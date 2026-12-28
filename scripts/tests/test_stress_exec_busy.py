"""The Linux ETXTBSY stress run notices every failure and never hides one."""
import importlib.util
import subprocess
import sys
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/stress-exec-busy.py"
FIXTURES = Path(__file__).parent / "fixtures"

spec = importlib.util.spec_from_file_location("stress_exec_busy", SCRIPT)
stress = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = stress
spec.loader.exec_module(stress)


def result(passed: int, failed: int = 0, ignored: int = 0) -> str:
    word = "FAILED" if failed else "ok"
    return f"test result: {word}. {passed} passed; {failed} failed; {ignored} ignored; 0 measured\n"


def cell(revision: str, *runs) -> "stress.Cell":
    made = stress.Cell("fixtures", "normal", revision, 2, ["test-binary"])
    made.add(list(runs))
    return made


CLEAN = stress.Run(1.0, [], None)
BUSY = stress.Run(1.0, [("a", "busy")], None)
DETECTED = {"name": "launcher", "mode": "normal", "detected": True}


class JudgeTests(unittest.TestCase):
    def test_finds_the_failures_ci_reported(self):
        for name, total in (("exec-busy-rust-161618780138", 25), ("exec-busy-node-161618780119", None)):
            log = (FIXTURES / f"{name}.log").read_text(encoding="utf-8")
            if total is None:
                total = sum(map(int, stress.RESULT.search(log).groups()[:2]))
            busy, other = stress.judge(log, 101, total)
            self.assertEqual((len(busy), other), (2, None), name)

    def test_a_clean_run_passes(self):
        self.assertEqual(stress.judge(result(2), 0, 2), ([], None))

    def test_a_skipped_missing_or_unfinished_test_is_a_failure(self):
        for output, code in ((result(1, ignored=1), 0), (result(1), 0), ("", 0), ("", -9), (result(2), None)):
            self.assertIsNotNone(stress.judge(output, code, 2)[1], (output, code))

    def test_another_failure_is_not_counted_as_busy(self):
        log = (
            "---- a stdout ----\nText file busy\n\n---- b stdout ----\nassertion failed\n"
            "\nfailures:\n    a\n    b\n\n" + result(0, 2)
        )
        busy, other = stress.judge(log, 101, 2)
        self.assertEqual([test for test, _ in busy], ["a"])
        self.assertEqual(other, "failed without ETXTBSY: b")

    def test_a_passing_test_that_printed_the_error_still_counts(self):
        busy, _ = stress.judge("---- a stdout ----\nspawn /x ETXTBSY\n\n" + result(2), 0, 2)
        self.assertEqual([test for test, _ in busy], ["a"])


class VerdictTests(unittest.TestCase):
    def test_only_the_fixed_revision_must_be_clean(self):
        self.assertEqual(stress.verdict([cell("baseline", BUSY), cell("fixed", CLEAN)], [DETECTED]), [])
        self.assertEqual(len(stress.verdict([cell("fixed", BUSY)], [DETECTED])), 1)
        self.assertEqual(len(stress.verdict([cell("fixed", stress.Run(1.0, [], "timed out"))], [])), 1)

    def test_an_unnoticed_open_writer_or_an_empty_run_fails(self):
        self.assertEqual(len(stress.verdict([], [{**DETECTED, "detected": False}])), 1)
        self.assertEqual(len(stress.verdict([stress.Cell("fixtures", "normal", "fixed", 2, [])], [])), 1)

    def test_the_report_says_when_the_baseline_did_not_fail(self):
        def report(baseline):
            cells = [cell("baseline", baseline), cell("fixed", CLEAN)]
            return stress.render({
                "revisions": {"baseline": "a" * 40, "fixed": "b" * 40},
                "threads": 8,
                "jobs": 4,
                "run_seconds": 2.0,
                "build_seconds": {},
                "host": "Linux",
                "cells": [stress.dataclasses.asdict(each) for each in cells],
                "controls": [DETECTED],
                "problems": [],
            })

        self.assertIn("Baseline race not reproduced: normal fixtures", report(CLEAN))
        self.assertNotIn("not reproduced", report(BUSY))
        self.assertIn("| normal | fixtures | 2 / 2 | 1 / 1 | 1 / 0 | 1 / 0 | 0 / 0 | 1 / 1 |", report(BUSY))


class CommandTests(unittest.TestCase):
    def test_every_suite_has_an_iteration_count(self):
        self.assertEqual(stress.ITERATIONS.keys(), {*stress.FIXTURES, *stress.EVERYSTATE})

    def test_the_run_is_bounded(self):
        for option in ("--scale", "--jobs", "--threads", "--timeout"):
            refused = subprocess.run([sys.executable, SCRIPT, option, "0"], capture_output=True, text=True)
            self.assertIn("must be at least 1", refused.stderr)


if __name__ == "__main__":
    unittest.main()
