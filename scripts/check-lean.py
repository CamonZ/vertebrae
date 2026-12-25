import argparse
import json
import os
import shutil
import subprocess
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "target/verification"
WORKSPACE = TOOLS / "lean"
PROOFS = {
    "replay": "Replay",
    "turn-delivery": "TurnDelivery",
    "stream-cursor": "StreamCursor",
    "catalog-sync": "CatalogSync",
    "review-anchors": "ReviewAnchors",
}


def run(*command, cwd=WORKSPACE):
    subprocess.run(command, cwd=cwd, check=True)


def extract(project):
    source = ROOT / "verification" / project
    lean = source / "proofs/lean"
    module = PROOFS[project]

    for generated in ("Extraction", "Assumptions"):
        directory = lean / module / generated
        if directory.exists():
            shutil.rmtree(directory)
    run("cargo", "hax", "into", "lean", cwd=source)

    destination = WORKSPACE / module
    if destination.exists():
        shutil.rmtree(destination)
    shutil.copytree(lean / module, destination)
    shutil.copyfile(source / "Check.lean", destination / "Check.lean")
    return lean


def dependencies(lean):
    return (
        (lean / "lean-toolchain").read_text(),
        tomllib.loads((lean / "lakefile.toml").read_text())["require"],
        json.loads((lean / "lake-manifest.json").read_text())["packages"],
    )


def prepare(projects):
    run("bash", "scripts/install-lean.sh", cwd=ROOT)
    WORKSPACE.mkdir(parents=True, exist_ok=True)
    first, *others = projects
    base = extract(first)
    pins = dependencies(base)
    for name in ("lean-toolchain", "lakefile.toml", "lake-manifest.json"):
        shutil.copyfile(base / name, WORKSPACE / name)

    with (WORKSPACE / "lakefile.toml").open("a") as lakefile:
        for project in others:
            if dependencies(extract(project)) != pins:
                raise SystemExit(f"{project} and {first} require different Lean dependencies")
            lakefile.write(f'\n[[lean_lib]]\nname = "{PROOFS[project]}"\n')

    if not (WORKSPACE / ".lake/packages/mathlib").is_dir():
        run("lake", "exe", "cache", "get")
    targets = [f"+{PROOFS[p]}.Verification.ProofObligations:deps" for p in projects]
    run("lake", "build", *targets)


def check(project):
    module = PROOFS[project]
    run("lake", "build", f"{module}.Verification.ProofObligations")
    run("lake", "env", "lean", f"{module}/Check.lean")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("project", nargs="?", choices=list(PROOFS))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--prepare", action="store_true")
    mode.add_argument("--prepared", action="store_true")
    mode.add_argument("--list", action="store_true")
    args = parser.parse_args()
    if args.list:
        print(json.dumps(list(PROOFS)))
        return

    os.environ["ELAN_HOME"] = str(TOOLS / "elan")
    os.environ["PATH"] = os.pathsep.join(
        [str(TOOLS / "bin"), str(TOOLS / "elan/bin"), os.environ["PATH"]]
    )

    projects = [args.project] if args.project else list(PROOFS)
    if not args.prepared:
        prepare(projects)
    if not args.prepare:
        for project in projects:
            check(project)


if __name__ == "__main__":
    main()
