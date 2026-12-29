#!/usr/bin/env python3
"""Checks the dictation model, its negative controls and recorded runs.

    check.py            the model, the controls and the rejected traces
    check.py --conform  record production runs of the service and check them
    check.py --composer record production runs of the chat composer and check them.
                        Needs `bun install` in crates/gui
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
MODEL = HERE / "Dictation.tla"
CONFIG = HERE / "Dictation.cfg"
COUNTEREXAMPLES = ROOT / "target/verification/counterexamples/dictation"
# Unlogged steps between two observations: closing the microphone and a callback
# that changed nothing.
HIDDEN = "2"

# Each guard that Broken turns off, and what must then fail.
CONTROLS = {
    "overlap": {"ExclusiveCapture"},
    "leak": {"MicrophoneReleased"},
    "late": {"CommittedOnceToOrigin", "NoStaleWrites"},
    "preview": {"NoStaleWrites"},
    "draft": {"CommittedOnceToOrigin"},
    "send": {"OnlyTheUserSends"},
}
LIVENESS = {"MicrophoneReleased", "StoppedSessionEnds", "StartResolves"}


def everystate():
    result = subprocess.run([ROOT / "scripts/install-everystate.sh"], check=True,
                            stdout=subprocess.PIPE, text=True)
    return result.stdout.strip()


def check(tool, config):
    """The model checker's verdict on a configuration."""
    with tempfile.NamedTemporaryFile("w", suffix=".cfg") as file:
        file.write(config)
        file.flush()
        result = subprocess.run([tool, "-json", "-workers", "auto", "-config", file.name, MODEL],
                                stdout=subprocess.PIPE, text=True)
    return json.loads(result.stdout)


def check_model(tool):
    config = CONFIG.read_text(encoding="utf-8")
    verdict = check(tool, config)
    if verdict["status"] != "ok":
        sys.exit(f"Dictation: {json.dumps(verdict)}")
    print(f"Dictation: ok, {verdict['distinct']} states")
    controls = [(f"Broken = {name}", config.replace('Broken = "none"', f'Broken = "{name}"'), names)
                for name, names in CONTROLS.items()]
    controls.append(("no fairness", config.replace("SPECIFICATION Spec", "SPECIFICATION Unfair"),
                     LIVENESS))
    COUNTEREXAMPLES.mkdir(parents=True, exist_ok=True)
    for label, broken, expected in controls:
        if broken == config:
            sys.exit(f"{label}: the configuration did not change")
        verdict = check(tool, broken)
        if verdict.get("name") not in expected:
            sys.exit(f"{label}: expected {sorted(expected)} to fail, got {json.dumps(verdict)[:2000]}")
        steps = COUNTEREXAMPLES / f"{label.split()[-1]}.json"
        steps.write_text(json.dumps(verdict, indent=2) + "\n", encoding="utf-8")
        print(f"{label}: violates {verdict['name']} as expected, see {steps.relative_to(ROOT)}")


def conform(tool, trace):
    return subprocess.run([tool, "conform", "-hidden", HIDDEN, "-config", CONFIG,
                           "-trace", trace, MODEL], stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True)


def check_violations(tool):
    traces = sorted((HERE / "violations").glob("*.jsonl"))
    if not traces:
        sys.exit("no rejected traces found")
    for trace in traces:
        result = conform(tool, trace)
        if result.returncode != 20:
            sys.exit(f"{trace.name} must not conform: {result.returncode}\n{result.stdout}")
        print(f"{trace.name}: rejected as expected")


def check_recorded(tool, traces, command, cwd, variable):
    """Runs the tests that record into a folder, then checks what they recorded."""
    traces.mkdir(parents=True, exist_ok=True)
    for old in traces.rglob("*.jsonl"):
        old.unlink()
    subprocess.run(command, cwd=cwd, check=True, env={**os.environ, variable: str(traces)})
    recorded = sorted(traces.rglob("*.jsonl"))
    if not recorded:
        sys.exit("the conformance tests recorded nothing")
    for trace in recorded:
        result = conform(tool, trace)
        if result.returncode != 0:
            sys.exit(f"{trace.name} does not conform\n{result.stdout}")
        print(f"{trace.name}: conforms")


def check_conformance(tool):
    driver = os.environ.get("VTB_RUST_DRIVER", "forge")
    check_recorded(tool, ROOT / "target/verification/traces/dictation",
                   [driver, "test", "--locked", "-p", "vertebrae-dictation", "--test",
                    "conformance"], ROOT, "VTB_DICTATION_TRACES")


def check_composer(tool):
    check_recorded(tool, ROOT / "target/verification/traces/dictation-composer",
                   ["bun", "run", "--bun", "test", "src/dictation/dictation.conformance.test.tsx"],
                   ROOT / "crates/gui", "VTB_GUI_TRACES")


def main(arguments):
    if arguments not in ([], ["--conform"], ["--composer"]):
        sys.exit(__doc__)
    tool = everystate()
    if arguments == ["--conform"]:
        check_conformance(tool)
    elif arguments == ["--composer"]:
        check_composer(tool)
    else:
        check_model(tool)
        check_violations(tool)


if __name__ == "__main__":
    main(sys.argv[1:])
