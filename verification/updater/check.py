"""Run from any directory with Python 3 and npm."""
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent
CHECKER = subprocess.check_output([ROOT.parents[1] / "scripts/install-everystate.sh"], text=True).strip()
CONFIG = (ROOT / "Recovery.cfg").read_text()


def check(label, config, violation=None, module="Recovery"):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "Check.cfg"
        path.write_text(config)
        run = subprocess.run(
            [CHECKER, "-json", "-config", str(path),
             module + ".tla"], cwd=ROOT, stdout=subprocess.PIPE, text=True)
    data = json.loads(run.stdout.splitlines()[-1])
    expected = (12, "invariant", violation) if violation else (0, "ok", None)
    if violation in ("Progress", "Completes"):
        expected = (13, "liveness", violation)
    if violation == "StartupKeepsDaemon":
        expected = (13, "action-property", violation)
    if (run.returncode, data["status"], data.get("name")) != expected:
        raise RuntimeError(f"{label}: {run.returncode} {run.stdout[:800]}")
    print(label, data["distinct"], data.get("name", "ok"))
    if label == "volatile":
        for step in data["trace"]:
            print(step["state"]["s"])
    if label == "legacy rollback 9 to 11":
        for step in data["trace"]:
            print(step["state"]["s"])
    if label == "incident":
        print(" -> ".join(step["action"] or "Init" for step in data["trace"]))


check("incident", (ROOT / "Incident.cfg").read_text(), "ManagedAfterRepair", "Incident")
for stop in ("install", "daemon", "none"):
    check(stop, CONFIG.replace('Stop = "none"', f'Stop = "{stop}"'))
check("gui", CONFIG.replace(next(line for line in CONFIG.splitlines() if "Cases =" in line), ' Cases = {"ok","stale"}'))
for bug, invariant in {
    "trust": "Trusted", "race": "Single", "discard": "Recoverable",
    "force": "Ownership", "early": "HealthyFirst", "volatile": "Once",
    "skip": "Success", "unfair": "Progress",
}.items():
    check(bug, CONFIG.replace('Bug = "none"', f'Bug = "{bug}"'), invariant)

UPGRADE = (ROOT / "Upgrade.cfg").read_text()


def upgrade(bug, only=None):
    config = UPGRADE.replace('Bug = "none"', f'Bug = "{bug}"')
    if only:
        line = next(line for line in config.splitlines() if "Cases =" in line)
        config = config.replace(line, f' Cases = {{"{only}"}}')
    return config


check("upgrade", UPGRADE, module="Upgrade")
for case in ("same", "protocol", "schema", "both", "unknown"):
    check(f"upgrade {case}", upgrade("none", case), module="Upgrade")
# The updater before this protocol, without interruptions: it rejects the healthy
# new daemon for its versions and starts the old one on the migrated store.
INCIDENT = "\n".join(
    "INVARIANTS NoIncident" if line.startswith("INVARIANTS") else line
    for line in upgrade("legacy", "both").replace("Crashes = 2", "Crashes = 0").splitlines())
check("legacy rollback 9 to 11", INCIDENT, "NoIncident", "Upgrade")
check("legacy restore", upgrade("legacy"), "NoIncompatibleRestore", "Upgrade")
for bug, invariant in {
    "race": "NoIncompatibleRestore", "noguard": "NoIncompatibleRestore",
    "skip": "NoUnverifiedTarget", "unlocked": "OneOwner", "forget": "TargetKept",
    "eager": "StartupKeepsDaemon", "unfair": "Completes",
}.items():
    check(f"upgrade {bug}", upgrade(bug), invariant, "Upgrade")
