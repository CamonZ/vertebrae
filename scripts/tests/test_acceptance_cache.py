"""Garage build cache contracts against an in-process S3 endpoint."""
from contextlib import redirect_stdout
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import io
import os
from pathlib import Path
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
from urllib.parse import parse_qs, urlsplit

SPEC = importlib.util.spec_from_file_location("acceptance_cache", Path(__file__).parents[1] / "acceptance_cache.py")
cache = importlib.util.module_from_spec(SPEC)
sys.modules["acceptance_cache"] = cache
SPEC.loader.exec_module(cache)

CREDENTIALS = ("test-access", "test-secret")
MASTER_PUSH = {"GITHUB_EVENT_NAME": "push", "GITHUB_REF": "refs/heads/master"}


class S3Handler(BaseHTTPRequestHandler):
    """Enough of S3 for one bucket. The server object holds objects, the request log and the fault to inject."""

    def log_message(self, *_args):
        pass

    def reply(self, status, body=b"", length=None):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body) if length is None else length))
        self.end_headers()
        self.wfile.write(body)

    def handle_request(self):
        url = urlsplit(self.path)
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        name = url.path.removeprefix("/ci-vertebrae").removeprefix("/")
        self.server.requests.append((self.command, name))
        signed = {key: self.headers[key] for key in ("x-amz-date", "x-amz-content-sha256")}
        expected = cache.authorization(self.command, self.headers["Host"], url.path, url.query, signed, CREDENTIALS)
        if self.headers["Authorization"] != expected:
            return self.reply(403, b"<Error><Code>AccessDenied</Code><Message>test-access</Message></Error>")
        if self.server.fault == "hang":
            self.server.release.wait(10)
            return self.reply(500)
        objects = self.server.objects
        if self.command == "PUT":
            if self.server.fault == "quota":
                return self.reply(403, b"<Error><Code>QuotaExceeded</Code></Error>")
            objects[name] = (body, len(self.server.requests))
            return self.reply(200)
        if self.command == "DELETE":
            del objects[name]
            return self.reply(204)
        if name:
            stored = objects[name][0]
            return self.reply(200, stored[:-1] if self.server.fault == "truncate" else stored, len(stored))
        if self.server.fault == "listing":
            return self.reply(200, b"not xml")
        prefix = parse_qs(url.query)["prefix"][0]
        items = "".join(f"<Contents><Key>{key}</Key><Size>{len(stored)}</Size>"
                        f"<LastModified>2026-01-01T00:00:00.{order:03}Z</LastModified></Contents>"
                        for key, (stored, order) in sorted(objects.items()) if key.startswith(prefix))
        self.reply(200, f'<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">{items}'
                        "<IsTruncated>false</IsTruncated></ListBucketResult>".encode())

    do_GET = do_PUT = do_DELETE = handle_request


class GarageCacheTests(unittest.TestCase):
    def setUp(self):
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), S3Handler)
        self.server.objects, self.server.requests, self.server.fault = {}, [], None
        self.server.release = threading.Event()
        threading.Thread(target=self.server.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.addCleanup(self.server.release.set)
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.env = {"PATH": os.environ["PATH"], "CI_S3_ENDPOINT": f"http://127.0.0.1:{self.server.server_port}",
                    "CI_S3_ACCESS_KEY_ID": CREDENTIALS[0], "CI_S3_SECRET_ACCESS_KEY": CREDENTIALS[1], **MASTER_PUSH}

    def invoke(self, command, key, suite="gui", directory=None, env=None, extra=()):
        """Run the CLI as the workflow does. Return its outputs; keep its log in self.log."""
        output = self.root / "output"
        output.write_text("")
        args = [command, suite, "--key", key, "--cache-dir", str(directory or self.root / "cache"), *extra]
        if command == "restore":
            args += ["--restore-prefix", "toolchain-"]
        log = io.StringIO()
        with patch.dict(os.environ, {**self.env, **(env or {}), "GITHUB_OUTPUT": str(output)}, clear=True), \
                redirect_stdout(log):
            self.assertEqual(cache.main(args), 0)
        self.log = log.getvalue()
        for credential in CREDENTIALS:
            self.assertNotIn(credential, self.log)
        return dict(line.split("=", 1) for line in output.read_text().splitlines())

    def source(self, content="unit"):
        directory = self.root / f"source-{content}"
        for path in ("forge/store", "cargo/registry", "forge/bin", "target"):
            (directory / path).mkdir(parents=True, exist_ok=True)
            (directory / path / "file").write_text(content)
        return directory

    def save(self, key, content="unit", **options):
        return self.invoke("save", key, directory=self.source(content), **options)

    def test_signature_matches_the_published_aws_example(self):
        # "GET Object" in the Amazon S3 Signature Version 4 documentation.
        headers = {"Range": "bytes=0-9", "x-amz-date": "20130524T000000Z", "x-amz-content-sha256": cache.EMPTY_SHA256}
        value = cache.authorization("GET", "examplebucket.s3.amazonaws.com", "/test.txt", "", headers,
                                    ("AKIAIOSFODNN7EXAMPLE", "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"), "us-east-1")
        self.assertTrue(value.endswith("Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"))

    def test_cold_then_warm_run_restores_only_the_cache_paths(self):
        self.assertEqual(self.invoke("restore", "toolchain-a"), {"available": "true"})
        self.assertEqual(self.save("toolchain-a"), {"stored": "true"})
        self.assertEqual(self.invoke("restore", "toolchain-a"),
                         {"available": "true", "hit": "true", "exact": "true", "matched-key": "toolchain-a"})
        restored = sorted(str(path.relative_to(self.root / "cache")) for path in (self.root / "cache").rglob("file"))
        self.assertEqual(restored, ["cargo/registry/file", "forge/store/file"])

    def test_changed_inputs_restore_the_newest_entry_of_the_same_suite_and_toolchain(self):
        self.save("toolchain-a", "old")
        self.save("toolchain-b", "new")
        self.save("other-c", "toolchain")
        self.assertEqual(self.invoke("restore", "toolchain-d")["matched-key"], "toolchain-b")
        self.assertEqual((self.root / "cache/forge/store/file").read_text(), "new")
        outputs = self.invoke("restore", "toolchain-a", suite="cli", directory=self.root / "cli")
        self.assertEqual(outputs, {"available": "true"})

    def test_stored_key_is_not_uploaded_again(self):
        self.save("toolchain-a")
        self.server.requests.clear()
        self.assertEqual(self.save("toolchain-a", "changed"), {"stored": "true"})
        self.assertEqual([method for method, _ in self.server.requests], ["GET"])

    def test_unusable_configuration_makes_no_request(self):
        for name in ("CI_S3_ENDPOINT", "CI_S3_ACCESS_KEY_ID", "CI_S3_SECRET_ACCESS_KEY"):
            with self.subTest(missing=name):
                self.assertEqual(self.invoke("restore", "toolchain-a", env={name: ""}), {})
                self.assertIn(f"{name} is not set", self.log)
        for endpoint in ("127.0.0.1:3900", "http://user:pass@127.0.0.1", "http://127.0.0.1/path", "ftp://127.0.0.1"):
            with self.subTest(endpoint=endpoint):
                self.assertEqual(self.invoke("restore", "toolchain-a", env={"CI_S3_ENDPOINT": endpoint}), {})
        self.assertEqual(self.server.requests, [])

    def test_only_master_pushes_write(self):
        for env in ({"GITHUB_EVENT_NAME": "pull_request"}, {"GITHUB_REF": "refs/heads/topic"},
                    {"GITHUB_EVENT_NAME": "workflow_dispatch"}):
            with self.subTest(env=env):
                self.assertEqual(self.save("toolchain-a", env=env), {})
        self.assertEqual(self.server.requests, [])

    def test_unavailable_storage_falls_back_without_a_partial_cache(self):
        self.save("toolchain-a")
        with patch.object(cache, "SOCKET_TIMEOUT_SECONDS", 0.2):
            for fault in ("hang", "listing", "truncate"):
                with self.subTest(fault=fault):
                    self.server.fault = fault
                    self.assertNotIn("hit", self.invoke("restore", "toolchain-a"))
                    self.assertNotIn("corrupt-entry", self.invoke("restore", "toolchain-a"))
                    self.assertFalse((self.root / "cache").exists())
        self.assertEqual(self.invoke("restore", "toolchain-a", env={"CI_S3_SECRET_ACCESS_KEY": "wrong"}), {})
        self.assertIn("403 AccessDenied", self.log)
        self.assertEqual(self.invoke("restore", "toolchain-a", env={"CI_S3_ENDPOINT": "http://127.0.0.1:1"}), {})

    def test_transfers_stop_at_their_deadline(self):
        self.save("toolchain-a")
        with patch.object(cache, "RESTORE_TIMEOUT_SECONDS", -1):
            self.assertEqual(self.invoke("restore", "toolchain-a"), {"available": "true"})
        with patch.object(cache, "SAVE_TIMEOUT_SECONDS", -1):
            self.assertEqual(self.save("toolchain-b"), {})
        self.assertIn("deadline", self.log)

    def test_corrupt_entry_is_rejected_then_replaced(self):
        name = f"build/gui/toolchain-a/{'0' * 64}.tar.zst"
        garbage = b"checksum matches but this is no archive"
        broken = f"build/gui/toolchain-a/{hashlib.sha256(garbage).hexdigest()}.tar.zst"
        for case, key, body in (("checksum", name, b"altered"), ("archive", broken, garbage)):
            with self.subTest(case=case):
                self.server.objects = {key: (body, 1)}
                outputs = self.invoke("restore", "toolchain-a")
                self.assertEqual(outputs, {"available": "true", "corrupt-entry": key})
                self.assertFalse((self.root / "cache").exists())
                self.assertEqual(self.save("toolchain-a", extra=("--corrupt-entry", key)), {"stored": "true"})
                self.assertNotIn(key, self.server.objects)
                self.assertEqual(len(self.server.objects), 1)

    def test_retention_is_bounded_per_suite(self):
        self.save("toolchain-a", suite="cli")
        for key in "abcd":
            self.save(f"toolchain-{key}")
        kept = [name.split("/")[1:3] for name in sorted(self.server.objects)]
        self.assertEqual(kept, [["cli", "toolchain-a"], ["gui", "toolchain-c"], ["gui", "toolchain-d"]])

        size = len(self.server.objects[next(name for name in self.server.objects if "/gui/" in name)][0])
        with patch.dict(cache.SUITE_BUDGET_BYTES, gui=size + size // 2):
            self.save("toolchain-e")
        self.assertEqual([name.split("/")[2] for name in self.server.objects if "/gui/" in name], ["toolchain-e"])
        with patch.dict(cache.SUITE_BUDGET_BYTES, gui=1):
            self.assertEqual(self.save("toolchain-f"), {})
        self.assertEqual(len(self.server.objects), 2)
        # The bucket is shared by all suites within a 9 GiB quota.
        self.assertLess(sum(cache.SUITE_BUDGET_BYTES.values()), 9 * cache.GIB)

    def test_refused_upload_is_not_reported_as_stored(self):
        self.server.fault = "quota"
        self.assertEqual(self.save("toolchain-a"), {})
        self.assertIn("403 QuotaExceeded", self.log)

    def test_timings_are_added_to_the_summary(self):
        timings, summary = self.root / "timings.jsonl", self.root / "summary"
        timings.write_text('{"phase": "build", "duration_seconds": 12.5, "exit_code": 0}\n')
        with patch.dict(os.environ, {"GITHUB_STEP_SUMMARY": str(summary)}), redirect_stdout(io.StringIO()):
            self.assertEqual(cache.main(["timings", str(timings)]), 0)
            self.assertEqual(cache.main(["timings", str(self.root / "missing")]), 0)
        self.assertEqual(summary.read_text(), "- build: 12.5s (exit 0)\n")


if __name__ == "__main__":
    unittest.main()
