import argparse
import hashlib
import json
import os
import platform
import re
import resource
import shutil
import subprocess
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "target/verification"
WORKSPACE = TOOLS / "lean"
DEPS_STAMP_REL = Path(".lake/packages/.vtb-deps-key.json")
DEPS_SCHEMA_VERSION = 1
MATHLIB_IMPORT_RE = re.compile(r"\bimport\s+(Mathlib(?:\.[A-Za-z0-9_]+)*)")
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


def collect_mathlib_imports(paths, exclude_dirs=()):
    imports = set()
    excluded = set(exclude_dirs)
    for base in paths:
        if not base.exists():
            continue
        files = [base] if base.is_file() else base.rglob("*.lean")
        for path in files:
            if excluded and any(part in excluded for part in path.parts):
                continue
            text = path.read_text(errors="ignore")
            for match in MATHLIB_IMPORT_RE.finditer(text):
                imports.add(match.group(1))
    return sorted(imports)


def deps_fingerprint(root=ROOT):
    selected = sorted(PROOFS)
    install_script = root / "scripts/install-lean.sh"
    payload = {
        "schema_version": DEPS_SCHEMA_VERSION,
        "install_lean_sha256": hashlib.sha256(install_script.read_bytes()).hexdigest(),
        "projects": {},
    }
    for project in selected:
        source = root / "verification" / project
        lean = source / "proofs/lean"
        module = PROOFS[project]
        manifest = json.loads((lean / "lake-manifest.json").read_text())
        payload["projects"][project] = {
            "hax_toml": (source / "hax.toml").read_text(),
            "packages": manifest["packages"],
            "mathlib_imports": collect_mathlib_imports(
                [source / "Check.lean", lean / module],
                exclude_dirs=("Extraction", "Assumptions"),
            ),
        }
    canonical = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(canonical).hexdigest()[:24]


def pins_fingerprint(workspace=WORKSPACE):
    toolchain, require, packages = dependencies(workspace)
    canonical = json.dumps(
        {
            "lean_toolchain": toolchain.strip(),
            "require": require,
            "packages": packages,
        },
        sort_keys=True,
        separators=(",", ":"),
    ).encode()
    return hashlib.sha256(canonical).hexdigest()[:24]


def expected_deps_stamp(root=ROOT, workspace=WORKSPACE):
    return {
        "schema_version": DEPS_SCHEMA_VERSION,
        "deps_key": deps_fingerprint(root=root),
        "pins_key": pins_fingerprint(workspace=workspace),
        "platform": f"{platform.system()}-{platform.machine()}",
    }


def read_deps_stamp(workspace=WORKSPACE):
    stamp_path = workspace / DEPS_STAMP_REL
    if not stamp_path.is_file():
        return None
    try:
        return json.loads(stamp_path.read_text())
    except (OSError, json.JSONDecodeError):
        return None


def write_deps_stamp(stamp, workspace=WORKSPACE):
    stamp_path = workspace / DEPS_STAMP_REL
    stamp_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = stamp_path.with_suffix(".json.tmp")
    tmp_path.write_text(json.dumps(stamp, sort_keys=True, indent=2) + "\n")
    tmp_path.replace(stamp_path)


def package_build_dir(package, workspace=WORKSPACE):
    base = workspace / ".lake/packages" / package["name"]
    sub_dir = package.get("subDir")
    if sub_dir:
        base = base / sub_dir
    return base / ".lake/build"


def deps_cache_ready(expected, workspace=WORKSPACE):
    existing = read_deps_stamp(workspace=workspace)
    if existing != expected:
        return False, existing
    manifest_path = workspace / "lake-manifest.json"
    if not manifest_path.is_file():
        return False, existing
    packages = {
        pkg["name"]: pkg
        for pkg in json.loads(manifest_path.read_text()).get("packages", [])
    }
    required_names = ("mathlib", "aeneas", "hax")
    for name in required_names:
        pkg = packages.get(name)
        if pkg is None or not package_build_dir(pkg, workspace=workspace).is_dir():
            return False, existing
    return True, existing


def hydrate_dependencies(projects, expected, workspace=WORKSPACE, root=ROOT):
    ready, existing = deps_cache_ready(expected, workspace=workspace)
    if ready:
        print(
            f"lean-deps: warm hit (key={expected['deps_key']}, pins={expected['pins_key']})",
            flush=True,
        )
        return False

    if existing is None:
        print(
            f"lean-deps: cold miss (key={expected['deps_key']}, pins={expected['pins_key']})",
            flush=True,
        )
    else:
        print(
            "lean-deps: invalidated "
            f"(old={existing.get('deps_key')}/{existing.get('pins_key')}, "
            f"new={expected['deps_key']}/{expected['pins_key']})",
            flush=True,
        )

    for stale in (workspace / ".lake/packages", workspace / ".lake/build"):
        if stale.exists():
            shutil.rmtree(stale)

    # Materialize pinned packages from lake-manifest.json without mutating it.
    run("lake", "env", "true", cwd=workspace)

    import_roots = [
        workspace / ".lake/packages/aeneas",
        workspace / ".lake/packages/hax",
        *(workspace / PROOFS[p] for p in projects),
    ]
    mathlib_imports = set(collect_mathlib_imports(import_roots))
    for project, module in PROOFS.items():
        source = root / "verification" / project
        mathlib_imports.update(
            collect_mathlib_imports(
                [source / "Check.lean", source / "proofs/lean" / module],
                exclude_dirs=("Extraction", "Assumptions"),
            )
        )
    sorted_imports = sorted(mathlib_imports)
    if sorted_imports:
        print(
            f"lean-deps: fetching targeted Mathlib cache for {len(sorted_imports)} direct imports",
            flush=True,
        )
        run("lake", "exe", "cache", "get", *sorted_imports, cwd=workspace)
    else:
        run("lake", "exe", "cache", "get", cwd=workspace)
    return True


def prepare(projects):
    t0 = time.monotonic()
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

    t_extract = time.monotonic()
    expected = expected_deps_stamp(root=ROOT, workspace=WORKSPACE)
    rehydrated = hydrate_dependencies(projects, expected, workspace=WORKSPACE)
    t_hydrate = time.monotonic()

    targets = [f"+{PROOFS[p]}.Verification.ProofObligations:deps" for p in projects]
    run("lake", "build", *targets)
    if rehydrated:
        write_deps_stamp(expected, workspace=WORKSPACE)
    t_build = time.monotonic()
    print(
        f"lean-timing: extract={t_extract - t0:.2f}s "
        f"hydrate={t_hydrate - t_extract:.2f}s "
        f"deps_build={t_build - t_hydrate:.2f}s "
        f"total={t_build - t0:.2f}s",
        flush=True,
    )


def check(project, prepared=False):
    rehydrated = False
    expected = None
    if prepared:
        expected = expected_deps_stamp(root=ROOT, workspace=WORKSPACE)
        ready, _ = deps_cache_ready(expected, workspace=WORKSPACE)
        if not ready:
            # Cold fallback if the keyed dependency cache missed in a prepared CI job.
            rehydrated = hydrate_dependencies(list(PROOFS), expected, workspace=WORKSPACE)

    module = PROOFS[project]
    t0 = time.monotonic()
    run("lake", "build", f"{module}.Verification.ProofObligations")
    if rehydrated and expected is not None:
        write_deps_stamp(expected, workspace=WORKSPACE)
    t_build = time.monotonic()
    run("lake", "env", "lean", f"{module}/Check.lean")
    t_check = time.monotonic()
    print(
        f"lean-timing({project}): proof_build={t_build - t0:.2f}s "
        f"axiom_check={t_check - t_build:.2f}s "
        f"total={t_check - t0:.2f}s",
        flush=True,
    )


def raise_open_file_limit(minimum=4096):
    try:
        soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    except (OSError, ValueError):
        return
    if soft != resource.RLIM_INFINITY and soft < minimum:
        target = minimum if hard == resource.RLIM_INFINITY else min(hard, minimum)
        if target > soft:
            try:
                resource.setrlimit(resource.RLIMIT_NOFILE, (target, hard))
            except (OSError, ValueError):
                pass


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("project", nargs="?", choices=list(PROOFS))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--prepare", action="store_true")
    mode.add_argument("--prepared", action="store_true")
    mode.add_argument("--list", action="store_true")
    mode.add_argument("--deps-key", action="store_true")
    args = parser.parse_args()
    if args.list:
        print(json.dumps(list(PROOFS)))
        return

    if args.deps_key:
        print(deps_fingerprint(root=ROOT))
        return

    projects = [args.project] if args.project else list(PROOFS)

    raise_open_file_limit()
    os.environ["ELAN_HOME"] = str(TOOLS / "elan")
    os.environ["PATH"] = os.pathsep.join(
        [str(TOOLS / "bin"), str(TOOLS / "elan/bin"), os.environ["PATH"]]
    )

    if not args.prepared:
        prepare(projects)
    if not args.prepare:
        for project in projects:
            check(project, prepared=args.prepared)


if __name__ == "__main__":
    main()
