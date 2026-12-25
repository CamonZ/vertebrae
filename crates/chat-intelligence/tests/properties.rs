//! Hegel property tests for classification cache bounding, deduplication, and
//! idempotency.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use vertebrae_chat_intelligence::tool_activity::{
    classifier_fingerprint, classify_durable, digest, merge_classifications, Classification,
    DecisionCache,
};
use vertebrae_sacrum_client::VertebraeConfigFile;

#[hegel::test]
fn decision_cache_never_exceeds_capacity_and_deduplicates_keys(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let capacity = tc.draw(gs::integers::<usize>().min_value(0).max_value(16));
    let ops = tc.draw(gs::integers::<usize>().min_value(1).max_value(64));
    let mut cache = DecisionCache::new(capacity);
    let base = Instant::now();

    for step in 0..ops {
        let settings = tc.draw(gs::integers::<u64>().min_value(0).max_value(3));
        let key_id = tc.draw(gs::integers::<u8>().min_value(0).max_value(12));
        let source = format!("cmd-{key_id}");
        let label = format!("label-{}", step % 4);
        let now = base + Duration::from_secs(step as u64);
        let ttl = Duration::from_secs(tc.draw(gs::integers::<u64>().min_value(1).max_value(10)));

        cache.insert((settings, source.clone()), vec![label.clone()], now, ttl);
        assert!(
            cache.len() <= capacity,
            "cache length {} exceeded capacity {}",
            cache.len(),
            capacity
        );

        if capacity > 0 {
            assert_eq!(cache.get(settings, &source, now), Some(vec![label]));
        } else {
            assert_eq!(cache.get(settings, &source, now), None);
        }
    }

    // Advancing past max TTL clears all entries on prune.
    let far_future = base + Duration::from_secs((ops as u64) + 100);
    cache.prune_expired(far_future);
    assert!(cache.is_empty());
}

#[hegel::test]
fn merge_classifications_deduplicates_bounds_and_is_idempotent(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let max_entries = tc.draw(gs::integers::<usize>().min_value(1).max_value(16));
    let existing_count = tc.draw(gs::integers::<usize>().min_value(0).max_value(20));
    let add_count = tc.draw(gs::integers::<usize>().min_value(0).max_value(20));

    let make_entry = |id: u8, tag: &str| {
        let hash = digest(format!("tool-{id}").as_bytes());
        Classification {
            tool_id: hash.clone(),
            input_hash: hash,
            classifier_fingerprint: "fp-v1".to_owned(),
            labels: vec![format!("{tag}-{id}")],
        }
    };

    let existing: Vec<Classification> = (0..existing_count)
        .map(|_| {
            let id = tc.draw(gs::integers::<u8>().min_value(0).max_value(10));
            make_entry(id, "old")
        })
        .collect();
    let additions: Vec<Classification> = (0..add_count)
        .map(|_| {
            let id = tc.draw(gs::integers::<u8>().min_value(0).max_value(10));
            make_entry(id, "new")
        })
        .collect();

    let merged = merge_classifications(&existing, additions.clone(), max_entries);

    // Bounded by max_entries.
    assert!(merged.len() <= max_entries);

    // Strictly deduplicated by tool_id.
    let unique_ids: BTreeSet<&str> = merged.iter().map(|c| c.tool_id.as_str()).collect();
    assert_eq!(unique_ids.len(), merged.len());

    // Idempotent: re-applying the exact same additions yields an identical vector.
    let reapplied = merge_classifications(&merged, additions, max_entries);
    assert_eq!(reapplied, merged);
}

#[hegel::test]
fn durable_classification_is_idempotent_with_duplicate_commands_in_batch(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(16));
    let ids: Vec<u8> = (0..count)
        .map(|_| tc.draw(gs::integers::<u8>().min_value(0).max_value(5)))
        .collect();
    let sources: Vec<String> = ids.iter().map(|id| format!("dup-cmd-{id}")).collect();

    let mut config = VertebraeConfigFile::default();
    config.decision_model.enabled = true;
    let fp = classifier_fingerprint(&config).unwrap();

    // Persist deduplicated entries for all unique IDs.
    let mut persisted = Vec::new();
    let mut seen = BTreeSet::new();
    for &id in &ids {
        if seen.insert(id) {
            let source = format!("dup-cmd-{id}");
            let hash = digest(source.as_bytes());
            persisted.push(Classification {
                tool_id: hash.clone(),
                input_hash: hash,
                classifier_fingerprint: fp.clone(),
                labels: if id % 2 == 0 {
                    vec!["checks".into()]
                } else {
                    vec![]
                },
            });
        }
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let (first_out, first_additions) = rt
        .block_on(classify_durable(
            config.clone(),
            sources.clone(),
            persisted.clone(),
        ))
        .unwrap();
    let (second_out, second_additions) = rt
        .block_on(classify_durable(config, sources, persisted))
        .unwrap();

    assert_eq!(first_out, second_out);
    assert!(first_additions.is_empty());
    assert!(second_additions.is_empty());
    assert_eq!(first_out.len(), count);
}
