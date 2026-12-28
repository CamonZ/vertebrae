"""Check the catalog outbox model, its negative controls and recorded runs.

Run from any directory with Python 3 and npx:
  check.py            model, controls, two-daemon traces and faulty traces
  check.py --conform  record runs of production delivery and check each one
  check.py --all      both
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
BASE = (ROOT / "CatalogOutbox.cfg").read_text()
# What a trace is allowed to leave out. Tests of the delivery code record every
# action but the peer's own steps, up to 10 of which pass between two
# observations. The relay between two daemons sees writes, but no reads and not
# which pass wrote. Its traces are matched without background passes and realtime
# events. That only leaves out behaviours, so a match is one of the full model.
LOGGED = {"Edit", "Delete", "Event", "Cut", "Restore", "Crash", "LoseCache"}
SOURCES = {
    "production": {"logged": LOGGED | {"Read", "Write"}, "hidden": 10,
                   "workers": ("locked", "background")},
    "two-daemon": {"logged": LOGGED | {"Send"}, "hidden": 8, "workers": ("locked",)},
}


def names(*entities):
    return "{" + ", ".join(f'"{entity}"' for entity in sorted(entities)) + "}"


def configure(base=BASE, **constants):
    for name, value in constants.items():
        base, count = re.subn(rf"^    {name} = .*", f"    {name} = {value}", base, flags=re.M)
        if not count:
            raise RuntimeError(f"no constant {name}")
    return base


REFUSAL = {"Entities": names("main", "thread", "discussion", "invalid", "invalidChat", "otherMain")}
PROJECTS = {"Entities": names("main", "thread", "invalid", "otherMain", "otherThread"), "MaxCrashes": 1}
EDITS = {"Entities": names("main", "thread", "invalid"), "MaxEdits": 2, "MaxCrashes": 1}
DELETION = {"Entities": names("known", "orphan", "orphanChat"), "Seeded": names("known"),
            "Deletable": names("known"), "Invalid": "{}", "MaxLosses": 1}
REPEATED = {**DELETION, "Entities": names("known", "orphan"), "MaxEdits": 2, "MaxCuts": 2}
SMALL = {"Entities": names("main", "thread", "invalid", "otherMain"), "MaxCrashes": 1}
UNFAIR = BASE.replace("SPECIFICATION Spec", "INIT Init\nNEXT Next")

MODELS = [
    # label, configuration, violated property
    ("refusal", configure(**REFUSAL), None),
    ("two projects", configure(**PROJECTS), None),
    ("repeated edits", configure(**EDITS), None),
    ("deletion and cache loss", configure(**DELETION), None),
    ("deletion and repeated edits", configure(**REPEATED), None),
    ("without parents first", configure(**SMALL, Ordered="FALSE"), "ParentsFirst"),
    ("without isolating a refusal", configure(**SMALL, Isolated="FALSE"), "Delivered"),
    ("without keeping an unanswered write", configure(**SMALL, KeepIntent="FALSE"), "NothingLost"),
    ("without revision and mutation checks", configure(**SMALL, Guarded="FALSE"), "AppliedOnce"),
    ("without rechecking the saved catalog", configure(**EDITS, Rechecks="FALSE"), "NothingLost"),
    ("without fairness", configure(UNFAIR, **SMALL), "Delivered"),
]


def everystate(*args):
    run = subprocess.run([CHECKER, *map(str, args)], cwd=ROOT, capture_output=True, text=True)
    lines = run.stdout.splitlines()
    if not lines:
        raise RuntimeError(f"everystate exited {run.returncode}: {run.stderr[:2000]}")
    return run.returncode, json.loads(lines[-1])


def check_model(case):
    label, config, violated = case
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "Check.cfg"
        path.write_text(config)
        status, result = everystate("-json", "-workers", "2", "-config", path, "CatalogOutbox.tla")
    expected = {None: 0, "Delivered": 13}.get(violated, 12)
    if (status, result.get("name")) != (expected, violated):
        raise RuntimeError(f"{label}: expected {violated or 'ok'}, got {status} {str(result)[:3000]}")
    return f"{label}: " + (f"violates {violated}" if violated else f"ok, {result['distinct']} states")


def check_trace(path, source):
    """Returns the everystate status: 0 conforms, 20 does not, 12 breaks an invariant."""
    source = SOURCES[source]
    schedule, observations = [], []
    for line in path.read_text().splitlines():
        step = json.loads(line)
        if "action" in step:
            schedule.append([step["action"], *step.get("params", [])])
        observations.append({"state": {**step["state"], "at": len(schedule)}})
    entities = next(set(seen["state"]["server"]) for seen in observations if "server" in seen["state"])
    config = configure(
        BASE.replace("SPECIFICATION Spec", "INIT TraceInit\nNEXT TraceNext"),
        Entities=names(*entities), Seeded=names(*entities & {"known"}),
        Invalid=names(*entities & {"invalid"}), Deletable=names(*entities & {"known"}),
        MaxEdits=2, MaxCuts=99, MaxCrashes=99, MaxLosses=99,
        Workers=names(*source["workers"]))
    config = re.sub(r"^PROPERTIES.*", "PROPERTIES DeadStaysDead", config, flags=re.M)
    steps = ", ".join("<<" + ", ".join(map(json.dumps, step)) + ">>" for step in schedule)
    with tempfile.TemporaryDirectory() as directory:
        directory = Path(directory)
        (directory / "Check.cfg").write_text(config)
        (directory / "trace.jsonl").write_text("\n".join(map(json.dumps, observations)))
        (directory / "Recording.tla").write_text(
            f"---- MODULE Recording ----\nSchedule == <<{steps}>>\n"
            f"Logged == {names(*source["logged"])}\n====\n")
        return everystate("conform", "-json", "-stutter", "-hidden", source["hidden"],
                          f"-DTLA-Library={directory}", "-config", directory / "Check.cfg",
                          "-trace", directory / "trace.jsonl", "CatalogOutboxTrace.tla")


def conforms(path, source):
    status, result = check_trace(path, source)
    if status:
        raise RuntimeError(f"{path.name} does not conform: {status} {str(result)[:3000]}")
    return f"{path.name}: conforms"


def rejected(path):
    source = "two-daemon" if path.name.startswith("two-daemon") else "production"
    status, result = check_trace(path, source)
    if status != 20:
        raise RuntimeError(f"{path.name} should be rejected, got {status} {str(result)[:3000]}")
    return f"{path.name}: rejected at line {result['line']}"


def found(pattern):
    paths = sorted(ROOT.glob(pattern))
    if not paths:
        raise RuntimeError(f"no {pattern}")
    return paths


def run_model():
    with ThreadPoolExecutor(3) as pool:
        for report in pool.map(check_model, MODELS):
            print(report, flush=True)
    for path in found("traces/two-daemon-*.jsonl"):
        print(conforms(path, "two-daemon"))
    for path in found("violations/*.jsonl"):
        print(rejected(path))


def run_conformance():
    traces = REPO / "target/verification/traces/catalog-outbox"
    shutil.rmtree(traces, ignore_errors=True)
    traces.mkdir(parents=True)
    subprocess.run(
        [os.environ.get("VTB_RUST_DRIVER", "forge"), "test", "--locked", "-p",
         "vertebrae-chat-runtime", "--lib", "outbox_conformance"],
        cwd=REPO, check=True, env={**os.environ, "VTB_CATALOG_OUTBOX_TRACES": str(traces)})
    paths = sorted(traces.glob("*.jsonl"))
    if not paths:
        raise RuntimeError("production recorded no traces")
    with ThreadPoolExecutor(4) as pool:
        reports = list(pool.map(lambda path: conforms(path, "production"), paths))
    print(f"{len(reports)} recorded production runs conform")


# Resolve the pinned release once; npx adds about a second to every call.
CHECKER = subprocess.run(
    ["npx", "--yes", "--package", "everystate@0.4.13", "-c", "command -v everystate"],
    check=True, stdout=subprocess.PIPE, text=True).stdout.strip()
if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else "model"
    if mode not in ("model", "--conform", "--all"):
        sys.exit(__doc__)
    if mode != "--conform":
        run_model()
    if mode != "model":
        run_conformance()
