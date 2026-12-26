import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT_PATH = Path(__file__).resolve().parents[1] / "check-lean.py"
SPEC = importlib.util.spec_from_file_location("check_lean", SCRIPT_PATH)
check_lean = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(check_lean)


def _create_fake_repo(root: Path) -> None:
    (root / "scripts").mkdir(parents=True, exist_ok=True)
    (root / "scripts/install-lean.sh").write_text("#!/usr/bin/env bash\necho v1\n")

    for project, module in check_lean.PROOFS.items():
        source = root / "verification" / project
        lean = source / "proofs/lean"
        (lean / module / "Verification").mkdir(parents=True, exist_ok=True)
        (source / "hax.toml").write_text(
            '[tools]\naeneas = "build-1"\ncharon = "nightly-1"\n\n'
            '[versions]\nlean = "leanprover/lean4:v4.36.0"\nhax-lean-lib = "v0.3.46"\n'
        )
        (source / "Check.lean").write_text(f"import {module}.Verification.ProofObligations\n")
        (lean / module / "Verification/ProofObligations.lean").write_text(
            f"import {module}.Extraction.Funs\n"
        )
        (lean / "lake-manifest.json").write_text(
            json.dumps(
                {
                    "version": "1.3.0",
                    "packages": [
                        {"name": "mathlib", "rev": "aaaa"},
                        {"name": "aeneas", "rev": "bbbb"},
                        {"name": "hax", "rev": "cccc"},
                    ],
                }
            )
        )


def _populate_workspace(workspace: Path, *, toolchain="leanprover/lean4:v4.36.0", mathlib_rev="aaaa") -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    (workspace / "lean-toolchain").write_text(toolchain + "\n")
    (workspace / "lakefile.toml").write_text(
        'name = "replay"\n[[require]]\nname = "hax"\nrev = "v0.3.46"\n'
    )
    (workspace / "lake-manifest.json").write_text(
        json.dumps(
            {
                "version": "1.3.0",
                "packages": [
                    {"name": "mathlib", "rev": mathlib_rev, "subDir": None},
                    {"name": "aeneas", "rev": "bbbb", "subDir": "backends/lean"},
                    {"name": "hax", "rev": "cccc", "subDir": None},
                ],
            }
        )
    )


def _populate_built_packages(workspace: Path) -> None:
    (workspace / ".lake/packages/mathlib/.lake/build").mkdir(parents=True, exist_ok=True)
    (workspace / ".lake/packages/aeneas/backends/lean/.lake/build").mkdir(parents=True, exist_ok=True)
    (workspace / ".lake/packages/hax/.lake/build").mkdir(parents=True, exist_ok=True)
    (workspace / ".lake/packages/aeneas/backends/lean/Aeneas.lean").write_text(
        "public import Mathlib.Data.BitVec\npublic import Mathlib.Tactic.Linarith\n"
    )
    (workspace / ".lake/packages/hax/CoreModels.lean").write_text(
        "import Mathlib.Data.Nat.Basic\n"
    )


class TestCheckLeanCache(unittest.TestCase):
    def test_deps_fingerprint_is_deterministic_and_sensitive_to_pins(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _create_fake_repo(root)
            base = check_lean.deps_fingerprint(root=root)
            self.assertEqual(len(base), 24)
            self.assertEqual(base, check_lean.deps_fingerprint(root=root))

            # Generated Extraction/Assumptions files must not affect the pre-extraction key.
            gen = root / "verification/replay/proofs/lean/Replay/Extraction"
            gen.mkdir(parents=True, exist_ok=True)
            (gen / "Funs.lean").write_text("import Mathlib.Algebra.Fake\n")
            self.assertEqual(base, check_lean.deps_fingerprint(root=root))

            # Toolchain change in hax.toml invalidates the key.
            hax_toml = root / "verification/replay/hax.toml"
            original_hax = hax_toml.read_text()
            hax_toml.write_text(original_hax.replace("v4.36.0", "v4.37.0"))
            self.assertNotEqual(base, check_lean.deps_fingerprint(root=root))
            hax_toml.write_text(original_hax)

            # Dependency revision change in lake-manifest.json invalidates the key.
            manifest_path = root / "verification/replay/proofs/lean/lake-manifest.json"
            original_manifest = manifest_path.read_text()
            manifest_path.write_text(original_manifest.replace("aaaa", "dddd"))
            self.assertNotEqual(base, check_lean.deps_fingerprint(root=root))
            manifest_path.write_text(original_manifest)

            # Adding a Mathlib import to a proof invalidates the key.
            proof_path = root / "verification/replay/proofs/lean/Replay/Verification/ProofObligations.lean"
            original_proof = proof_path.read_text()
            proof_path.write_text("import Mathlib.Data.List.Basic\n" + original_proof)
            self.assertNotEqual(base, check_lean.deps_fingerprint(root=root))
            proof_path.write_text(original_proof)

            # Changing install-lean.sh invalidates the key.
            install_path = root / "scripts/install-lean.sh"
            install_path.write_text("#!/usr/bin/env bash\necho v2\n")
            self.assertNotEqual(base, check_lean.deps_fingerprint(root=root))

    def test_warm_reuse_skips_cache_get(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "repo"
            ws = Path(tmp) / "ws"
            _create_fake_repo(root)
            _populate_workspace(ws)
            _populate_built_packages(ws)
            expected = check_lean.expected_deps_stamp(root=root, workspace=ws)
            check_lean.write_deps_stamp(expected, workspace=ws)

            with mock.patch.object(check_lean, "run") as mocked_run:
                rehydrated = check_lean.hydrate_dependencies(
                    list(check_lean.PROOFS), expected, workspace=ws, root=root
                )
            self.assertFalse(rehydrated)
            mocked_run.assert_not_called()

    def test_cold_fallback_materializes_and_runs_targeted_cache_get(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "repo"
            ws = Path(tmp) / "ws"
            _create_fake_repo(root)
            _populate_workspace(ws)
            proof_path = root / "verification/turn-delivery/proofs/lean/TurnDelivery/Verification/ProofObligations.lean"
            proof_path.write_text("import Mathlib.Data.List.Basic\n" + proof_path.read_text())
            expected = check_lean.expected_deps_stamp(root=root, workspace=ws)

            commands = []

            def fake_run(*cmd, cwd=None):
                commands.append(cmd)
                if cmd == ("lake", "env", "true"):
                    _populate_built_packages(ws)

            with mock.patch.object(check_lean, "run", side_effect=fake_run):
                rehydrated = check_lean.hydrate_dependencies(
                    ["replay"], expected, workspace=ws, root=root
                )

            self.assertTrue(rehydrated)
            self.assertEqual(commands[0], ("lake", "env", "true"))
            self.assertEqual(
                commands[1],
                (
                    "lake",
                    "exe",
                    "cache",
                    "get",
                    "Mathlib.Data.BitVec",
                    "Mathlib.Data.List.Basic",
                    "Mathlib.Data.Nat.Basic",
                    "Mathlib.Tactic.Linarith",
                ),
            )

    def test_invalidation_removes_stale_packages_and_build_outputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "repo"
            ws = Path(tmp) / "ws"
            _create_fake_repo(root)
            _populate_workspace(ws, toolchain="leanprover/lean4:v4.36.0")
            _populate_built_packages(ws)
            stale_marker = ws / ".lake/packages/stale.marker"
            stale_marker.write_text("old")
            stale_build = ws / ".lake/build/stale.olean"
            stale_build.parent.mkdir(parents=True, exist_ok=True)
            stale_build.write_text("old")

            old_stamp = check_lean.expected_deps_stamp(root=root, workspace=ws)
            check_lean.write_deps_stamp(old_stamp, workspace=ws)

            # Bump Lean toolchain in workspace -> stamp mismatch -> invalidation.
            _populate_workspace(ws, toolchain="leanprover/lean4:v4.37.0")
            new_stamp = check_lean.expected_deps_stamp(root=root, workspace=ws)
            self.assertNotEqual(old_stamp, new_stamp)

            def fake_run(*cmd, cwd=None):
                if cmd == ("lake", "env", "true"):
                    self.assertFalse(stale_marker.exists())
                    self.assertFalse(stale_build.exists())
                    _populate_built_packages(ws)

            with mock.patch.object(check_lean, "run", side_effect=fake_run):
                rehydrated = check_lean.hydrate_dependencies(
                    list(check_lean.PROOFS), new_stamp, workspace=ws, root=root
                )

            self.assertTrue(rehydrated)


class TestCiLeanWorkflowContract(unittest.TestCase):
    def setUp(self):
        repo_root = Path(__file__).resolve().parents[2]
        self.ci_text = (repo_root / ".github/workflows/ci.yml").read_text(encoding="utf-8")

    def test_ci_uses_keyed_lean_deps_cache_and_excludes_packages_from_handoff(self):
        self.assertIn("deps_key: ${{ steps.deps-key.outputs.key }}", self.ci_text)
        self.assertIn(
            "key: lean-deps-v1-ubuntu24.04-${{ runner.arch }}-${{ steps.deps-key.outputs.key }}",
            self.ci_text,
        )
        self.assertIn(
            "key: lean-deps-v1-ubuntu24.04-${{ runner.arch }}-${{ needs.lean-build.outputs.deps_key }}",
            self.ci_text,
        )
        self.assertIn("--exclude='lean/.lake/packages'", self.ci_text)
        self.assertIn("lean-project.tar.zst", self.ci_text)
        self.assertIn("python3 scripts/check-lean.py --prepared \"$PROOF\"", self.ci_text)
        self.assertIn("lean-build", self.ci_text)
        self.assertIn("formal-lean", self.ci_text)


if __name__ == "__main__":
    unittest.main()
