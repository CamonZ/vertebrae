use super::*;
use hegel::{generators as gs, TestCase};
use std::{fs, path::Path};

/// The TS hash as specified: BigInt FNV-1a over `charCodeAt` units, the
/// surrogate pairs worked out from each scalar value, masked to 64 bits.
fn typescript_model(text: &str) -> String {
    let units = text.chars().flat_map(|character| {
        let scalar = u32::from(character);

        match scalar.checked_sub(0x1_0000) {
            None => vec![scalar],
            Some(offset) => vec![0xd800 + (offset >> 10), 0xdc00 + (offset & 0x3ff)],
        }
    });

    let hash = units.fold(u128::from(OFFSET), |hash, unit| {
        ((hash ^ u128::from(unit)) * u128::from(PRIME)) % (1u128 << 64)
    });

    format!("{hash:016x}")
}

#[test]
fn published_ascii_vectors() {
    assert_eq!(fnv1a64(""), "cbf29ce484222325");
    assert_eq!(fnv1a64("a"), "af63dc4c8601ec8c");
    assert_eq!(fnv1a64("foobar"), "85944171f73967e8");
}

#[test]
fn matches_the_digests_the_gui_hash_gave() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fnv1a64.json");
    let cases: Vec<(String, String)> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();

    assert!(cases.iter().any(|(text, _)| text.is_empty()));
    assert!(cases
        .iter()
        .any(|(text, _)| text.chars().any(|c| u32::from(c) > 0xffff)));

    for (text, digest) in cases {
        assert_eq!(fnv1a64(&text), digest, "{text:?}");
    }
}

#[hegel::test]
fn matches_the_typescript_model_on_any_text(tc: TestCase) {
    let text = tc.draw(gs::text().max_size(64));

    let digest = fnv1a64(&text);

    assert_eq!(digest, typescript_model(&text));
    assert_eq!(digest.len(), 16);
    assert!(digest
        .bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
}
