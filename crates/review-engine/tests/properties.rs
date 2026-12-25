//! Hegel property tests for review-story hunk partitioning, composition,
//! and pure line-anchor remapping.

use std::collections::{BTreeSet, HashSet};

use hegel::generators as gs;
use vertebrae_review_engine::anchor_math::{remap_range, AnchorRange, RemapOutcome};
use vertebrae_review_engine::review_anchors::{LineMap, ReviewLineRange};
use vertebrae_review_engine::review_story::parts::{
    joined, partition, plan, ComposedChapter, Limits,
};
use vertebrae_review_engine::review_story::{DraftChapter, DraftRef};

const SAMPLE_PATHS: [&str; 8] = [
    "README.md",
    "Cargo.toml",
    "src/lib.rs",
    "src/main.rs",
    "src/api/client.rs",
    "src/api/server.rs",
    "src/api/tls/cert.rs",
    "tests/integration.rs",
];

/// Every diff hunk `0..count` is placed in exactly one part by `partition`:
/// no drops, no duplicates, no empty parts, and every part obeys the bounds.
#[hegel::test(test_cases = 250)]
fn partition_places_every_hunk_exactly_once_without_drops_or_duplicates(tc: hegel::TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(60));
    let paths: Vec<&str> = (0..count)
        .map(|_| tc.draw(gs::sampled_from(&SAMPLE_PATHS[..])))
        .collect();
    let max_hunks = tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
    let max_bytes = tc.draw(gs::integers::<usize>().min_value(16).max_value(200));
    let sizes: Vec<usize> = (0..count)
        .map(|_| tc.draw(gs::integers::<usize>().min_value(1).max_value(max_bytes)))
        .collect();

    let parts = partition(&paths, &sizes, max_hunks, max_bytes);

    let mut seen = BTreeSet::new();
    let mut total = 0usize;
    for part in &parts {
        assert!(!part.is_empty(), "partition produced an empty part");
        assert!(
            part.len() <= max_hunks,
            "part length {} exceeded max_hunks {}",
            part.len(),
            max_hunks
        );
        let bytes: usize = part.iter().map(|&idx| sizes[idx]).sum();
        assert!(
            bytes <= max_bytes,
            "part bytes {bytes} exceeded max_bytes {max_bytes}"
        );
        for &idx in part {
            assert!(idx < count, "hunk index {idx} out of bounds {count}");
            assert!(seen.insert(idx), "duplicate hunk index {idx}");
            total += 1;
        }
    }
    assert_eq!(total, count, "hunk count mismatch");
    assert_eq!(seen.len(), count, "missing hunks");
}

/// `plan` produces a valid exact partition whenever inputs satisfy the limits,
/// and rejects empty or oversized inputs cleanly.
#[hegel::test(test_cases = 200)]
fn plan_places_every_hunk_exactly_once_across_single_and_multi_part_pr(tc: hegel::TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(50));
    let paths: Vec<&str> = (0..count)
        .map(|_| tc.draw(gs::sampled_from(&SAMPLE_PATHS[..])))
        .collect();
    let preamble = tc.draw(gs::integers::<usize>().min_value(0).max_value(40));
    let part_hunks = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
    let part_bytes = tc.draw(gs::integers::<usize>().min_value(60).max_value(300));
    let budget = part_bytes.saturating_sub(preamble);
    let sizes: Vec<usize> = (0..count)
        .map(|_| {
            tc.draw(
                gs::integers::<usize>()
                    .min_value(1)
                    .max_value(budget.max(1)),
            )
        })
        .collect();
    let limits = Limits {
        prompt_bytes: part_bytes + 50,
        part_hunks,
        part_bytes,
        most_hunks: 100,
        concurrency: 4,
    };

    let parts = plan(&paths, &sizes, preamble, &limits).expect("valid inputs must plan");
    let flat: Vec<usize> = parts.iter().flatten().copied().collect();
    let unique: HashSet<usize> = flat.iter().copied().collect();

    assert_eq!(flat.len(), count, "no drops or duplicates");
    assert_eq!(unique.len(), count, "every hunk unique");
    for idx in 0..count {
        assert!(unique.contains(&idx), "hunk {idx} was dropped");
    }
    for part in &parts {
        assert!(!part.is_empty());
        let bytes: usize = part.iter().map(|&idx| sizes[idx]).sum();
        assert!(bytes <= budget);
    }
}

/// `joined` preserves every section's hunk refs exactly once regardless of
/// whether the composer duplicates, omits, or invents section IDs.
#[hegel::test(test_cases = 150)]
fn joined_preserves_every_section_hunk_exactly_once(tc: hegel::TestCase) {
    let section_count = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
    let mut sections = Vec::with_capacity(section_count);
    let mut expected_hunks = Vec::new();
    for s in 0..section_count {
        let id = format!("s{}", s + 1);
        let hunks_in_section = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let refs: Vec<DraftRef> = (0..hunks_in_section)
            .map(|h| {
                let hunk_id = format!("h_{s}_{h}");
                expected_hunks.push(hunk_id.clone());
                DraftRef {
                    hunk: hunk_id,
                    why: "reason".into(),
                }
            })
            .collect();
        sections.push((
            id,
            DraftChapter {
                title: format!("Section {s}"),
                summary: "summary".into(),
                refs,
            },
        ));
    }

    let chapter_count = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
    let mut composed = Vec::with_capacity(chapter_count);
    for c in 0..chapter_count {
        let pick_count = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
        let mut picked = Vec::with_capacity(pick_count);
        for _ in 0..pick_count {
            let pick = tc.draw(
                gs::integers::<usize>()
                    .min_value(0)
                    .max_value(section_count + 2),
            );
            picked.push(format!("s{}", pick + 1));
        }
        composed.push(ComposedChapter {
            title: format!("Chapter {c}"),
            summary: "sum".into(),
            sections: picked,
        });
    }

    let result = joined(composed, sections);
    let mut actual: Vec<String> = result
        .into_iter()
        .flat_map(|ch| ch.refs.into_iter().map(|r| r.hunk))
        .collect();
    actual.sort();
    expected_hunks.sort();
    assert_eq!(actual, expected_hunks);
}

/// Pure `anchor_math::remap_range` preserves valid 1-indexed bounds, span length,
/// and agrees with `LineMap::map` over arbitrary line edits.
#[hegel::test(test_cases = 150)]
fn anchor_math_agrees_with_line_map_and_preserves_bounds(tc: hegel::TestCase) {
    let orig_len = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));
    let mut orig_lines: Vec<String> = (1..=orig_len).map(|i| format!("line-{i}\n")).collect();
    let original: String = orig_lines.concat();

    // Apply 1..=3 random edits to build `current`.
    let edits = tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
    for e in 0..edits {
        let pos = tc.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value(orig_lines.len()),
        );
        let del = tc.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value((orig_lines.len() - pos).min(3)),
        );
        let ins = tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
        let new_lines: Vec<String> = (0..ins).map(|k| format!("ins-{e}-{k}\n")).collect();
        orig_lines.splice(pos..pos + del, new_lines);
    }
    let current: String = orig_lines.concat();

    let start = tc.draw(
        gs::integers::<u32>()
            .min_value(1)
            .max_value(orig_len as u32),
    );
    let end = tc.draw(
        gs::integers::<u32>()
            .min_value(start)
            .max_value(orig_len as u32),
    );
    let range = ReviewLineRange {
        start_line: start,
        line: end,
    };

    let map = LineMap::new(original.as_bytes(), current.as_bytes()).expect("line map");
    let pure = remap_range(AnchorRange::from(range), map.hunks());
    let git_mapped = map.map(range).expect("map");

    match (pure, git_mapped) {
        (RemapOutcome::Mapped { start_line, line }, Some(mapped)) => {
            assert!(start_line >= 1 && start_line <= line);
            assert_eq!(line - start_line, end - start);
            assert_eq!(mapped, ReviewLineRange { start_line, line });
        }
        (RemapOutcome::Outdated, None) => {}
        (_, other_git) => {
            panic!("pure remap disagreed with git_mapped={other_git:?}")
        }
    }
}
