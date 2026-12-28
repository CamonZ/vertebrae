//! The walk's hunk units against `git diff` as an independent oracle, over
//! generated edits of a Rust file and a generated new file:
//!
//! - every changed new-side line `git diff -U0` reports is in exactly one
//!   hunk unit;
//! - a new file's pieces cover it from its first line to its last with no
//!   gap or overlap;
//! - block and function units appear only where they overlap a range
//!   `git diff` changed (its hunks' new sides, context included).
use std::path::Path;

mod support;
use hegel::{generators as gs, TestCase};
use support::repos::{git, write};
use vertebrae_syntax::semantic::LineSpan;
use vertebrae_worktree_changes::{
    comparison::{load_comparison, ComparisonEndpoint, ComparisonRequest},
    units::{units, ScoringUnit, UnitScope},
};

fn functions(names: impl Iterator<Item = usize>, body: usize) -> Vec<String> {
    names
        .flat_map(|n| {
            let mut lines = vec![format!("fn f{n}(x: u32) -> u32 {{")];
            lines.extend((0..body).map(|k| format!("    let v{k} = x + {k};")));
            lines.extend(["    x".to_owned(), "}".to_owned(), String::new()]);
            lines
        })
        .collect()
}

fn text(lines: &[String]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// `git diff` hunk ranges on the new side of `path` against HEAD.
fn git_hunks(root: &Path, path: &str, context: u32) -> Vec<LineSpan> {
    let output = support::repos::command()
        .arg("-C")
        .arg(root)
        .args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            &format!("-U{context}"),
            "HEAD",
            "--",
            path,
        ])
        .output()
        .unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let new = line
                .strip_prefix("@@ ")?
                .split(' ')
                .nth(1)?
                .strip_prefix('+')?;
            let (start, count) = new.split_once(',').unwrap_or((new, "1"));
            let (start, count): (u32, u32) = (start.parse().ok()?, count.parse().ok()?);
            (count > 0).then(|| LineSpan {
                start,
                end: start + count - 1,
            })
        })
        .collect()
}

fn hunks(units: &[ScoringUnit]) -> Vec<LineSpan> {
    units
        .iter()
        .filter(|unit| matches!(unit.scope, UnitScope::Hunk { .. }))
        .map(|unit| unit.lines)
        .collect()
}

/// Block and function units lie on ranges `changed` names.
fn scoped(units: &[ScoringUnit], changed: &[LineSpan]) {
    for unit in units
        .iter()
        .filter(|unit| matches!(unit.scope, UnitScope::Block | UnitScope::Function))
    {
        assert!(
            changed
                .iter()
                .any(|range| unit.lines.overlaps(range.start, range.end)),
            "{:?} {:?} overlaps no changed range {changed:?}",
            unit.scope,
            unit.lines
        );
    }
}

#[hegel::test(test_cases = 40)]
fn hunk_units_partition_what_git_diff_changed(tc: TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let body = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
    let old = functions(0..count, body);
    // Per line: keep, drop, rewrite, or add a line after it.
    let mut new = Vec::new();
    for (index, line) in old.iter().enumerate() {
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(9)) {
            0 => {}
            1 => new.push(format!("    let edited{index} = {index};")),
            2 => {
                new.push(line.clone());
                new.push(format!("    let added{index} = {index};"));
            }
            _ => new.push(line.clone()),
        }
    }
    let pieces = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
    let created = functions(100..100 + pieces, body);

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.email", "walk@example.com"]);
    git(root, &["config", "user.name", "Walk"]);
    write(root, "src/edited.rs", text(&old));
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "base"]);
    write(root, "src/edited.rs", text(&new));
    write(root, "src/created.rs", text(&created));

    let changes = load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref("HEAD".into())),
            target: ComparisonEndpoint::WorkingTree,
            merge_base: false,
        },
    )
    .unwrap();
    for change in &changes.files {
        let cut = units(root, &changes.comparison, change, "Edit the functions").unwrap();
        let hunks = hunks(&cut);
        if change.path == "src/created.rs" {
            assert_eq!(hunks.first().map(|h| h.start), Some(1));
            assert_eq!(hunks.last().map(|h| h.end), Some(created.len() as u32));
            for pair in hunks.windows(2) {
                assert_eq!(pair[1].start, pair[0].end + 1, "pieces {hunks:?}");
            }
            continue;
        }
        assert_eq!(change.path, "src/edited.rs");
        for range in git_hunks(root, &change.path, 0) {
            for line in range.start..=range.end {
                let holding = hunks
                    .iter()
                    .filter(|h| h.start <= line && line <= h.end)
                    .count();
                assert_eq!(
                    holding, 1,
                    "changed line {line} in {holding} hunks: {hunks:?}"
                );
            }
        }
        scoped(&cut, &git_hunks(root, &change.path, 3));
    }
}

/// Functions are named within what encloses them, and a test that is no
/// declaration by its first line.
#[test]
fn function_units_carry_their_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.email", "walk@example.com"]);
    git(root, &["config", "user.name", "Walk"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", "base"]);
    write(
        root,
        "src/a.rs",
        "struct A;\n\nimpl A {\n    fn one(&self) -> u32 {\n        1\n    }\n}\n\nfn two() {}\n",
    );
    write(
        root,
        "src/a.test.ts",
        "it(\"adds\", () => {\n  expect(1 + 1).toBe(2);\n});\n",
    );

    let changes = load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref("HEAD".into())),
            target: ComparisonEndpoint::WorkingTree,
            merge_base: false,
        },
    )
    .unwrap();
    let names: Vec<String> = changes
        .files
        .iter()
        .flat_map(|change| units(root, &changes.comparison, change, "").unwrap())
        .filter(|unit| unit.scope == UnitScope::Function)
        .map(|unit| unit.name)
        .collect();

    assert_eq!(names, ["A > one", "two", "it(\"adds\", () => {"]);
}
