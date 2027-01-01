"""CI workflow contracts for parallel Rust TLA+ trace conformance."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
CI_WORKFLOW = REPO_ROOT / ".github" / "workflows" / "ci.yml"
VALIDATE_SCRIPT = REPO_ROOT / "scripts" / "validate.sh"


def parse_ci_jobs(workflow_text: str) -> dict[str, str]:
    """Return mapping of top-level CI job id -> raw YAML block."""
    match = re.search(r"^jobs:\n", workflow_text, re.MULTILINE)
    if not match:
        raise AssertionError("jobs: section not found in ci.yml")
    jobs_body = workflow_text[match.end():]
    headers = list(re.finditer(r"^  ([a-zA-Z0-9_-]+):\n", jobs_body, re.MULTILINE))
    jobs: dict[str, str] = {}
    for index, header in enumerate(headers):
        start = header.end()
        end = headers[index + 1].start() if index + 1 < len(headers) else len(jobs_body)
        jobs[header.group(1)] = jobs_body[start:end]
    return jobs


def parse_needs(job_block: str) -> list[str]:
    match = re.search(r"^\s+needs:\s*\[([^\]]+)\]", job_block, re.MULTILINE)
    if match:
        return [item.strip() for item in match.group(1).split(",") if item.strip()]
    scalar = re.search(r"^\s+needs:\s*([a-zA-Z0-9_-]+)\s*$", job_block, re.MULTILINE)
    if scalar:
        return [scalar.group(1)]
    return []


def extract_ci_gate_command(ci_block: str) -> str:
    match = re.search(r"python3 -c '([^']+)'", ci_block)
    if not match:
        raise AssertionError("Check & Test python3 gate assertion not found")
    return match.group(1)


class CiTlaConformContractTests(unittest.TestCase):
    def setUp(self):
        self.workflow_text = CI_WORKFLOW.read_text(encoding="utf-8")
        self.jobs = parse_ci_jobs(self.workflow_text)

    def test_tla_conform_runs_once_in_dedicated_parallel_job(self):
        invoking_jobs = [
            job_id
            for job_id, block in self.jobs.items()
            if "scripts/validate.sh tla-conform" in block
        ]
        self.assertEqual(invoking_jobs, ["rust-tla-conform"])
        self.assertNotIn("tla-conform", self.jobs["rust-coverage"])
        self.assertNotIn("tla-conform", self.jobs["rust"])

    def test_tla_conform_job_has_no_coverage_dependency_and_uses_forge(self):
        conform_block = self.jobs["rust-tla-conform"]
        self.assertEqual(parse_needs(conform_block), [])
        self.assertIn("uses: ./.github/actions/setup-cached-forge", conform_block)
        setup = REPO_ROOT / ".github/actions/setup-cached-forge/action.yml"
        self.assertIn("scripts/install-forge.sh", setup.read_text(encoding="utf-8"))
        self.assertIn("scripts/validate.sh tla-conform", conform_block)
        self.assertNotRegex(conform_block, r"\bcargo\s+(test|build|check|clippy)\b")

    def test_failing_tla_conform_blocks_check_and_test(self):
        ci_block = self.jobs["ci"]
        needs = parse_needs(ci_block)
        self.assertIn("rust-tla-conform", needs)

        gate_code = extract_ci_gate_command(ci_block)
        all_success = {job: {"result": "success"} for job in needs}
        passing = subprocess.run(
            [sys.executable, "-c", gate_code],
            env={**os.environ, "RESULTS": json.dumps(all_success)},
            capture_output=True,
            text=True,
        )
        self.assertEqual(passing.returncode, 0, passing.stderr)

        conform_failed = {**all_success, "rust-tla-conform": {"result": "failure"}}
        failing = subprocess.run(
            [sys.executable, "-c", gate_code],
            env={**os.environ, "RESULTS": json.dumps(conform_failed)},
            capture_output=True,
            text=True,
        )
        self.assertNotEqual(failing.returncode, 0)
        self.assertIn("rust-tla-conform", failing.stderr)

    def test_local_validation_entrypoint_is_preserved(self):
        validate_text = VALIDATE_SCRIPT.read_text(encoding="utf-8")
        self.assertIn("tla-conform) run_tla_conform ;;", validate_text)
        self.assertIn("bash scripts/check-local-backend-tla.sh --conform", validate_text)
        self.assertIn("run_tla_conform", validate_text)


if __name__ == "__main__":
    unittest.main()
