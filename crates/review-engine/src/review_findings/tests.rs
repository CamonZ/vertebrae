use serde_json::json;

use super::*;

/// Chunks as the review has them: path, content, declaration and lines.
fn chunk(path: &str, content: &str, scope: &str, lines: (u32, u32)) -> ChangeChunk {
    // `LineSpan` is only reachable through what holds it.
    serde_json::from_value(json!({
        "path": path, "fingerprint": content, "scope": scope,
        "lines": { "start": lines.0, "end": lines.1 },
    }))
    .unwrap()
}

fn finding(key: &str) -> Value {
    json!({ "key": key, "kind": "behaviour", "severity": "high", "title": "t", "problem": "p" })
}

fn on(lines: (u32, u32), chunks: &[ChangeChunk], text: &str) -> Result<FindingAnchor, String> {
    let mut input = finding("k");
    input["path"] = json!("a.rs");
    input["lines"] = json!({ "start": lines.0, "end": lines.1 });
    let read = read_findings(vec![input])?.remove(0);

    Ok(read.anchored(chunks, Some(text))?.anchor.unwrap())
}

#[test]
fn a_bad_finding_is_refused_by_name() {
    let with = |field: &str, value: Value| {
        let mut bad = finding("bad");
        bad[field] = value;
        bad
    };
    let lines = json!({ "start": 1, "end": 2 });
    let mut backwards = with("path", json!("a.rs"));
    backwards["lines"] = json!({ "start": 3, "end": 2 });
    let mut outside = with("path", json!("../a.rs"));
    outside["lines"] = lines.clone();

    for (bad, problem) in [
        (with("kind", json!("typo")), "unknown variant `typo`"),
        (with("sevrity", json!("low")), "unknown field `sevrity`"),
        (with("title", json!(" ")), "needs a title and a problem"),
        (with("problem", Value::Null), "invalid type: null"),
        (with("path", json!("a.rs")), "both the path and the lines"),
        (with("lines", lines), "both the path and the lines"),
        (backwards, "not a range"),
        (outside, "invalid worktree path"),
        (finding("good"), "in the report twice"),
    ] {
        let name = named(bad["key"].as_str().unwrap());
        let error = read_findings(vec![finding("good"), bad]).unwrap_err();
        assert!(
            error.starts_with(&name) && error.contains(problem),
            "{error}"
        );
    }

    for bad in [json!({ "kind": "design" }), finding(" "), json!(3)] {
        let error = read_findings(vec![finding("good"), bad]).unwrap_err();
        assert!(error.starts_with("Finding 2: "), "{error}");
    }
}

#[test]
fn lines_outside_the_file_are_refused_by_name() {
    let error = on((2, 4), &[], "one\ntwo\nthree\n").unwrap_err();
    assert!(error.starts_with("Finding \"k\": lines 2–4 are outside a.rs"));

    let read = read_findings(vec![finding("k")]).unwrap().remove(0);
    let missing = FindingInput {
        path: Some("gone.rs".into()),
        lines: Some(FindingLines { start: 1, end: 1 }),
        ..read
    };
    let error = missing.anchored(&[], None).unwrap_err();
    assert!(error.contains("gone.rs is not a text file"), "{error}");
}

#[test]
fn a_finding_sits_on_the_first_changed_line_with_text() {
    let text = "above\n\nchanged\nbelow\n";
    let chunks = [chunk("a.rs", "c", "fn a", (2, 4))];

    let anchor = on((1, 4), &chunks, text).unwrap();

    assert_eq!((anchor.line, anchor.code.as_str()), (3, "changed"));
    let held = anchor.chunk.unwrap();
    assert_eq!((held.offset, held.scope.as_str()), (1, "fn a"));
    let outside = on((1, 1), &chunks, text).unwrap();
    assert_eq!((outside.line, outside.chunk), (1, None));
}

#[test]
fn a_finding_is_placed_by_content_then_line_then_declaration() {
    let anchor = on(
        (2, 2),
        &[chunk("a.rs", "c", "fn a", (1, 3))],
        "open\nline\nclose\n",
    )
    .unwrap();
    let at = |chunks: &[ChangeChunk], text: &str| anchor.placed(chunks, Some(text));

    // Moved down with its content: the same chunk.
    assert_eq!(
        at(
            &[chunk("a.rs", "c", "fn a", (3, 5))],
            "line\n\nopen\nline\nclose\n"
        ),
        FindingPlacement::InPlace { line: 4 }
    );
    // Its chunk was edited around it, and another one reads the same.
    assert_eq!(
        at(
            &[
                chunk("a.rs", "x", "fn b", (1, 2)),
                chunk("a.rs", "d", "fn a", (3, 5)),
            ],
            "open\nline\nnew\nnew\nline\n"
        ),
        FindingPlacement::Changed { line: 5 }
    );
    // The line itself was edited.
    assert_eq!(
        at(
            &[chunk("a.rs", "d", "fn a", (1, 3))],
            "open\nother\nclose\n"
        ),
        FindingPlacement::Changed { line: 2 }
    );
    for gone in [
        chunk("a.rs", "d", "fn b", (1, 1)),
        chunk("b.rs", "c", "fn a", (1, 1)),
    ] {
        assert_eq!(at(&[gone], "other\n"), FindingPlacement::Gone);
    }
    assert_eq!(anchor.placed(&[], None), FindingPlacement::Gone);
}

#[test]
fn of_chunks_with_equal_content_a_finding_stays_on_its_own() {
    let twice = |by: u32| {
        [
            chunk("a.rs", "c", "", (1 + by, 2 + by)),
            chunk("a.rs", "c", "", (3 + by, 4 + by)),
        ]
    };
    let anchor = on((4, 4), &twice(0), "a\nb\na\nb\n").unwrap();

    assert_eq!(anchor.chunk.as_ref().unwrap().nth, 1);
    assert_eq!(
        anchor.placed(&twice(4), Some("\n\n\n\na\nb\na\nb\n")),
        FindingPlacement::InPlace { line: 8 }
    );
}

#[test]
fn code_outside_the_diff_is_in_place_while_it_is_there() {
    let anchor = on((2, 2), &[], "a\nkept\n").unwrap();

    assert_eq!(
        anchor.placed(&[], Some("a\nb\nkept\n")),
        FindingPlacement::InPlace { line: 3 }
    );
    assert_eq!(anchor.placed(&[], Some("a\nb\n")), FindingPlacement::Gone);
}
