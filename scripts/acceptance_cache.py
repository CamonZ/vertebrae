#!/usr/bin/env python3
"""Store acceptance build caches in the homelab's Garage bucket.

Every failure is reported and leaves the build to fall back to GitHub's cache or a clean build.
An entry is named by its checksum, so it is never overwritten and is verified before extraction.
"""

import argparse
from dataclasses import dataclass
import datetime
import hashlib
import hmac
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time
from urllib.parse import quote, urlsplit
import xml.etree.ElementTree as ElementTree

BUCKET = "ci-vertebrae"
REGION = "garage"
GIB = 1024 ** 3
# Suites save concurrently, so each owns a fixed share. Together they leave 1 GiB of the 9 GiB quota free.
SUITE_BUDGET_BYTES = {"cli": 2 * GIB, "daemon": 2 * GIB, "gui": 4 * GIB}
ENTRIES_PER_SUITE = 2
CACHE_PATHS = ("cargo/registry", "cargo/git", "npm", "forge/store", "forge/native-cache")
SOCKET_TIMEOUT_SECONDS = 15
RESTORE_TIMEOUT_SECONDS = 120
SAVE_TIMEOUT_SECONDS = 240
EMPTY_SHA256 = hashlib.sha256(b"").hexdigest()
CHUNK_BYTES = 1024 * 1024
KEY_PATTERN = re.compile(r"[A-Za-z0-9._-]+")


class CacheError(Exception):
    """The cache cannot serve this request. The message is safe to log."""


class CorruptEntry(CacheError):
    """A stored entry does not match its checksum or cannot be extracted."""


@dataclass(frozen=True)
class Entry:
    name: str
    size: int
    modified: str

    @property
    def cache_key(self):
        return self.name.split("/")[2]

    @property
    def sha256(self):
        return self.name.rsplit("/", 1)[1].removesuffix(".tar.zst")


def suite_prefix(suite):
    return f"build/{suite}/"


def authorization(method, host, path, query, headers, credentials, region=REGION):
    """AWS Signature Version 4 for one request. Headers must include x-amz-date and x-amz-content-sha256."""
    access_key, secret_key = credentials
    signed = {name.lower(): value for name, value in {**headers, "host": host}.items()}
    names = ";".join(sorted(signed))
    canonical = "\n".join([method, quote(path, safe="/-_.~"), query,
                           *(f"{name}:{signed[name]}" for name in sorted(signed)), "",
                           names, signed["x-amz-content-sha256"]])
    timestamp = signed["x-amz-date"]
    scope = f"{timestamp[:8]}/{region}/s3/aws4_request"
    to_sign = "\n".join(["AWS4-HMAC-SHA256", timestamp, scope, hashlib.sha256(canonical.encode()).hexdigest()])
    key = f"AWS4{secret_key}".encode()
    for part in (*scope.split("/"), to_sign):
        key = hmac.new(key, part.encode(), hashlib.sha256).digest()
    return f"AWS4-HMAC-SHA256 Credential={access_key}/{scope},SignedHeaders={names},Signature={key.hex()}"


class DeadlineReader:
    """Bound a whole upload; the socket timeout only bounds one stalled write."""

    def __init__(self, source, deadline):
        self.source = source
        self.deadline = deadline

    def read(self, size=-1):
        check_deadline(self.deadline)
        return self.source.read(size)


def check_deadline(deadline):
    if time.monotonic() > deadline:
        raise CacheError("the transfer exceeded its deadline")


class Garage:
    """Path-style S3 client for one bucket."""

    def __init__(self, endpoint, credentials):
        url = urlsplit(endpoint)
        if url.scheme != "http" or not url.hostname or url.username or url.path.strip("/") or url.query:
            raise CacheError("CI_S3_ENDPOINT must be http://host:port")
        self.host = url.netloc
        self.credentials = credentials

    @classmethod
    def from_env(cls, env):
        """Connect with the runner's endpoint and the step's credentials, or explain which is missing."""
        for name in ("CI_S3_ENDPOINT", "CI_S3_ACCESS_KEY_ID", "CI_S3_SECRET_ACCESS_KEY"):
            if not env.get(name):
                raise CacheError(f"{name} is not set")
        return cls(env["CI_S3_ENDPOINT"], (env["CI_S3_ACCESS_KEY_ID"], env["CI_S3_SECRET_ACCESS_KEY"]))

    def request(self, method, name="", query=None, body=None, size=0, sha256=EMPTY_SHA256):
        path = f"/{BUCKET}/{name}" if name else f"/{BUCKET}"
        encoded = "&".join(f"{quote(key, safe='-_.~')}={quote(value, safe='-_.~')}"
                           for key, value in sorted((query or {}).items()))
        now = datetime.datetime.now(datetime.timezone.utc)
        headers = {"x-amz-date": now.strftime("%Y%m%dT%H%M%SZ"), "x-amz-content-sha256": sha256}
        headers["Authorization"] = authorization(method, self.host, path, encoded, headers, self.credentials)
        if body is not None:
            headers["Content-Length"] = str(size)
        connection = http.client.HTTPConnection(self.host, timeout=SOCKET_TIMEOUT_SECONDS, blocksize=CHUNK_BYTES)
        try:
            connection.request(method, quote(path) + (f"?{encoded}" if encoded else ""), body=body, headers=headers)
            response = connection.getresponse()
            if response.status >= 300:
                # Error bodies can echo the signed request. Report only the S3 error code.
                code = re.search(rb"<Code>(\w+)</Code>", response.read(65536))
                raise CacheError(f"{method} returned {response.status} {code[1].decode() if code else ''}".strip())
            return connection, response
        except (OSError, http.client.HTTPException) as error:
            connection.close()
            raise CacheError(f"{method} failed: {type(error).__name__}") from error
        except BaseException:
            connection.close()
            raise

    def call(self, *args, **kwargs):
        connection, response = self.request(*args, **kwargs)
        try:
            return response.read()
        except (OSError, http.client.HTTPException) as error:
            raise CacheError(f"reading a response failed: {type(error).__name__}") from error
        finally:
            connection.close()

    def entries(self, prefix):
        """List entries, newest first."""
        body = self.call("GET", query={"list-type": "2", "prefix": prefix})
        try:
            root = ElementTree.fromstring(body)
            if root.findtext("{*}IsTruncated") == "true":
                raise CacheError(f"too many entries under {prefix}")
            found = [Entry(item.findtext("{*}Key"), int(item.findtext("{*}Size")), item.findtext("{*}LastModified"))
                     for item in root.iterfind("{*}Contents")]
        except (ElementTree.ParseError, TypeError, ValueError) as error:
            raise CacheError("the bucket listing is invalid") from error
        pattern = re.compile(r"build/\w+/[A-Za-z0-9._-]+/[0-9a-f]{64}\.tar\.zst")
        return sorted((entry for entry in found if pattern.fullmatch(entry.name)),
                      key=lambda entry: entry.modified, reverse=True)

    def download(self, entry, target, deadline):
        """Fetch an entry and verify it against the checksum in its name."""
        digest = hashlib.sha256()
        connection, response = self.request("GET", entry.name)
        try:
            with target.open("wb") as output:
                while chunk := response.read(CHUNK_BYTES):
                    check_deadline(deadline)
                    digest.update(chunk)
                    output.write(chunk)
            # A sized read() returns a short body instead of raising IncompleteRead.
            if target.stat().st_size != int(response.headers["Content-Length"]):
                raise CacheError("the download was truncated")
        except (OSError, http.client.HTTPException) as error:
            raise CacheError(f"download failed: {type(error).__name__}") from error
        finally:
            connection.close()
        if digest.hexdigest() != entry.sha256:
            raise CorruptEntry(f"{entry.name} does not match its checksum")

    def upload(self, name, source, size, sha256, deadline):
        with source.open("rb") as body:
            self.call("PUT", name, body=DeadlineReader(body, deadline), size=size, sha256=sha256)

    def delete(self, name):
        self.call("DELETE", name)


def pipeline(producer, consumer):
    """Run producer | consumer and return whether both succeeded."""
    with subprocess.Popen(producer, stdout=subprocess.PIPE) as source:
        try:
            status = subprocess.run(consumer, stdin=source.stdout).returncode
        finally:
            source.stdout.close()
    return status == 0 and source.returncode == 0


def pack(cache_dir, archive):
    paths = [path for path in CACHE_PATHS if (cache_dir / path).is_dir()]
    if not paths:
        raise CacheError("there is nothing to save")
    if not pipeline(["tar", "-cf", "-", "-C", str(cache_dir), *paths],
                    ["zstd", "-q", "-T0", "-o", str(archive)]):
        raise CacheError("the cache could not be archived")


def unpack(archive, cache_dir):
    """Extract beside the cache directory, so a failure leaves no partial cache behind."""
    if cache_dir.exists() and any(cache_dir.iterdir()):
        raise CacheError(f"{cache_dir} is not empty")
    cache_dir.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cache_dir.parent) as directory:
        staging = Path(directory) / "cache"
        staging.mkdir()
        if not pipeline(["zstd", "-q", "-d", "-c", str(archive)], ["tar", "-xf", "-", "-C", str(staging)]):
            raise CorruptEntry("the archive could not be extracted")
        if cache_dir.exists():
            cache_dir.rmdir()
        staging.rename(cache_dir)


def file_sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def restore(garage, suite, key, restore_prefix, cache_dir):
    """Restore the exact entry, or the newest one sharing the prefix. Return the step's outputs."""
    deadline = time.monotonic() + RESTORE_TIMEOUT_SECONDS
    entries = garage.entries(f"{suite_prefix(suite)}{restore_prefix}")
    # From here the bucket is known to be usable, so a trusted build may save to it.
    outputs = {"available": "true"}
    entry = next((entry for entry in entries if entry.cache_key == key), None) or next(iter(entries), None)
    if entry is None:
        report("Garage restore: miss")
        return outputs

    try:
        with tempfile.TemporaryDirectory(dir=cache_dir.parent) as directory:
            archive = Path(directory) / "cache.tar.zst"
            started = time.monotonic()
            garage.download(entry, archive, deadline)
            downloaded = time.monotonic()
            unpack(archive, cache_dir)
    except CorruptEntry as error:
        report(f"Garage restore: rejected a corrupt entry ({error})")
        return {**outputs, "corrupt-entry": entry.name}
    except CacheError as error:
        report(f"Garage restore: failed ({error})")
        return outputs
    exact = entry.cache_key == key
    report(f"Garage restore: {'exact' if exact else 'partial'} hit on {entry.cache_key}, {entry.size} bytes, "
           f"downloaded and verified in {downloaded - started:.1f}s, extracted in {time.monotonic() - downloaded:.1f}s")
    return {**outputs, "hit": "true", "exact": str(exact).lower(), "matched-key": entry.cache_key}


def save(garage, suite, key, cache_dir, corrupt_entry=""):
    """Store a new entry within the suite's share of the bucket. Return the step's outputs."""
    entries = garage.entries(suite_prefix(suite))
    expired = [entry for entry in entries if entry.name == corrupt_entry]
    entries = [entry for entry in entries if entry.name != corrupt_entry]
    if any(entry.cache_key == key for entry in entries):
        report(f"Garage save: {key} is already stored")
        return {"stored": "true"}

    with tempfile.TemporaryDirectory(dir=cache_dir.parent) as directory:
        archive = Path(directory) / "cache.tar.zst"
        started = time.monotonic()
        pack(cache_dir, archive)
        size = archive.stat().st_size
        sha256 = file_sha256(archive)
        packed = time.monotonic()
        budget = SUITE_BUDGET_BYTES[suite] - size
        if budget < 0:
            raise CacheError(f"{size} bytes exceed the {suite} budget")
        for position, entry in enumerate(entries, start=1):
            budget -= entry.size
            if position >= ENTRIES_PER_SUITE or budget < 0:
                expired.append(entry)
        # Free the space first: an upload beyond the bucket quota is refused.
        for entry in expired:
            garage.delete(entry.name)
        garage.upload(f"{suite_prefix(suite)}{key}/{sha256}.tar.zst", archive, size, sha256,
                      time.monotonic() + SAVE_TIMEOUT_SECONDS)
    report(f"Garage save: stored {key}, {size} bytes, packed in {packed - started:.1f}s, "
           f"uploaded in {time.monotonic() - packed:.1f}s, removed {len(expired)} old entries")
    return {"stored": "true"}


def report(message):
    print(message, flush=True)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a") as output:
            output.write(f"- {message}\n")


def report_timings(path):
    """Add the build's phase durations to the job summary."""
    if path.exists():
        for line in path.read_text().splitlines():
            record = json.loads(line)
            report(f"{record['phase']}: {record['duration_seconds']}s (exit {record['exit_code']})")


def trusted_push(env):
    return env.get("GITHUB_EVENT_NAME") == "push" and env.get("GITHUB_REF") == "refs/heads/master"


def cache_name(value):
    if not KEY_PATTERN.fullmatch(value):
        raise argparse.ArgumentTypeError("expected letters, digits, '.', '_' or '-'")
    return value


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("restore", "save"):
        options = commands.add_parser(command)
        options.add_argument("suite", choices=SUITE_BUDGET_BYTES)
        options.add_argument("--key", type=cache_name, required=True)
        options.add_argument("--cache-dir", type=Path, required=True)
        if command == "restore":
            options.add_argument("--restore-prefix", type=cache_name, required=True)
        else:
            options.add_argument("--corrupt-entry", default="", help="Entry that restore rejected; replaced by this save")
    commands.add_parser("timings").add_argument("path", type=Path)
    args = parser.parse_args(argv)
    if args.command == "timings":
        report_timings(args.path)
        return 0

    try:
        if args.command == "save" and not trusted_push(os.environ):
            raise CacheError("only pushes to master may save")
        garage = Garage.from_env(os.environ)
        if args.command == "restore":
            outputs = restore(garage, args.suite, args.key, args.restore_prefix, args.cache_dir)
        else:
            outputs = save(garage, args.suite, args.key, args.cache_dir, args.corrupt_entry)
    except (CacheError, OSError) as error:
        report(f"Garage {args.command}: skipped ({error})")
        return 0
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        output.writelines(f"{name}={value}\n" for name, value in outputs.items())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
