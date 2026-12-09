//! The crate cuts and routes the units the GUI scored before the
//! extraction: same kinds, lines, hunk identities and `Job::key`s over the
//! shared walk fixtures. `units.json` was captured from the GUI's
//! `comparison_scoring::candidates` (with the walk's pieces) before it
//! moved here, using a ticket title for every hunk.
use std::{fs, path::Path};

mod support;
use serde_json::{json, Value};
use vertebrae_worktree_changes::{
    comparison::{load_comparison, ComparisonEndpoint, ComparisonRequest},
    units::{units, UnitScope},
};

#[test]
fn units_match_the_pre_extraction_capture() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/walk/units.json");
    let captured: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let title = captured["title"].as_str().unwrap();
    let mut cut = Vec::new();
    for fixture in support::repos::comparisons() {
        let root = fixture.dir.path();
        let changes = load_comparison(
            root,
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
        for change in changes.files.iter().filter(|f| f.marker.is_none()) {
            for unit in units(root, &changes.comparison, change, title).unwrap() {
                let key = unit.job.key();
                assert_eq!(key.len(), 64);
                assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
                let hunk = match &unit.scope {
                    UnitScope::Hunk { id } => Some(id.as_str()),
                    _ => None,
                };
                cut.push(json!({
                    "comparison": fixture.name,
                    "path": change.path,
                    "kind": serde_json::to_value(&unit.scope).unwrap()["kind"],
                    "line": unit.lines.start,
                    "end_line": unit.lines.end,
                    "hunk": hunk,
                }));
            }
        }
    }
    let expected: Vec<Value> = captured["units"]
        .as_array()
        .unwrap()
        .iter()
        .cloned()
        .map(|mut item| {
            item.as_object_mut().unwrap().remove("key");
            item
        })
        .collect();
    assert_eq!(cut, expected);
}
