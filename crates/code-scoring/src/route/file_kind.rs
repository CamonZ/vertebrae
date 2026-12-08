//! Layer 1: what a file is, from its path and first lines alone.
//!
//! Allowlist first: only source languages the heads were trained on are
//! code. Within them, files that use a source extension without holding
//! application logic (tool configs, type declarations, generated output,
//! vendored code, fixtures, migrations) are not code either.

/// Source languages the design and test heads read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Language {
    Rust,
    TypeScript,
    JavaScript,
    Elixir,
    Python,
    Shell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileKind {
    /// Docs, configs, lockfiles, data, generated, vendored: hunk heads only.
    Other,
    /// Test helpers, mocks and fixtures setup: test code that holds no
    /// test cases, so neither design nor test heads.
    Support(Language),
    Test(Language),
    Production(Language),
}

const EXCLUDED_DIRS: &[&str] = &[
    "fixtures",
    "__fixtures__",
    "__snapshots__",
    "testdata",
    "vendor",
    "third_party",
    "node_modules",
    "migrations",
];

const CONFIG_NAMES: &[&str] = &["mix.exs", ".formatter.exs", ".credo.exs"];

const GENERATED_NAMES: &[&str] = &["bindings.ts"];
const GENERATED_STEM_SUFFIXES: &[&str] = &["_pb2", "_pb2_grpc"];
const ECMASCRIPT_STEM_SUFFIXES: &[&str] = &[".config", ".d", ".min", ".bundle"];
const GENERATED_INFIXES: &[&str] = &[".generated.", ".gen."];

const HEADER_LINES: usize = 10;

const SUPPORT_STEMS: &[&str] = &[
    "conftest",
    "testUtils",
    "test-utils",
    "test_utils",
    "setupTests",
    "test_helper",
];

impl Language {
    fn of(extension: &str) -> Option<Self> {
        Some(match extension {
            "rs" => Self::Rust,
            "ts" | "tsx" | "mts" | "cts" => Self::TypeScript,
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "ex" | "exs" => Self::Elixir,
            "py" => Self::Python,
            "sh" | "bash" | "zsh" => Self::Shell,
            _ => return None,
        })
    }

    fn names_test(self, name: &str, stem: &str) -> bool {
        match self {
            Self::Rust => stem.ends_with("_test") || name == "tests.rs",
            Self::TypeScript | Self::JavaScript => {
                name.contains(".test.") || name.contains(".spec.")
            }
            Self::Elixir => name.ends_with("_test.exs"),
            Self::Python => stem.starts_with("test_") || stem.ends_with("_test"),
            Self::Shell => false,
        }
    }

    /// The stem of the file a test file's stem says it tests: `foo` for
    /// `foo_test`, `foo.test`, `test_foo`.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(crate) fn tested_stem(self, stem: &str) -> &str {
        let stripped = match self {
            Self::TypeScript | Self::JavaScript => stem
                .strip_suffix(".test")
                .or_else(|| stem.strip_suffix(".spec")),
            Self::Python => stem
                .strip_prefix("test_")
                .or_else(|| stem.strip_suffix("_test")),
            _ => stem.strip_suffix("_test"),
        };
        stripped.unwrap_or(stem)
    }

    /// Extensions of the production code its tests test, likeliest first.
    pub(crate) fn subject_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &["rs"],
            Self::TypeScript | Self::JavaScript => {
                &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"]
            }
            Self::Elixir => &["ex"],
            Self::Python => &["py"],
            Self::Shell => &[],
        }
    }

    /// Whether every file under a `test/` directory is a test (JavaScript's
    /// and Python's runners), rather than only those named as tests
    /// (ExUnit's `test/…_test.exs`, next to its helpers).
    fn test_dir_is_tests(self) -> bool {
        self != Self::Elixir
    }
}

impl FileKind {
    pub(crate) fn of(path: &str, text: &str) -> Self {
        let mut parts = path.rsplit('/');
        let name = parts.next().unwrap_or(path);
        let dirs: Vec<&str> = parts.rev().collect();
        let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
        let Some(language) = Language::of(&extension.to_ascii_lowercase()) else {
            return Self::Other;
        };
        let has_dir = |dir: &str| dirs.contains(&dir);
        let ecmascript = matches!(language, Language::TypeScript | Language::JavaScript);
        let excluded = dirs.iter().any(|dir| EXCLUDED_DIRS.contains(dir))
            || CONFIG_NAMES.contains(&name)
            || (language == Language::Elixir
                && extension == "exs"
                && dirs.last() == Some(&"config"))
            || GENERATED_NAMES.contains(&name)
            || GENERATED_STEM_SUFFIXES
                .iter()
                .any(|suffix| stem.ends_with(suffix))
            || (ecmascript
                && ECMASCRIPT_STEM_SUFFIXES
                    .iter()
                    .any(|suffix| stem.ends_with(suffix)))
            || GENERATED_INFIXES.iter().any(|infix| name.contains(infix))
            || generated_header(text);
        if excluded {
            return Self::Other;
        }

        let support = SUPPORT_STEMS.contains(&stem)
            || has_dir("__mocks__")
            || dirs.windows(2).any(|pair| pair == ["test", "support"]);
        let test_dir = has_dir("test");
        let test = has_dir("tests")
            || has_dir("__tests__")
            || language.names_test(name, stem)
            || (test_dir && language.test_dir_is_tests());
        if support || ((test || test_dir) && language == Language::Shell) {
            // Shell has no test heads: its test scripts are helpers too.
            Self::Support(language)
        } else if test {
            Self::Test(language)
        } else if test_dir {
            // `test/test_helper.exs` next to ExUnit's `test/…_test.exs`.
            Self::Support(language)
        } else {
            Self::Production(language)
        }
    }
}

/// A generator's header near the top: `@generated`, `Code generated …
/// DO NOT EDIT.`, protoc's and others' `auto-generated` notices.
fn generated_header(text: &str) -> bool {
    text.lines().take(HEADER_LINES).any(|line| {
        let lower = line.to_ascii_lowercase();
        line.contains("@generated")
            || line.contains("DO NOT EDIT")
            || line.contains("Code generated by")
            || lower.contains("auto-generated")
            || lower.contains("autogenerated")
    })
}
