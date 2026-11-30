#!/usr/bin/env python3
"""Refresh GUI feature weights from successful Acceptance Tests logs or timing JSONL."""

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
from statistics import median

from acceptance import GUI_FEATURE_DIRECTORY, GUI_FEATURE_TIMINGS, ROOT


def read_timings(inputs):
    durations = defaultdict(list)
    decoder = json.JSONDecoder()
    for path in inputs:
        with path.open() as records:
            for line in records:
                if line.startswith("Colima GUI project setup\t"):
                    continue
                _, marker, payload = line.partition("ACCEPTANCE_TIMING ")
                if not marker:
                    payload = line.lstrip()
                    if not payload.startswith("{"):
                        continue
                try:
                    record, _ = decoder.raw_decode(payload)
                except json.JSONDecodeError:
                    # Docker and GitHub can emit partial or interleaved log lines.
                    continue
                if record.get("suite") == "gui" and record.get("phase") == "scenario":
                    durations[record["name"]].append(record["duration_ms"])
    return durations


def feature_timings(directory, durations):
    scenarios = {}
    for path in sorted(directory.rglob("*.feature")):
        source = path.read_text()
        # Outline examples need separate timing identities before they can be summed.
        if re.search(r"^[ \t]*(?:Scenario Outline|Scenario Template):", source, re.M):
            continue
        name = path.relative_to(directory).as_posix()
        scenarios[name] = re.findall(r"^[ \t]*(?:Scenario|Example):[ \t]*(.+)$", source, re.M)
    occurrences = Counter(name for names in scenarios.values() for name in names)
    # The runner currently identifies timing records by scenario name alone.
    # Missing or ambiguous samples leave the whole feature on the source estimate.
    return {
        feature: round(sum(median(durations[name]) for name in names))
        for feature, names in scenarios.items()
        if names and all(occurrences[name] == 1 and name in durations for name in names)
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", nargs="+", type=Path, help="Successful run logs or gui-timings.jsonl files")
    args = parser.parse_args()
    timings = feature_timings(ROOT / GUI_FEATURE_DIRECTORY, read_timings(args.inputs))
    if not timings:
        parser.error("no complete GUI feature timings found")
    (ROOT / GUI_FEATURE_TIMINGS).write_text(json.dumps(timings, indent=2, sort_keys=True) + "\n")
    print(f"Recorded {len(timings)} GUI feature timings in {GUI_FEATURE_TIMINGS}")


if __name__ == "__main__":
    main()
