//! The Rust walk cuts the same steps `walkSteps.ts` cut before new-file
//! pieces moved here: same IDs, pieces, new-side lines, piece patches and
//! fingerprints, over the shared walk fixtures (`golden.json` was captured
//! from the TS walk; `walkSteps.golden.test.ts` keeps the TS side on it).
use std::{fs, path::Path};

mod support;
use serde_json::{json, Value};
use vertebrae_worktree_changes::{
    comparison::{load_comparison, ComparisonEndpoint, ComparisonRequest},
    walk,
};

fn golden() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/walk/golden.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn rust_walk_matches_the_captured_typescript_walk() {
    let walked: Vec<Value> = support::repos::comparisons()
        .iter()
        .map(|fixture| {
            let changes = load_comparison(
                fixture.dir.path(),
                ComparisonRequest {
                    base: Some(ComparisonEndpoint::Ref(fixture.base.into())),
                    target: if fixture.working_tree {
                        ComparisonEndpoint::WorkingTree
                    } else {
                        ComparisonEndpoint::Head
                    },
                    merge_base: false,
                },
            )
            .unwrap();
            let steps: Vec<Value> = changes
                .files
                .iter()
                .flat_map(|change| {
                    walk::steps(change)
                        .into_iter()
                        .map(move |step| (change, step))
                })
                .map(|(change, step)| {
                    let (piece, patch) = match &step.kind {
                        walk::StepKind::Piece {
                            index,
                            count,
                            patch,
                            ..
                        } => (json!({"index": index, "count": count}), json!(patch)),
                        _ => (Value::Null, Value::Null),
                    };
                    json!({
                        "id": step.id,
                        "path": change.path,
                        "piece": piece,
                        "lines": step.new_lines(),
                        "patch": patch,
                        "fingerprint": step.fingerprint,
                    })
                })
                .collect();
            json!({"name": fixture.name, "steps": steps})
        })
        .collect();
    assert_eq!(Value::Array(walked), golden());
}
