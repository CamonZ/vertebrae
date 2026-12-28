#!/usr/bin/env python3
"""Fail when a workspace manifest declares Proptest; property tests use Hegel.

Only declared dependencies count, so Proptest may still be in Cargo.lock
because a third-party crate needs it. Requires Python 3.11+.
"""
import os
from pathlib import Path
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
DEPENDENCY_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")
SKIPPED_DIRECTORIES = {".git", "node_modules", "target"}


def manifests(root):
    for directory, children, files in os.walk(root):
        children[:] = sorted(set(children) - SKIPPED_DIRECTORIES)
        if "Cargo.toml" in files:
            yield Path(directory) / "Cargo.toml"


def dependency_tables(manifest):
    """Yield each (label, table), including workspace and per-target ones."""
    scopes = [("", manifest), ("workspace.", manifest.get("workspace", {}))]
    scopes += [(f"target.'{name}'.", table)
               for name, table in manifest.get("target", {}).items()]
    for prefix, scope in scopes:
        for table in DEPENDENCY_TABLES:
            yield prefix + table, scope.get(table, {})


def direct_proptest(manifest):
    """The declarations of Proptest or its companion crates, renamed or not."""
    found = []
    for label, table in dependency_tables(manifest):
        for name, spec in table.items():
            package = spec.get("package", name) if isinstance(spec, dict) else name
            if package.replace("_", "-").split("-")[0] == "proptest":
                found.append(f"{label}.{name}")
    return found


def main(root=ROOT):
    violations = [f"{path.relative_to(root)}: {declaration}"
                  for path in manifests(root)
                  for declaration in direct_proptest(tomllib.loads(path.read_text(encoding="utf-8")))]
    for violation in violations:
        print(f"{violation} depends on Proptest directly. Use hegeltest instead; "
              "see Property tests in docs/testing.md.", file=sys.stderr)
    return 1 if violations else 0


if __name__ == "__main__":
    sys.exit(main())
