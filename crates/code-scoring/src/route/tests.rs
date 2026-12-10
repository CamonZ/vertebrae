//! Each property's oracle is what its generator wrote: a path built from a
//! chosen convention, a file whose test and production items are known,
//! a header with or without a generator's notice. Results are read only
//! through the units' jobs.
use super::*;
use hegel::{generators as gs, TestCase};

const HUNK: [&str; 2] = ["hunk_doing", "hunk_importance"];
const BLOCK: [&str; 3] = ["block_form", "block_subject", "block_flags"];
const TEST_HEADS: [&str; 3] = ["test_quality", "test_case_quality", "test_pair_quality"];
const DESIGN_HEADS: [&str; 8] = [
    "aposd_diff",
    "aposd_file",
    "aposd_fn",
    "concurrency_and_actors",
    "resilience_and_observability",
    "type_and_domain",
    "architecture_and_ddd",
    "distributed_and_otp",
];
/// Production code free of every routing signal.
const BODY: &str = "let total = compute(input);\n";

fn heads(job: &Option<Job>) -> BTreeSet<&'static str> {
    job.iter()
        .flat_map(|job| &job.passes)
        .flat_map(|pass| &pass.heads)
        .map(|head| head.name())
        .collect()
}

fn set<const N: usize>(names: [&'static str; N]) -> BTreeSet<&'static str> {
    names.into()
}

fn line(n: u32) -> LineSpan {
    LineSpan { start: n, end: n }
}

#[derive(Clone, Copy, Debug)]
enum Intent {
    Production,
    Test,
    Support,
    Other,
}

const LANGUAGES: [(&str, &[&str]); 6] = [
    ("rust", &["rs"]),
    ("typescript", &["ts", "tsx", "mts"]),
    ("javascript", &["js", "jsx", "mjs", "cjs"]),
    ("elixir", &["ex", "exs"]),
    ("python", &["py"]),
    ("shell", &["sh", "bash", "zsh"]),
];

/// A path that is `intent` by the conventions the ticket names, with the
/// language it was written in and what it is: shell has no test heads, so
/// its test scripts are support.
fn path(tc: &TestCase, intent: Intent) -> (String, &'static str, Intent) {
    let dir = tc.draw(gs::sampled_from(
        &[
            "",
            "src/",
            "lib/",
            "pkg/core/",
            "web/components/",
            "src/pkg/",
        ][..],
    ));
    let stem = tc.draw(gs::sampled_from(
        &["counter", "user_service", "index", "main", "setup", "state"][..],
    ));
    let (language, extensions) = tc.draw(gs::sampled_from(&LANGUAGES[..]));
    let ext = tc.draw(gs::sampled_from(extensions));
    let pick = |options: &[String]| tc.draw(gs::sampled_from(options)).clone();
    let path = match (intent, language) {
        (Intent::Production, "elixir") => format!("{dir}{stem}.ex"),
        (Intent::Production, _) => format!("{dir}{stem}.{ext}"),
        (Intent::Test, "shell") | (Intent::Support, "shell") => {
            let path = pick(&[format!("tests/{stem}.sh"), format!("test/{stem}.sh")]);
            return (path, "shell", Intent::Support);
        }
        (Intent::Test, "rust") => pick(&[
            format!("tests/{stem}.rs"),
            format!("{dir}{stem}_test.rs"),
            format!("{dir}tests.rs"),
        ]),
        (Intent::Test, "typescript" | "javascript") => pick(&[
            format!("{dir}{stem}.test.{ext}"),
            format!("{dir}{stem}.spec.{ext}"),
            format!("{dir}__tests__/{stem}.{ext}"),
            format!("test/{stem}.{ext}"),
        ]),
        (Intent::Test, "elixir") => pick(&[
            format!("test/{stem}_test.exs"),
            format!("apps/web/test/web/{stem}_test.exs"),
        ]),
        (Intent::Test, "python") => pick(&[
            format!("{dir}test_{stem}.py"),
            format!("{dir}{stem}_test.py"),
            format!("tests/{stem}.py"),
        ]),
        (Intent::Test, _) => unreachable!(),
        (Intent::Support, "elixir") => pick(&[
            format!("test/support/{stem}.ex"),
            "test/test_helper.exs".into(),
        ]),
        (Intent::Support, "python") => {
            pick(&[format!("{dir}conftest.py"), "tests/conftest.py".into()])
        }
        (Intent::Support, "typescript" | "javascript") => pick(&[
            format!("{dir}__mocks__/{stem}.{ext}"),
            format!("{dir}setupTests.{ext}"),
            format!("{dir}testUtils.{ext}"),
        ]),
        (Intent::Support, "rust") => {
            // Rust has no helper convention; use a shared one.
            return (format!("{dir}__mocks__/{stem}.{ext}"), language, intent);
        }
        (Intent::Support, _) => unreachable!(),
        (Intent::Other, _) => pick(&[
            format!("{dir}{stem}.md"),
            format!("{dir}{stem}.toml"),
            format!("{dir}{stem}.json"),
            format!("{dir}{stem}.yaml"),
            ".github/workflows/ci.yml".into(),
            "Cargo.lock".into(),
            "package-lock.json".into(),
            ".gitattributes".into(),
            "Makefile".into(),
            "Dockerfile".into(),
            format!("{dir}{stem}.css"),
            format!("{dir}{stem}.svg"),
            format!("{dir}{stem}.scm"),
            format!("{dir}{stem}.snap"),
            format!("{dir}{stem}.pyi"),
            format!("{dir}vite.config.ts"),
            format!("{dir}{stem}.d.ts"),
            "mix.exs".into(),
            ".formatter.exs".into(),
            "config/runtime.exs".into(),
            format!("{dir}{stem}_pb2.py"),
            "src/bindings.ts".into(),
            format!("{dir}{stem}.min.js"),
            format!("{dir}{stem}.generated.{ext}"),
            format!("vendor/{stem}.{ext}"),
            format!("{dir}fixtures/{stem}.{ext}"),
            format!("{dir}__snapshots__/{stem}.{ext}"),
            format!("priv/repo/migrations/{stem}.exs"),
            format!("node_modules/pkg/{stem}.js"),
        ]),
    };
    (path, language, intent)
}

#[hegel::test]
fn every_unit_gets_the_heads_of_what_its_file_is(tc: TestCase) {
    let intent = tc.draw(gs::sampled_from(
        &[
            Intent::Production,
            Intent::Test,
            Intent::Support,
            Intent::Other,
        ][..],
    ));
    let (path, language, intent) = path(&tc, intent);
    let text = BODY.repeat(tc.draw(gs::integers::<usize>().min_value(1).max_value(4)));
    let source = Source::new(path.clone(), text);
    let hunk = source.hunk(
        "t".into(),
        &[],
        HunkLines {
            old: None,
            new: Some(line(1)),
        },
        "@@ -1 +1 @@\n+x\n",
    );
    let (file, diff) = (heads(&source.file()), heads(&source.diff("+x".into())));
    let (block, function) = (
        heads(&source.block(line(1))),
        heads(&source.function(line(1))),
    );
    let context = format!("{intent:?} {path}");

    assert_eq!(heads(&Some(hunk)), set(HUNK), "{context}");
    let none = BTreeSet::new();
    match intent {
        Intent::Other => {
            for units in [&file, &diff, &block, &function] {
                assert_eq!(units, &none, "{context}");
            }
        }
        Intent::Support => {
            assert_eq!(
                (&file, &diff, &function),
                (&none, &none, &none),
                "{context}"
            );
            assert_eq!(block, set(BLOCK), "{context}");
        }
        Intent::Test => {
            assert_eq!(file, set(["test_quality"]), "{context}");
            // Neither a production head nor, for code no test case holds,
            // the test-case head.
            assert_eq!((&diff, &function), (&none, &none), "{context}");
            assert_eq!(block, set(BLOCK), "{context}");
        }
        Intent::Production => {
            let mut expected = set(["aposd_file", "resilience_and_observability"]);
            if language != "shell" {
                expected.extend(["type_and_domain", "architecture_and_ddd"]);
            }
            if language == "elixir" {
                expected.insert("distributed_and_otp");
            }
            assert_eq!(file, expected, "{context}");
            assert_eq!(diff, set(["aposd_diff"]), "{context}");
            assert_eq!(function, set(["aposd_fn"]), "{context}");
            assert_eq!(block, set(BLOCK), "{context}");
        }
    }
}

struct Item {
    name: String,
    lines: LineSpan,
    role: Role,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    Production,
    Case,
    Helper,
}

#[hegel::test]
fn rust_inline_tests_split_from_production(tc: TestCase) {
    let concurrent = tc.draw(gs::booleans());
    let mut source = String::new();
    let mut items = Vec::new();
    let write = |source: &mut String, text: &str| {
        let start = source.lines().count() as u32 + 1;
        source.push_str(text);
        LineSpan {
            start,
            end: source.lines().count() as u32,
        }
    };
    for index in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(6)) {
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                // Concurrency in production code only ever comes from here.
                let body = if concurrent {
                    "let (tx, rx) = mpsc::channel();"
                } else {
                    BODY.trim_end()
                };
                let name = format!("prod_{index}");
                let lines = write(&mut source, &format!("fn {name}() {{\n    {body}\n}}\n"));
                items.push(Item {
                    name,
                    lines,
                    role: Role::Production,
                });
            }
            1 => {
                let name = format!("case_{index}");
                write(&mut source, "#[tokio::test]\n");
                let lines = write(
                    &mut source,
                    &format!("async fn {name}() {{\n    spawn(work());\n}}\n"),
                );
                items.push(Item {
                    name,
                    lines,
                    role: Role::Case,
                });
            }
            _ => {
                write(&mut source, "#[cfg(test)]\nmod tests {\n");
                for inner in 0..tc.draw(gs::integers::<usize>().max_value(3)) {
                    let (name, role) = if tc.draw(gs::booleans()) {
                        write(&mut source, "    #[test]\n");
                        (format!("inner_{index}_{inner}"), Role::Case)
                    } else {
                        (format!("helper_{index}_{inner}"), Role::Helper)
                    };
                    let lines = write(&mut source, &format!("    fn {name}() {{}}\n"));
                    items.push(Item { name, lines, role });
                }
                write(&mut source, "}\n");
            }
        }
    }
    let src = Source::new("src/state.rs", source.clone());

    for item in &items {
        let expected = match item.role {
            Role::Production => set(["aposd_fn"]),
            Role::Case => set(["test_case_quality"]),
            Role::Helper => BTreeSet::new(),
        };
        assert_eq!(
            heads(&src.function(item.lines)),
            expected,
            "{}\n{source}",
            item.name
        );
    }

    let job = src.file().expect("production file");
    let has = |role| items.iter().any(|item| item.role == role);
    let (has_production, has_tests) = (has(Role::Production), source.contains("#["));
    let passes: Vec<_> = job
        .passes
        .iter()
        .map(|pass| {
            let names: BTreeSet<_> = pass.heads.iter().map(|head| head.name()).collect();
            (names, &pass.prompt)
        })
        .collect();
    let mut design = set([
        "aposd_file",
        "resilience_and_observability",
        "type_and_domain",
        "architecture_and_ddd",
    ]);
    if concurrent && has_production {
        design.insert("concurrency_and_actors");
    }
    let expected: Vec<_> = match (has_production, has_tests) {
        (_, false) => vec![design],
        (true, true) => vec![design, set(["test_quality"]), set(["test_pair_quality"])],
        (false, true) => vec![set(["test_quality"])],
    };
    assert_eq!(
        passes
            .iter()
            .map(|(names, _)| names.clone())
            .collect::<Vec<_>>(),
        expected,
        "{source}"
    );

    let holds = |prompt: &str, role: Role| {
        items
            .iter()
            .filter(|item| (item.role == Role::Production) == (role == Role::Production))
            .all(|item| prompt.contains(&format!("fn {}(", item.name)))
    };
    for (names, prompt) in &passes {
        let excludes = |role| {
            items
                .iter()
                .filter(|item| (item.role == Role::Production) == (role == Role::Production))
                .all(|item| !prompt.contains(&format!("fn {}(", item.name)))
        };
        if names.contains("aposd_file") && has_tests {
            assert!(
                holds(prompt, Role::Production) && excludes(Role::Case),
                "{prompt}"
            );
        }
        if names.contains("test_quality") {
            assert!(
                holds(prompt, Role::Case) && excludes(Role::Production),
                "{prompt}"
            );
        }
        if names.contains("test_pair_quality") {
            assert!(
                holds(prompt, Role::Production) && holds(prompt, Role::Case),
                "{prompt}"
            );
        }
    }
}

#[hegel::test]
fn a_generator_header_marks_the_file_generated(tc: TestCase) {
    let marker = tc.draw(gs::sampled_from(
        &[
            "// @generated by specta",
            "// Code generated by sqlc. DO NOT EDIT.",
            "# This file is auto-generated, DO NOT EDIT",
            "/* Autogenerated file */",
        ][..],
    ));
    let at = tc.draw(gs::integers::<usize>().max_value(14));
    let mut lines = vec![BODY.trim_end(); 15];
    lines.insert(at, marker);
    let source = Source::new("src/api.ts", lines.join("\n"));
    let generated = at < 10;
    assert_eq!(
        source.file().is_none(),
        generated,
        "marker at line {}",
        at + 1
    );
    assert_eq!(source.block(line(1)).is_none(), generated);
}

#[hegel::test]
fn concurrency_and_actor_heads_read_only_code_that_has_them(tc: TestCase) {
    let (language, extension) = tc.draw(gs::sampled_from(
        &[
            ("rust", "rs"),
            ("typescript", "tsx"),
            ("python", "py"),
            ("elixir", "ex"),
            ("shell", "sh"),
        ][..],
    ));
    let concurrency = tc.draw(gs::optional(gs::sampled_from(
        &[
            "tokio::spawn(task)",
            "Mutex::new(0)",
            "let (tx, rx) = mpsc::channel();",
            "async fn run()",
            "Promise.all(xs)",
            "select! { }",
            "Task.async(f)",
            "GenServer.call(pid, :x)",
        ][..],
    )));
    let actor = tc.draw(gs::optional(gs::sampled_from(
        &[
            "use ractor::Actor;",
            "Supervisor.start_link(children)",
            "gen_server:call(Pid, x)",
        ][..],
    )));
    let mut code = String::from("export function Button() { return <button>{label}</button> }\n");
    code.extend(
        concurrency
            .iter()
            .chain(&actor)
            .map(|line| format!("{line}\n")),
    );
    let file = heads(&Source::new(format!("src/widget.{extension}"), code.clone()).file());

    let concurrent = concurrency.is_some();
    let actors = language == "elixir"
        || (language != "shell"
            && (actor.is_some() || concurrency.is_some_and(|line| line.contains("GenServer"))));
    assert_eq!(
        file.contains("concurrency_and_actors"),
        concurrent,
        "{language}: {code}"
    );
    assert_eq!(
        file.contains("distributed_and_otp"),
        actors,
        "{language}: {code}"
    );
}

#[test]
fn test_cases_that_are_not_declarations_are_units() {
    let source = Source::new(
        "src/counter.test.ts",
        "describe('counter', () => {\n  it('adds', () => {\n    expect(add(1, 1)).toBe(2);\n  });\n});\nfunction fixture() {}\n",
    );
    assert_eq!(source.test_cases(), [LineSpan { start: 2, end: 4 }]);
    assert_eq!(
        heads(&source.function(LineSpan { start: 2, end: 4 })),
        set(["test_case_quality"])
    );
    assert_eq!(heads(&source.function(line(6))), BTreeSet::new());
}

#[test]
fn source_extension_configs_are_not_code_but_nested_setup_py_is() {
    for path in [
        "vite.config.ts",
        "web/jest.config.cjs",
        "src/types.d.ts",
        "mix.exs",
        "config/dev.exs",
        ".credo.exs",
    ] {
        assert!(Source::new(path, BODY).file().is_none(), "{path}");
    }
    for path in [
        "src/pkg/setup.py",
        "setup.py",
        "lib/app/config.ex",
        "config/loader.ts",
    ] {
        let file = heads(&Source::new(path, BODY).file());
        assert!(file.contains("aposd_file"), "{path}");
        assert!(file.is_disjoint(&set(TEST_HEADS)), "{path}");
    }
}

#[test]
fn keys_change_with_routing_not_only_with_text() {
    // The same text, routed as production and as test code.
    let production = Source::new("src/a.rs", BODY).file().unwrap();
    let test = Source::new("tests/a.rs", BODY).file().unwrap();
    assert_ne!(production.key(), test.key());
    assert_eq!(
        production.key(),
        Source::new("lib/a.rs", BODY).file().unwrap().key()
    );
}

#[test]
fn design_heads_only_carry_a_gate() {
    let source = Source::new("src/a.rs", BODY);
    assert!(source.file().unwrap().gate.is_some());
    assert!(source.block(line(1)).unwrap().gate.is_none());
    assert!(Source::new("tests/a.rs", BODY)
        .file()
        .unwrap()
        .gate
        .is_none());
    assert!(DESIGN_HEADS.iter().all(|name| Head::ALL
        .iter()
        .any(|head| head.name() == *name && head.family() == Family::Design)));
}

/// A test file and the production file it tests, by one of each
/// language's layouts, with whether the two share a directory (so a
/// same-named file sharing none is farther away).
fn tested_pair(tc: &TestCase) -> (String, String, bool) {
    let root = tc.draw(gs::sampled_from(&["", "apps/web/"][..]));
    let mods = tc.draw(gs::sampled_from(&["", "billing/", "billing/invoices/"][..]));
    let stem = tc.draw(gs::sampled_from(&["counter", "user_service", "index"][..]));
    let ts = tc.draw(gs::sampled_from(&["ts", "tsx", "js"][..]));
    let nested = !root.is_empty() || !mods.is_empty();
    let pairs = [
        (
            format!("{root}{mods}{stem}_test.rs"),
            format!("{root}{mods}{stem}.rs"),
            true,
        ),
        (
            format!("{root}tests/{stem}.rs"),
            format!("{root}src/{stem}.rs"),
            !root.is_empty(),
        ),
        (
            format!("{root}src/{mods}{stem}/tests.rs"),
            format!("{root}src/{mods}{stem}.rs"),
            true,
        ),
        (
            format!("{root}{mods}{stem}.test.{ts}"),
            format!("{root}{mods}{stem}.{ts}"),
            true,
        ),
        (
            format!("{root}{mods}__tests__/{stem}.{ts}"),
            format!("{root}{mods}{stem}.{ts}"),
            true,
        ),
        (
            format!("{root}test/{mods}{stem}_test.exs"),
            format!("{root}lib/{mods}{stem}.ex"),
            nested,
        ),
        (
            format!("{root}tests/{mods}test_{stem}.py"),
            format!("{root}src/{mods}{stem}.py"),
            nested,
        ),
        (
            format!("{root}{mods}{stem}_test.py"),
            format!("{root}{mods}{stem}.py"),
            true,
        ),
    ];
    tc.draw(gs::sampled_from(&pairs[..])).clone()
}

/// The oracle is the layout: whatever else shares the name (another
/// module, another language, a helper, a test), the file the layout pairs
/// with the test is the one read with it.
#[hegel::test]
fn a_test_file_is_read_with_the_file_its_layout_names(tc: TestCase) {
    use vertebrae_syntax::intelligence::{Budget, EmbeddedProvider, MemorySnapshot};
    let (test, subject, shares_a_dir) = tested_pair(&tc);
    let (dirs, name) = subject.rsplit_once('/').unwrap_or(("", &subject));
    let (stem, ext) = name.rsplit_once('.').unwrap();
    let sibling = |file: &str| match dirs {
        "" => file.to_owned(),
        _ => format!("{dirs}/{file}"),
    };
    let mut files = vec![
        (test.clone(), BODY.to_owned()),
        (subject.clone(), "let subject = 1;\n".to_owned()),
        (sibling(&format!("unrelated.{ext}")), BODY.into()),
        (sibling(&format!("{stem}.md")), BODY.into()),
        (sibling(&format!("{stem}_test.{ext}")), BODY.into()),
        (format!("vendor/{stem}.{ext}"), BODY.into()),
        (format!("test/support/{stem}.{ext}"), BODY.into()),
    ];
    if shares_a_dir && tc.draw(gs::booleans()) {
        files.push((format!("zz_decoy/deep/{stem}.{ext}"), BODY.into()));
    }
    let snapshot: MemorySnapshot = files.iter().cloned().collect();
    let mut source = Source::new(test.clone(), BODY);
    source.find_subject(
        || Some(Box::new(snapshot)),
        &EmbeddedProvider::new(),
        &Budget::default(),
    );
    let job = source.file().expect("test files get test heads");
    let pair = Unit::TestPair {
        production: "let subject = 1;\n".into(),
        tests: BODY.into(),
    };
    let pairs: Vec<_> = job
        .passes
        .iter()
        .filter(|pass| pass.heads.contains(&Head::TestPairQuality))
        .map(|pass| pass.prompt.clone())
        .collect();
    assert_eq!(pairs, [pair.prompt(source.lang)], "{test} → {subject}");
    assert_eq!(
        heads(&Some(job)),
        set(["test_quality", "test_pair_quality"])
    );
}

#[test]
fn equally_close_names_pair_nothing_without_calls() {
    use vertebrae_syntax::intelligence::{Budget, EmbeddedProvider, MemorySnapshot};
    let snapshot: MemorySnapshot = [
        (
            "tests/test_counter.py",
            "def test_counts():\n    assert True\n",
        ),
        ("src/a/counter.py", "def count():\n    return 1\n"),
        ("src/b/counter.py", "def count():\n    return 2\n"),
    ]
    .into_iter()
    .collect();
    let mut source = Source::new(
        "tests/test_counter.py",
        "def test_counts():\n    assert True\n",
    );
    source.find_subject(
        || Some(Box::new(snapshot)),
        &EmbeddedProvider::new(),
        &Budget::default(),
    );
    assert_eq!(heads(&source.file()), set(["test_quality"]));
}

/// An integration test named for no file is read with the file its calls
/// reach most.
#[test]
fn a_test_named_for_no_file_is_read_with_what_it_calls() {
    use vertebrae_syntax::intelligence::{Budget, EmbeddedProvider, MemorySnapshot};
    // Calls inside `assert_eq!(…)` are macro tokens, not calls.
    let tests = "use calc::math::{add, sub};\nuse calc::fmt::show;\n\n#[test]\nfn adds() {\n    let sum = add(1, 2);\n    let back = sub(add(1, 2), 1);\n    show(sum);\n    assert_eq!(back, 2);\n}\n";
    let math = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\npub fn sub(a: i32, b: i32) -> i32 {\n    a - b\n}\n";
    let snapshot: MemorySnapshot = [
        ("tests/arithmetic.rs", tests),
        ("Cargo.toml", "[package]\nname = \"calc\"\n"),
        ("src/lib.rs", "pub mod fmt;\npub mod math;\n"),
        ("src/math.rs", math),
        (
            "src/fmt.rs",
            "pub fn show(value: i32) -> String {\n    value.to_string()\n}\n",
        ),
    ]
    .into_iter()
    .collect();
    let mut source = Source::new("tests/arithmetic.rs", tests);
    source.find_subject(
        || Some(Box::new(snapshot)),
        &EmbeddedProvider::new(),
        &Budget::default(),
    );
    let job = source.file().unwrap();
    let pair = Unit::TestPair {
        production: math.into(),
        tests: tests.into(),
    };
    assert!(
        job.passes
            .iter()
            .any(|pass| pass.prompt == pair.prompt("rust")),
        "{:#?}",
        job.passes
    );
}

#[test]
fn only_test_files_look_for_a_subject() {
    use vertebrae_syntax::intelligence::{Budget, EmbeddedProvider};
    for path in [
        "src/counter.rs",
        "README.md",
        "test/support/case.ex",
        "src/counter.test.ts",
    ] {
        let text = if path.ends_with(".ts") { "" } else { BODY };
        let mut source = Source::new(path, text);
        source.find_subject(
            || panic!("{path} opened a snapshot"),
            &EmbeddedProvider::new(),
            &Budget::default(),
        );
    }
}

#[hegel::test]
fn hunk_key_tracks_diff_lines_not_position_or_metadata(tc: TestCase) {
    let old_start = tc.draw(gs::integers::<u32>().min_value(1).max_value(500));
    let new_start = tc.draw(gs::integers::<u32>().min_value(1).max_value(500));
    let shift = tc.draw(gs::integers::<u32>().min_value(1).max_value(200));
    let value_a = tc.draw(gs::integers::<u32>().min_value(1).max_value(100));
    let delta = tc.draw(gs::integers::<u32>().min_value(1).max_value(100));
    let value_b = value_a + delta;

    let body = format!(" fn f() {{\n-    let x = {value_a};\n+    let x = {value_b};\n }}\n");
    let hunk_a = format!("@@ -{old_start},3 +{new_start},3 @@ fn f()\n{body}");
    let hunk_b = format!(
        "@@ -{},3 +{},3 @@ fn other()\n{body}",
        old_start + shift,
        new_start + shift
    );
    let hunk_changed = format!(
        "@@ -{old_start},3 +{new_start},3 @@ fn f()\n fn f() {{\n-    let x = {value_a};\n+    let x = {};\n }}\n",
        value_b + 1
    );

    let source_a = Source::new("src/a.rs", BODY);
    let source_b = Source::new("src/b.rs", BODY);
    let lines = HunkLines {
        old: Some(LineSpan { start: 1, end: 3 }),
        new: Some(LineSpan { start: 1, end: 3 }),
    };

    let job_a = source_a.hunk("Title A".into(), &[], lines, &hunk_a);
    let job_b = source_b.hunk(
        "Title B".into(),
        &[],
        HunkLines {
            old: Some(LineSpan { start: 10, end: 12 }),
            new: Some(LineSpan { start: 20, end: 22 }),
        },
        &hunk_b,
    );
    let job_changed = source_a.hunk(
        "Title A".into(),
        &[],
        HunkLines {
            old: Some(LineSpan { start: 1, end: 3 }),
            new: Some(LineSpan { start: 1, end: 3 }),
        },
        &hunk_changed,
    );

    assert_eq!(job_a.key(), job_b.key());
    assert_ne!(job_a.key(), job_changed.key());
    assert!(job_a.passes[0].prompt.contains("Title: Title A"));
    assert!(job_b.passes[0].prompt.contains("Title: Title B"));
    assert!(job_a.passes[0].prompt.contains(&hunk_a));
    assert!(job_b.passes[0].prompt.contains(&hunk_b));
}

#[hegel::test]
fn function_block_file_and_diff_keys_track_own_content(tc: TestCase) {
    let header_a = tc.draw(gs::integers::<u32>().min_value(1).max_value(100));
    let header_b = header_a + tc.draw(gs::integers::<u32>().min_value(1).max_value(100));
    let body_a = tc.draw(gs::integers::<u32>().min_value(1).max_value(100));
    let body_b = body_a + tc.draw(gs::integers::<u32>().min_value(1).max_value(100));

    let make_file = |header: u32, body: u32| {
        format!(
            "const HEADER: u32 = {header};\n\npub fn target(x: u32) -> u32 {{\n    x + {body}\n}}\n"
        )
    };

    let text_a = make_file(header_a, body_a);
    let text_shifted_header = make_file(header_b, body_a);
    let text_changed_body = make_file(header_a, body_b);

    let source_a = Source::new("src/lib.rs", text_a);
    let source_header = Source::new("src/lib.rs", text_shifted_header);
    let source_body = Source::new("src/lib.rs", text_changed_body);
    let fn_span = LineSpan { start: 3, end: 5 };

    assert_eq!(
        source_a.function(fn_span).unwrap().key(),
        source_header.function(fn_span).unwrap().key()
    );
    assert_ne!(
        source_a.function(fn_span).unwrap().key(),
        source_body.function(fn_span).unwrap().key()
    );

    assert_eq!(
        source_a.block(fn_span).unwrap().key(),
        source_header.block(fn_span).unwrap().key()
    );
    assert_ne!(
        source_a.block(fn_span).unwrap().key(),
        source_body.block(fn_span).unwrap().key()
    );

    assert_ne!(
        source_a.file().unwrap().key(),
        source_header.file().unwrap().key()
    );
    assert_ne!(
        source_a.file().unwrap().key(),
        source_body.file().unwrap().key()
    );

    let patch_a =
        format!("@@ -1,1 +1,1 @@\n-const HEADER: u32 = 0;\n+const HEADER: u32 = {header_a};\n");
    let patch_b =
        format!("@@ -1,1 +1,1 @@\n-const HEADER: u32 = 999;\n+const HEADER: u32 = {header_a};\n");
    assert_ne!(
        source_a.diff(patch_a.clone()).unwrap().key(),
        source_a.diff(patch_b).unwrap().key()
    );
    assert_ne!(
        source_a.diff(patch_a.clone()).unwrap().key(),
        source_header.diff(patch_a).unwrap().key()
    );
}
