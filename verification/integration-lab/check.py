#!/usr/bin/env python3
"""Checks the integration lab's lifecycle and that each guard is needed."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
MODEL = HERE / "IntegrationLab.tla"

# Each guard that Broken turns off, and what must then fail.
CONTROLS = {
    "lock": {"ReadyIsWhole", "EndsClean", "ObserverHasLab"},
    "tracked": {"ReadyIsWhole", "EndsClean"},
    "marker": {"ReadyIsWhole"},
    "unscoped": {"InstalledUntouched"},
}


def check(tool, config):
    with tempfile.NamedTemporaryFile("w", suffix=".cfg") as file:
        file.write(config)
        file.flush()
        result = subprocess.run([tool, "-json", "-workers", "auto", "-config", file.name, MODEL],
                                stdout=subprocess.PIPE, text=True)
    return json.loads(result.stdout)


def main():
    tool = subprocess.check_output([ROOT / "scripts/install-everystate.sh"], text=True).strip()
    config = (HERE / "IntegrationLab.cfg").read_text()
    verdict = check(tool, config)
    if verdict["status"] != "ok":
        sys.exit(f"IntegrationLab: {json.dumps(verdict)}")
    print(f"IntegrationLab: ok, {verdict['distinct']} states")

    for name, expected in CONTROLS.items():
        verdict = check(tool, config.replace('Broken = "none"', f'Broken = "{name}"'))
        if verdict.get("name") not in expected:
            sys.exit(f"Broken = {name}: expected {sorted(expected)} to fail, got {json.dumps(verdict)[:2000]}")
        print(f"Broken = {name}: violates {verdict['name']} as expected")


if __name__ == "__main__":
    main()
