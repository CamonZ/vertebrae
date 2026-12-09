//! Head routing: which heads read which code, decided before inference so
//! every caller routes alike and code no head applies to never reaches
//! the backbone.
//!
//! Layer 1 ([`FileKind`]) sorts files by path and header: other files get
//! the hunk heads only, test files only test heads, production files only
//! design heads. Layer 2 sorts units: test heads read single test cases
//! (and a Rust file's inline tests, split from its production part), the
//! test-pair head reads tests with the production code they test, and
//! the heads specific to concurrency and to actors read code that has
//! them. The model applies the last gate, which needs it: design heads are
//! dropped for code its `block_flags` head finds generated.
mod file_kind;
mod subject;
#[cfg(test)]
mod tests;

use crate::head::{Family, Head};
use crate::unit::{HunkLines, Unit};
use file_kind::{FileKind, Language};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use vertebrae_syntax::{
    code_blocks::MAX_LINES,
    intelligence::{self, CodeIntelligence, Snapshot},
    semantic::{self, Budget, DeclarationDiff, LineSpan, TestCode},
    Grammar,
};

pub(crate) const GENERATED_THRESHOLD: f32 = 0.60;

/// Words that mark concurrent code: tasks, locks, channels, actors.
const CONCURRENCY: &[&str] = &[
    "async",
    "await",
    "spawn",
    "spawn_blocking",
    "thread",
    "Mutex",
    "RwLock",
    "Semaphore",
    "Condvar",
    "channel",
    "mpsc",
    "oneshot",
    "select!",
    "join!",
    "GenServer",
    "Task.",
    "Agent.",
    "Promise.all",
    "Promise.race",
    "asyncio",
    "threading",
    "multiprocessing",
];

/// Words that mark actors and supervision outside Elixir.
const ACTORS: &[&str] = &[
    "GenServer",
    "Supervisor",
    "DynamicSupervisor",
    "spawn_link",
    "gen_server",
    "gen_statem",
    "Actor",
    "actix",
    "ractor",
    "kameo",
];

/// One file's new side, as the router reads it. Each unit cut from it is
/// a [`Job`], or `None` when no head applies to that unit.
pub struct Source {
    path: String,
    text: String,
    lang: &'static str,
    kind: FileKind,
    tests: TestCode,
    /// For a test file, the production code it tests.
    subject: Option<String>,
}

/// What one scoring request runs: one backbone pass per distinct prompt,
/// each read by its own heads. It holds only what the model reads, so it
/// crosses the scorer's socket whole (see [`crate::wire`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    passes: Vec<Pass>,
    /// The block prompt whose `block_flags` decide whether the design
    /// heads read generated code; set when the job has design heads.
    gate: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pass {
    pub(crate) prompt: String,
    pub(crate) heads: BTreeSet<Head>,
}

impl Source {
    /// `text` is the file's new contents, empty when it was deleted or is
    /// not text.
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        let (path, text) = (path.into(), text.into());
        let kind = FileKind::of(&path, &text);
        let grammar = Grammar::for_path(&path);
        // Test code is only read where a test head may run on it.
        let tests = match (kind, grammar) {
            (FileKind::Test(_) | FileKind::Production(Language::Rust), Some(grammar)) => {
                semantic::test_code(grammar, &text, &Budget::default()).unwrap_or_default()
            }
            _ => TestCode::default(),
        };
        Self {
            lang: grammar.map_or("text", Grammar::name),
            path,
            text,
            kind,
            tests,
            subject: None,
        }
    }

    /// For a test file, finds the production file it tests in `snapshot`,
    /// the revision `text` is from (see `subject`), so [`Source::file`]
    /// reads the two as a pair. `open` is called only for test files.
    pub fn find_subject(
        &mut self,
        open: impl FnOnce() -> Option<Box<dyn Snapshot>>,
        provider: &dyn CodeIntelligence,
        budget: &intelligence::Budget,
    ) {
        let FileKind::Test(language) = self.kind else {
            return;
        };
        if self.text.trim().is_empty() {
            return;
        }
        let Some(snapshot) = open() else {
            return;
        };
        self.subject = subject::find(&self.path, language, snapshot.as_ref(), provider, budget)
            .map(|(_, text)| text);
    }

    /// Single test cases (a `test(…)` call, a `#[test]` function), for
    /// callers that cut function units: test cases that are not
    /// declarations are units too.
    pub fn test_cases(&self) -> &[LineSpan] {
        &self.tests.cases
    }

    /// Hunks are read whatever the file is.
    #[expect(
        clippy::expect_used,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn hunk(
        &self,
        title: String,
        declarations: &[DeclarationDiff],
        lines: HunkLines,
        hunk: &str,
    ) -> Job {
        let unit = Unit::hunk(title, &self.path, declarations, lines, hunk);
        self.job(unit, |unit| {
            vec![(unit, [Head::HunkDoing, Head::HunkImportance].into())]
        })
        .expect("hunk heads always apply")
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn diff(&self, patch: String) -> Option<Job> {
        let heads = match self.kind {
            FileKind::Production(_) => BTreeSet::from([Head::AposdDiff]),
            _ => BTreeSet::new(),
        };
        let unit = Unit::Diff {
            after: self.text.clone(),
            diff: patch,
        };
        self.job(unit, |unit| vec![(unit, heads)])
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn block(&self, lines: LineSpan) -> Option<Job> {
        let heads = match self.kind {
            FileKind::Other => BTreeSet::new(),
            _ => [Head::BlockForm, Head::BlockSubject, Head::BlockFlags].into(),
        };
        self.job(Unit::Block(self.cut(lines)?), |unit| vec![(unit, heads)])
    }

    /// A function or test case: test cases get the test-case head,
    /// production functions the function design head, helpers in test
    /// code neither.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn function(&self, lines: LineSpan) -> Option<Job> {
        let within = |spans: &[LineSpan]| {
            spans
                .iter()
                .any(|span| span.contains(lines.start) && span.contains(lines.end))
        };
        let heads = match self.kind {
            FileKind::Test(_) | FileKind::Production(Language::Rust)
                if within(&self.tests.cases) =>
            {
                BTreeSet::from([Head::TestCaseQuality])
            }
            FileKind::Production(_) if !within(&self.tests.regions) => {
                BTreeSet::from([Head::AposdFn])
            }
            _ => BTreeSet::new(),
        };
        self.job(Unit::Function(self.cut(lines)?), |unit| vec![(unit, heads)])
    }

    /// The whole file. A test file is read alone and, once its subject is
    /// found, with it; a Rust file with inline tests as its production part,
    /// its test part, and the pair of them.
    pub fn file(&self) -> Option<Job> {
        let unit = Unit::File(self.text.clone());
        match self.kind {
            FileKind::Test(_) => self.job(unit, |unit| {
                let mut passes = vec![(unit, BTreeSet::from([Head::TestQuality]))];
                if let Some(production) = self.subject.clone() {
                    let tests = self.text.clone();
                    let pair = Unit::TestPair { production, tests };
                    passes.push((pair, [Head::TestPairQuality].into()));
                }
                passes
            }),
            FileKind::Production(language) if self.tests.regions.is_empty() => {
                let heads = design_file_heads(language, &self.text);
                self.job(unit, |unit| vec![(unit, heads)])
            }
            FileKind::Production(language) => {
                let (production, tests) = self.split();
                self.job(unit, |_| {
                    let mut passes = vec![(
                        Unit::File(tests.clone()),
                        BTreeSet::from([Head::TestQuality]),
                    )];
                    if !production.trim().is_empty() {
                        passes.push((
                            Unit::TestPair {
                                production: production.clone(),
                                tests,
                            },
                            [Head::TestPairQuality].into(),
                        ));
                        let heads = design_file_heads(language, &production);
                        passes.insert(0, (Unit::File(production), heads));
                    }
                    passes
                })
            }
            FileKind::Other | FileKind::Support(_) => None,
        }
    }

    /// The job for `unit`, from the units its passes read and their heads;
    /// `None` when no pass has a head.
    fn job(
        &self,
        unit: Unit,
        passes: impl FnOnce(Unit) -> Vec<(Unit, BTreeSet<Head>)>,
    ) -> Option<Job> {
        let passes: Vec<_> = passes(unit)
            .into_iter()
            .filter(|(_, heads)| !heads.is_empty())
            .inspect(|(unit, heads)| {
                debug_assert!(heads.iter().all(|head| head.spec().kind == unit.kind()));
            })
            .map(|(unit, heads)| Pass {
                prompt: unit.prompt(self.lang),
                heads,
            })
            .collect();
        if passes.is_empty() {
            return None;
        }
        let design = passes
            .iter()
            .flat_map(|pass| &pass.heads)
            .any(|head| head.family() == Family::Design);
        let gate = design.then(|| {
            let lines: String = self.text.split_inclusive('\n').take(MAX_LINES).collect();
            Unit::Block(lines).prompt(self.lang)
        });
        Some(Job { passes, gate })
    }

    fn cut(&self, span: LineSpan) -> Option<String> {
        let lines: Vec<_> = self.text.split_inclusive('\n').collect();
        lines
            .get((span.start as usize).checked_sub(1)?..span.end as usize)
            .map(|lines| lines.concat())
    }

    fn split(&self) -> (String, String) {
        let (mut production, mut tests) = (String::new(), String::new());
        for (index, line) in self.text.split_inclusive('\n').enumerate() {
            let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
            match self.tests.regions.iter().any(|span| span.contains(number)) {
                true => tests.push_str(line),
                false => production.push_str(line),
            }
        }
        (production, tests)
    }
}

/// File design heads for production code in `language`: shell scripts have
/// no types, domain model or actors; the concurrency and actor heads read
/// only code that uses them (any Elixir code is actor code).
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn design_file_heads(language: Language, code: &str) -> BTreeSet<Head> {
    let mut heads = BTreeSet::from([Head::AposdFile, Head::ResilienceAndObservability]);
    if language != Language::Shell {
        heads.extend([Head::TypeAndDomain, Head::ArchitectureAndDdd]);
    }
    if mentions(code, CONCURRENCY) {
        heads.insert(Head::ConcurrencyAndActors);
    }
    let actors = match language {
        Language::Elixir => true,
        Language::Shell => false,
        _ => mentions(code, ACTORS),
    };
    if actors {
        heads.insert(Head::DistributedAndOtp);
    }
    heads
}

/// Whether `code` has any of `words` as a whole word: no identifier
/// character before it, nor after it unless it ends in punctuation
/// (`Task.`, `select!`).
fn mentions(code: &str, words: &[&str]) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    words.iter().any(|word| {
        let open = !word.ends_with(ident);
        code.match_indices(word).any(|(at, _)| {
            let before = code[..at].chars().next_back();
            let after = code[at + word.len()..].chars().next();
            !before.is_some_and(ident) && (open || !after.is_some_and(ident))
        })
    })
}

impl Job {
    /// A job from its parts, as the wire carries them. `None` unless they
    /// hold what routing guarantees: at least one pass, each read by some
    /// head, and a gate exactly when a design head reads.
    pub(crate) fn from_parts(passes: Vec<Pass>, gate: Option<String>) -> Option<Self> {
        let design = passes
            .iter()
            .flat_map(|pass| &pass.heads)
            .any(|head| head.family() == Family::Design);
        let routed = !passes.is_empty()
            && passes.iter().all(|pass| !pass.heads.is_empty())
            && design == gate.is_some();

        routed.then_some(Self { passes, gate })
    }

    /// Identifies everything the model reads and every routing decision
    /// that shapes the result, for caching scores by content.
    pub fn key(&self) -> String {
        let mut hash = Sha256::new();
        let mut field = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };

        field(b"route/2");
        field(crate::pinned::version().as_bytes());
        field(&GENERATED_THRESHOLD.to_le_bytes());

        for pass in &self.passes {
            hash_pass_content(&pass.prompt, &mut field);
            for head in &pass.heads {
                field(head.name().as_bytes());
            }
        }

        format!("{:x}", hash.finalize())
    }

    pub(crate) fn passes(&self) -> &[Pass] {
        &self.passes
    }

    pub(crate) fn gate(&self) -> Option<&str> {
        self.gate.as_deref()
    }
}

fn hash_pass_content(prompt: &str, field: &mut impl FnMut(&[u8])) {
    if !prompt.starts_with("[TASK:HUNK ") {
        field(prompt.as_bytes());
        return;
    }

    let Some((header, rest)) = prompt.split_once('\n') else {
        field(prompt.as_bytes());
        return;
    };

    let Some(diff_offset) = rest.rfind("\nDiff:\n") else {
        field(prompt.as_bytes());
        return;
    };

    field(header.as_bytes());

    let diff = &rest[diff_offset + "\nDiff:\n".len()..];
    for line in diff.split_inclusive('\n') {
        if !line.starts_with("@@ ") {
            field(line.as_bytes());
        }
    }
}
