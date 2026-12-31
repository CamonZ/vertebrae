"""Check the schema migration model, its negative controls and recorded runs.

Run from any directory with Python 3 and npm:
  check.py            model, controls and faulty traces
  check.py --conform  record runs of the production migrations and check each one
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
CONFIG = (ROOT / "SchemaMigration.cfg").read_text()
CHECKER = subprocess.check_output([REPO / "scripts/install-everystate.sh"], text=True).strip()
# Unlogged steps between two observations: opening, a skipped migration, taking
# the lock, rechecking, and a newer release taking the lock.
HIDDEN = 6


def everystate(*args, **constants):
    config = CONFIG
    for name, value in constants.items():
        config, count = re.subn(rf"^    {name} = .*", f"    {name} = {value}", config, flags=re.M)
        if not count:
            raise RuntimeError(f"no constant {name}")

    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "Check.cfg"
        path.write_text(config)
        run = subprocess.run([CHECKER, *map(str, args), "-json", "-config", path, "SchemaMigration.tla"],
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
    lines = [json.loads(line) for line in path.read_text().splitlines()]
    newest = max(line["state"].get("stored", 0) for line in lines)
    older = lines[0]["older"]
    status, result = everystate("conform", "-stutter", "-hidden", HIDDEN, "-trace", path,
                                Older=older, Newest=max(newest, older))
    if status != expected:
        raise RuntimeError(f"{path.name}: expected {expected}, got {status} {str(result)[:3000]}")


def found(directory):
    paths = sorted(directory.glob("*.jsonl"))
    if not paths:
        raise RuntimeError(f"no traces in {directory}")
    return paths


def run_model():
    check_model("model")
    check_model("without the recheck", "AcceptsOnlyKnownSchemas", Rechecks="FALSE")
    check_model("reading outside the write lock", "NeverMigratesNewerSchema", Exclusive="FALSE")
    for path in found(ROOT / "violations"):
        check_trace(path, 20)
        print(f"{path.name}: rejected")


def run_conformance():
    traces = REPO / "target/verification/traces/schema-migration"
    shutil.rmtree(traces, ignore_errors=True)
    traces.mkdir(parents=True)
    subprocess.run(
        [os.environ.get("VTB_RUST_DRIVER", "forge"), "test", "--locked", "-p", "vertebrae-chat-runtime",
         "--test", "schema_migration", "an_older_release_stops_at_a_newer_schema"],
        cwd=REPO, check=True, env={**os.environ, "VTB_SCHEMA_MIGRATION_TRACES": str(traces)})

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
