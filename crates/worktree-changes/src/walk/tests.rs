use super::*;
use hegel::{generators as gs, TestCase};

/// A new file's patch of `lines` lines, as git writes it.
fn new_file(lines: u32) -> String {
    let mut patch = format!(
        "diff --git a/n.rs b/n.rs\nnew file mode 100644\n--- /dev/null\n+++ b/n.rs\n@@ -0,0 +1,{lines} @@\n"
    );
    for line in 1..=lines {
        patch.push_str(&format!("+line {line}\n"));
    }
    patch
}

/// Pieces cut from any blocks cover the new file from line 1 to its end,
/// in order, without gaps or overlap; only the first block may start past
/// the end, and none other survives that does.
#[hegel::test]
fn pieces_tile_a_new_file(tc: TestCase) {
    let lines = tc.draw(gs::integers::<u32>().min_value(1).max_value(80));
    let mut starts =
        tc.draw(gs::vecs(gs::integers::<u32>().min_value(1).max_value(100)).max_size(12));
    starts.sort();
    starts.dedup();
    let blocks: Vec<LineSpan> = starts
        .iter()
        .map(|&start| LineSpan { start, end: start })
        .collect();
    let patch = new_file(lines);
    let hunk = created(&patch).expect("a new file's patch creates it");
    let Some(pieces) = cut(&hunk, blocks.clone()) else {
        assert!(blocks.is_empty());
        return;
    };
    assert_eq!(pieces[0].start, 1);
    assert_eq!(pieces.last().unwrap().end, lines);
    for pair in pieces.windows(2) {
        assert_eq!(pair[1].start, pair[0].end + 1);
        assert!(pair[0].start <= pair[0].end);
    }
    let kept = 1 + starts
        .iter()
        .skip(1)
        .filter(|&&start| start <= lines)
        .count();
    assert_eq!(pieces.len(), kept);
}

#[test]
fn a_piece_patch_keeps_the_missing_final_newline() {
    let patch = "diff --git a/n.py b/n.py\n--- /dev/null\n+++ b/n.py\n@@ -0,0 +1,2 @@\n+a\n+b\n\\ No newline at end of file\n";
    let hunk = created(patch).unwrap();
    assert_eq!(source(&hunk), "a\nb");
    let change = WorktreeChange {
        path: "n.py".into(),
        old_path: None,
        status: crate::patch::FileStatus::Added,
        patch: patch.into(),
        totals: Default::default(),
        marker: None,
    };
    let steps = steps_with(
        &change,
        Some(&[LineSpan { start: 1, end: 1 }, LineSpan { start: 2, end: 2 }]),
    );
    let ids: Vec<_> = steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["n.py#1:1", "n.py#2:1"]);
    let StepKind::Piece {
        index,
        count,
        hunk,
        patch,
        ..
    } = &steps[1].kind
    else {
        panic!("a new file walks in pieces: {:?}", steps[1]);
    };
    assert_eq!((*index, *count), (2, 2));
    assert_eq!(
        patch,
        "diff --git a/n.py b/n.py\n--- /dev/null\n+++ b/n.py\n@@ -0,0 +2,1 @@\n+b\n\\ No newline at end of file\n"
    );
    assert!(hunk.starts_with("@@ -0,0 +2,1 @@"));
}
