//! Writes the walk fixtures: synthetic comparisons loaded the way Changes
//! loads them, with the pieces the backend cuts each new file in.
//! `walkSteps.ts` walks them; both walks are checked against the golden
//! steps captured from `walkSteps.ts` before the cut moved to Rust (see
//! `walk_golden.rs`). Regenerate with
//! `cargo test -p vertebrae-worktree-changes --test walk_fixtures -- --ignored`.
use std::{fs, path::Path};

mod support;
use vertebrae_worktree_changes::{
    comparison::{load_comparison, ComparisonEndpoint, ComparisonRequest},
    walk,
};

fn snapshot(name: &str, root: &Path, request: ComparisonRequest) -> serde_json::Value {
    let changes = load_comparison(root, request).unwrap();
    // The pieces `walkPieces` hands the walk for each new file.
    let pieces: serde_json::Map<_, _> = changes
        .files
        .iter()
        .filter(|f| f.marker.is_none())
        .filter_map(|f| {
            Some((
                f.path.clone(),
                serde_json::json!(walk::pieces(&f.path, &f.patch)?),
            ))
        })
        .collect();
    serde_json::json!({
        "name": name,
        "files": changes.files,
        "pieces": pieces,
    })
}

fn load(fixture: &support::repos::Fixture) -> serde_json::Value {
    snapshot(
        fixture.name,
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
}

#[test]
#[ignore = "regenerates tests/fixtures/walk/comparisons.json"]
fn write_walk_fixtures() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/walk/comparisons.json");
    let json = serde_json::to_string_pretty(
        &support::repos::comparisons()
            .iter()
            .map(load)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    fs::write(path, json + "\n").unwrap();
}
