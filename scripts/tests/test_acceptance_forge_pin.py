import re
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]


class ForgePinAgreementTest(unittest.TestCase):
    def _read_install_forge_pin(self) -> tuple[str, str]:
        script = (REPO_ROOT / "scripts/install-forge.sh").read_text(encoding="utf-8")
        version_match = re.search(r"^forge_version=(v\d+\.\d+\.\d+)$", script, re.MULTILINE)
        revision_match = re.search(r"^forge_revision=([0-9a-f]{40})$", script, re.MULTILINE)
        self.assertIsNotNone(version_match, "scripts/install-forge.sh must pin forge_version")
        self.assertIsNotNone(revision_match, "scripts/install-forge.sh must pin a 40-char forge_revision")
        return version_match.group(1), revision_match.group(1)

    def test_gui_runner_dockerfile_matches_install_forge_pin(self) -> None:
        version, revision = self._read_install_forge_pin()
        dockerfile = (REPO_ROOT / "docker/gui-test-runner.Dockerfile").read_text(encoding="utf-8")
        self.assertIn(
            f"https://raw.githubusercontent.com/0xtlt/forge/{revision}/install.sh",
            dockerfile,
            "docker/gui-test-runner.Dockerfile must use the same Forge installer revision",
        )
        self.assertIn(
            f"--version {version}",
            dockerfile,
            "docker/gui-test-runner.Dockerfile must install the same Forge version",
        )

    def test_gui_development_doc_matches_install_forge_pin(self) -> None:
        version, revision = self._read_install_forge_pin()
        doc = (REPO_ROOT / "docs/gui-development.md").read_text(encoding="utf-8")
        self.assertIn(f"Forge {version}", doc)
        self.assertIn(revision, doc)

    def test_ci_workflows_hash_install_forge_in_cache_keys(self) -> None:
        for rel_path in (
            ".github/workflows/ci.yml",
            ".github/workflows/release-build.yml",
            ".github/workflows/acceptance-build.yml",
        ):
            workflow = (REPO_ROOT / rel_path).read_text(encoding="utf-8")
            self.assertIn(
                "'scripts/install-forge.sh'",
                workflow,
                f"{rel_path} must include scripts/install-forge.sh in cache key inputs",
            )


if __name__ == "__main__":
    unittest.main()
