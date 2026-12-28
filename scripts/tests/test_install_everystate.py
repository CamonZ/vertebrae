"""The pinned everystate is installed once, before anything runs it in parallel."""
import os
import shutil
import subprocess
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from test_ci_tla_conform import CI_WORKFLOW, parse_ci_jobs

REPO_ROOT = Path(__file__).resolve().parents[2]
INSTALLER = "scripts/install-everystate.sh"

# Leaves the binary incomplete for a moment, as a real download does.
STUB_NPM = """#!/usr/bin/env bash
set -euo pipefail
echo "$*" >> "$NPM_LOG"
[[ $1 == install && $2 == --prefix ]]
mkdir -p "$3/node_modules/.bin"
bin="$3/node_modules/.bin/everystate"
printf '#!/bin/sh\\nexit 1\\n' > "$bin"
chmod +x "$bin"
sleep 0.3
printf '#!/bin/sh\\necho complete\\n' > "$bin"
"""


class InstallEverystateTests(unittest.TestCase):
    def test_concurrent_installs_share_one_complete_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / "scripts").mkdir()
            shutil.copy2(REPO_ROOT / INSTALLER, root / INSTALLER)
            npm = root / "bin/npm"
            npm.parent.mkdir()
            npm.write_text(STUB_NPM)
            npm.chmod(0o755)
            log = root / "npm.log"
            env = {**os.environ, "PATH": f"{npm.parent}:{os.environ['PATH']}", "NPM_LOG": str(log)}

            def install_and_run(_):
                checker = subprocess.check_output([root / INSTALLER], env=env, text=True).strip()
                return checker, subprocess.check_output([checker], text=True).strip()

            with ThreadPoolExecutor(4) as pool:
                results = set(pool.map(install_and_run, range(4)))
            self.assertEqual({output for _, output in results}, {"complete"})
            self.assertEqual(len(results), 1)
            self.assertEqual(len(list((root / "target/verification").iterdir())), 1)

            installs = log.read_text()
            install_and_run(None)
            self.assertEqual(log.read_text(), installs, "an installed copy must be reused")

    def test_coverage_job_puts_everystate_on_path_before_the_tests(self):
        coverage = parse_ci_jobs(CI_WORKFLOW.read_text(encoding="utf-8"))["rust-coverage"]
        tests = coverage.index("scripts/validate.sh rust-coverage")
        self.assertLess(coverage.index(INSTALLER), tests)
        self.assertLess(coverage.index('echo "${everystate%/*}" >> "$GITHUB_PATH"'), tests)

    def test_only_the_installer_downloads_everystate(self):
        found = subprocess.run(
            ["git", "grep", "-lE", r"everystate@|npx.*everystate", "--",
             ".github", "crates", "docker", "scripts", "verification", ":!*.md", ":!scripts/tests"],
            cwd=REPO_ROOT, stdout=subprocess.PIPE, text=True, check=True,
        ).stdout.split()
        self.assertEqual(found, [INSTALLER])


if __name__ == "__main__":
    unittest.main()
