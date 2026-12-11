use super::*;
use hegel::{generators as gs, TestCase};

fn character_model(text: &str, max_bytes: usize) -> (String, bool) {
    let mut kept = String::new();

    for character in text.chars() {
        if kept.len() + character.len_utf8() > max_bytes {
            return (kept, true);
        }

        kept.push(character);
    }

    (kept, false)
}

#[hegel::test]
fn keeps_the_longest_whole_character_prefix_within_the_budget(tc: TestCase) {
    let text = tc.draw(gs::text().max_size(48));
    let max_bytes = tc.draw(gs::integers::<usize>().min_value(0).max_value(200));

    let (kept, cut_short) = cut(&text, max_bytes);
    let (expected, expected_cut_short) = character_model(&text, max_bytes);

    assert_eq!(kept, expected);
    assert_eq!(cut_short, expected_cut_short);
    assert!(kept.len() <= max_bytes);
    assert!(text.starts_with(kept));
}

#[test]
fn multibyte_characters_are_never_split() {
    assert_eq!(cut("héllo", 2), ("h", true));
    assert_eq!(cut("héllo", 3), ("hé", true));
    assert_eq!(cut("🦀🦀", 7), ("🦀", true));
    assert_eq!(cut("e\u{301}", 1), ("e", true));
    assert_eq!(cut("", 0), ("", false));
    assert_eq!(cut("abc", 3), ("abc", false));
    assert_eq!(cut("abc", 0), ("", true));
}
