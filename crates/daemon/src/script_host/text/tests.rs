use hegel::generators as gs;
use rhai::{Engine, Scope};

use super::*;

fn engine() -> Engine {
    let mut engine = Engine::new();
    engine.register_static_module(NAMESPACE, module().into());
    engine
}

fn truncate(text: &str, max_bytes: INT) -> (String, bool) {
    let mut scope = Scope::new();
    scope.push("text", text.to_owned());
    scope.push("max_bytes", max_bytes);

    let result = engine()
        .eval_with_scope::<Map>(&mut scope, "vtb::text::truncate_bytes(text, max_bytes)")
        .unwrap();

    (
        result["text"].clone().into_string().unwrap(),
        result["cut_short"].as_bool().unwrap(),
    )
}

fn error_kind(script: &str) -> String {
    let script =
        format!("let caught = (); try {{ {script}; }} catch (error) {{ caught = error; }} caught");
    let error = engine().eval::<Map>(&script).unwrap();

    error["kind"].clone().into_string().unwrap()
}

#[hegel::test(test_cases = 256)]
fn keeps_the_longest_prefix_that_fits_without_splitting_a_character(tc: hegel::TestCase) {
    // Printable text, as Proptest's arbitrary strings were.
    let text = tc.draw(gs::text().exclude_categories(&["C"]).max_size(32));
    let max_bytes = tc.draw(gs::integers::<i64>().min_value(0).max_value(63));

    let (kept, cut_short) = truncate(&text, max_bytes);
    let budget = usize::try_from(max_bytes).unwrap();

    assert!(text.starts_with(&kept));
    assert!(kept.len() <= budget);
    assert_eq!(cut_short, kept.len() < text.len());

    if let Some(next) = text[kept.len()..].chars().next() {
        assert!(kept.len() + next.len_utf8() > budget);
    }
}

#[test]
fn multibyte_text_is_cut_on_character_boundaries() {
    assert_eq!(truncate("héllo", 2), ("h".to_owned(), true));
    assert_eq!(truncate("héllo", 3), ("hé".to_owned(), true));
    assert_eq!(truncate("🦀", 3), (String::new(), true));
    assert_eq!(truncate("ok", 2), ("ok".to_owned(), false));
}

#[test]
fn negative_budgets_and_non_strings_are_invalid() {
    assert_eq!(
        error_kind(r#"vtb::text::truncate_bytes("abc", -1)"#),
        "invalid"
    );
    assert_eq!(
        error_kind(r#"vtb::text::truncate_bytes("abc", 1.5)"#),
        "invalid"
    );
    assert_eq!(error_kind("vtb::text::truncate_bytes(42, 1)"), "invalid");
}
