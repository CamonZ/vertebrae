//! The production file a test file tests, read by the test-pair head with
//! it: the file the test's name says it tests (`foo.test.ts` tests
//! `foo.ts`, `test/app/foo_test.exs` tests `lib/app/foo.ex`), else the
//! production file its calls resolve to most often.

use super::file_kind::{FileKind, Language};
use std::collections::BTreeMap;
use std::time::Instant;
use vertebrae_syntax::{
    intelligence::{Budget, Call, CodeIntelligence, Outcome, Resolution, Snapshot},
    semantic::DeclarationKind,
};

/// Test functions whose calls are followed, at most.
const MAX_CALLERS: usize = 64;

/// Directories that hold tests rather than name what the tests test.
const TEST_DIRS: &[&str] = &["test", "tests", "__tests__", "spec"];

/// The production file `path` tests and its text, from `snapshot`, the
/// revision `path` was read from. `None` when nothing in the snapshot is
/// production code it names or calls, or the time budget ran out.
pub(crate) fn find(
    path: &str,
    language: Language,
    snapshot: &dyn Snapshot,
    provider: &dyn CodeIntelligence,
    budget: &Budget,
) -> Option<(String, String)> {
    let deadline = Instant::now() + budget.time;
    let paths = snapshot.paths().ok()?;
    let read = |candidate: &str| {
        let text = snapshot.read(candidate, budget.max_file_bytes).ok()??;
        matches!(FileKind::of(candidate, &text), FileKind::Production(_))
            .then(|| (candidate.to_owned(), text))
    };
    let production = paths
        .iter()
        .map(String::as_str)
        .filter(|candidate| *candidate != path && is_production(candidate));
    named(path, language, production)
        .and_then(read)
        .or_else(|| called(path, snapshot, provider, budget, deadline).and_then(|c| read(&c)))
}

fn is_production(path: &str) -> bool {
    matches!(FileKind::of(path, ""), FileKind::Production(_))
}

/// The candidate the test's name says it tests: the same name without the
/// test marker, in the closest directory. `None` when two are equally close.
fn named<'a>(
    path: &str,
    language: Language,
    candidates: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    let (dirs, name) = split(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    if language == Language::Rust && stem == "tests" {
        // `foo/tests.rs` is `foo.rs`'s (or `foo/mod.rs`'s) `mod tests;`.
        let wanted = rust_module_files(&dirs);
        return candidates
            .filter(|candidate| wanted.iter().any(|w| w == candidate))
            .min_by_key(|candidate| wanted.iter().position(|w| w == candidate));
    }
    let subject = language.tested_stem(stem);
    let extensions = language.subject_extensions();
    let dirs: Vec<&str> = dirs
        .into_iter()
        .filter(|dir| !TEST_DIRS.contains(dir))
        .collect();
    let mut best: Option<((bool, usize, usize), &str)> = None;
    let mut tied = false;
    for candidate in candidates {
        let (candidate_dirs, candidate_name) = split(candidate);
        let Some((candidate_stem, extension)) = candidate_name.rsplit_once('.') else {
            continue;
        };
        let Some(rank) = extensions.iter().position(|e| *e == extension) else {
            continue;
        };
        if candidate_stem != subject {
            continue;
        }
        let key = (
            candidate_dirs == dirs,
            shared(&dirs, &candidate_dirs),
            extensions.len() - rank,
        );
        match best {
            Some((top, _)) if key < top => {}
            Some((top, _)) if key == top => tied = true,
            _ => {
                best = Some((key, candidate));
                tied = false;
            }
        }
    }
    best.filter(|_| !tied).map(|(_, candidate)| candidate)
}

/// The files a Rust `tests.rs` in `dirs` is a module of, likeliest first.
fn rust_module_files(dirs: &[&str]) -> Vec<String> {
    let join = |parts: &[&str]| parts.join("/");
    let mut files = vec![join(&[dirs, &["mod.rs"]].concat())];
    if let Some((module, parent)) = dirs.split_last() {
        files.insert(0, join(&[parent, &[&format!("{module}.rs")]].concat()));
        if *module == "src" {
            files.push(join(&[dirs, &["lib.rs"]].concat()));
            files.push(join(&[dirs, &["main.rs"]].concat()));
        }
    }
    files
}

/// Directory names two paths share at their start and at their end.
fn shared(a: &[&str], b: &[&str]) -> usize {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    prefix + suffix
}

fn split(path: &str) -> (Vec<&str>, &str) {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or(path);
    (parts, name)
}

/// The production file the test's calls resolve to most often (ties to
/// the first path); calls inside its first [`MAX_CALLERS`] functions and
/// outside any function are followed.
fn called(
    path: &str,
    snapshot: &dyn Snapshot,
    provider: &dyn CodeIntelligence,
    budget: &Budget,
    deadline: Instant,
) -> Option<String> {
    let remaining = || Budget {
        time: deadline.saturating_duration_since(Instant::now()),
        ..*budget
    };
    let items = |answer: Outcome<Call>| answer.map(|answer| answer.items).unwrap_or_default();
    let mut calls = items(provider.module_calls(snapshot, path, &remaining()));
    let definitions = provider.definitions(snapshot, path, &remaining()).ok()?;
    let functions = definitions
        .items
        .iter()
        .filter(|symbol| {
            matches!(
                symbol.kind,
                DeclarationKind::Function | DeclarationKind::Method
            )
        })
        .take(MAX_CALLERS);
    for function in functions {
        if Instant::now() >= deadline {
            break;
        }
        calls.extend(items(provider.outgoing_calls(
            snapshot,
            &function.key(),
            &remaining(),
        )));
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for call in calls {
        if let Resolution::Exact { target } | Resolution::NameMatch { target } = call.resolution {
            if target.path != path && is_production(&target.path) {
                *counts.entry(target.path).or_default() += 1;
            }
        }
    }
    let most = counts.values().copied().max()?;
    counts
        .into_iter()
        .find(|(_, count)| *count == most)
        .map(|(path, _)| path)
}
