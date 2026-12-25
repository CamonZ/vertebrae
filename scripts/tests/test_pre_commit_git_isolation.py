import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import unittest


REPO_ROOT = Path(__file__).resolve().parents[2]
PRE_COMMIT_HOOK = REPO_ROOT / ".githooks" / "pre-commit"
VALIDATE_SCRIPT = REPO_ROOT / "scripts" / "validate.sh"


def clean_git_env() -> dict[str, str]:
    env = os.environ.copy()
    local_vars = subprocess.check_output(
        ["git", "rev-parse", "--local-env-vars"],
        text=True,
    ).splitlines()
    for var in local_vars:
        if var:
            env.pop(var, None)
    return env


def run_git(cwd: Path, *args: str, env: dict[str, str] | None = None) -> str:
    result = subprocess.run(
        ["git", "-C", str(cwd), *args],
        env=clean_git_env() if env is None else env,
        text=True,
        capture_output=True,
        check=True,
    )
    return result.stdout.strip()


def make_executable(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def setup_disposable_main_and_worktree(tmp: Path) -> tuple[Path, Path, Path]:
    main_repo = tmp / "main-repo"
    worktree = tmp / "linked-worktree"
    main_repo.mkdir()

    run_git(main_repo, "init", "-q", "-b", "main")
    run_git(main_repo, "config", "user.name", "Test User")
    run_git(main_repo, "config", "user.email", "test@example.com")
    run_git(main_repo, "config", "commit.gpgsign", "false")

    (main_repo / "README.md").write_text("initial\n", encoding="utf-8")
    (main_repo / "crates" / "gui").mkdir(parents=True)
    (main_repo / "crates" / "gui" / ".gitkeep").write_text("", encoding="utf-8")
    scripts_dir = main_repo / "scripts"
    scripts_dir.mkdir()
    shutil.copy2(VALIDATE_SCRIPT, scripts_dir / "validate.sh")
    hooks_dir = main_repo / ".githooks"
    hooks_dir.mkdir()
    shutil.copy2(PRE_COMMIT_HOOK, hooks_dir / "pre-commit")

    run_git(main_repo, "add", ".")
    run_git(main_repo, "commit", "-q", "-m", "initial")

    run_git(main_repo, "worktree", "add", "-q", "-b", "feature-wt", str(worktree))
    wt_git_dir = Path(run_git(worktree, "rev-parse", "--absolute-git-dir"))
    return main_repo, worktree, wt_git_dir


def create_stub_tools(bin_dir: Path, fixture_repo: Path) -> None:
    bin_dir.mkdir(parents=True, exist_ok=True)
    # Stub forge: simulates scripts/validate.sh rust-coverage running a test that
    # invokes `git init -q` in a fresh temporary directory without overriding env.
    make_executable(
        bin_dir / "forge",
        f"""#!/usr/bin/env bash
set -euo pipefail
if [[ "${{1:-}}" == "llvm-cov" && "${{2:-}}" == "show-env" ]]; then
  exit 0
fi
if [[ "${{1:-}}" == "test" ]]; then
  mkdir -p "{fixture_repo}"
  (cd "{fixture_repo}" && git init -q)
  exit 0
fi
exit 0
""",
    )
    make_executable(
        bin_dir / "bun",
        """#!/usr/bin/env bash
exit 0
""",
    )


class PreCommitGitIsolationTests(unittest.TestCase):
    def test_pre_commit_hook_environment_preserves_shared_config_heads_and_staged_trees(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str).resolve()
            main_repo, worktree, wt_git_dir = setup_disposable_main_and_worktree(tmp)
            fixture_repo = tmp / "fixture-repo"
            stub_bin = tmp / "bin"
            create_stub_tools(stub_bin, fixture_repo)

            # Stage distinct files in both checkouts before running the hook.
            (main_repo / "main-staged.txt").write_text("main staged\n", encoding="utf-8")
            run_git(main_repo, "add", "main-staged.txt")
            (worktree / "wt-staged.txt").write_text("wt staged\n", encoding="utf-8")
            run_git(worktree, "add", "wt-staged.txt")

            shared_config_path = main_repo / ".git" / "config"
            shared_config_before = shared_config_path.read_text(encoding="utf-8")
            main_head_before = run_git(main_repo, "rev-parse", "HEAD")
            wt_head_before = run_git(worktree, "rev-parse", "HEAD")
            main_tree_before = run_git(main_repo, "write-tree")
            wt_tree_before = run_git(worktree, "write-tree")

            hook_env = clean_git_env()
            hook_env["PATH"] = f"{stub_bin}{os.pathsep}{hook_env['PATH']}"
            hook_env["GIT_DIR"] = str(wt_git_dir)
            hook_env["GIT_INDEX_FILE"] = str(wt_git_dir / "index")
            hook_env["GIT_PREFIX"] = ""

            result = subprocess.run(
                [str(worktree / ".githooks" / "pre-commit")],
                cwd=worktree,
                env=hook_env,
                text=True,
                capture_output=True,
            )
            self.assertEqual(
                result.returncode,
                0,
                f"pre-commit failed:\nstdout:\n{result.stdout}\nstderr:\n{result.stderr}",
            )

            self.assertEqual(
                shared_config_path.read_text(encoding="utf-8"),
                shared_config_before,
                "shared .git/config must not be modified by hook validation subprocesses",
            )
            self.assertEqual(run_git(main_repo, "config", "--get", "core.bare"), "false")
            self.assertEqual(
                Path(run_git(main_repo, "rev-parse", "--show-toplevel")).resolve(),
                main_repo,
            )
            self.assertEqual(
                Path(run_git(worktree, "rev-parse", "--show-toplevel")).resolve(),
                worktree,
            )
            self.assertEqual(run_git(main_repo, "rev-parse", "HEAD"), main_head_before)
            self.assertEqual(run_git(worktree, "rev-parse", "HEAD"), wt_head_before)
            self.assertEqual(run_git(main_repo, "write-tree"), main_tree_before)
            self.assertEqual(run_git(worktree, "write-tree"), wt_tree_before)
            self.assertTrue(
                (fixture_repo / ".git").is_dir(),
                "fixture git init must create its own .git repository",
            )
            self.assertEqual(
                Path(run_git(fixture_repo, "rev-parse", "--show-toplevel")).resolve(),
                fixture_repo,
            )

    def test_real_git_commit_in_linked_worktree_preserves_staged_index_and_config(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str).resolve()
            main_repo, worktree, _wt_git_dir = setup_disposable_main_and_worktree(tmp)
            fixture_repo = tmp / "fixture-repo"
            stub_bin = tmp / "bin"
            create_stub_tools(stub_bin, fixture_repo)

            run_git(main_repo, "config", "core.hooksPath", ".githooks")

            (worktree / "staged.txt").write_text("staged content\n", encoding="utf-8")
            (worktree / "unstaged.txt").write_text("unstaged content\n", encoding="utf-8")
            run_git(worktree, "add", "staged.txt")

            shared_config_path = main_repo / ".git" / "config"
            shared_config_before = shared_config_path.read_text(encoding="utf-8")
            main_head_before = run_git(main_repo, "rev-parse", "HEAD")
            expected_tree = run_git(worktree, "write-tree")

            commit_env = clean_git_env()
            commit_env["PATH"] = f"{stub_bin}{os.pathsep}{commit_env['PATH']}"

            result = subprocess.run(
                ["git", "-C", str(worktree), "commit", "-m", "worktree commit"],
                env=commit_env,
                text=True,
                capture_output=True,
            )
            self.assertEqual(
                result.returncode,
                0,
                f"git commit failed:\nstdout:\n{result.stdout}\nstderr:\n{result.stderr}",
            )

            self.assertEqual(
                shared_config_path.read_text(encoding="utf-8"),
                shared_config_before,
            )
            self.assertEqual(run_git(main_repo, "config", "--get", "core.bare"), "false")
            self.assertEqual(run_git(main_repo, "rev-parse", "HEAD"), main_head_before)
            self.assertEqual(run_git(worktree, "rev-parse", "HEAD^{tree}"), expected_tree)
            self.assertEqual(
                Path(run_git(main_repo, "rev-parse", "--show-toplevel")).resolve(),
                main_repo,
            )
            self.assertEqual(
                Path(run_git(worktree, "rev-parse", "--show-toplevel")).resolve(),
                worktree,
            )
            self.assertTrue((fixture_repo / ".git").is_dir())
            self.assertEqual(
                Path(run_git(fixture_repo, "rev-parse", "--show-toplevel")).resolve(),
                fixture_repo,
            )

    def test_validate_sh_rust_coverage_isolates_inherited_git_env(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str).resolve()
            main_repo, worktree, wt_git_dir = setup_disposable_main_and_worktree(tmp)
            fixture_repo = tmp / "fixture-repo"
            stub_bin = tmp / "bin"
            create_stub_tools(stub_bin, fixture_repo)

            (worktree / "wt-staged.txt").write_text("wt staged\n", encoding="utf-8")
            run_git(worktree, "add", "wt-staged.txt")

            shared_config_path = main_repo / ".git" / "config"
            shared_config_before = shared_config_path.read_text(encoding="utf-8")
            main_head_before = run_git(main_repo, "rev-parse", "HEAD")
            wt_head_before = run_git(worktree, "rev-parse", "HEAD")
            wt_tree_before = run_git(worktree, "write-tree")

            env = clean_git_env()
            env["PATH"] = f"{stub_bin}{os.pathsep}{env['PATH']}"
            env["GIT_DIR"] = str(wt_git_dir)
            env["GIT_INDEX_FILE"] = str(wt_git_dir / "index")
            env["GIT_PREFIX"] = ""

            result = subprocess.run(
                [str(worktree / "scripts" / "validate.sh"), "rust-coverage"],
                cwd=worktree,
                env=env,
                text=True,
                capture_output=True,
            )
            self.assertEqual(
                result.returncode,
                0,
                f"validate.sh failed:\nstdout:\n{result.stdout}\nstderr:\n{result.stderr}",
            )

            self.assertEqual(
                shared_config_path.read_text(encoding="utf-8"),
                shared_config_before,
            )
            self.assertEqual(run_git(main_repo, "config", "--get", "core.bare"), "false")
            self.assertEqual(
                Path(run_git(main_repo, "rev-parse", "--show-toplevel")).resolve(),
                main_repo,
            )
            self.assertEqual(
                Path(run_git(worktree, "rev-parse", "--show-toplevel")).resolve(),
                worktree,
            )
            self.assertEqual(run_git(main_repo, "rev-parse", "HEAD"), main_head_before)
            self.assertEqual(run_git(worktree, "rev-parse", "HEAD"), wt_head_before)
            self.assertEqual(run_git(worktree, "write-tree"), wt_tree_before)
            self.assertTrue((fixture_repo / ".git").is_dir())


if __name__ == "__main__":
    unittest.main()
