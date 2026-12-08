use super::*;
use hegel::{generators as gs, TestCase};
use serde_json::Value;

fn scores(heads: Value) -> Value {
    json!({"heads": heads, "gguf_sha256": "model", "ui_hidden_probes": ["s10_7_duplicate_handlers"]})
}

fn unit(path: &str, kind: &str, lines: (u32, u32), hunk: Option<&str>, heads: Value) -> Value {
    let mut unit = json!({"path": path, "kind": kind, "lines": {"start": lines.0, "end": lines.1},
           "key": format!("{path}{kind}{}", lines.0), "scores": scores(heads)});
    if let Some(hunk) = hunk {
        unit["hunk"] = json!(hunk);
    }
    unit
}

fn document(units: Vec<Value>) -> Document {
    serde_json::from_value(
        json!({"version": VERSION, "model": pinned::version(), "target": "commit",
        "head": "h", "base": "b", "worktree": "/w", "units": units}),
    )
    .unwrap()
}

/// Hints name the hunk's likeliest purpose, then the signals its file's
/// file and diff units fire: a smell when likely, a missing quality when
/// unlikely; never another file's, and nothing for an unknown hunk.
#[hegel::test]
fn hints_belong_to_the_hunk_and_its_file(tc: TestCase) {
    let prob = f32::from(tc.draw(gs::integers::<u8>().min_value(0).max_value(10))) / 10.0;
    let probes = json!({"aposd_file": {"s5_2_shared_global_state": prob,
        "s4_4_interface_small_relative_to_functionality": prob, "s10_7_duplicate_handlers": 1.0}});
    let document = document(vec![
        unit(
            "p",
            "hunk",
            (1, 2),
            Some("p#1:1"),
            json!({"hunk_doing": {"plumbing": 0.9, "logic": 0.1}}),
        ),
        unit("p", "file", (1, 10), None, probes.clone()),
        unit(
            "q",
            "diff",
            (1, 10),
            None,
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
    let function = |lines, heads| unit("p", "function", lines, None, heads);
    let document = document(vec![
        unit("p", "hunk", (10, 12), Some("id"), json!({})),
        function(
            (1, 9),
            json!({"test_case_quality": {"tc_vacuous_assertion": 1}}),
        ),
        function(
            (13, 20),
            json!({"test_case_quality": {"tc_swallows_errors_in_test": 1}}),
        ),
        function(
            (1, 10),
            json!({"aposd_fn": {"s2_4_long_function_grown_over_time": 1, "s6_8_many_edge_case_branches": 1}}),
        ),
        function(
            (12, 18),
            json!({"aposd_fn": {"s6_8_null_checks_for_absent_state": 1, "s9_3_repeated_statement_sequences": 1,
            "s9_7_method_does_unrelated_tasks": 1, "s10_1_verbose_try_blocks_obscure_logic": 1,
            "s18_2_generic_container_for_structured_data": 1}}),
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

/// Scores name a PR only when read from its committed head: a working-tree
/// run over the PR's base and head never passes for the published PR, and
/// a PR run passes only for that PR, base and head.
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
    // The artifact round-trips what it scored.
    let stored: Scored = serde_json::from_value(serde_json::to_value(&scored).unwrap()).unwrap();
    assert_eq!(stored, scored);
}
