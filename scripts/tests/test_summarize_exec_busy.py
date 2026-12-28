"""ETXTBSY launch failures are named in the Rust CI job summaries."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest

from test_ci_tla_conform import CI_WORKFLOW, REPO_ROOT, parse_ci_jobs

SCRIPT = "scripts/summarize-exec-busy.py"
FIXTURES = Path(__file__).parent / "fixtures"
NODE_LOG = (FIXTURES / "exec-busy-node-161618780119.log").read_text(encoding="utf-8")
RUST_LOG = (FIXTURES / "exec-busy-rust-161618780138.log").read_text(encoding="utf-8")
NODE_TESTS = [
    "daemon_recovery_conforms_and_drains_once",
    "everystate_conform_jsonl_trace_for_retries_crashes_and_double_turn_ended",
]
RUST_TESTS = [
    "local_daemon::tests::a_failed_enrollment_reports_the_error_line_not_the_trailing_hint",
    "local_daemon::tests::enrollment_status_parses_what_the_daemon_reports",
]
NODE = "Node `spawn ETXTBSY`"
RUST = "`Text file busy` (os error 26)"


def failed_test(name: str, output: str) -> str:
    return (
        f"failures:\n\n---- {name} stdout ----\n{output}\n\n"
        f"failures:\n    {name}\n\ntest result: FAILED. 0 passed; 1 failed\n"
    )


class SummarizeExecBusyTests(unittest.TestCase):
    def summarize(self, log: str | bytes, *args: str) -> str:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "job.log"
            path.write_bytes(log if isinstance(log, bytes) else log.encode())
            return subprocess.check_output(
                [sys.executable, REPO_ROOT / SCRIPT, path, *args], text=True
            )

    def entries(self, log: str | bytes) -> list[str]:
        return [line for line in self.summarize(log).splitlines() if line.startswith("- ")]

    def test_names_each_failed_test_in_the_sampled_jobs(self):
        self.assertEqual(self.entries(NODE_LOG), [f"- `{test}`: {NODE}" for test in NODE_TESTS])
        self.assertEqual(self.entries(RUST_LOG), [f"- `{test}`: {RUST}" for test in RUST_TESTS])

    def test_links_the_job_only_when_a_url_is_given(self):
        url = "https://github.com/o/r/actions/runs/1/job/2"
        self.assertIn(f"[Job log]({url})", self.summarize(RUST_LOG, url))
        self.assertNotIn("Job log", self.summarize(RUST_LOG))

    def test_recognizes_other_spellings_of_the_same_error(self):
        for output, cause in (
            ("Error: spawn /tmp/fake ETXTBSY", NODE),
            ("Error: spawnSync /tmp/fake ETXTBSY", NODE),
            ('Os { code: 26, kind: ExecutableFileBusy, message: "Text file busy" }', RUST),
        ):
            with self.subTest(output):
                self.assertEqual(self.entries(failed_test("a::b", output)), [f"- `a::b`: {cause}"])

    def test_unrelated_failures_add_nothing(self):
        for log in (
            "",
            failed_test("a::b", "assertion failed: left == right"),
            failed_test("a::b", "Error: spawn ENOENT"),
            failed_test("a::b", "Permission denied (os error 13)"),
            "test auth::retries_etxtbsy ... ok\n" + failed_test("a::b", "token expired"),
            'error: unused\n12 |     "Text file busy (os error 26)"\n   |     ^^^^\n',
        ):
            with self.subTest(log):
                self.assertEqual(self.summarize(log, "https://example.test"), "")

    def test_only_the_affected_test_is_named(self):
        log = failed_test("a::other", "token expired") + failed_test("a::busy", "spawn ETXTBSY")
        self.assertEqual(self.entries(log), [f"- `a::busy`: {NODE}"])

    def test_a_launch_failure_outside_a_test_is_not_blamed_on_one(self):
        log = failed_test("a::b", "token expired") + "forge: Text file busy (os error 26)\n"
        self.assertEqual(self.entries(log), [f"- Outside a failed test: {RUST}"])

    def test_captured_output_never_reaches_the_summary(self):
        output = "TOKEN=hunter2 spawn /home/me/hunter2 ETXTBSY\nhunter2: Text file busy"
        summary = self.summarize(failed_test("a::b", output).encode() + b"\xff\n")
        self.assertIn("`a::b`", summary)
        self.assertNotIn("hunter2", summary)


class WorkflowTests(unittest.TestCase):
    """Run the workflow's own shell for both jobs against a stubbed validate.sh."""

    def steps(self, job: str, step_id: str) -> tuple[str, str]:
        blocks = re.split(r"^      - ", parse_ci_jobs(CI_WORKFLOW.read_text())[job], flags=re.M)
        run = next(b for b in blocks if f"        id: {step_id}\n" in b)
        report = next(b for b in blocks if b.startswith("name: Report busy executables\n"))
        self.assertEqual(blocks.index(report), blocks.index(run) + 1)
        self.assertIn(f"if: failure() && steps.{step_id}.outcome == 'failure'", report)
        self.assertIn("JOB_ID: ${{ job.check_run_id }}", report)
        for block in (run, report):
            self.assertIn("        shell: bash\n", block)
            self.assertNotIn("continue-on-error", block)
        return tuple(
            textwrap.dedent(b.split("        run: |\n", 1)[1]) for b in (run, report)
        )

    def run_job(self, job: str, step_id: str, log: str, code: int, job_id: str = "2"):
        run, report = self.steps(job, step_id)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir()
            (root / "bin").mkdir()
            shutil.copy2(REPO_ROOT / SCRIPT, root / SCRIPT)
            (root / "sample.log").write_text(log, encoding="utf-8")
            calls = root / "calls"
            for path, body in {
                # Half on each stream: both must be captured.
                "scripts/validate.sh": f'echo "$1" >> calls\necho out\ncat sample.log >&2\nexit {code}',
                "bin/runuser": 'while [ "$1" != -- ]; do shift; done\nshift\nexec "$@"',
                "bin/ccache": "exit 0",
            }.items():
                (root / path).write_text(f"#!/bin/sh\n{body}\n")
                (root / path).chmod(0o755)
            summary = root / "summary.md"
            env = {
                **os.environ,
                "PATH": f"{root / 'bin'}:{os.environ['PATH']}",
                "RUNNER_TEMP": tmp,
                "GITHUB_STEP_SUMMARY": str(summary),
                "GITHUB_SERVER_URL": "https://github.com",
                "GITHUB_REPOSITORY": "o/r",
                "GITHUB_RUN_ID": "1",
                "JOB_ID": job_id,
            }
            bash = ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c"]
            result = subprocess.run([*bash, run], cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(result.stdout, "out\n" + log, "the job log must stay complete")
            self.assertEqual(calls.read_text(), f"{step_id}\n", "a failed job must not be retried")
            subprocess.run([*bash, report], cwd=root, env=env, check=True)
            return result.returncode, summary.read_text(encoding="utf-8")

    def test_jobs_keep_their_exit_code_and_report_the_failure(self):
        for job, step_id, log, tests in (
            ("rust", "rust-checks", RUST_LOG, RUST_TESTS),
            ("rust-coverage", "rust-coverage", NODE_LOG, NODE_TESTS),
        ):
            with self.subTest(job):
                code, summary = self.run_job(job, step_id, log, 101)
                self.assertEqual(code, 101)
                for test in tests:
                    self.assertIn(f"`{test}`", summary)
                self.assertIn("(https://github.com/o/r/actions/runs/1/job/2)", summary)

                _, summary = self.run_job(job, step_id, log, 101, job_id="")
                self.assertIn("(https://github.com/o/r/actions/runs/1)", summary)

                self.assertEqual(self.run_job(job, step_id, "token expired\n", 1), (1, ""))
                self.assertEqual(self.run_job(job, step_id, "ok\n", 0), (0, ""))


if __name__ == "__main__":
    unittest.main()
