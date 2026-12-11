use super::*;
use hegel::{generators as gs, TestCase};
use serde_json::Value;

fn scores_value(heads: Value) -> Scores {
    serde_json::from_value(json!({
        "heads": heads,
        "gguf_sha256": "model",
        "ui_hidden_probes": ["s10_7_duplicate_handlers"]
    }))
    .unwrap()
}

fn pr_document(entries: Vec<(&str, UnitScope, (u32, u32), Value)>) -> Document {
    let mut units = BTreeMap::new();
    let mut refs = Vec::new();

    for (index, (path, scope, (start, end), heads)) in entries.into_iter().enumerate() {
        let key = format!("k-{index}");
        units.insert(key.clone(), scores_value(heads));
        refs.push(UnitRef {
            path: path.to_owned(),
            scope,
            lines: LineSpan { start, end },
            key,
        });
    }

    Document {
        version: VERSION,
        model: pinned::version().to_owned(),
        units,
        pull_request: Some(PullRequestScores {
            pr: PullRequest {
                owner: "o".into(),
                repo: "r".into(),
                number: 1,
            },
            base: "b".into(),
            head: "h".into(),
            units: refs,
        }),
    }
}

#[hegel::test]
fn hints_belong_to_the_hunk_and_its_file(tc: TestCase) {
    let prob = f32::from(tc.draw(gs::integers::<u8>().min_value(0).max_value(10))) / 10.0;
    let probes = json!({
        "aposd_file": {
            "s5_2_shared_global_state": prob,
            "s4_4_interface_small_relative_to_functionality": prob,
            "s10_7_duplicate_handlers": 1.0
        }
    });

    let document = pr_document(vec![
        (
            "p",
            UnitScope::Hunk { id: "p#1:1".into() },
            (1, 2),
            json!({"hunk_doing": {"plumbing": 0.9, "logic": 0.1}}),
        ),
        ("p", UnitScope::File, (1, 10), probes),
        (
            "q",
            UnitScope::Diff,
            (1, 10),
            json!({"aposd_file": {"s9_7_method_does_unrelated_tasks": 1.0}}),
        ),
    ]);

    assert_eq!(document.hints("p", "missing"), None);
    assert_eq!(document.hints("q", "p#1:1"), None);

    let mut expected = vec!["hunk_doing=plumbing"];
    if prob <= 0.5 {
        expected.push("s4_4_interface_small_relative_to_functionality");
    }
    if prob >= 0.5 {
        expected.push("s5_2_shared_global_state");
    }
    assert_eq!(document.hints("p", "p#1:1"), Some(expected.join(", ")));
}

#[test]
fn function_probes_require_overlap_and_are_capped_after_filtering() {
    let document = pr_document(vec![
        (
            "p",
            UnitScope::Hunk { id: "id".into() },
            (10, 12),
            json!({}),
        ),
        (
            "p",
            UnitScope::Function,
            (1, 9),
            json!({"test_case_quality": {"tc_vacuous_assertion": 1}}),
        ),
        (
            "p",
            UnitScope::Function,
            (13, 20),
            json!({"test_case_quality": {"tc_swallows_errors_in_test": 1}}),
        ),
        (
            "p",
            UnitScope::Function,
            (1, 10),
            json!({"aposd_fn": {"s2_4_long_function_grown_over_time": 1, "s6_8_many_edge_case_branches": 1}}),
        ),
        (
            "p",
            UnitScope::Function,
            (12, 18),
            json!({
                "aposd_fn": {
                    "s6_8_null_checks_for_absent_state": 1,
                    "s9_3_repeated_statement_sequences": 1,
                    "s9_7_method_does_unrelated_tasks": 1,
                    "s10_1_verbose_try_blocks_obscure_logic": 1,
                    "s18_2_generic_container_for_structured_data": 1
                }
            }),
        ),
    ]);

    assert_eq!(
        document.hints("p", "id").as_deref(),
        Some(
            "s10_1_verbose_try_blocks_obscure_logic, s18_2_generic_container_for_structured_data, \
              s2_4_long_function_grown_over_time, s6_8_many_edge_case_branches, \
              s6_8_null_checks_for_absent_state, s9_3_repeated_statement_sequences"
        )
    );
}

#[test]
fn hints_among_a_working_tree_split_read_what_a_pr_snapshot_reads() {
    let document = pr_document(vec![
        (
            "p",
            UnitScope::Hunk { id: "p#1:1".into() },
            (1, 2),
            json!({"hunk_importance": {"high": 0.8, "low": 0.2}}),
        ),
        (
            "p",
            UnitScope::Diff,
            (1, 10),
            json!({"aposd_file": {"s5_2_shared_global_state": 1.0}}),
        ),
    ]);
    let units = document.pull_request.clone().unwrap().units;
    let working_tree = Document {
        pull_request: None,
        ..document.clone()
    };

    assert_eq!(working_tree.hints("p", "p#1:1"), None);
    assert_eq!(
        working_tree.hints_among(&units, "p", "p#1:1"),
        document.hints("p", "p#1:1")
    );
    assert_eq!(
        working_tree.hints_among(&units, "p", "p#1:1").as_deref(),
        Some("hunk_importance=high, s5_2_shared_global_state")
    );
    assert_eq!(working_tree.hints_among(&[], "p", "p#1:1"), None);
}

#[hegel::test]
fn only_a_committed_pr_run_is_that_pr(tc: TestCase) {
    let working_tree = tc.draw(gs::booleans());
    let named = tc.draw(gs::booleans());
    let pr = PullRequest {
        owner: "o".into(),
        repo: "r".into(),
        number: 7,
    };
    let comparison = ComparisonSnapshot {
        base_commit: "base".into(),
        selected_base_commit: "base".into(),
        target_commit: "head".into(),
        working_tree,
        merge_base: false,
    };

    let scored = Scored::new(&comparison, named.then(|| pr.clone()), "/w".into());
    let published = named && !working_tree;
    assert_eq!(scored.is_pull_request(&pr, "base", "head"), published);

    let other = PullRequest {
        number: 8,
        ..pr.clone()
    };
    assert!(!scored.is_pull_request(&other, "base", "head"));
    assert!(!scored.is_pull_request(&pr, "base", "other"));
    assert!(!scored.is_pull_request(&pr, "other", "head"));

    let expected = match (working_tree, named) {
        (true, _) => ScoredTarget::WorkingTree {
            head: "head".into(),
        },
        (false, true) => ScoredTarget::PullRequest {
            pr,
            head: "head".into(),
        },
        (false, false) => ScoredTarget::Commit {
            head: "head".into(),
        },
    };
    assert_eq!(scored.target, expected);

    let stored: Scored = serde_json::from_value(serde_json::to_value(&scored).unwrap()).unwrap();
    assert_eq!(stored, scored);
}
