#!/usr/bin/env python3
"""Split timestamped logs of the "Rust coverage" job into phases, one CSV row per log.

Takes job logs from `gh api repos/OWNER/REPO/actions/jobs/ID/logs`, or any output of
`scripts/validate.sh rust-coverage` whose lines start with a UTC timestamp. Print a line
after that command: it checks the coverage gate for a while after its last output, and
`report_s` of such a log ends at the last line. Queue time is not in a log; the jobs API
has it as `started_at` minus `created_at`.
"""

from __future__ import annotations

import csv
import dataclasses
import datetime as dt
import hashlib
import re
import sys
from pathlib import Path

ANSI = re.compile(r"\x1b\[[0-9;]*m")
COMMAND = re.compile(r"##\[group\]Run ccache --zero-stats")
RESTORED = re.compile(r"- Source: \S+, restored in (\d+)s")
BUILT = re.compile(r"\s*Finished `test` profile")
TARGET = re.compile(r"\s*Running (?:unittests )?(\S+) \(.*/([^/]+)-[0-9a-f]{16}\)")
TEST = re.compile(r"test (\S+)(?: - should panic)? \.\.\. ")
FAILED = re.compile(r"    ([\w:]+)$")
RESULT = re.compile(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored")
TESTED = re.compile(r"real\t")
TOTAL = re.compile(r"TOTAL\s")
COMMAND_END = re.compile(r"##\[(?:group|error)\]")


@dataclasses.dataclass
class Times:
    log: str
    restore_s: int | None = None
    compile_s: float | None = None
    test_s: float | None = None
    report_s: float | None = None
    passed: int = 0
    failed: int = 0
    ignored: int = 0
    # Equal hashes mean that the same tests were selected.
    selection: str = ""
    line_coverage: str = ""
    failures: str = ""


def seconds(start: dt.datetime | None, end: dt.datetime | None) -> float | None:
    return round((end - start).total_seconds(), 1) if start and end else None


def measure(name: str, log: str) -> Times:
    times = Times(name)
    now = started = built = tested = reported = None
    target = ""
    selected: set[str] = set()
    failures: set[str] = set()
    listed: set[str] = set()
    lines = ANSI.sub("", log).splitlines()
    # A log without job steps is the output of the command alone.
    command_only = not any(COMMAND.search(line) for line in lines)

    for line in lines:
        stamp, _, text = line.lstrip("\ufeff").partition(" ")
        try:
            # GitHub writes more digits than datetime accepts.
            now = dt.datetime.fromisoformat(stamp[:26].rstrip("Z"))
        except ValueError:
            continue
        if started is None and command_only:
            started = now

        if match := RESTORED.match(text):
            times.restore_s = int(match[1])
        elif COMMAND.match(text):
            started = now
        elif started is None or reported:
            continue
        elif built is None and BUILT.match(text):
            built = now
        elif match := TARGET.match(text):
            target = f"{match[2]} {match[1]}"
        elif match := RESULT.match(text):
            times.passed += int(match[1])
            times.failed += int(match[2])
            times.ignored += int(match[3])
            if int(match[2]):
                failures |= listed
        elif text == "failures:":
            # The output of the failed tests comes first, then the list of their names.
            listed = set()
        elif match := FAILED.match(text):
            listed.add(match[1])
        elif match := TEST.match(text):
            selected.add(f"{target} {match[1]}")
        elif tested is None and TESTED.match(text):
            tested = now
        elif TOTAL.match(text):
            # Regions, functions and lines each have a total, a missed count and a share.
            times.line_coverage = text.split()[9]
        elif built and COMMAND_END.match(text):
            reported = now

    if command_only and reported is None:
        reported = now

    times.compile_s = seconds(started, built)
    times.test_s = seconds(built, tested)
    times.report_s = seconds(tested, reported) if times.line_coverage else None
    times.selection = hashlib.sha256("\n".join(sorted(selected)).encode()).hexdigest()[:12]
    times.failures = " ".join(sorted(failures))
    return times


def main() -> None:
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(f"{__doc__}\nUsage: {Path(sys.argv[0]).name} LOG...")
        raise SystemExit(len(sys.argv) < 2)

    columns = [field.name for field in dataclasses.fields(Times)]
    writer = csv.DictWriter(sys.stdout, columns, lineterminator="\n")
    writer.writeheader()
    for path in map(Path, sys.argv[1:]):
        log = path.read_text(encoding="utf-8", errors="replace")
        writer.writerow(dataclasses.asdict(measure(path.stem, log)))


if __name__ == "__main__":
    main()
