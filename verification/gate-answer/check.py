"""Check that a gate's answer reaches the next step's prompt.

Run from any directory with Python 3:
  check.py                  the model and its negative controls (needs npm)
  check.py --sacrum [SEED]  fixture and generated answers through a Sacrum release (needs Docker)

SACRUM_IMAGE selects the release, as in docker-compose.yml.
"""
import json
import os
from pathlib import Path
import random
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
CONFIG = (ROOT / "GateAnswer.cfg").read_text()
GENERATED = 500
PIECES = ["a", "Z", "0", " ", "\n", "\r\n", "\t", '"', "'", "\\", "\\n", "{{", "}}", "{%", "%}",
          "{{ task.id }}", "é", "日本", "🙂", "<b>", "&amp;", "null", "- item"]


def check_model(checker, label, violated=None, **constants):
    config = CONFIG
    for name, value in constants.items():
        config, count = re.subn(rf"^    {name} = .*", f"    {name} = {value}", config, flags=re.M)
        if not count:
            raise RuntimeError(f"no constant {name}")

    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "Check.cfg"
        path.write_text(config)
        run = subprocess.run([checker, "-json", "-config", path, "GateAnswer.tla"],
                             cwd=ROOT, capture_output=True, text=True)
    if not run.stdout:
        raise RuntimeError(f"everystate exited {run.returncode}: {run.stderr[:2000]}")

    result = json.loads(run.stdout.splitlines()[-1])
    if (run.returncode, result.get("name")) != (12 if violated else 0, violated):
        raise RuntimeError(f"{label}: expected {violated or 'ok'}, got {run.returncode} {str(result)[:3000]}")

    print(f"{label}: " + (f"violates {violated}" if violated else f"ok, {result['distinct']} states"))
    if violated:
        print("  " + " -> ".join(step["action"] or "Init" for step in result["trace"]))


def run_model():
    checker = subprocess.check_output([REPO / "scripts/install-everystate.sh"], text=True).strip()
    check_model(checker, "model")
    check_model(checker, "bare reference", "PromptCarriesAnswer", Reference='"bare"')
    check_model(checker, "without the schema", "BlankNeverRecorded", Validates="FALSE")
    check_model(checker, "without the lock", "ResolvedOnce", Locks="FALSE")


def render(cases):
    """What the Sacrum release accepts and renders for each answer. It gets no network."""
    run = subprocess.run(
        ["docker", "run", "--rm", "--network", "none", "--user", "root", "--entrypoint", "/bin/sh",
         "-e", "CASES", "-e", "DATABASE_URL=ecto://unused:unused@localhost/unused",
         "-e", "SECRET_KEY_BASE=" + "x" * 64,
         os.environ.get("SACRUM_IMAGE", "ghcr.io/camonz/sacrum:master"),
         "-c", 'chmod -R a+x /app/bin && exec /app/bin/sacrum eval "$0"', (ROOT / "render.exs").read_text()],
        env={**os.environ, "CASES": json.dumps(cases)}, capture_output=True, text=True)

    results = [line for line in run.stdout.splitlines() if line.startswith("RESULTS ")]
    if run.returncode or len(results) != 1:
        raise RuntimeError(f"sacrum exited {run.returncode}: {(run.stdout + run.stderr)[-3000:]}")
    return json.loads(results[0].removeprefix("RESULTS "))


def run_sacrum(seed):
    cases = json.loads((ROOT / "fixture.json").read_text())
    generator = random.Random(seed)
    cases["answers"] += ["".join(generator.choices(PIECES, k=generator.randint(0, 12))) for _ in range(GENERATED)]
    cases["answers"].append("")
    results = render(cases)
    print(f"seed {seed}: {len(cases['answers'])} answers")

    lost = []
    for answer, result in zip(cases["answers"], results, strict=True):
        if result["accepted"] != (answer != ""):
            raise RuntimeError(f"schema: accepted={result['accepted']} for {answer!r}")

        expected = f"Operator answer: {answer}\nRead the ticket."
        for name in ("qualified", "by_step"):
            if result["rendered"][name] != expected:
                raise RuntimeError(f"{name}: {result['rendered'][name]!r} for {answer!r}")
        if answer and result["rendered"]["bare"] != expected:
            lost.append(answer)

    print("qualified, by_step: every prompt carries its answer")
    print("schema: refuses only the empty answer")
    accepted = sum(answer != "" for answer in cases["answers"])
    print(f"bare: loses {len(lost)} of {accepted} answers" + (f", such as {min(lost, key=len)!r}" if lost else ""))


if __name__ == "__main__":
    match sys.argv[1:]:
        case []:
            run_model()
        case ["--sacrum"]:
            run_sacrum(2715)
        case ["--sacrum", seed]:
            run_sacrum(int(seed))
        case _:
            sys.exit(__doc__)
