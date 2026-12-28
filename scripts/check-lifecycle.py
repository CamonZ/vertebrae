"""Check the bounded delivery protocol and preserve named counterexamples."""
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "verification/turn-delivery"
OUT = ROOT / "target/verification/lifecycle"
OUT.mkdir(parents=True, exist_ok=True)
TOOL = subprocess.check_output([ROOT / "scripts/install-everystate.sh"], text=True).strip()


def check(fault, expected):
    config = (MODEL / "Lifecycle.cfg").read_text().replace("Fault = 0", f"Fault = {fault}")
    path = OUT / f"{fault}.cfg"
    path.write_text(config)
    result = subprocess.run(
        [TOOL, "-json", "-config", str(path), "Lifecycle.tla"],
        cwd=MODEL, stdout=subprocess.PIPE, text=True, timeout=90,
    )
    (OUT / f"{expected}.json").write_text(result.stdout)
    data = json.loads(result.stdout)
    if fault == 0:
        if result.returncode or data["status"] != "ok":
            sys.exit(result.stdout)
        print(data)
    elif (result.returncode != (13 if expected == "Durable" else 12)
          or data["status"] != ("liveness" if expected == "Durable" else "invariant")
          or data["name"] != expected or not data["trace"]):
        sys.exit(f"Expected {expected}, got {result.stdout}")
    else:
        print(f"Detected {expected} in {len(data['trace'])} states")


for index, name in enumerate(["ok", "EquivalentRouting", "NoSilentLoss", "ExclusiveOwner",
                              "CompletedStable", "AtMostOnce", "Durable"]):
    check(index, name)
