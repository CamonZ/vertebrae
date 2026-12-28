use super::*;
use hegel::{generators as gs, TestCase};
use indexmap::IndexMap;
use vertebrae_code_scoring::catalog::{Polarity, BANDS, CATALOG};
use vertebrae_code_scoring::Scores;
use vertebrae_syntax::semantic::LineSpan;

const PATHS: [&str; 3] = ["src/a.rs", "src/b.ts", "web/c.ts"];
const HIDDEN: &str = "s10_7_duplicate_handlers";
const IMPORTANCE: &str = "hunk_importance";

/// Every (head, probe) the catalog names, descriptors included.
fn probes() -> Vec<(&'static str, &'static str)> {
    CATALOG
        .heads
        .iter()
        .flat_map(|head| head.probes.iter().map(move |probe| (head.name, probe.id)))
        .collect()
}

fn scope(kind: u8, line: u32) -> UnitScope {
    match kind {
        0 => UnitScope::Hunk {
            id: format!("p#{line}:{line}"),
        },
        1 => UnitScope::Diff,
        2 => UnitScope::Block,
        3 => UnitScope::Function,
        _ => UnitScope::File,
    }
}

fn draw_unit(tc: &TestCase, probes: &[(&'static str, &'static str)]) -> UnitScore {
    let path = tc.draw(gs::sampled_from(PATHS.to_vec()));
    let start = tc.draw(gs::integers::<u32>().min_value(1).max_value(30));
    let length = tc.draw(gs::integers::<u32>().min_value(0).max_value(10));
    let kind = tc.draw(gs::integers::<u8>().min_value(0).max_value(4));
    let mut heads: IndexMap<String, IndexMap<String, f32>> = IndexMap::new();

    for (head, probe) in tc.draw(gs::vecs(gs::sampled_from(probes.to_vec())).max_size(6)) {
        let probability = f32::from(tc.draw(gs::integers::<u8>().max_value(20))) / 20.0;
        heads
            .entry(head.into())
            .or_default()
            .insert(probe.into(), probability);
    }

    if kind == 0 {
        let high = f32::from(tc.draw(gs::integers::<u8>().max_value(10))) / 10.0;
        heads.insert(
            IMPORTANCE.to_owned(),
            [("high".into(), high), ("low".into(), 1.0 - high)].into(),
        );
    }

    UnitScore {
        path: path.into(),
        scope: scope(kind, start),
        lines: LineSpan {
            start,
            end: start + length,
        },
        name: String::new(),
        key: String::new(),
        scores: Scores {
            gguf_sha256: String::new(),
            heads,
            ui_hidden_probes: vec![HIDDEN.into()],
        },
    }
}

/// The findings an independent reading of the catalog expects: every
/// non-hidden review probe whose confidence (its probability for a smell,
/// the complement for a missing quality) reaches both the firing band and
/// `min_confidence`, on a kept path.
fn expected(
    units: &[UnitScore],
    min_confidence: f32,
    keep: impl Fn(&str) -> bool,
) -> Vec<(usize, String, String)> {
    let mut expected = Vec::new();

    for (index, unit) in units
        .iter()
        .enumerate()
        .filter(|(_, unit)| keep(&unit.path))
    {
        for (head_name, predictions) in &unit.scores.heads {
            let Some(head) = CATALOG.heads.iter().find(|head| head.name == head_name) else {
                continue;
            };

            for (id, probability) in predictions {
                let Some(review) = head
                    .probes
                    .iter()
                    .find(|probe| probe.id == id)
                    .and_then(|probe| probe.review.as_ref())
                else {
                    continue;
                };
                let confidence = match review.polarity {
                    Polarity::Smell => *probability,
                    Polarity::MissingQuality => 1.0 - probability,
                };

                if id != HIDDEN && confidence >= BANDS.fires_at && confidence >= min_confidence {
                    expected.push((index, head_name.clone(), id.clone()));
                }
            }
        }
    }

    expected.sort();
    expected
}

/// Findings are exactly the kept, unhidden review signals at or above the
/// threshold, each carrying its catalog review, ranked by band, then hunk
/// importance, then confidence.
#[hegel::test(test_cases = 200)]
fn findings_are_the_catalog_signals_above_the_threshold_in_rank_order(tc: TestCase) {
    let probes = probes();
    let count = tc.draw(gs::integers::<usize>().max_value(8));
    let units: Vec<UnitScore> = (0..count).map(|_| draw_unit(&tc, &probes)).collect();
    let min_confidence = f32::from(tc.draw(gs::integers::<u8>().max_value(10))) / 10.0;
    let prefix = tc.draw(gs::sampled_from(vec!["", "src/", "web/"]));
    let keep = |path: &str| path.starts_with(prefix);

    let found = findings(&units, min_confidence, keep);

    let mut actual: Vec<_> = found
        .iter()
        .map(|finding| {
            let index = units
                .iter()
                .position(|unit| std::ptr::eq(unit, finding.unit))
                .unwrap();
            (
                index,
                finding.signal.head.to_owned(),
                finding.signal.probe.to_owned(),
            )
        })
        .collect();
    actual.sort();
    assert_eq!(actual, expected(&units, min_confidence, keep));

    for finding in &found {
        assert_eq!(finding.probe.id, finding.signal.probe);
        assert!(std::ptr::eq(
            finding.review,
            finding.probe.review.as_ref().unwrap()
        ));
    }

    for pair in found.windows(2) {
        let rank = |finding: &Finding| {
            (
                finding.signal.band == ConfidenceBand::Strong,
                finding.importance,
                finding.signal.confidence,
            )
        };
        assert!(
            rank(&pair[0]) >= rank(&pair[1]),
            "{:?} before {:?}",
            rank(&pair[0]),
            rank(&pair[1])
        );
    }
}

/// Between equally strong signals, the one inside the more important hunk
/// ranks first, whatever its confidence; a unit overlapping no hunk counts
/// as unimportant.
#[test]
fn equally_strong_signals_rank_by_the_importance_of_the_hunk_they_overlap() {
    let unit =
        |path: &str, scope, lines: (u32, u32), heads: Vec<(&str, Vec<(&str, f32)>)>| UnitScore {
            path: path.into(),
            scope,
            lines: LineSpan {
                start: lines.0,
                end: lines.1,
            },
            name: String::new(),
            key: String::new(),
            scores: Scores {
                gguf_sha256: String::new(),
                heads: heads
                    .into_iter()
                    .map(|(head, probes)| {
                        (
                            head.into(),
                            probes.into_iter().map(|(id, p)| (id.into(), p)).collect(),
                        )
                    })
                    .collect(),
                ui_hidden_probes: vec![],
            },
        };
    let hunk = |line: u32, high: f32| {
        unit(
            "p",
            scope(0, line),
            (line, line + 2),
            vec![(IMPORTANCE, vec![("high", high), ("low", 1.0 - high)])],
        )
    };
    let function = |lines, probability| {
        unit(
            "p",
            UnitScope::Function,
            lines,
            vec![(
                "aposd_fn",
                vec![("s9_7_method_does_unrelated_tasks", probability)],
            )],
        )
    };
    let units = vec![
        hunk(1, 0.1),
        hunk(20, 0.9),
        function((1, 5), 0.95),
        function((19, 25), 0.85),
        function((40, 45), 0.99),
    ];

    let ranked: Vec<_> = findings(&units, 0.0, |_| true)
        .iter()
        .map(|finding| (finding.unit.lines.start, finding.importance))
        .collect();

    assert_eq!(ranked, vec![(19, 0.9), (1, 0.1), (40, 0.0)]);
}

/// Every finding has a key of its own, which moving all the code down does
/// not change, nor does leaving some of them out.
#[hegel::test(test_cases = 200)]
fn keys_are_unique_and_hold_when_code_moves(tc: TestCase) {
    let probes = probes();
    let count = tc.draw(gs::integers::<usize>().max_value(8));
    let mut units: Vec<UnitScore> = (0..count)
        .map(|_| UnitScore {
            name: tc
                .draw(gs::sampled_from(vec!["", "f", "f#2", "S > f"]))
                .into(),
            ..draw_unit(&tc, &probes)
        })
        .collect();
    let keys = |units: &[UnitScore], min_confidence, prefix: &str| -> Vec<String> {
        findings(units, min_confidence, |path| path.starts_with(prefix))
            .into_iter()
            .map(|finding| finding.key)
            .collect()
    };

    let all = keys(&units, 0.0, "");
    let distinct: HashSet<&String> = all.iter().collect();
    assert_eq!(distinct.len(), all.len(), "{all:?}");
    let some = keys(&units, 0.8, "src/");
    assert!(some.iter().all(|key| all.contains(key)));

    for unit in &mut units {
        unit.lines.start += 40;
        unit.lines.end += 40;
    }
    assert_eq!(keys(&units, 0.0, ""), all);
}
