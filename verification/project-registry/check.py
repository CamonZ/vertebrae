"""Check the project registry model, its negative controls and recorded runs.

Run from any directory with Python 3 and npm:
  check.py            model, controls and faulty traces
  check.py --conform  record runs of the production registry and check each one
"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
CONFIG = (ROOT / "ProjectRegistry.cfg").read_text()
CHECKER = subprocess.check_output([REPO / "scripts/install-everystate.sh"], text=True).strip()
# Unlogged steps of the longest operation, a change that has to import first.
HIDDEN = 7
RECORDED = {"Processes": '{"p"}', "Checkouts": "{1, 2}"}


def everystate(*args, **constants):
    config = CONFIG
    for name, value in constants.items():
        config, count = re.subn(rf"^    {name} = .*", f"    {name} = {value}", config, flags=re.M)
        if not count:
            raise RuntimeError(f"no constant {name}")

    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "Check.cfg"
        path.write_text(config)
        run = subprocess.run([CHECKER, *map(str, args), "-json", "-config", path, "ProjectRegistry.tla"],
                             cwd=ROOT, capture_output=True, text=True)
    if not run.stdout:
        raise RuntimeError(f"everystate exited {run.returncode}: {run.stderr[:2000]}")
    return run.returncode, json.loads(run.stdout.splitlines()[-1])


def check_model(label, violated=None, **constants):
    status, result = everystate(**constants)
    if (status, result.get("name")) != (12 if violated else 0, violated):
        raise RuntimeError(f"{label}: expected {violated or 'ok'}, got {status} {str(result)[:3000]}")
    print(f"{label}: " + (f"violates {violated}" if violated else f"ok, {result['distinct']} states"))
    if violated:
        print("  " + " -> ".join(step["action"] or "Init" for step in result["trace"]))


def check_trace(path, expected):
    status, result = everystate("conform", "-stutter", "-hidden", HIDDEN, "-trace", path, **RECORDED)
    if status != expected:
        raise RuntimeError(f"{path.name}: expected {expected}, got {status} {str(result)[:3000]}")


def found(directory):
    paths = sorted(directory.glob("*.jsonl"))
    if not paths:
        raise RuntimeError(f"no traces in {directory}")
    return paths


def run_model():
    check_model("two projects")
    check_model("two checkouts for one project", Slugs='{"a"}', Checkouts="{1, 2}")
    check_model("without looking for the tables again", "NothingLost", Rechecks="FALSE")
    check_model("importing without the file lock", "NothingLost", LocksFile="FALSE")
    check_model("importing without looking for the mark again", "NothingLost", ImportsOnce="FALSE")
    check_model("marking before copying", "NothingLost", MarksAtomic="FALSE")
    for path in found(ROOT / "violations"):
        check_trace(path, 20)
        print(f"{path.name}: rejected")


def run_conformance():
    traces = REPO / "target/verification/traces/project-registry"
    shutil.rmtree(traces, ignore_errors=True)
    traces.mkdir(parents=True)
    subprocess.run(
        [os.environ.get("VTB_RUST_DRIVER", "forge"), "test", "--locked", "-p", "vertebrae-project-registry",
         "--test", "registry", "histories_are_recorded_for_the_model"],
        cwd=REPO, check=True, env={**os.environ, "VTB_PROJECT_REGISTRY_TRACES": str(traces)})

    paths = found(traces)
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda path: check_trace(path, 0), paths))
    print(f"{len(paths)} recorded production runs conform")


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else "model"
    if mode == "model":
        run_model()
    elif mode == "--conform":
        run_conformance()
    else:
        sys.exit(__doc__)
