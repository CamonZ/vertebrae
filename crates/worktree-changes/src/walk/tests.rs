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
        content: None,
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

fn change(path: &str, status: crate::patch::FileStatus, patch: String) -> WorktreeChange {
    WorktreeChange {
        path: path.into(),
        old_path: None,
        status,
        patch,
        totals: Default::default(),
        marker: None,
        content: None,
    }
}

/// A line of any text, Unicode included; newlines would end the row.
fn line_text(tc: &TestCase) -> String {
    tc.draw(gs::text().max_size(12)).replace(['\n', '\r'], " ")
}

/// What `walkSteps.ts` hashes: the path, then each changed line signed.
fn model_fingerprint<'a>(
    path: &str,
    changed: impl IntoIterator<Item = &'a (char, String)>,
) -> String {
    let lines = changed
        .into_iter()
        .filter(|(sign, _)| *sign != ' ')
        .map(|(sign, text)| format!("\n{sign}{text}"));

    fnv1a64(
        &std::iter::once(path.to_owned())
            .chain(lines)
            .collect::<String>(),
    )
}

/// Every hunk of a generated modified file is fingerprinted by its path
/// and changed rows alone, whatever context surrounds them.
#[hegel::test]
fn a_hunk_is_fingerprinted_by_its_changed_rows(tc: TestCase) {
    let path = "src/ünï/lib.rs";
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));

    let hunks: Vec<Vec<(char, String)>> = (0..count)
        .map(|_| {
            let rows = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));

            (0..rows)
                .map(|_| {
                    (
                        tc.draw(gs::sampled_from(vec![' ', '+', '-'])),
                        line_text(&tc),
                    )
                })
                .collect()
        })
        .collect();

    let mut patch = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
    let mut start = 1;

    for rows in &hunks {
        let old = rows.iter().filter(|(sign, _)| *sign != '+').count();
        let new = rows.iter().filter(|(sign, _)| *sign != '-').count();

        patch.push_str(&format!(
            "@@ -{start},{old} +{start},{new} @@ fn context()\n"
        ));
        for (sign, text) in rows {
            patch.push_str(&format!("{sign}{text}\n"));
        }

        start += old.max(new) + 10;
    }

    let steps = steps_with(
        &change(path, crate::patch::FileStatus::Modified, patch),
        None,
    );

    let fingerprints: Vec<String> = steps.into_iter().map(|step| step.fingerprint).collect();
    let expected: Vec<String> = hunks
        .iter()
        .map(|rows| model_fingerprint(path, rows))
        .collect();

    assert_eq!(fingerprints, expected);
}

/// A new file's pieces are fingerprinted by the lines each one adds.
#[hegel::test]
fn a_piece_is_fingerprinted_by_its_added_lines(tc: TestCase) {
    let path = "new/🦀.rs";
    let lines: Vec<(char, String)> = (0..tc
        .draw(gs::integers::<usize>().min_value(1).max_value(12)))
        .map(|_| ('+', line_text(&tc)))
        .collect();

    let mut starts = tc.draw(
        gs::vecs(
            gs::integers::<usize>()
                .min_value(2)
                .max_value(lines.len().max(2)),
        )
        .max_size(4),
    );
    starts.push(1);
    starts.retain(|&start| start <= lines.len());
    starts.sort_unstable();
    starts.dedup();

    let pieces: Vec<LineSpan> = starts
        .iter()
        .enumerate()
        .map(|(i, &start)| LineSpan {
            start: start as u32,
            end: starts.get(i + 1).map_or(lines.len(), |next| next - 1) as u32,
        })
        .collect();

    let mut patch = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    );
    for (sign, text) in &lines {
        patch.push_str(&format!("{sign}{text}\n"));
    }

    let steps = steps_with(
        &change(path, crate::patch::FileStatus::Added, patch),
        Some(&pieces),
    );

    let fingerprints: Vec<String> = steps.into_iter().map(|step| step.fingerprint).collect();
    let expected: Vec<String> = pieces
        .iter()
        .map(|piece| model_fingerprint(path, &lines[piece.start as usize - 1..piece.end as usize]))
        .collect();

    assert_eq!(fingerprints, expected);
}

#[test]
fn a_whole_file_step_hashes_its_path_status_and_patch() {
    let patch = "diff --git a/logo.png b/logo.png\nBinary files differ\n";
    let steps = steps_with(
        &change("logo.png", crate::patch::FileStatus::Modified, patch.into()),
        None,
    );

    assert_eq!(steps.len(), 1);
    assert_eq!(
        steps[0].fingerprint,
        fnv1a64(&format!("logo.png\nmodified\n{patch}"))
    );
}

#[test]
fn a_named_whole_file_is_the_guis_step() {
    let mut file = change(
        "logo.png",
        crate::patch::FileStatus::Modified,
        String::new(),
    );
    file.marker = Some(crate::git::MarkerReason::Binary);
    let fingerprint = |file: &WorktreeChange| steps_with(file, None).remove(0).fingerprint;

    // The same two values as "a whole file's step follows what its contents
    // are named" in the GUI's walkSteps.property.test.ts.
    assert_eq!(fingerprint(&file), "b2c915b17eed8ffe");
    file.content = Some("aa..bb".into());
    assert_eq!(fingerprint(&file), "b23cfa544fd2c252");
}
