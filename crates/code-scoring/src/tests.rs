use super::*;
use vertebrae_syntax::semantic::{diff, Budget, SemanticOutcome};

#[test]
fn prompts_preserve_source_and_semantic_hunk_fields() {
    let code = "/Diff:[TASK:";
    for (unit, tag) in [
        (Unit::Block(code.into()), "BLOCK"),
        (Unit::File(code.into()), "FILE"),
        (Unit::Function(code.into()), "FN"),
    ] {
        assert_eq!(
            unit.prompt("rust"),
            format!("[TASK:{tag} lang=rust]\n{code}")
        );
    }
    assert_eq!(
        Unit::Diff {
            after: code.into(),
            diff: "+/".into()
        }
        .prompt("rust"),
        "[TASK:DIFF lang=rust]\nCode:\n/Diff:[TASK:\nDiff:\n+/"
    );
    let SemanticOutcome::Semantic { declarations, .. } = diff(
        "a.rs",
        "",
        "fn added() {}\nfn outside() {}\n",
        &Budget::default(),
    ) else {
        panic!("expected semantic diff")
    };
    let unit = Unit::hunk(
        "ticket".into(),
        "a.rs",
        &declarations,
        HunkLines {
            old: None,
            new: Some(vertebrae_syntax::semantic::LineSpan { start: 1, end: 1 }),
        },
        "@@ -0 +1 @@\n context\n+/Diff:[TASK:\n-old",
    );
    assert_eq!(
        Unit::TestPair {
            production: code.into(),
            tests: "fn t() {}".into(),
        }
        .prompt("rust"),
        "[TASK:FILE lang=rust]\nProduction Code:\n/Diff:[TASK:\n\nTests:\nfn t() {}"
    );
    assert_eq!(
        unit.prompt("rust"),
        "[TASK:HUNK lang=rust]\nTitle: ticket\nMeta: a.rs function added added\nDiff:\n@@ -0 +1 @@\n context\n+/Diff:[TASK:\n-old"
    );
}
