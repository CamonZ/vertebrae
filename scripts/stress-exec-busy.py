#!/usr/bin/env python3
"""Stress concurrent test executable launches on Linux before and after the ETXTBSY fixes.

Usage: scripts/stress-exec-busy.py [--scale N] [--threads N] [--work DIR]

Builds a baseline and a fixed revision, normally and with coverage
instrumentation, then runs the same tests from both, alternating between the
revisions. Before that it holds a launched file open for writing on purpose, to
prove that this script would notice the failure.

It exits with 1 when the fixed revision fails any test, when a test is skipped,
or when the deliberate failure goes unnoticed. Nothing is retried. A baseline
that never fails is reported, but is not an error: the race depends on timing.
docs/testing.md describes the setup and the last results.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import dataclasses
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import signal
import subprocess
import sys
import time

REPO_ROOT = Path(__file__).resolve().parents[1]
# master just before the first ETXTBSY fix.
BASELINE = "6d8f025ca0374d4d63a0eb7d5bbea88d81ecdac0"
MODES = ("normal", "instrumented")

# Library tests that launch an executable the test created, by package.
FIXTURES = {
    "gui": ["local_daemon::tests::"],
    "vertebrae-github": ["auth::tests::"],
    "vertebrae-harness": ["claude::tests::", "codex::launcher::", "codex::models::", "model_picker::"],
    "vertebrae-code-scoring": ["scorer::"],
    "vertebrae-daemon": [
        "actors::project_supervisor::tests::startup::",
        "reviews::tests::",
        "script_host::cmd::",
        "script_host::code::tests::",
    ],
    "vertebrae-installer": ["claude_plugin_dir::"],
    "vertebrae-chat-runtime": ["harnesses::claude::"],
}
# These launch no executable a test created, and sometimes fail on both revisions
# because they read a story's status before it changes.
UNRELATED = "reviews::tests::stories::"
# Integration tests of vertebrae-chat-runtime that run `everystate conform`.
TURN_DELIVERY = [
    "daemon_recovery_conforms_and_drains_once",
    "everystate_conform_jsonl_trace_for_retries_crashes_and_double_turn_ended",
    "paused_discard_conforms_through_client",
]
CONFORMANCE = {
    "turn_delivery_integration": TURN_DELIVERY,
    "permission_registry_integration": ["everystate_conform_passes_on_rust_permission_lifecycle_trace"],
    "uds_ipc_integration": ["uds_stream_cursor_everystate_conform_trace"],
}
# The tests that failed in CI job 161618780138.
ENROLLMENT = [
    "local_daemon::tests::a_failed_enrollment_reports_the_error_line_not_the_trailing_hint",
    "local_daemon::tests::enrollment_status_parses_what_the_daemon_reports",
]
EVERYSTATE = {
    # Installed once before the tests, as CI does now.
    "everystate, shared install": CONFORMANCE,
    # Not installed, so the parallel tests each fetch it, as in the failed jobs.
    "everystate, cold install": {"turn_delivery_integration": TURN_DELIVERY},
}
COLD = "everystate, cold install"
# Runs of each suite per revision and mode. Slow suites run less often.
ITERATIONS = {
    "gui": 400,
    "vertebrae-github": 60,
    "vertebrae-harness": 15,
    "vertebrae-code-scoring": 30,
    "vertebrae-daemon": 15,
    "vertebrae-installer": 200,
    "vertebrae-chat-runtime": 400,
    "everystate, shared install": 40,
    COLD: 40,
}
FAILED_NAME = re.compile(r"^    ([\w:]+)$", re.M)
RESULT = re.compile(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored")


def load_find_failures():
    """Use the detector that CI uses, so both agree on what an ETXTBSY failure is."""
    spec = importlib.util.spec_from_file_location(
        "summarize_exec_busy", REPO_ROOT / "scripts/summarize-exec-busy.py"
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.find_failures


find_failures = load_find_failures()


@dataclasses.dataclass
class Run:
    """One launch of one test binary."""

    seconds: float
    busy: list[tuple[str | None, str]]
    # Why the run failed for another reason than ETXTBSY, or None.
    other: str | None


@dataclasses.dataclass
class Cell:
    """All runs of one suite, mode and revision."""

    suite: str
    mode: str
    revision: str
    tests: int
    commands: list[str]
    iterations: int = 0
    busy_iterations: int = 0
    busy_failures: int = 0
    other_failures: int = 0
    seconds: float = 0.0
    failures: dict[str, int] = dataclasses.field(default_factory=dict)

    def add(self, runs: list[Run]) -> None:
        self.iterations += 1
        self.busy_iterations += any(run.busy for run in runs)
        self.seconds += sum(run.seconds for run in runs)
        for run in runs:
            self.busy_failures += len(run.busy)
            self.other_failures += run.other is not None
            reasons = [f"{test or 'outside a failed test'}: {cause}" for test, cause in run.busy]
            for reason in reasons + ([run.other] if run.other else []):
                self.failures[reason] = self.failures.get(reason, 0) + 1


def judge(output: str, code: int | None, expected: int) -> tuple[list, str | None]:
    """Classify the output of one test binary; code is None after a timeout."""
    busy = find_failures(output)
    if code is None:
        return busy, "timed out"
    result = RESULT.search(output)
    if not result:
        return busy, f"exit code {code} without a test result"
    passed, failed, ignored = map(int, result.groups())
    if ignored or passed + failed != expected:
        return busy, f"ran {passed + failed} of {expected} tests, {ignored} ignored"
    names = set(FAILED_NAME.findall(output.rpartition("\nfailures:\n")[2])) if failed else set()
    unexplained = sorted(names - {test for test, _ in busy})
    if unexplained:
        return busy, f"failed without ETXTBSY: {', '.join(unexplained)}"
    if len(names) != failed or (code != 0) != bool(failed):
        return busy, f"{failed} failed tests, {len(names)} named, exit code {code}"
    return busy, None


def verdict(cells: list[Cell], controls: list[dict]) -> list[str]:
    """Return the reasons this stress run does not prove the fix."""
    problems = []
    for control in controls:
        if not control["detected"]:
            problems.append(f"{control['mode']} {control['name']}: the open writer went unnoticed")
    for cell in cells:
        if cell.revision == "fixed" and (cell.busy_failures or cell.other_failures):
            problems.append(
                f"{cell.mode} {cell.suite}: {cell.busy_failures} ETXTBSY and "
                f"{cell.other_failures} other failures on the fixed revision"
            )
        if not cell.iterations:
            problems.append(f"{cell.mode} {cell.suite} {cell.revision}: never ran")
    return problems


def pairs(cells: list) -> list[tuple]:
    """Group cells, which alternate between the baseline and the fixed revision."""
    return list(zip(cells[::2], cells[1::2], strict=True))


def render(report: dict) -> str:
    lines = [
        "### ETXTBSY stress run",
        "",
        f"Baseline `{report['revisions']['baseline'][:8]}`, fixed `{report['revisions']['fixed'][:8]}`, "
        f"{report['threads']} test threads, {report['jobs']} suites at a time, {report['host']}.",
        "",
        "Each cell shows baseline / fixed.",
        "",
        "| Mode | Suite | Tests | Iterations | Iterations with ETXTBSY | ETXTBSY failures "
        "| Other failures | Seconds |",
        "|---|---|---|---|---|---|---|---|",
    ]
    for baseline, fixed in pairs(report["cells"]):
        columns = [
            f"{baseline[key]} / {fixed[key]}"
            for key in ("tests", "iterations", "busy_iterations", "busy_failures", "other_failures")
        ]
        columns.append(f"{baseline['seconds']:.0f} / {fixed['seconds']:.0f}")
        lines.append(f"| {baseline['mode']} | {baseline['suite']} | {' | '.join(columns)} |")
    lines.append("")
    for control in report["controls"]:
        outcome = "detected" if control["detected"] else "NOT DETECTED"
        lines.append(f"- Open writer, {control['mode']} {control['name']}: {outcome}")
    quiet = [
        f"{baseline['mode']} {baseline['suite']}"
        for baseline, _ in pairs(report["cells"])
        if not baseline["busy_failures"]
    ]
    if quiet:
        lines.append(f"- Baseline race not reproduced: {'; '.join(quiet)}")
    for cell in report["cells"]:
        for reason, count in cell["failures"].items():
            lines.append(f"- {count}x {cell['revision']}, {cell['mode']} {cell['suite']}: {reason}")
    lines += [f"- FAILED: {problem}" for problem in report["problems"]]
    lines.append(f"- Test runs took {report['run_seconds']:.0f} s; builds took {report['build_seconds']}")
    if not report["problems"]:
        lines.append("- Passed: no failures on the fixed revision")
    return "\n".join(lines) + "\n"


class Stress:
    def __init__(self, args: argparse.Namespace):
        self.args = args
        self.work = args.work.resolve()
        self.logs = self.work / "logs"
        self.npm_cache = self.work / "npm-cache"
        self.revisions = {
            label: git("rev-parse", "--verify", f"{revision}^{{commit}}")
            for label, revision in (("baseline", args.baseline), ("fixed", args.fixed))
        }
        self.build_commands: list[str] = []
        self.build_seconds: dict[str, float] = {}
        # (revision, mode) -> package or integration test name -> (binary, package directory)
        self.binaries: dict[tuple[str, str], dict[str, tuple[Path, Path]]] = {}
        self.everystate = ""

    def checkout(self, label: str) -> Path:
        path = self.work / label
        if not path.exists():
            subprocess.run(["git", "clone", "--quiet", "--no-checkout", REPO_ROOT, path], check=True)
        sha = self.revisions[label]
        # A clone copies only branches, so fetch a commit that no branch holds.
        if subprocess.run(["git", "cat-file", "-e", sha], cwd=path, stderr=subprocess.DEVNULL).returncode:
            subprocess.run(["git", "fetch", "--quiet", REPO_ROOT, sha], cwd=path, check=True)
        subprocess.run(["git", "checkout", "--quiet", "--force", "--detach", sha], cwd=path, check=True)
        return path

    def build(self, label: str, mode: str) -> None:
        command = ["forge", "test", "--locked", "--no-run", "--message-format=json", "--lib"]
        for package in FIXTURES:
            command += ["-p", package]
        for target in CONFORMANCE:
            command += ["--test", target]
        if mode == "instrumented":
            # The same instrumentation as `scripts/validate.sh rust-coverage`.
            command.insert(2, "--llvm")
            coverage = 'eval "$(forge llvm-cov show-env --sh --no-rustc-wrapper)"; exec "$@"'
            command = ["bash", "-euc", coverage, "bash", *command]
        env = {
            **os.environ,
            "CARGO_TARGET_DIR": str(self.work / "target" / f"{label}-{mode}"),
            "CARGO_INCREMENTAL": "0",
            "CARGO_PROFILE_DEV_DEBUG": "0",
            "CARGO_PROFILE_TEST_DEBUG": "0",
        }
        self.build_commands.append(f"({label}, {mode}) {shlex.join(command)}")
        print(f"==> Building {label} ({mode})", flush=True)
        started = time.monotonic()
        log = self.logs / f"build-{label}-{mode}.log"
        with log.open("w") as stderr:
            built = subprocess.run(
                command, cwd=self.work / label, env=env, stdout=subprocess.PIPE, stderr=stderr, text=True
            )
        if built.returncode:
            raise SystemExit(f"building {label} ({mode}) failed; see {log}")
        self.build_seconds[f"{label}-{mode}"] = round(time.monotonic() - started, 1)
        found = {}
        for line in built.stdout.splitlines():
            message = json.loads(line) if line.startswith("{") else {}
            if message.get("reason") != "compiler-artifact" or not message.get("executable"):
                continue
            directory = Path(message["manifest_path"]).parent
            target = message["target"]
            name = target["name"] if "test" in target["kind"] else package_name(directory)
            found[name] = (Path(message["executable"]), directory)
        missing = {*FIXTURES, *CONFORMANCE} - found.keys()
        if missing:
            raise SystemExit(f"{label} ({mode}) built no test binary for {sorted(missing)}")
        self.binaries[label, mode] = found

    def select(self, mode: str) -> dict[str, list[str]]:
        """Fixture tests that both revisions have, by package."""
        selected = {}
        for package, prefixes in FIXTURES.items():
            names = []
            for label in self.revisions:
                binary, directory = self.binaries[label, mode][package]
                listed = subprocess.check_output([binary, "--list"], cwd=directory, text=True)
                names.append({
                    line.removesuffix(": test")
                    for line in listed.splitlines()
                    if line.endswith(": test")
                    and line.startswith(tuple(prefixes))
                    and not line.startswith(UNRELATED)
                })
            selected[package] = sorted(names[0] & names[1])
            for prefix in prefixes:
                if not any(name.startswith(prefix) for name in selected[package]):
                    raise SystemExit(f"{package} has no common tests under {prefix}")
        return selected

    def command(self, label: str, mode: str, target: str, tests: list[str]) -> list[str]:
        binary = self.binaries[label, mode][target][0]
        # --show-output also reveals ETXTBSY in the output of a passing test.
        return [str(binary), "--exact", "--show-output", f"--test-threads={self.args.threads}", *tests]

    def run(self, label: str, mode: str, target: str, tests: list[str], name: str, path: str) -> Run:
        profiles = self.work / "profiles" / name
        env = {
            **os.environ,
            "PATH": path,
            "npm_config_cache": str(self.npm_cache),
            "LLVM_PROFILE_FILE": str(profiles / "%p-%m.profraw"),
        }
        started = time.monotonic()
        log = self.logs / f"{name}.log"
        with log.open("wb") as output:
            process = subprocess.Popen(
                self.command(label, mode, target, tests),
                cwd=self.binaries[label, mode][target][1],
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=output,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
            try:
                code = process.wait(self.args.timeout)
            except subprocess.TimeoutExpired:
                code = None
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()
        seconds = time.monotonic() - started
        busy, other = judge(log.read_text(encoding="utf-8", errors="replace"), code, len(tests))
        if other is None and profiles.exists() != (mode == "instrumented"):
            other = "the binary's instrumentation does not match the mode"
        shutil.rmtree(profiles, ignore_errors=True)
        if not busy and other is None:
            log.unlink()
        return Run(seconds, busy, other)

    def install_everystate(self) -> None:
        installer = self.work / "fixed/scripts/install-everystate.sh"
        env = {**os.environ, "npm_config_cache": str(self.npm_cache)}
        installed = Path(subprocess.check_output([installer], env=env, text=True).strip())
        # Keep it outside the checkouts, which start each cold run without a copy.
        shared = self.work / "everystate"
        shutil.rmtree(shared, ignore_errors=True)
        shutil.copytree(installed.parents[2], shared, symlinks=True)
        self.everystate = str(shared / "node_modules/.bin")
        subprocess.run([f"{self.everystate}/everystate", "--version"], check=True)

    def controls(self, mode: str) -> list[dict]:
        """Hold a launched file open for writing and expect the CI failures."""
        native = [
            path
            for path in Path(self.everystate).parent.glob("everystate/native/*/everystate")
            if path.parent.name.startswith("linux-")
        ]
        shared = f"{self.everystate}{os.pathsep}{os.environ['PATH']}"
        cases = [
            ("fixture launcher", [self.work / "fixed/crates/test-executables/launcher.sh"], "gui", ENROLLMENT),
            ("everystate binary", native, "turn_delivery_integration", TURN_DELIVERY),
        ]
        results = []
        for name, files, target, tests in cases:
            writers = [path.open("ab") for path in files]
            try:
                run = self.run("fixed", mode, target, tests, f"control-{mode}-{target}", shared)
            finally:
                for writer in writers:
                    writer.close()
            detected = sorted({test for test, _ in run.busy if test})
            results.append({
                "name": name,
                "mode": mode,
                "command": shlex.join(self.command("fixed", mode, target, tests)),
                "failures": run.busy,
                "detected": bool(files) and detected == sorted(tests),
            })
        return results

    def iterate(self, cell: Cell, tests: dict[str, list[str]]) -> None:
        path = os.environ["PATH"]
        if cell.suite != COLD:
            path = f"{self.everystate}{os.pathsep}{path}"
        else:
            # Start each iteration without an installed copy, as a new CI runner does.
            shutil.rmtree(self.npm_cache / "_npx", ignore_errors=True)
            shutil.rmtree(self.work / cell.revision / "target/verification", ignore_errors=True)
        cell.add([
            self.run(
                cell.revision, cell.mode, target, names,
                f"{cell.suite.replace(', ', '-').replace(' ', '-')}-{cell.mode}-{cell.revision}-{cell.iterations + 1}-{target}", path,
            )
            for target, names in tests.items()
        ])

    def main(self) -> int:
        shutil.rmtree(self.logs, ignore_errors=True)
        self.logs.mkdir(parents=True)
        for label in self.revisions:
            self.checkout(label)

        def build_mode(mode: str) -> None:
            for label in self.revisions:
                self.build(label, mode)

        with ThreadPoolExecutor(len(self.args.modes)) as pool:
            list(pool.map(build_mode, self.args.modes))
        self.install_everystate()

        started = time.monotonic()
        controls = [control for mode in self.args.modes for control in self.controls(mode)]
        cells: list[Cell] = []
        # Each lane runs in order. The cold installs share one npm cache and the
        # checkouts, so they share a lane.
        lanes: dict[str, list] = {}
        for mode in self.args.modes:
            fixtures = {package: {package: tests} for package, tests in self.select(mode).items()}
            for suite, tests in {**fixtures, **EVERYSTATE}.items():
                pair = []
                for label in self.revisions:
                    commands = [
                        shlex.join(self.command(label, mode, target, names))
                        for target, names in tests.items()
                    ]
                    pair.append(Cell(suite, mode, label, sum(map(len, tests.values())), commands))
                cells += pair
                lane = suite if suite == COLD else f"{suite} {mode}"
                lanes.setdefault(lane, []).append((pair, tests))

        def run_lane(lane: list) -> None:
            for pair, tests in lane:
                for _ in range(ITERATIONS[pair[0].suite] * self.args.scale):
                    for cell in pair:
                        self.iterate(cell, tests)
                print(f"==> Finished {pair[0].suite} ({pair[0].mode})", flush=True)

        # Start the slowest suites first; they have the fewest iterations.
        ordered = sorted(lanes.values(), key=lambda lane: ITERATIONS[lane[0][0][0].suite])
        with ThreadPoolExecutor(self.args.jobs) as pool:
            list(pool.map(run_lane, ordered))

        report = {
            "revisions": self.revisions,
            "threads": self.args.threads,
            "jobs": self.args.jobs,
            "run_seconds": round(time.monotonic() - started, 1),
            "host": f"{platform.system()} {platform.release()} {platform.machine()}, {os.cpu_count()} CPUs",
            "command": shlex.join(sys.argv),
            "build_commands": self.build_commands,
            "build_seconds": self.build_seconds,
            "controls": controls,
            "cells": [dataclasses.asdict(cell) for cell in cells],
            "problems": verdict(cells, controls),
        }
        (self.work / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        summary = render(report)
        (self.work / "report.md").write_text(summary)
        print(summary)
        return 1 if report["problems"] else 0


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], cwd=REPO_ROOT, text=True).strip()


def package_name(directory: Path) -> str:
    return re.search(r'^name = "(.+)"', (directory / "Cargo.toml").read_text(), re.M)[1]


def positive(value: str) -> int:
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("must be at least 1")
    return number


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--baseline", default=BASELINE, help="revision before the fixes")
    parser.add_argument("--fixed", default="HEAD", help="revision that must not fail (default: HEAD)")
    parser.add_argument("--scale", type=positive, default=1, help="multiply every iteration count")
    parser.add_argument("--jobs", type=positive, default=4, help="suites to run at a time (default: 4)")
    parser.add_argument("--threads", type=positive, default=8, help="test threads in every run (default: 8)")
    parser.add_argument("--timeout", type=positive, default=120, help="seconds allowed per test binary")
    parser.add_argument("--modes", nargs="+", choices=MODES, default=list(MODES))
    parser.add_argument("--work", type=Path, default=REPO_ROOT / "target/exec-busy", help="builds, logs and reports")
    return parser.parse_args(argv)


if __name__ == "__main__":
    arguments = parse_args()
    if platform.system() != "Linux":
        raise SystemExit("ETXTBSY launches fail only on Linux; run this in a Linux container")
    if shutil.which("everystate"):
        raise SystemExit("remove everystate from PATH, so the cold runs install it")
    raise SystemExit(Stress(arguments).main())
