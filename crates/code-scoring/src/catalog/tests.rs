use super::*;
use hegel::{generators as gs, TestCase};
use indexmap::IndexMap;
use std::collections::{BTreeSet, HashMap};

/// Byte-identical copy of the pinned model's manifest; the GUI's pinned
/// download test checks its digest, so a model bump fails until the catalog
/// and this fixture follow.
pub(crate) const PINNED_MANIFEST: &str = include_str!("../../fixtures/heads_manifest.json");

#[derive(serde::Deserialize)]
struct Manifest {
    meta: HashMap<String, Vec<String>>,
    ui_hidden_probes: Vec<String>,
}

fn manifest() -> Manifest {
    serde_json::from_str(PINNED_MANIFEST).unwrap()
}

#[test]
fn every_pinned_head_and_probe_has_a_complete_catalog_entry() {
    let manifest = manifest();
    let keys: BTreeSet<_> = Head::ALL.iter().map(|head| head.spec().key).collect();
    for key in manifest.meta.keys() {
        assert!(
            keys.contains(key.as_str()),
            "manifest head {key} is not in the head registry"
        );
    }
    assert_eq!(HEADS.len(), Head::ALL.len(), "a head lacks a catalog entry");
    for (head, model) in HEADS.iter().zip(Head::ALL) {
        let spec = model.spec();
        assert_eq!(head.name, spec.name, "catalog is out of head order");
        let labels = &manifest.meta[spec.key];
        let catalog: BTreeSet<_> = head.probes.iter().map(|probe| probe.id).collect();
        assert_eq!(
            catalog.len(),
            head.probes.len(),
            "{} repeats a probe",
            head.name
        );
        assert_eq!(
            labels.iter().map(String::as_str).collect::<BTreeSet<_>>(),
            catalog,
            "{} probes differ from the pinned manifest",
            head.name
        );
        for probe in head.probes {
            let what = format!("{}/{}", head.name, probe.id);
            assert!(!probe.label.trim().is_empty(), "{what} label");
            assert!(!probe.meaning.trim().is_empty(), "{what} meaning");
            // Ranked heads describe code; independent (sigmoid) heads flag it.
            assert_eq!(probe.review.is_none(), spec.softmax, "{what} role");
            if let Some(review) = &probe.review {
                assert!(!review.guidance.trim().is_empty(), "{what} guidance");
                assert!(!review.verify.is_empty(), "{what} verify");
                assert!(
                    review.verify.iter().all(|check| !check.trim().is_empty()),
                    "{what} verify"
                );
            }
        }
    }
    for id in &manifest.ui_hidden_probes {
        assert!(
            HEADS.iter().any(|head| head.probe(id).is_some()),
            "hidden probe {id} is not in the catalog"
        );
    }
}

fn scores(entries: &[(&str, &str, f32)], hidden: &[&str]) -> Scores {
    let mut heads: IndexMap<String, IndexMap<String, f32>> = IndexMap::new();
    for (head, probe, p) in entries {
        heads
            .entry((*head).into())
            .or_default()
            .insert((*probe).into(), *p);
    }
    Scores {
        gguf_sha256: String::new(),
        heads,
        ui_hidden_probes: hidden.iter().map(|id| (*id).into()).collect(),
    }
}

#[test]
fn band_boundaries_follow_polarity() {
    const SMELL: (&str, &str) = ("aposd_fn", "s9_3_repeated_statement_sequences");
    const MISSING: (&str, &str) = (
        "aposd_file",
        "s4_4_interface_small_relative_to_functionality",
    );
    use ConfidenceBand::{Moderate, Strong};
    for ((head, probe), p, expected) in [
        (SMELL, 0.49, None),
        (SMELL, 0.5, Some(Moderate)),
        (SMELL, 0.79, Some(Moderate)),
        (SMELL, 0.8, Some(Strong)),
        (MISSING, 0.51, None),
        (MISSING, 0.5, Some(Moderate)),
        (MISSING, 0.21, Some(Moderate)),
        (MISSING, 0.2, Some(Strong)),
        (("block_form", "checks"), 1.0, None),
        (("aposd_fn", "not_in_catalog"), 1.0, None),
    ] {
        let fired = scores(&[(head, probe, p)], &[]).signals();
        assert_eq!(fired.first().map(|s| s.band), expected, "{probe} at {p}");
    }
    let hidden = scores(&[(SMELL.0, SMELL.1, 1.0)], &[SMELL.1]).signals();
    assert!(hidden.is_empty());
}

/// Scores over every catalog head with random probabilities, hidden probes
/// and stray entries, checked against a direct reading of the catalog.
#[hegel::test]
fn signals_match_the_catalog_reading_of_each_probability(tc: TestCase) {
    let mut entries = Vec::new();
    let mut hidden = Vec::new();
    for head in HEADS {
        if !tc.draw(gs::booleans()) {
            continue;
        }
        for probe in head.probes {
            let p = tc.draw(
                gs::floats::<f32>()
                    .min_value(0.0)
                    .max_value(1.0)
                    .allow_nan(false),
            );
            entries.push((head.name, probe.id, p));
            if tc.draw(gs::booleans()) && tc.draw(gs::booleans()) {
                hidden.push(probe.id);
            }
        }
    }
    entries.push(("unknown_head", "s9_3_repeated_statement_sequences", 1.0));
    entries.push(("aposd_fn", "unknown_probe", 1.0));
    let fired = scores(&entries, &hidden).signals();

    let mut expected = BTreeSet::new();
    for (head, id, p) in &entries {
        let Some(review) = super::head(head)
            .and_then(|h| h.probe(id))
            .and_then(|p| p.review.as_ref())
        else {
            continue;
        };
        let present = match review.polarity {
            Polarity::Smell => *p,
            Polarity::MissingQuality => 1.0 - p,
        };
        if !hidden.contains(id) && present >= 0.5 {
            expected.insert((*head, *id));
        }
    }
    let actual: BTreeSet<_> = fired.iter().map(|s| (s.head, s.probe)).collect();
    assert_eq!(actual, expected);
    assert_eq!(actual.len(), fired.len(), "a probe fired twice");
    for signal in &fired {
        assert_eq!(
            signal.band == ConfidenceBand::Strong,
            signal.confidence >= 0.8
        );
    }
    assert!(fired
        .windows(2)
        .all(|pair| pair[0].confidence >= pair[1].confidence));
}

/// Every importance label the head emits has a weight, so renaming one
/// cannot silently zero a hunk's importance.
#[test]
fn every_importance_label_has_a_weight() {
    let labels: BTreeSet<&str> = descriptors::IMPORTANCE
        .iter()
        .map(|probe| probe.id)
        .collect();
    let weighted: BTreeSet<&str> = descriptors::IMPORTANCE_WEIGHTS
        .iter()
        .map(|(label, _)| *label)
        .collect();

    assert_eq!(weighted, labels);
}

/// Expected importance is the weighted sum of the importance head's
/// probabilities, and absent when that head did not read the unit.
#[hegel::test]
fn hunk_importance_weighs_each_label_by_its_probability(tc: TestCase) {
    let tenths = |tc: &TestCase| f32::from(tc.draw(gs::integers::<u8>().max_value(10))) / 10.0;
    let (low, medium, high) = (tenths(&tc), tenths(&tc), tenths(&tc));
    let scores = |heads: IndexMap<String, IndexMap<String, f32>>| Scores {
        gguf_sha256: String::new(),
        heads,
        ui_hidden_probes: vec![],
    };
    let read = scores(IndexMap::from([(
        "hunk_importance".to_owned(),
        IndexMap::from([
            ("low".to_owned(), low),
            ("medium".to_owned(), medium),
            ("high".to_owned(), high),
        ]),
    )]));

    let importance = read.hunk_importance().unwrap();

    assert!((importance - (0.5 * medium + high)).abs() < 1e-6);
    assert_eq!(scores(IndexMap::new()).hunk_importance(), None);
}
