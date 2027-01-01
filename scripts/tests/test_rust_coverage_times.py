"""Rust coverage logs are split into phases, with the tests they ran."""
import csv
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from test_ci_tla_conform import REPO_ROOT

SCRIPT = REPO_ROOT / "scripts/rust-coverage-times.py"
HASH = "0123456789abcdef"
SETUP = [
    (0, "##[group]Run timeout 4m python3 scripts/acceptance_cache.py restore"),
    (8, "- Source: Garage, restored in 8s"),
    (9, "##[group]Run ccache --zero-stats"),
]
BUILD = [
    (10, "\x1b[1m\x1b[92m   Compiling\x1b[0m libc v0.2.182"),
    (89, "\x1b[1m\x1b[92m    Finished\x1b[0m `test` profile [unoptimized] target(s) in 1m 19s"),
]


def target(at: int, name: str, *tests: str, source: str = "src/lib.rs", status: str = "ok") -> list[tuple[int, str]]:
    failed = len(tests) if status == "FAILED" else 0
    lines = [f"     Running unittests {source} (target/llvm-cov/debug/deps/{name}-{HASH})"]
    lines += [f"test {test} ... {status}" for test in tests]
    if failed:
        lines += ["failures:", "", f"---- {tests[0]} stdout ----", "    not_a_test", ""]
        lines += ["failures:", *(f"    {test}" for test in tests), ""]
    lines.append(
        f"test result: {status}. {len(tests) - failed} passed; {failed} failed; 1 ignored; "
        "0 measured; 0 filtered out; finished in 1.00s"
    )
    return [(at, line) for line in lines]


COMMAND_REPORT = [
    (200, "real\t3m11.000s"),
    (230, "TOTAL   248329   34524   86.10%   19200   3091   83.90%   164474   21262   87.07%   0   0   -"),
]
REPORT = COMMAND_REPORT + [
    (260, "##[group]Run {"),
    (300, "real\t9m0.000s"),
]


class RustCoverageTimesTests(unittest.TestCase):
    def measure(self, *logs: list[tuple[int, str]]) -> list[dict[str, str]]:
        with tempfile.TemporaryDirectory() as tmp:
            paths = []
            for number, log in enumerate(logs):
                path = Path(tmp) / f"{number}.txt"
                path.write_text("".join(
                    f"2027-01-01T14:{at // 60:02}:{at % 60:02}.1234567Z {text}\n" for at, text in log
                ), encoding="utf-8-sig")
                paths.append(str(path))
            output = subprocess.check_output([sys.executable, str(SCRIPT), *paths], text=True)
        return list(csv.DictReader(io.StringIO(output)))

    def test_a_passing_job_has_every_phase(self):
        [row] = self.measure(SETUP + BUILD + target(90, "one", "a", "b") + target(95, "two", "c") + REPORT)

        self.assertEqual(
            {key: row[key] for key in ("restore_s", "compile_s", "test_s", "report_s")},
            {"restore_s": "8", "compile_s": "80.0", "test_s": "111.0", "report_s": "60.0"},
        )
        self.assertEqual((row["passed"], row["failed"], row["ignored"]), ("3", "0", "2"))
        self.assertEqual((row["line_coverage"], row["failures"]), ("87.07%", ""))

    def test_output_of_the_command_alone_runs_from_its_first_line_to_its_last(self):
        log = BUILD + target(90, "one", "a") + COMMAND_REPORT
        row, ended = self.measure(log, log + [(260, "done")])

        self.assertEqual(
            {key: row[key] for key in ("restore_s", "compile_s", "test_s", "report_s")},
            {"restore_s": "", "compile_s": "79.0", "test_s": "111.0", "report_s": "30.0"},
        )
        self.assertEqual(row["line_coverage"], "87.07%")
        self.assertEqual(ended, row | {"log": "1", "report_s": "60.0"})

    def test_a_failed_job_names_its_tests_and_has_no_report(self):
        log = SETUP + BUILD + target(90, "one", "a::slow", "a::late", status="FAILED")
        [row] = self.measure(log + [(200, "real\t3m11.000s"), (201, "##[error]Process completed with exit code 101.")])

        self.assertEqual((row["failures"], row["failed"]), ("a::late a::slow", "2"))
        self.assertEqual((row["test_s"], row["report_s"], row["line_coverage"]), ("111.0", "", ""))

    def test_selection_ignores_order_and_result_but_not_the_tests_or_their_target(self):
        def log(name: str, *tests: str, status: str = "ok") -> list[tuple[int, str]]:
            return SETUP + BUILD + target(90, name, *tests, status=status) + REPORT

        first, reordered, failed, fewer, moved = (row["selection"] for row in self.measure(
            log("one", "a", "b"), log("one", "b", "a"), log("one", "a", "b", status="FAILED"),
            log("one", "a"), log("two", "a", "b"),
        ))

        self.assertEqual({first, reordered, failed}, {first})
        self.assertEqual(len({first, fewer, moved}), 3)


if __name__ == "__main__":
    unittest.main()
