"""The guard against direct Proptest dependencies."""
import contextlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_direct_proptest", REPO_ROOT / "scripts" / "check-direct-proptest.py")
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


class DirectProptestTests(unittest.TestCase):
    def check(self, files):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name, text in files.items():
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(text, encoding="utf-8")
            errors = io.StringIO()
            with contextlib.redirect_stderr(errors):
                return guard.main(root), errors.getvalue()

    def test_every_way_to_declare_proptest_is_refused(self):
        for declaration, label in [
            ('[dependencies]\nproptest = "1"', "dependencies.proptest"),
            ('[dev-dependencies]\nproptest = { version = "1" }', "dev-dependencies.proptest"),
            ("[dev-dependencies.proptest]\nworkspace = true", "dev-dependencies.proptest"),
            ('[build-dependencies]\nproptest = "1"', "build-dependencies.proptest"),
            ('[workspace.dependencies]\nproptest = "1"', "workspace.dependencies.proptest"),
            ("[target.'cfg(unix)'.dev-dependencies]\nproptest = \"1\"",
             "target.'cfg(unix)'.dev-dependencies.proptest"),
            ('[dev-dependencies]\npt = { package = "proptest", version = "1" }',
             "dev-dependencies.pt"),
            ('[dev-dependencies]\nproptest-derive = "0.5"', "dev-dependencies.proptest-derive"),
        ]:
            with self.subTest(declaration=declaration):
                status, errors = self.check({"crates/a/Cargo.toml": declaration})
                self.assertEqual(status, 1)
                self.assertIn(f"crates/a/Cargo.toml: {label} ", errors)

    def test_transitive_and_build_output_uses_are_allowed(self):
        status, errors = self.check({
            "Cargo.toml": '[dev-dependencies]\nhegeltest = "0.50.3"',
            "Cargo.lock": '[[package]]\nname = "proptest"\nversion = "1.12.0"',
            "target/package/a/Cargo.toml": '[dependencies]\nproptest = "1"',
        })
        self.assertEqual((status, errors), (0, ""))

    def test_the_repository_has_no_direct_proptest_and_ci_checks_it(self):
        self.assertEqual(guard.main(), 0)
        validate = (REPO_ROOT / "scripts" / "validate.sh").read_text(encoding="utf-8")
        rust_checks = validate.split("run_rust_checks() {", 1)[1].split("\n}", 1)[0]
        self.assertIn("python3 scripts/check-direct-proptest.py", rust_checks)


if __name__ == "__main__":
    unittest.main()
