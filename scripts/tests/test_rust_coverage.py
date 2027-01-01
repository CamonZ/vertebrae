#!/usr/bin/env python3
import os
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
VALIDATE_SH = REPO_ROOT / "scripts" / "validate.sh"
CI_YML = REPO_ROOT / ".github" / "workflows" / "ci.yml"


def make_executable(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def create_stub_forge(
    bin_dir: Path,
    log_file: Path,
    *,
    test_exit: int = 0,
    report_exit: int = 0,
) -> None:
    bin_dir.mkdir(parents=True, exist_ok=True)
    make_executable(
        bin_dir / "forge",
        f"""#!/usr/bin/env bash
set -euo pipefail
printf 'ARGS:%s|TARGET:%s|INC:%s|DEV_DBG:%s|TEST_DBG:%s\\n' \\
  "$*" \\
  "${{CARGO_TARGET_DIR:-}}" \\
  "${{CARGO_INCREMENTAL:-}}" \\
  "${{CARGO_PROFILE_DEV_DEBUG:-}}" \\
  "${{CARGO_PROFILE_TEST_DEBUG:-}}" >> "{log_file}"
if [[ "${{1:-}}" == "llvm-cov" && "${{2:-}}" == "show-env" ]]; then
  printf "export LLVM_PROFILE_FILE='%s/test-%%p.profraw'\\n" "$CARGO_TARGET_DIR"
  printf "export CARGO_LLVM_COV=1\\n"
  exit 0
fi
if [[ "${{1:-}}" == "test" ]]; then
  exit {test_exit}
fi
if [[ "${{1:-}}" == "llvm-cov" && "${{2:-}}" == "report" ]]; then
  exit {report_exit}
fi
exit 0
""",
    )


class RustCoverageValidationTests(unittest.TestCase):
    def _run_validate(
        self,
        bin_dir: Path,
        target_parent: Path,
        extra_env: dict[str, str] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        env = os.environ.copy()
        env["PATH"] = f"{bin_dir}:{env.get('PATH', '')}"
        env["CARGO_TARGET_DIR"] = str(target_parent)
        env.pop("VTB_COVERAGE_ISOLATED_TEMP", None)
        if extra_env:
            env.update(extra_env)
        return subprocess.run(
            ["bash", str(VALIDATE_SH), "rust-coverage"],
            cwd=REPO_ROOT,
            env=env,
            text=True,
            capture_output=True,
        )

    def test_uses_stable_isolated_dir_purges_stale_outputs_and_preserves_deps(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str).resolve()
            bin_dir = tmp / "bin"
            target_parent = tmp / "target"
            log_file = tmp / "forge.log"
            create_stub_forge(bin_dir, log_file)

            cov_dir = target_parent / "llvm-cov"
            cov_debug_dir = cov_dir / "debug"
            deps_dir = cov_debug_dir / "deps"
            examples_dir = cov_debug_dir / "examples"
            build_dir = cov_debug_dir / "build" / "llama-cpp-sys-2-abc"
            regular_debug_dir = target_parent / "debug"
            deps_dir.mkdir(parents=True)
            examples_dir.mkdir(parents=True)
            build_dir.mkdir(parents=True)
            regular_debug_dir.mkdir(parents=True)

            # Seed stale outputs that must be purged, and deps/regular outputs that must stay.
            stale_profraw = cov_dir / "stale.profraw"
            stale_profdata = cov_dir / "stale.profdata"
            stale_test_bin = deps_dir / "deleted_test-deadbeef"
            stale_top_gui_bin = cov_debug_dir / "gui"
            stale_top_scorer_bin = cov_debug_dir / "vtb-scorer"
            stale_example_bin = examples_dir / "stale_example"
            keep_rlib = deps_dir / "libserde-1234.rlib"
            keep_dylib = deps_dir / "libproc_macro-1234.dylib"
            keep_build_out = build_dir / "libllama.a"
            keep_regular_bin = regular_debug_dir / "vtb"

            stale_profraw.write_text("stale", encoding="utf-8")
            stale_profdata.write_text("stale", encoding="utf-8")
            make_executable(stale_test_bin, "#!/bin/sh\nexit 0\n")
            make_executable(stale_top_gui_bin, "#!/bin/sh\nexit 0\n")
            make_executable(stale_top_scorer_bin, "#!/bin/sh\nexit 0\n")
            make_executable(stale_example_bin, "#!/bin/sh\nexit 0\n")
            keep_rlib.write_text("rlib", encoding="utf-8")
            make_executable(keep_dylib, "dylib")
            keep_build_out.write_text("native", encoding="utf-8")
            make_executable(keep_regular_bin, "#!/bin/sh\nexit 0\n")

            proc = self._run_validate(bin_dir, target_parent)
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)

            # Stale coverage profiles and executable test/top-level/example binaries were removed.
            self.assertFalse(stale_profraw.exists())
            self.assertFalse(stale_profdata.exists())
            self.assertFalse(stale_test_bin.exists())
            self.assertFalse(stale_top_gui_bin.exists())
            self.assertFalse(stale_top_scorer_bin.exists())
            self.assertFalse(stale_example_bin.exists())
            # Compiled dependency libraries, build outputs, and non-coverage target stayed intact.
            self.assertTrue(keep_rlib.exists())
            self.assertTrue(keep_dylib.exists())
            self.assertTrue(keep_build_out.exists())
            self.assertTrue(keep_regular_bin.exists())
            # Lock directory was cleaned up on exit.
            self.assertFalse((target_parent / "llvm-cov.lock").exists())

            log_lines = log_file.read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(log_lines), 3)
            self.assertIn(f"|TARGET:{cov_dir}|", log_lines[0])
            self.assertIn("|INC:0|DEV_DBG:0|TEST_DBG:0", log_lines[1])
            self.assertIn(
                "ARGS:test --llvm --locked --tests --workspace --exclude gui "
                "--exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance|",
                log_lines[1],
            )
            self.assertIn(
                "ARGS:llvm-cov report --fail-under-lines 75|",
                log_lines[2],
            )

    def test_concurrent_lock_falls_back_to_disposable_temp_dir(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str).resolve()
            bin_dir = tmp / "bin"
            target_parent = tmp / "target"
            log_file = tmp / "forge.log"
            create_stub_forge(bin_dir, log_file)

            lock_dir = target_parent / "llvm-cov.lock"
            lock_dir.mkdir(parents=True)
            # Current test process PID is alive, so the lock must be respected.
            (lock_dir / "pid").write_text(f"{os.getpid()}\n", encoding="utf-8")

            proc = self._run_validate(bin_dir, target_parent)
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)

            log_lines = log_file.read_text(encoding="utf-8").splitlines()
            target_entry = [
                part.split(":", 1)[1]
                for part in log_lines[1].split("|")
                if part.startswith("TARGET:")
            ][0]
            self.assertIn(f"{target_parent}/coverage.", target_entry)
            self.assertFalse(Path(target_entry).exists())
            # Live lock was preserved.
            self.assertTrue(lock_dir.exists())

    def test_propagates_test_and_coverage_gate_failures_and_releases_lock(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str).resolve()
            target_parent = tmp / "target"

            # 1. Test failure must stop before llvm-cov report and release the lock.
            bin_fail_test = tmp / "bin-fail-test"
            log_fail_test = tmp / "fail-test.log"
            create_stub_forge(bin_fail_test, log_fail_test, test_exit=101, report_exit=0)
            proc = self._run_validate(bin_fail_test, target_parent)
            self.assertEqual(proc.returncode, 101)
            self.assertFalse((target_parent / "llvm-cov.lock").exists())
            self.assertNotIn(
                "llvm-cov report",
                log_fail_test.read_text(encoding="utf-8"),
            )

            # 2. Coverage threshold failure must exit non-zero and release the lock.
            bin_fail_rep = tmp / "bin-fail-rep"
            log_fail_rep = tmp / "fail-rep.log"
            create_stub_forge(bin_fail_rep, log_fail_rep, test_exit=0, report_exit=1)
            proc = self._run_validate(bin_fail_rep, target_parent)
            self.assertEqual(proc.returncode, 1)
            self.assertFalse((target_parent / "llvm-cov.lock").exists())

    def test_ci_workflow_caches_cargo_forge_and_ccache_with_path_normalization(
        self,
    ) -> None:
        ci_text = CI_YML.read_text(encoding="utf-8")
        start = ci_text.index("  rust-coverage:\n")
        end = ci_text.index("  rust-tla-conform:\n", start)
        job = ci_text[start:end]

        setup = (REPO_ROOT / ".github/actions/setup-cached-forge/action.yml").read_text(encoding="utf-8")
        for setting in (
            "FORGE_NATIVE_CACHE=0",
            'echo "$BUILD_CACHE/compilers" >> "$GITHUB_PATH"',
            "CCACHE_NOHASHDIR=1",
            "CCACHE_COMPILERCHECK=content",
            "CCACHE_BASEDIR=$GITHUB_WORKSPACE",
            "CCACHE_DIR=$BUILD_CACHE/ccache",
            "CARGO_HOME=$BUILD_CACHE/cargo",
            "FORGE_STORE=$BUILD_CACHE/forge/store",
            # Forge rejects a plugin below a world-writable directory, such as homelab's /home/runner.
            "FORGE_HOME: /var/lib/forge",
        ):
            self.assertIn(setting, setup)
        self.assertNotIn("FORGE_ALLOW_UNTRUSTED_BACKEND", setup + ci_text)
        self.assertIn("suite: coverage", job)
        self.assertIn("uses: ./.github/actions/setup-cached-forge", job)
        # validate.sh compiles with these settings, so the cache key must see them too.
        for setting in ("CARGO_PROFILE_DEV_DEBUG", "CARGO_PROFILE_TEST_DEBUG"):
            self.assertIn(f"{setting}: '0'", job)
            self.assertIn(f"export {setting}=0", VALIDATE_SH.read_text(encoding="utf-8"))
        self.assertIn("forge store gc --older-than 7d", job)
        # The summary step also runs when Forge failed to install.
        record = job[job.index("- name: Record coverage cache use") : job.index("- name: Prune Forge cache")]
        self.assertLess(record.index("if command -v forge"), record.index("forge store status"))
        self.assertIn("scripts/validate.sh rust-coverage", job)


if __name__ == "__main__":
    unittest.main()
