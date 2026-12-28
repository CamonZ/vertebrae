use hegel::generators as gs;
use serde_json::json;

use super::*;
use crate::review_story::diagrams::{BeatChapter, PartCode, Shown};
use crate::review_story::{DraftChapter, DraftRef};

/// `content` of `scope` in `path`; lines are not part of what it is.
fn chunk(path: &str, scope: &str, content: u32) -> ChangeChunk {
    ChangeChunk {
        path: path.into(),
        fingerprint: format!("{path}:{content}"),
        scope: scope.into(),
        lines: None,
    }
}

fn draft(chapters: &[&[(&str, &str)]]) -> ReviewStoryDraft {
    let chapter = |(at, refs): (usize, &&[(&str, &str)])| DraftChapter {
        title: format!("Chapter {at}"),
        summary: String::new(),
        refs: refs
            .iter()
            .map(|(hunk, why)| DraftRef {
                hunk: (*hunk).into(),
                why: (*why).into(),
            })
            .collect(),
    };
    ReviewStoryDraft {
        title: " What it does ".into(),
        explanation: "Why.".into(),
        chapters: chapters.iter().enumerate().map(chapter).collect(),
        unverified: Vec::new(),
        diagrams: Vec::new(),
    }
}

fn answer(new: &[&str], refs: &[(&str, u32, &str)]) -> ReviewStoryAmendment {
    ReviewStoryAmendment {
        chapters: new
            .iter()
            .map(|title| NewChapter {
                title: (*title).into(),
                summary: String::new(),
            })
            .collect(),
        refs: refs
            .iter()
            .map(|(hunk, chapter, why)| PlacedRef {
                hunk: (*hunk).into(),
                chapter: *chapter,
                why: (*why).into(),
            })
            .collect(),
    }
}

/// Each chapter's chunks: position, reason and whether it changed.
fn told_in(placement: &Placement) -> Vec<Vec<(u32, &str, bool)>> {
    let chunks = |chapter: &'_ PlacedChapter| chapter.chunks.len();
    assert!(placement.chapters.iter().all(|c| chunks(c) > 0));
    placement
        .chapters
        .iter()
        .map(|chapter| {
            chapter
                .chunks
                .iter()
                .map(|c| (c.chunk, c.why.as_str(), c.changed))
                .collect()
        })
        .collect()
}

#[test]
fn a_story_says_what_is_new_changed_and_gone() {
    let seen = [
        chunk("a", "fn one", 1),
        chunk("a", "fn two", 1),
        chunk("b", "", 1),
    ];
    let story = Story::from_draft(
        draft(&[&[("h2", "two"), ("h1", "one")], &[("h3", "b")]]),
        &seen,
    );
    assert_eq!(story.title, "What it does");
    assert_eq!(story.place(&seen, &seen).staleness(), None);

    let now = [
        chunk("a", "fn one", 2),
        chunk("a", "fn two", 1),
        chunk("c", "", 1),
    ];
    let placement = story.place(&seen, &now);

    assert_eq!(told_in(&placement), [[(1, "two", false), (0, "one", true)]]);
    assert_eq!((placement.new.as_slice(), placement.gone), (&[2][..], 1));
    let stale = Staleness {
        new: 1,
        changed: 1,
        gone: 1,
    };
    assert_eq!(placement.staleness(), Some(stale));
}

#[test]
fn a_rebase_that_changes_no_chunk_leaves_the_story_current() {
    let seen = [chunk("a", "fn one", 1), chunk("a", "fn two", 2)];
    let story = Story::from_draft(draft(&[&[("h1", "one")]]), &seen);
    let moved: Vec<ChangeChunk> = seen
        .iter()
        .map(|chunk| ChangeChunk {
            lines: serde_json::from_value(json!({ "start": 90, "end": 95 })).unwrap(),
            ..chunk.clone()
        })
        .collect();

    assert_eq!(story.place(&seen, &moved), story.place(&seen, &seen));
    assert_eq!(story.place(&seen, &moved).staleness(), None);
}

#[test]
fn what_the_story_left_out_is_neither_new_nor_a_changed_one() {
    let seen = [chunk("a", "fn one", 1), chunk("a", "fn one", 2)];
    let story = Story::from_draft(draft(&[&[("h1", "one")]]), &seen);
    assert_eq!(story.place(&seen, &seen).left_out, [1]);

    // The told chunk goes; the one left out is in the same declaration.
    let placement = story.place(&seen, &seen[1..]);
    assert_eq!(
        (placement.left_out.as_slice(), placement.gone),
        (&[0][..], 1)
    );
    assert!(placement.new.is_empty());

    // A copy of a told chunk was not left out: it was not there.
    let copied = [seen[0].clone(), seen[1].clone(), seen[0].clone()];
    let placement = story.place(&seen, &copied);
    assert_eq!((placement.left_out, placement.new), (vec![1], vec![2]));
}

#[test]
fn a_draft_tells_each_chunk_once() {
    let chunks = [chunk("a", "", 1), chunk("b", "", 1)];
    let refs: &[&[(&str, &str)]] = &[&[("h1", " first ")], &[("h1", "again"), ("h9", "none")]];

    let story = Story::from_draft(draft(refs), &chunks);

    assert_eq!(story.chapters.len(), 1);
    assert_eq!(story.chapters[0].chunks[0].why, "first");
}

#[test]
fn fitting_places_the_new_drops_the_gone_and_rewrites_changed_reasons() {
    let seen = [
        chunk("a", "fn one", 1),
        chunk("a", "fn two", 1),
        chunk("b", "", 1),
    ];
    let story = Story::from_draft(
        draft(&[&[("h3", "goes")], &[("h1", "old"), ("h2", "kept")]]),
        &seen,
    );
    let now = [
        chunk("a", "fn one", 2),
        chunk("a", "fn two", 1),
        chunk("c", "", 1),
        chunk("d", "", 1),
    ];
    let fit = Fit::new(story.clone(), story.place(&seen, &now));

    assert_eq!(fit.asked(), [2, 3, 0]);
    assert_eq!(fit.outline().chapters.len(), 1, "the emptied one is gone");
    assert_eq!(
        fit.told(),
        [ToldHunk {
            hunk: "h3".into(),
            chapter: 0,
            why: "old".into()
        }]
    );
    let refs = [("h1", 0, "c"), ("h2", 1, "d"), ("h3", 1, "rewritten")];
    let fitted = fit.clone().apply(answer(&["More"], &refs), &now);

    let placement = fitted.place(&now, &now);
    assert_eq!(placement.staleness(), None);
    assert_eq!(
        told_in(&placement),
        [
            vec![(0, "rewritten", false), (1, "kept", false), (2, "c", false)],
            vec![(3, "d", false)]
        ]
    );
    assert_eq!(fitted.explanation, story.explanation);

    // A reason the model did not write again is still of older code.
    let refs = [("h1", 0, "c"), ("h2", 0, "d"), ("h3", 0, " ")];
    let fitted = fit.apply(answer(&[], &refs), &now);
    let placement = fitted.place(&now, &now);
    assert_eq!(told_in(&placement)[0][0], (0, "old", true));
    assert_eq!(placement.staleness().map(|stale| stale.changed), Some(1));
    assert_eq!(Fit::new(fitted, placement).asked(), [0], "and asked again");
}

#[test]
fn a_diagram_follows_its_chapters_and_code_and_only_loses_its_links() {
    let seen = [
        chunk("a", "fn one", 1),
        chunk("a", "fn two", 1),
        chunk("b", "", 1),
    ];
    let mut draft = draft(&[&[], &[("h1", "one")], &[("h2", "two")]]);
    draft.unverified = vec![" Never run on Windows. ".into(), " ".into()];
    let beats = [("start", 1), ("stray", 9), ("empty", 0)];
    let parts = [("one", "h1"), ("untold", "h3"), ("stray", "h9")];
    draft.diagrams = vec![diagram(2, &beats, &parts)];

    let story = Story::from_draft(draft, &seen);

    assert_eq!(story.unverified, ["Never run on Windows."]);
    let links = |placement: &Placement| {
        let Diagram { shows, parts, .. } = &placement.diagrams[0];
        let beats = shows.beats.iter().map(|b| (b.beat.clone(), b.chapter));
        let parts = parts.iter().map(|p| (p.part.clone(), p.code));
        (shows.chapter, beats.collect(), parts.collect())
    };
    type Links = (Option<u32>, Vec<(String, u32)>, Vec<(String, u32)>);
    let expect = |chapter, beats: &[(&str, u32)], parts: &[(&str, u32)]| -> Links {
        let own = |named: &[(&str, u32)]| named.iter().map(|(n, at)| ((*n).into(), *at)).collect();
        (chapter, own(beats), own(parts))
    };
    let placement = story.place(&seen, &seen);
    let all = expect(Some(1), &[("start", 0)], &[("one", 0), ("untold", 2)]);
    assert_eq!(links(&placement), all);

    // The first chapter's code goes, and the untold chunk with it.
    let now = [chunk("z", "", 1), chunk("a", "fn two", 2)];
    let placement = story.place(&seen, &now);
    assert_eq!(links(&placement), expect(Some(0), &[], &[]));

    // The code a part stands for changes: fitted, it is still found.
    let now = [chunk("z", "", 1), chunk("a", "fn one", 2)];
    let placement = story.place(&seen, &now);
    let lost = expect(None, &[("start", 0)], &[("one", 1)]);
    assert_eq!(links(&placement), lost);
    let fitted = Fit::new(story, placement).apply(answer(&["More"], &[("h1", 1, "z")]), &now);
    assert_eq!(links(&fitted.place(&now, &now)), lost);
    assert_eq!(fitted.unverified, ["Never run on Windows."]);
}

const PATHS: [&str; 2] = ["a", "b"];
const SCOPES: [&str; 3] = ["", "fn one", "fn two"];

/// Few names, so that chunks are often alike or in one declaration.
fn draw_chunks(tc: &hegel::TestCase) -> Vec<ChangeChunk> {
    let count = tc.draw(gs::integers::<usize>().max_value(7));
    (0..count)
        .map(|_| {
            chunk(
                tc.draw(gs::sampled_from(&PATHS[..])),
                tc.draw(gs::sampled_from(&SCOPES[..])),
                tc.draw(gs::integers::<u32>().max_value(2)),
            )
        })
        .collect()
}

/// Names of hunks as a model gives them: some twice, some of none.
fn draw_hunk(tc: &hegel::TestCase) -> String {
    hunk_id(tc.draw(gs::integers::<usize>().max_value(8)))
}

fn draw_why(tc: &hegel::TestCase) -> String {
    tc.draw(gs::sampled_from(&["", "because"][..])).into()
}

/// A diagram as the model links it.
fn diagram(chapter: u32, beats: &[(&str, u32)], parts: &[(&str, &str)]) -> Diagram<String> {
    let beat = |&(beat, chapter): &(&str, u32)| BeatChapter {
        beat: beat.into(),
        chapter,
    };
    let part = |&(part, hunk): &(&str, &str)| PartCode {
        part: part.into(),
        code: hunk.into(),
    };
    Diagram {
        title: "How".into(),
        source: "version: 1".into(),
        shows: Shown {
            chapter: Some(chapter),
            beats: beats.iter().map(beat).collect(),
        },
        parts: parts.iter().map(part).collect(),
    }
}

/// Its beats and title say which chapter they were drawn for.
fn draw_diagram(tc: &hegel::TestCase) -> Diagram<String> {
    let number = || tc.draw(gs::integers::<u32>().max_value(6));
    let (chapter, beat, hunk) = (number(), number(), draw_hunk(tc));
    Diagram {
        title: format!("Chapter {chapter}"),
        ..diagram(
            chapter,
            &[(&format!("Chapter {beat}"), beat)],
            &[(&hunk, &hunk)],
        )
    }
}

/// Every link leads to the chapter it was drawn for, and one is only lost
/// with its chapter.
fn assert_links_hold(placement: &Placement, chunks: &[ChangeChunk]) {
    assert_eq!(placement.diagrams.len(), 3, "a diagram is never dropped");
    let titles: Vec<&str> = placement
        .chapters
        .iter()
        .map(|chapter| chapter.title.as_str())
        .collect();
    for Diagram {
        title,
        shows,
        parts,
        ..
    } in &placement.diagrams
    {
        let shown = shows.chapter.map(|at| titles[at as usize]);
        let is_there = |title: &&str| titles.contains(title);
        assert_eq!(shown, Some(title.as_str()).filter(is_there));
        for BeatChapter { beat, chapter } in &shows.beats {
            assert_eq!(titles[*chapter as usize], beat);
        }
        assert!(parts.iter().all(|part| (part.code as usize) < chunks.len()));
    }
}

fn draw_draft(tc: &hegel::TestCase) -> ReviewStoryDraft {
    let size = || tc.draw(gs::integers::<usize>().max_value(4));
    let chapter = |at| DraftChapter {
        title: format!("Chapter {at}"),
        summary: String::new(),
        refs: (0..size())
            .map(|_| DraftRef {
                hunk: draw_hunk(tc),
                why: draw_why(tc),
            })
            .collect(),
    };
    ReviewStoryDraft {
        title: String::new(),
        explanation: String::new(),
        chapters: (0..size()).map(chapter).collect(),
        unverified: Vec::new(),
        diagrams: (0..3).map(|_| draw_diagram(tc)).collect(),
    }
}

fn draw_amendment(tc: &hegel::TestCase) -> ReviewStoryAmendment {
    let count = tc.draw(gs::integers::<usize>().max_value(9));
    let mut amendment = answer(&["More"], &[]);
    amendment.refs = (0..count)
        .map(|_| PlacedRef {
            hunk: draw_hunk(tc),
            chapter: tc.draw(gs::integers::<u32>().max_value(6)),
            why: draw_why(tc),
        })
        .collect();
    amendment
}

fn assert_each_once(placement: &Placement, chunks: &[ChangeChunk]) {
    let told = placement.chapters.iter().flat_map(|c| &c.chunks);
    let mut places: Vec<u32> = told
        .map(|told| told.chunk)
        .chain(placement.left_out.iter().copied())
        .chain(placement.new.iter().copied())
        .collect();
    places.sort_unstable();
    let every: Vec<u32> = (0..count(chunks.len())).collect();
    assert_eq!(places, every, "each chunk in exactly one place");
}

#[hegel::test(test_cases = 500)]
fn every_chunk_is_in_one_place_after_writing_and_any_number_of_fits(tc: hegel::TestCase) {
    let mut seen = draw_chunks(&tc);
    let mut story = Story::from_draft(draw_draft(&tc), &seen);
    let written = story.place(&seen, &seen);
    assert_each_once(&written, &seen);
    assert_eq!(written.staleness(), None);
    assert_links_hold(&written, &seen);

    for _ in 0..tc.draw(gs::integers::<usize>().max_value(4)) {
        let now = draw_chunks(&tc);
        let placement = story.place(&seen, &now);
        assert_each_once(&placement, &now);
        assert_links_hold(&placement, &now);
        for &at in &placement.new {
            let is_same = |chunks: &[ChangeChunk]| {
                let same = |chunk: &&ChangeChunk| chunk.fingerprint == now[at as usize].fingerprint;
                chunks.iter().filter(same).count()
            };
            assert!(
                is_same(&now) > is_same(&seen),
                "new only when it was not there"
            );
        }

        let fit = Fit::new(story.clone(), placement);
        story = fit.apply(draw_amendment(&tc), &now);
        seen = now;
        let fitted = story.place(&seen, &seen);
        assert_each_once(&fitted, &seen);
        assert_links_hold(&fitted, &seen);
        assert_eq!((fitted.new.len(), fitted.gone), (0, 0));
    }
}

#[test]
fn an_edit_is_taken_in_where_it_was_made() {
    let seen = [
        chunk("a", "fn one", 1),
        chunk("b", "", 1),
        chunk("c", "", 1),
    ];
    let story = Story::from_draft(
        draft(&[&[("h1", "one")], &[("h2", "b"), ("h3", "")]]),
        &seen,
    );
    let now = [
        chunk("a", "fn one", 2),
        chunk("a", "fn two", 3),
        chunk("c", "", 1),
        chunk("d", "", 1),
    ];

    let story = story.after_edit(&seen, &seen, &now, "Name it").unwrap();
    let placement = story.place(&now, &now);

    assert_eq!(
        told_in(&placement),
        [
            vec![(0, "one", false), (1, "Name it", false)],
            vec![(2, "", false), (3, "Name it", false)],
        ]
    );
    let nothing = [chunk("e", "", 1)];
    let story = story
        .after_edit(&now, &now, &nothing, "Start over")
        .unwrap();
    assert_eq!(
        told_in(&story.place(&nothing, &nothing)),
        [[(0, "Start over", false)]]
    );
}

/// Whatever an edit does: a story that fitted goes on fitting, and one that
/// did not is left alone.
#[hegel::test]
fn an_edit_leaves_a_story_as_current_as_it_was(tc: hegel::TestCase) {
    let [written, seen, now] = [(); 3].map(|()| draw_chunks(&tc));
    let story = Story::from_draft(draw_draft(&tc), &written);
    let seen = if tc.draw(gs::booleans()) {
        written.clone()
    } else {
        seen
    };
    let current = story.place(&written, &seen).staleness().is_none();

    let after = story.after_edit(&written, &seen, &now, "Asked for");

    assert_eq!(after.is_some(), current);
    if let Some(after) = after {
        let placement = after.place(&now, &now);
        assert_eq!(placement.staleness(), None);
        assert_each_once(&placement, &now);
        assert_links_hold(&placement, &now);
    }
}
