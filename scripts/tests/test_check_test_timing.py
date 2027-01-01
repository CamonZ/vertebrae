"""The guard against Rust tests that depend on real time."""
import contextlib
import importlib.util
import io
from pathlib import Path
import random
import sys
import tempfile
import textwrap
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_test_timing", REPO_ROOT / "scripts" / "check-test-timing.py")
guard = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = guard
SPEC.loader.exec_module(guard)

TEST = "crates/a/tests/a.rs"
SLEEP = "tokio::time::sleep(SHORT).await;"
IMPORTS = "use std::time::Instant;\n"
TOKIO = "use tokio::time::{self, Instant};\n"


def entry(**changes):
    fields = {"path": TEST, "function": "waits", "code": "tokio::time::sleep(SHORT)",
              "kind": "os-lock", "reason": "Another process holds the lock."} | changes
    lines = [f"{name} = {value!r}" for name, value in fields.items() if value is not None]
    return "\n".join(["[[exception]]", *lines, ""])


class TimingTests(unittest.TestCase):
    def check(self, files, exceptions=""):
        """The exit status, and each error without the closing advice."""
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            files = {"crates/a/Cargo.toml": "", "crates/a/src/lib.rs": "",
                     guard.EXCEPTIONS: exceptions} | files
            for name, text in files.items():
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(textwrap.dedent(text), encoding="utf-8")

            errors = io.StringIO()
            with contextlib.redirect_stderr(errors), contextlib.redirect_stdout(io.StringIO()):
                status = guard.main(root)
            return status, errors.getvalue().split("\n\n")[0].splitlines()

    def assert_refused(self, files, *expected, exceptions=""):
        status, errors = self.check(files, exceptions)
        self.assertEqual((status, len(errors)), (1, len(expected)), errors)
        for error, part in zip(errors, expected):
            self.assertIn(part, error)

    def assert_allowed(self, files, exceptions=""):
        self.assertEqual(self.check(files, exceptions), (0, []))

    def test_every_way_to_wait_for_time_is_refused(self):
        for body in [
            SLEEP,
            "std::thread::sleep(SHORT);",
            "use std::thread; thread::sleep(SHORT);",
            "use tokio::time::sleep as nap; nap(SHORT).await;",
            "tokio::time::sleep_until(soon).await;",
            "std::thread::park_timeout(SHORT);",
            "tokio::time::interval(SHORT).tick().await;",
            "use tokio::time::interval; interval(SHORT).tick().await;",
            "tokio::select! { () = tokio::time::sleep(SHORT) => {} _ = other => {} }",
            f"let _ = tokio::time::timeout(LIMIT, async {{ {SLEEP} }}).await;",
        ]:
            with self.subTest(body=body):
                self.assert_refused({TEST: f"#[tokio::test]\nasync fn waits() {{ {body} }}"},
                                    f"{TEST}:2: waits waits for time to pass: ")

    def test_loops_without_a_state_or_a_limit_are_refused(self):
        for body in [
            f"loop {{ if done() {{ return; }} {SLEEP} }}",
            f"while !done() {{ {SLEEP} }}",
            f"for count in 0.. {{ if done() {{ return; }} {SLEEP} }}",
            f"while Instant::now() < deadline {{ {SLEEP} }}",
            f"for _ in 0..10 {{ {SLEEP} }}",
            # The limit and the exit belong to another loop.
            f"for case in cases {{ {SLEEP} while !done() {{ assert!(Instant::now() < deadline); break; }} }}",
            f"let poll = async {{ while !done() {{ {SLEEP} }} }}; timeout(LIMIT, other).await;",
        ]:
            with self.subTest(body=body):
                self.assert_refused({TEST: f"{IMPORTS}async fn waits() {{ {body} }}"}, "waits for time")

    def test_bounded_polls_are_allowed(self):
        for body in [
            f"while !done() {{ assert!(Instant::now() < deadline, \"late\"); {SLEEP} }}",
            f"while Instant::now() < deadline && !done() {{ {SLEEP} }}",
            f"loop {{ if done() {{ return; }} if started.elapsed() > LIMIT {{ panic!() }} {SLEEP} }}",
            f"for _ in 0..500 {{ if done() {{ return; }} {SLEEP} }}",
            f"timeout(LIMIT, async {{ while !done() {{ {SLEEP} }} }}).await.unwrap();",
            f"let poll = async {{ while !done() {{ {SLEEP} }} }}; timeout(LIMIT, poll).await.unwrap();",
        ]:
            with self.subTest(body=body):
                self.assert_allowed({TEST: f"{IMPORTS}async fn waits() {{ {body} }}"})

    def test_a_helper_is_bounded_only_if_every_call_is(self):
        helper = f"async fn until() {{ while !done() {{ {SLEEP} }} }}\n"
        bounded = "async fn a() { timeout(LIMIT, until()).await.unwrap(); }\n"
        self.assert_allowed({TEST: helper + bounded})
        self.assert_refused({TEST: helper + bounded + "async fn b() { until().await; }"},
                            "until waits for time to pass")

    def test_wall_clock_assertions_are_refused(self):
        for body in [
            "let started = Instant::now(); work(); assert!(started.elapsed() < LIMIT);",
            "let started = Instant::now(); work(); let took = started.elapsed(); assert!(took < LIMIT);",
            "let started = Instant::now(); work(); assert!(Instant::now() - started < LIMIT);",
            "work(); assert_eq!(1, started.elapsed().as_secs());",
            "work(); debug_assert!(Instant::now() < deadline);",
            "work(); if started.elapsed() > LIMIT { panic!(\"slow\"); }",
            # Every turn measures its own work.
            "for case in cases { let started = Instant::now(); if work(case) { break; }"
            " assert!(started.elapsed() < LIMIT); }",
        ]:
            with self.subTest(body=body):
                self.assert_refused({TEST: f"{IMPORTS}fn waits() {{ {body} }}"},
                                    "waits asserts how long real time took: ")

    def test_watchdogs_messages_and_fixture_data_are_allowed(self):
        for body in [
            "while !done() { assert!(Instant::now() < deadline); std::thread::yield_now(); }",
            "timeout(LIMIT, events.recv()).await.unwrap(); receiver.recv_timeout(LIMIT).unwrap();",
            "assert!(done(), \"{:?}\", started.elapsed());",
            "assert_eq!(a, b, \"{:?}\", started.elapsed());",
            "let started = cpu_time(); work(); assert!(cpu_time() - started < LIMIT);",
            "let record = Record { at: Instant::now() }; assert_eq!(record.name, \"a\");",
            "println!(\"{:?}\", started.elapsed());",
            "run(\"sh\", \"sleep 60\"); // tokio::time::sleep(SHORT)",
            "let script = r#\"thread::sleep(\"1\")\"#;",
            "clock.sleep(SHORT); let interval = interval(3);",
        ]:
            with self.subTest(body=body):
                self.assert_allowed({TEST: f"{IMPORTS}async fn waits() {{ {body} }}"})

    def test_only_tokios_clock_can_be_paused(self):
        virtual = (f"let started = Instant::now(); {SLEEP} "
                   "assert_eq!(started.elapsed(), SHORT);")
        paused = "#[tokio::test(start_paused = true)]\nasync fn waits()"
        self.assert_allowed({TEST: f"{TOKIO}{paused} {{ {virtual} }}"})
        self.assert_allowed({TEST: f"{TOKIO}async fn waits() {{ time::pause(); {virtual} }}"})

        self.assert_refused({TEST: f"{IMPORTS}{paused} {{ {virtual} }}"}, "asserts how long")
        self.assert_refused({TEST: f"{TOKIO}{paused} {{ std::thread::sleep(SHORT); }}"}, "waits for")
        for before in ["", "time::pause(); time::resume();"]:
            with self.subTest(before=before):
                self.assert_refused({TEST: f"{TOKIO}async fn waits() {{ {before} {virtual} }}"},
                                    "waits for", "asserts how long")

        other = f"{TOKIO}{paused} {{}}\n#[tokio::test]\nasync fn other() {{ {SLEEP} }}"
        self.assert_refused({TEST: other}, "other waits for")

    def test_only_code_that_tests_compile_is_checked(self):
        wait = f"async fn waits() {{ {SLEEP} }}"
        library = "crates/a/src/lib.rs"
        for attribute in ["test", "all(test, unix)", "any(test, feature = \"test-support\")"]:
            with self.subTest(attribute=attribute):
                self.assert_refused({library: f"#[cfg({attribute})]\nmod tests {{ {wait} }}"}, library)
                self.assert_refused({library: f"#[cfg({attribute})]\nfn a<A, B>() {{ {SLEEP} }}"}, library)
        for attribute in ["unix", "not(test)", "any(test, target_os = \"macos\")"]:
            with self.subTest(attribute=attribute):
                self.assert_allowed({library: f"#[cfg({attribute})]\nmod code {{ {wait} }}"})
        self.assert_allowed({library: f"{wait}\n#[cfg(test)]\nmod tests {{}}"})
        self.assert_refused({library: f"#[test]\nfn waits() {{ {SLEEP} }}\n{wait}"}, f"{library}:2")

    def test_test_modules_are_found_in_other_files(self):
        wait = f"async fn waits() {{ {SLEEP} }}"
        files = {
            "crates/a/src/lib.rs": "mod a; mod b;",
            "crates/a/src/a.rs": "#[cfg(test)]\nmod tests;\n#[cfg(test)]\n#[path = \"shared.rs\"]\nmod c;",
            "crates/a/src/a/tests.rs": "mod nested;",
            "crates/a/src/a/tests/nested.rs": wait,
            "crates/a/src/shared.rs": wait,
            "crates/a/src/b.rs": wait,
            "crates/a/tests/support/mod.rs": wait,
            "crates/a/target/tests/a.rs": wait,
        }
        self.assert_refused(files, "src/a/tests/nested.rs:1", "src/shared.rs:1", "tests/support/mod.rs:1")

    def test_an_exception_allows_only_the_code_it_names(self):
        wait = f"async fn waits() {{ {SLEEP} }}"
        self.assert_allowed({TEST: wait}, entry())
        # Neither a moved nor a reformatted line changes what is allowed.
        reformatted = "\n\nasync fn waits() {\n    tokio::time::sleep(\n        SHORT,\n    )\n    .await; }"
        self.assert_allowed({TEST: reformatted}, entry())

        longer = wait.replace("SHORT", "LONG")
        self.assert_refused({TEST: longer}, f"{TEST}:1: waits waits", "remove what is gone",
                            exceptions=entry())
        self.assert_refused({TEST: wait + wait.replace("waits", "other")}, "other waits for",
                            exceptions=entry())

    def test_exceptions_are_counted(self):
        twice = f"async fn waits() {{ {SLEEP}\n{SLEEP} }}"
        self.assert_allowed({TEST: twice}, entry(count=2))
        self.assert_refused({TEST: twice}, f"{TEST}:1", f"{TEST}:2", exceptions=entry())
        self.assert_refused({TEST: twice}, "lists 3, found 2", exceptions=entry(count=3))

    def test_a_stale_exception_is_refused(self):
        bounded = f"timeout(LIMIT, async {{ while !done() {{ {SLEEP} }} }}).await;"
        for source in ["async fn waits() {}", f"async fn waits() {{ {bounded} }}"]:
            with self.subTest(source=source):
                self.assert_refused({TEST: source}, "lists 1, found 0; remove what is gone",
                                    exceptions=entry())
        self.assert_refused({}, "remove what is gone", exceptions=entry())

    def test_an_exception_says_why(self):
        files = {TEST: f"async fn waits() {{ {SLEEP} }}"}
        for changes, error in [
            ({"reason": None}, "needs exactly"), ({"reason": " "}, "needs exactly"),
            ({"note": "x"}, "needs exactly"), ({"kind": "flaky"}, "kind is not one of"),
            ({"count": 0}, "count must be"),
        ]:
            with self.subTest(changes=changes):
                status, errors = self.check(files, entry(**changes))
                self.assertEqual(status, 1)
                self.assertIn(error, errors[0])
        self.assert_refused(files, "listed twice", "lists 2, found 1", exceptions=entry() + entry())

    def test_masking_keeps_code_and_blanks_everything_else(self):
        """Compared with what each piece is by construction."""
        code = ["sleep(1);", "fn f<'a>(x: &'a str) {}", "'outer: loop {}", "r#type", "{ }", "b - c / d"]
        hidden = ['// it\'s "odd', '// say "hi"', "// /*", '/* a /* "b */ c\n\' */', '"a \\" // b\\\\"', '"/*"',
                  'r"\\"', 'r#"a " b"#', 'br##"x"# y"##', "'\"'", "'\\''", "'\\\\'", "'\\u{1F600}'", "b'{'",
                  '"two\nlines"', '""']
        for seed in range(2_000):
            choose = random.Random(seed)
            source, expected = "", ""
            for _ in range(choose.randint(1, 12)):
                piece = choose.choice(code + hidden)
                blank = "".join(c if c == "\n" else " " for c in piece)
                kept = {"b'{'": "b   "}.get(piece, blank)
                source += piece + "\n"
                expected += (piece if piece in code else kept) + "\n"
            self.assertEqual(guard.mask(source), expected, (seed, source))

    def test_the_repository_passes_and_ci_checks_it(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(guard.main(), 0)

        validate = (REPO_ROOT / "scripts" / "validate.sh").read_text(encoding="utf-8")
        rust_checks = validate.split("run_rust_checks() {", 1)[1].split("\n}", 1)[0]
        self.assertIn("python3 scripts/check-test-timing.py", rust_checks)
        workflow = (REPO_ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        self.assertIn("scripts/validate.sh rust-checks", workflow)


if __name__ == "__main__":
    unittest.main()
