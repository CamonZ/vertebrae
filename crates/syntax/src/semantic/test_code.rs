//! Where one file's test code is, read from the same `@test` and
//! `@test.marker` captures the semantic diff marks test changes with.

use super::tree::{NodeId, SyntaxTree};
use super::{Budget, Deadline, FallbackReason, LineSpan};
use crate::Grammar;
use std::time::Instant;

/// One file's test code, in line order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestCode {
    /// Test code with its markers, coalesced: a `#[cfg(test)] mod tests`,
    /// a `describe` block, a `Test*` class, a `#[test]` function.
    pub regions: Vec<LineSpan>,
    /// The single test cases within the regions, with their markers: a
    /// `#[test]`-like function, a `test`/`it` call, an ExUnit `test`
    /// block, a `test*` function. Helpers under `#[cfg(test)]`, groups
    /// (`describe`, `mod tests`, `Test*` classes) and setup are not cases.
    pub cases: Vec<LineSpan>,
}

/// Test code in `source`, parsed as `grammar`. A file that does not parse
/// cleanly still reports the test code tree-sitter recovered.
pub fn test_code(
    grammar: Grammar,
    source: &str,
    budget: &Budget,
) -> Result<TestCode, FallbackReason> {
    let (Some(profile), Some(compiled)) = (grammar.profile(), grammar.compiled()) else {
        return Err(FallbackReason::UnsupportedLanguage);
    };
    if source.len() > budget.max_bytes {
        return Err(FallbackReason::TooLarge);
    }
    let deadline = Deadline::new(Instant::now() + budget.time);
    let syntax = grammar
        .parse_with_deadline(source, Some(deadline.at))
        .ok_or(FallbackReason::TimedOut)?;
    let tree = SyntaxTree::build(
        source,
        &syntax,
        &compiled.declarations,
        &compiled.facts,
        profile.literals,
        profile.arity.as_ref(),
        budget.max_nodes,
        &deadline,
    )?;
    Ok(TestCode {
        regions: coalesce(
            tree.captures
                .tests
                .iter()
                .filter(|&&id| !declares_external_module(&tree, id))
                .map(|&id| tree.nodes[id].lines),
        ),
        cases: {
            // Neighbouring cases stay apart: each is one test.
            let mut cases: Vec<_> = cases(&tree).collect();
            cases.sort();
            cases.dedup();
            cases
        },
    })
}

/// A `#[test]`-like marker marks its item as a case; `#[cfg(test)]` marks
/// a scope. Other test nodes are cases by what they are.
fn cases<'t>(tree: &'t SyntaxTree<'_>) -> impl Iterator<Item = LineSpan> + 't {
    let marked = tree
        .captures
        .markers
        .iter()
        .filter(|&&marker| !tree.text(marker).starts_with("#[cfg"))
        .filter_map(|&marker| {
            let item = item_after(tree, marker)?;
            Some(LineSpan::new(
                tree.nodes[marker].lines.start,
                tree.nodes[item].lines.end,
            ))
        });
    let unmarked = tree
        .captures
        .tests
        .iter()
        .filter(|&&id| is_case(tree, id))
        .map(|&id| tree.nodes[id].lines);
    marked.chain(unmarked)
}

/// A Rust `mod tests;` (or its `#[cfg(test)]` marker) only names a module
/// kept in another file: no test code is here.
fn declares_external_module(tree: &SyntaxTree<'_>, id: NodeId) -> bool {
    let item = if tree.nodes[id].kind == "attribute_item" {
        item_after(tree, id)
    } else {
        Some(id)
    };
    item.is_some_and(|item| {
        tree.nodes[item].kind == "mod_item" && tree.field_child(item, "body").is_none()
    })
}

fn item_after(tree: &SyntaxTree<'_>, marker: NodeId) -> Option<NodeId> {
    let mut next = tree.siblings(marker).1;
    while let Some(id) = next {
        let kind = tree.nodes[id].kind;
        if !(kind.contains("attribute") || kind.contains("comment")) {
            return Some(id);
        }
        next = tree.siblings(id).1;
    }
    None
}

/// Calls to `test`/`it` (and `test.each`, `it.only`, …), ExUnit `test`
/// blocks, and `test*` functions; not groups, setup or classes.
fn is_case(tree: &SyntaxTree<'_>, id: NodeId) -> bool {
    let callee = |field| {
        tree.field_child(id, field).is_some_and(|callee| {
            let name = tree.text(callee);
            matches!(name.split('.').next(), Some("test" | "it"))
        })
    };
    match tree.nodes[id].kind {
        "function_definition" | "decorated_definition" => true,
        "call_expression" => callee("function"),
        "call" => callee("target"),
        _ => false,
    }
}

/// Sorted, with overlapping and adjacent spans merged.
fn coalesce(spans: impl Iterator<Item = LineSpan>) -> Vec<LineSpan> {
    let mut spans: Vec<_> = spans.collect();
    spans.sort();
    let mut out: Vec<LineSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        match out.last_mut() {
            Some(last) if span.start <= last.end.saturating_add(1) => {
                last.end = last.end.max(span.end);
            }
            _ => out.push(span),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::{generators as gs, TestCase};

    fn find(grammar: Grammar, source: &str) -> TestCode {
        test_code(grammar, source, &Budget::default()).unwrap()
    }

    /// The oracle is the generator: every item's lines and role are known
    /// before the file is parsed.
    #[hegel::test]
    fn rust_cases_and_regions_match_the_items_written(tc: TestCase) {
        let mut source = String::new();
        let mut line = 1;
        let (mut cases, mut regions) = (Vec::new(), Vec::new());
        let item = |source: &mut String, line: &mut u32, text: &str| {
            let start = *line;
            source.push_str(text);
            *line += text.lines().count() as u32;
            LineSpan::new(start, *line - 1)
        };
        const MARKERS: [&str; 5] = [
            "#[test]\n",
            "#[tokio::test]\n",
            "#[hegel::test]\n",
            "#[rstest]\n",
            "#[rstest::rstest]\n#[case(1)]\n",
        ];
        for index in 0..tc.draw(gs::integers::<usize>().max_value(6)) {
            match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => {
                    item(
                        &mut source,
                        &mut line,
                        &format!("fn prod_{index}() {{\n    work();\n}}\n"),
                    );
                }
                1 => {
                    let text = format!(
                        "{}fn case_{index}() {{\n    check();\n}}\n",
                        tc.draw(gs::sampled_from(&MARKERS[..]))
                    );
                    let span = item(&mut source, &mut line, &text);
                    cases.push(span);
                    regions.push(span);
                }
                _ => {
                    let start = line;
                    item(&mut source, &mut line, "#[cfg(test)]\nmod tests {\n");
                    for inner in 0..tc.draw(gs::integers::<usize>().max_value(3)) {
                        if tc.draw(gs::booleans()) {
                            let text =
                                format!("    #[test]\n    fn inner_{index}_{inner}() {{}}\n");
                            cases.push(item(&mut source, &mut line, &text));
                        } else {
                            let text = format!("    fn helper_{index}_{inner}() {{}}\n");
                            item(&mut source, &mut line, &text);
                        }
                    }
                    let end = item(&mut source, &mut line, "}\n").end;
                    regions.push(LineSpan::new(start, end));
                }
            }
        }
        let found = find(Grammar::Rust, &source);
        assert_eq!(found.cases, cases, "{source}");
        assert_eq!(found.regions, coalesce(regions.into_iter()), "{source}");
    }

    #[test]
    fn cases_exclude_groups_setup_and_helpers() {
        let js = "describe('a', () => {\n  beforeEach(() => {});\n  it('b', () => {});\n  test.each([1])('c', () => {});\n});\nfunction helper() {}\n";
        let found = find(Grammar::JavaScript, js);
        assert_eq!(found.regions, [LineSpan::new(1, 5)]);
        assert_eq!(found.cases, [LineSpan::new(3, 3), LineSpan::new(4, 4)]);

        let ex = "defmodule ATest do\n  setup do\n    :ok\n  end\n  describe \"x\" do\n    test \"y\" do\n      :ok\n    end\n  end\n  defp helper, do: :ok\nend\n";
        let found = find(Grammar::Elixir, ex);
        assert_eq!(found.regions, [LineSpan::new(2, 9)]);
        assert_eq!(found.cases, [LineSpan::new(6, 8)]);

        let py = "class TestA:\n    def test_b(self):\n        pass\n    def helper(self):\n        pass\ndef build():\n    pass\n";
        let found = find(Grammar::Python, py);
        assert_eq!(found.regions, [LineSpan::new(1, 5)]);
        assert_eq!(found.cases, [LineSpan::new(2, 3)]);

        let rs = "#[cfg(test)]\nfn helper() {}\n#[cfg(not(test))]\nfn prod() {}\n";
        let found = find(Grammar::Rust, rs);
        assert_eq!(found.regions, [LineSpan::new(1, 2)]);
        assert!(found.cases.is_empty());
    }

    /// `mod tests;` only names a test file: it is not test code here,
    /// whether or not `#[cfg(test)]` gates it.
    #[test]
    fn out_of_line_test_modules_are_not_test_code() {
        for rs in [
            "struct A;\nimpl A {}\n#[cfg(test)]\nmod tests;\n",
            "struct A;\nmod tests;\n",
            "#[cfg(test)]\n#[path = \"a_tests.rs\"]\nmod tests;\n",
        ] {
            assert_eq!(find(Grammar::Rust, rs), TestCode::default(), "{rs}");
        }
        let inline = "struct A;\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() {}\n}\n";
        let found = find(Grammar::Rust, inline);
        assert_eq!(found.regions, [LineSpan::new(2, 6)]);
        assert_eq!(found.cases, [LineSpan::new(4, 5)]);
    }
}
