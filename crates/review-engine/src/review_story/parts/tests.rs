use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use hegel::generators as gs;
use serde_json::{json, Value};

use super::super::prompt::{Brief, Subject, COMPOSE_RULES};
use super::super::{ChapterOutline, DraftRef, PlacedRef, ReviewStoryPr};
use super::*;

fn test_pr() -> ReviewStoryPr {
    ReviewStoryPr {
        owner: "acme".into(),
        repo: "widgets".into(),
        number: 42,
    }
}

fn hunk(id: &str, patch: &str) -> StoryHunk {
    StoryHunk {
        walk_id: None,
        id: id.into(),
        path: "src/lib.rs".into(),
        scope: "impl Widget > fn spin".into(),
        patch: patch.into(),
    }
}

const PATHS: [&str; 7] = [
    "README.md",
    "src/lib.rs",
    "src/main.rs",
    "src/net/client.rs",
    "src/net/server.rs",
    "src/net/tls/config.rs",
    "tests/net.rs",
];

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn contiguous<K: Eq + std::hash::Hash>(order: &[usize], key: impl Fn(usize) -> K) -> bool {
    let mut closed = HashSet::new();
    let mut current = None;
    for &i in order {
        let k = key(i);
        if current.as_ref() != Some(&k) {
            if closed.contains(&k) {
                return false;
            }
            if let Some(previous) = current.replace(k) {
                closed.insert(previous);
            }
        }
    }
    true
}

#[hegel::test(test_cases = 300)]
fn a_partition_places_every_hunk_once_files_and_directories_together_within_bounds(
    tc: hegel::TestCase,
) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
    let paths: Vec<&str> = (0..count)
        .map(|_| tc.draw(gs::sampled_from(&PATHS[..])))
        .collect();
    let max_hunks = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let max_bytes = tc.draw(gs::integers::<usize>().min_value(10).max_value(80));
    let sizes: Vec<usize> = (0..count)
        .map(|_| tc.draw(gs::integers::<usize>().min_value(1).max_value(max_bytes)))
        .collect();

    let parts = partition(&paths, &sizes, max_hunks, max_bytes);
    let order: Vec<usize> = parts.concat();

    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        (0..count).collect::<Vec<_>>(),
        "every hunk exactly once"
    );
    for part in &parts {
        assert!(!part.is_empty());
        assert!(part.len() <= max_hunks);
        assert!(part.iter().map(|&i| sizes[i]).sum::<usize>() <= max_bytes);
    }
    assert!(contiguous(&order, |i| paths[i]), "a file's hunks together");
    assert!(
        contiguous(&order, |i| parent(paths[i])),
        "a directory's files together"
    );
    for path in PATHS {
        let of_file: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&i| paths[i] == path)
            .collect();
        assert!(
            of_file.windows(2).all(|w| w[0] < w[1]),
            "a file's hunks in order"
        );
        let bytes: usize = of_file.iter().map(|&i| sizes[i]).sum();
        if !of_file.is_empty() && of_file.len() <= max_hunks && bytes <= max_bytes {
            let holding = parts.iter().filter(|p| p.iter().any(|&i| paths[i] == path));
            assert_eq!(holding.count(), 1, "{path} fits one part, so is in one");
        }
    }
}

const SMALL: Limits = Limits {
    prompt_bytes: 100_000,
    part_hunks: 5,
    part_bytes: 50_000,
    most_hunks: 60,
    concurrency: 3,
};

#[test]
fn a_plan_asks_once_only_what_fits_one_part_and_balances_the_rest() {
    let paths = ["a.rs"; 5];
    assert_eq!(
        plan(&paths, &[10; 5], 100, &SMALL).unwrap(),
        vec![(0..5).collect::<Vec<_>>()]
    );
    let six: Vec<usize> = plan(&["a.rs"; 6], &[10; 6], 100, &SMALL)
        .unwrap()
        .iter()
        .map(Vec::len)
        .collect();
    assert_eq!(six, [3, 3]);
    let heavy = plan(&["a.rs", "b.rs"], &[30_000, 30_000], 100, &SMALL).unwrap();
    assert_eq!(heavy.len(), 2);
    assert!(plan(&[], &[], 100, &SMALL).is_err());
    assert!(plan(&["a.rs"; 61], &[1; 61], 100, &SMALL).is_err());
    assert!(plan(&["a.rs"], &[49_950], 100, &SMALL).is_err());
    assert!(plan(&["a.rs"; 6], &[10; 6], 50_000, &SMALL).is_err());
}

fn chapter(title: &str, refs: &[&str]) -> DraftChapter {
    DraftChapter {
        title: title.into(),
        summary: format!("{title} summary"),
        refs: refs
            .iter()
            .map(|hunk| DraftRef {
                hunk: (*hunk).into(),
                why: String::new(),
            })
            .collect(),
    }
}

#[hegel::test(test_cases = 300)]
fn joining_keeps_every_section_whole_once_where_the_composer_first_put_it(tc: hegel::TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
    let mut next = 0;
    let sections: Vec<(String, DraftChapter)> = (1..=count)
        .map(|n| {
            let size = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
            let refs: Vec<String> = (0..size)
                .map(|_| {
                    next += 1;
                    format!("h{next}")
                })
                .collect();
            let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
            (format!("s{n}"), chapter(&format!("Section {n}"), &refs))
        })
        .collect();
    let named: Vec<String> = (1..=count + 2).map(|n| format!("s{n}")).collect();
    let composed: Vec<ComposedChapter> = (0..tc.draw(gs::integers::<usize>().max_value(4)))
        .map(|c| ComposedChapter {
            title: format!("Chapter {c}"),
            summary: String::new(),
            sections: tc.draw(gs::vecs(gs::sampled_from(named.clone())).max_size(4)),
        })
        .collect();

    let chapters = joined(composed.clone(), sections.clone());

    let section_of: HashMap<String, String> = sections
        .iter()
        .flat_map(|(id, s)| s.refs.iter().map(move |r| (r.hunk.clone(), id.clone())))
        .collect();
    let all: Vec<&str> = chapters
        .iter()
        .flat_map(|c| c.refs.iter().map(|r| r.hunk.as_str()))
        .collect();
    let mut sorted = all.clone();
    sorted.sort_unstable();
    let mut expected: Vec<&str> = section_of.keys().map(String::as_str).collect();
    expected.sort_unstable();
    assert_eq!(sorted, expected, "every hunk once");
    for (id, section) in &sections {
        let hunks: Vec<&str> = section.refs.iter().map(|r| r.hunk.as_str()).collect();
        let first_named = composed.iter().find(|c| c.sections.contains(id));
        let home = chapters
            .iter()
            .find(|c| c.refs.iter().any(|r| section_of[&r.hunk] == *id))
            .unwrap();
        let held: Vec<&str> = home
            .refs
            .iter()
            .map(|r| r.hunk.as_str())
            .skip_while(|h| section_of[*h] != *id)
            .take(hunks.len())
            .collect();
        assert_eq!(held, hunks, "{id} whole and in order");
        match first_named {
            Some(composer) => assert_eq!(home.title, composer.title),
            None => assert_eq!(home.title, section.title, "{id} unnamed keeps its own"),
        }
    }
    assert!(chapters.iter().all(|c| !c.refs.is_empty()));
}

#[derive(Debug, PartialEq, Eq)]
enum Home {
    Existing(u32),
    New(String),
    Nowhere,
}

fn home(existing: usize, chapters: &[NewChapter], chapter: u32) -> Home {
    match (chapter as usize).checked_sub(existing) {
        None => Home::Existing(chapter),
        Some(new) => chapters
            .get(new)
            .map_or(Home::Nowhere, |c| Home::New(c.title.trim().to_lowercase())),
    }
}

#[hegel::test(test_cases = 300)]
fn merging_amendments_keeps_every_ref_where_it_was_and_one_chapter_per_title(tc: hegel::TestCase) {
    let existing = tc.draw(gs::integers::<usize>().max_value(3));
    let titles = ["Plumbing", " plumbing", "Tests", "Docs"];
    let parts: Vec<ReviewStoryAmendment> = (0..tc.draw(gs::integers::<usize>().max_value(4)))
        .map(|p| {
            let chapters: Vec<NewChapter> = (0..tc.draw(gs::integers::<usize>().max_value(3)))
                .map(|_| NewChapter {
                    title: tc.draw(gs::sampled_from(&titles[..])).into(),
                    summary: String::new(),
                })
                .collect();
            let bound = existing + chapters.len();
            // Up to two past the last chapter: refs to none.
            let refs = (0..tc.draw(gs::integers::<usize>().max_value(4)))
                .map(|r| PlacedRef {
                    hunk: format!("p{p}r{r}"),
                    chapter: tc.draw(gs::integers::<u32>().max_value(bound as u32 + 1)),
                    why: String::new(),
                })
                .collect();
            ReviewStoryAmendment { chapters, refs }
        })
        .collect();
    let before: Vec<(String, Home)> = parts
        .iter()
        .flat_map(|part| {
            part.refs
                .iter()
                .map(|r| (r.hunk.clone(), home(existing, &part.chapters, r.chapter)))
        })
        .collect();

    let merged = merged(existing, parts);

    let after: Vec<(String, Home)> = merged
        .refs
        .iter()
        .map(|r| (r.hunk.clone(), home(existing, &merged.chapters, r.chapter)))
        .collect();
    assert_eq!(after, before);
    let unique: HashSet<String> = merged
        .chapters
        .iter()
        .map(|c| c.title.trim().to_lowercase())
        .collect();
    assert_eq!(unique.len(), merged.chapters.len());
}

#[derive(Debug, Clone, Copy)]
enum Fails {
    Run,
    Shape,
}

#[derive(Debug, Clone)]
struct Behaviour {
    drop: [bool; 2],
    fail: [Option<Fails>; 2],
}

#[derive(Default)]
struct Seen {
    asked: HashMap<String, usize>,
    returned: HashSet<String>,
    returned_first: HashSet<String>,
    written: HashMap<String, usize>,
    answered: usize,
    composer_asked: usize,
    in_flight: usize,
    most_in_flight: usize,
}

#[derive(Debug, Clone, Copy)]
enum Composer {
    Fails,
    AllInOneWithStrayNames,
    FirstHalfOnly,
}

struct Fake {
    behaviour: HashMap<String, Behaviour>,
    paths: HashMap<String, String>,
    existing: usize,
    compose: Composer,
    seen: Mutex<Seen>,
}

fn lines_after<'a>(prompt: &'a str, marker: &'a str) -> impl Iterator<Item = &'a str> {
    prompt
        .lines()
        .filter_map(move |line| line.strip_prefix(marker))
}

impl Fake {
    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap()
    }

    async fn ask(&self, question: Question<()>) -> Result<Value, StoryRunFailure> {
        {
            let mut seen = self.seen();
            seen.in_flight += 1;
            seen.most_in_flight = seen.most_in_flight.max(seen.in_flight);
        }
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
        let answer = self.answer(&question);
        self.seen().in_flight -= 1;
        answer
    }

    fn answer(&self, question: &Question<()>) -> Result<Value, StoryRunFailure> {
        if question.prompt.starts_with(COMPOSE_RULES) {
            return self.compose(&question.prompt);
        }
        let ids: Vec<String> = lines_after(&question.prompt, "## Hunk ")
            .map(String::from)
            .collect();
        let mut seen = self.seen();
        let attempts: Vec<usize> = ids
            .iter()
            .map(|id| {
                let asked = seen.asked.entry(id.clone()).or_default();
                *asked += 1;
                assert!(*asked <= 2, "{id} asked more than twice");
                *asked - 1
            })
            .collect();
        for (id, &attempt) in ids.iter().zip(&attempts) {
            if attempt == 1 {
                assert!(!seen.returned.contains(id), "{id} asked again once placed");
            }
        }
        let failure = ids
            .iter()
            .zip(&attempts)
            .find_map(|(id, &attempt)| self.behaviour[id].fail[attempt]);
        match failure {
            Some(Fails::Run) => return Err(StoryRunFailure::Transient(invalid("fake"))),
            Some(Fails::Shape) => return Ok(json!({ "nonsense": true })),
            None => {}
        }
        seen.answered += 1;
        let kept: Vec<&String> = ids
            .iter()
            .zip(&attempts)
            .filter(|(id, &attempt)| !self.behaviour[*id].drop[attempt])
            .map(|(id, _)| id)
            .collect();
        seen.returned.extend(kept.iter().map(|id| (*id).clone()));
        for (id, &attempt) in ids.iter().zip(&attempts) {
            if attempt == 0 && kept.contains(&id) {
                seen.returned_first.insert(id.clone());
            }
        }
        let why = |id: &str| {
            if id.len() % 2 == 0 {
                String::new()
            } else {
                format!("w {id}")
            }
        };
        let mut refs: Vec<Value> = kept
            .iter()
            .map(|id| json!({ "hunk": id, "why": why(id) }))
            .collect();
        refs.push(json!({ "hunk": "zz", "why": "" }));
        if let Some(first) = refs.first().cloned() {
            refs.push(first);
        }
        for r in &refs {
            *seen
                .written
                .entry(r["hunk"].as_str().unwrap().into())
                .or_default() += 1;
        }
        if question.schema == super::super::prompt::amend_schema() {
            let bound = self.existing + 1;
            let refs: Vec<Value> = refs
                .into_iter()
                .enumerate()
                .map(|(n, mut r)| {
                    r["chapter"] = json!(if r["hunk"] == "zz" { 99 } else { n % bound });
                    r
                })
                .collect();
            return Ok(json!({
                "chapters": [{ "title": "Plumbing", "summary": "" }],
                "refs": refs,
            }));
        }
        let mut chapters: Vec<Value> = Vec::new();
        for r in refs {
            let path = self
                .paths
                .get(r["hunk"].as_str().unwrap())
                .cloned()
                .unwrap_or_default();
            match chapters.iter_mut().find(|c| c["title"] == json!(path)) {
                Some(c) => c["refs"].as_array_mut().unwrap().push(r),
                None => chapters.push(json!({ "title": path, "summary": "", "refs": [r] })),
            }
        }
        Ok(json!({ "title": "", "explanation": "Part.", "chapters": chapters }))
    }

    fn compose(&self, prompt: &str) -> Result<Value, StoryRunFailure> {
        self.seen().composer_asked += 1;
        let sections: Vec<&str> = lines_after(prompt, "### Section ")
            .map(|line| line.split_once(':').unwrap().0)
            .collect();
        match self.compose {
            Composer::Fails => Err(StoryRunFailure::Transient(invalid("fake"))),
            Composer::AllInOneWithStrayNames => {
                let mut named: Vec<&str> = sections.iter().rev().copied().collect();
                named.push("s999");
                named.extend(sections.first());
                Ok(json!({ "title": "", "explanation": "Whole.", "chapters": [
                    { "title": "All", "summary": "", "sections": named }
                ] }))
            }
            Composer::FirstHalfOnly => {
                Ok(json!({ "title": "", "explanation": "Whole.", "chapters": [
                { "title": "Half", "summary": "", "sections": &sections[..sections.len() / 2] }
            ] }))
            }
        }
    }
}

fn draw_behaviour(tc: &hegel::TestCase) -> Behaviour {
    let fail = || {
        if tc.draw(gs::weighted_booleans(0.15)) {
            Some(if tc.draw(gs::booleans()) {
                Fails::Run
            } else {
                Fails::Shape
            })
        } else {
            None
        }
    };
    Behaviour {
        fail: [fail(), fail()],
        drop: [
            tc.draw(gs::weighted_booleans(0.2)),
            tc.draw(gs::weighted_booleans(0.3)),
        ],
    }
}

fn outline(chapters: usize) -> StoryOutline {
    StoryOutline {
        explanation: "So far.".into(),
        chapters: (0..chapters)
            .map(|n| ChapterOutline {
                title: format!("Existing {n}"),
                summary: String::new(),
            })
            .collect(),
    }
}

#[hegel::test(test_cases = 200)]
fn a_story_holds_exactly_the_hunks_its_runs_returned(tc: hegel::TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(30));
    let hunks: Vec<StoryHunk> = (0..count)
        .map(|n| StoryHunk {
            path: tc.draw(gs::sampled_from(&PATHS[..])).into(),
            ..hunk(&format!("h{n}"), "+x")
        })
        .collect();
    let behaviour: HashMap<String, Behaviour> = hunks
        .iter()
        .map(|h| (h.id.clone(), draw_behaviour(&tc)))
        .collect();
    let amending = tc.draw(gs::booleans());
    let existing = tc.draw(gs::integers::<usize>().max_value(2));
    let limits = Limits {
        concurrency: tc.draw(gs::integers::<usize>().min_value(1).max_value(4)),
        ..SMALL
    };
    let fake = Fake {
        paths: hunks
            .iter()
            .map(|h| (h.id.clone(), h.path.clone()))
            .collect(),
        behaviour,
        existing,
        compose: tc.draw(gs::sampled_from(
            &[
                Composer::Fails,
                Composer::AllInOneWithStrayNames,
                Composer::FirstHalfOnly,
            ][..],
        )),
        seen: Mutex::default(),
    };
    let pr = test_pr();
    let phases = std::sync::Arc::new(Mutex::new(Vec::new()));
    let stop = StoryStop::default();
    let asking = Asking {
        brief: Brief {
            subject: Subject::PullRequest {
                pr: &pr,
                title: Some("Add widgets"),
            },
            told: &[],
            hunks: &hunks,
            scores: None,
            ticket: None,
        },
        limits,
        ask: |question| fake.ask(question),
        stop: &stop,
        progress: Progress::new((), {
            let phases = phases.clone();
            move |phase, _| phases.lock().unwrap().push(phase)
        }),
    };
    let story = outline(existing);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let placed: Result<Vec<(String, String)>, StoryError> = runtime.block_on(async {
        if amending {
            let amendment = asking.amend(&story).await?;
            let chapters = existing + amendment.chapters.len();
            for r in &amendment.refs {
                assert_eq!((r.chapter as usize) < chapters, r.hunk != "zz", "{r:?}");
            }
            Ok(amendment
                .refs
                .into_iter()
                .map(|r| (r.hunk, r.why))
                .collect())
        } else {
            let draft = asking.write().await?;
            Ok(draft
                .chapters
                .into_iter()
                .flat_map(|c| c.refs)
                .map(|r| (r.hunk, r.why))
                .collect())
        }
    });

    let seen = fake.seen();
    assert!(seen.most_in_flight <= limits.concurrency);
    assert_eq!(seen.in_flight, 0, "no run outlives the request");
    for id in seen.asked.keys() {
        if !seen.returned_first.contains(id) {
            assert_eq!(
                seen.asked[id], 2,
                "{id} lacked from its first answer, so asked again"
            );
        }
    }
    assert_eq!(seen.asked.len(), count, "every hunk asked");
    let Ok(placed) = placed else {
        assert_eq!(seen.answered, 0, "fails only when no run answered");
        return;
    };
    assert!(seen.answered > 0);
    let mut written: HashMap<String, usize> = HashMap::new();
    for (id, _) in &placed {
        *written.entry(id.clone()).or_default() += 1;
    }
    assert_eq!(
        written, seen.written,
        "every ref the model wrote, none lost or added"
    );
    let known: HashSet<&String> = placed
        .iter()
        .map(|(id, _)| id)
        .filter(|id| fake.paths.contains_key(*id))
        .collect();
    assert_eq!(
        known,
        seen.returned.iter().collect(),
        "exactly the hunks returned"
    );
    for (id, why) in placed.iter().filter(|(id, _)| id != "zz") {
        assert_eq!(
            *why,
            if id.len() % 2 == 0 {
                String::new()
            } else {
                format!("w {id}")
            }
        );
    }
    let phases = phases.lock().unwrap();
    match phases
        .iter()
        .rev()
        .find(|p| !matches!(p, ReviewStoryPhase::Composing))
    {
        Some(ReviewStoryPhase::Reading { done, parts }) => {
            assert_eq!(done, parts);
            assert!(*parts > 1);
        }
        Some(ReviewStoryPhase::Writing) => {}
        other => panic!("unexpected phases: {other:?}"),
    }
    let composing = phases.contains(&ReviewStoryPhase::Composing);
    assert_eq!(composing, seen.composer_asked > 0);
    assert!(
        !(amending && composing),
        "amendments are merged, not composed"
    );
}

struct Waiting<'a> {
    stop: &'a StoryStop,
    started: Mutex<usize>,
    running: tokio::sync::watch::Sender<usize>,
    first_fails: bool,
}

impl Waiting<'_> {
    async fn ask(&self, _question: Question<()>) -> Result<Value, StoryRunFailure> {
        let first = {
            let mut started = self.started.lock().unwrap();
            *started += 1;
            *started == 1
        };
        if first && self.first_fails {
            return Err(StoryRunFailure::Final(invalid("no model")));
        }
        self.running.send_modify(|running| *running += 1);
        self.stop.stopped().await;
        self.running.send_modify(|running| *running -= 1);
        Err(StoryRunFailure::Final(stopped()))
    }
}

fn many_parts() -> Vec<StoryHunk> {
    (0..30)
        .map(|n| StoryHunk {
            path: format!("src/f{n}.rs"),
            ..hunk(&format!("h{n}"), "+x")
        })
        .collect()
}

#[tokio::test]
async fn stopping_a_request_stops_every_part_in_flight_and_asks_no_more() {
    let pr = test_pr();
    let hunks = many_parts();
    let stop = StoryStop::default();
    let model = Waiting {
        stop: &stop,
        started: Mutex::new(0),
        running: tokio::sync::watch::Sender::new(0),
        first_fails: false,
    };
    let asking = Asking {
        brief: Brief {
            subject: Subject::PullRequest {
                pr: &pr,
                title: Some("Add widgets"),
            },
            told: &[],
            hunks: &hunks,
            scores: None,
            ticket: None,
        },
        limits: SMALL,
        ask: |question| model.ask(question),
        stop: &stop,
        progress: Progress::new((), |_, _| {}),
    };
    let mut running = model.running.subscribe();
    let (written, ()) = tokio::join!(asking.write(), async {
        running
            .wait_for(|&running| running == SMALL.concurrency)
            .await
            .unwrap();
        stop.stop();
    });
    assert_eq!(written.unwrap_err().message, stopped().message);
    assert_eq!(*model.running.borrow(), 0);
    assert_eq!(*model.started.lock().unwrap(), SMALL.concurrency);
}

#[tokio::test]
async fn a_run_that_cannot_be_asked_again_stops_the_other_parts() {
    let pr = test_pr();
    let hunks = many_parts();
    let stop = StoryStop::default();
    let model = Waiting {
        stop: &stop,
        started: Mutex::new(0),
        running: tokio::sync::watch::Sender::new(0),
        first_fails: true,
    };
    let asking = Asking {
        brief: Brief {
            subject: Subject::PullRequest {
                pr: &pr,
                title: Some("Add widgets"),
            },
            told: &[],
            hunks: &hunks,
            scores: None,
            ticket: None,
        },
        limits: SMALL,
        ask: |question| model.ask(question),
        stop: &stop,
        progress: Progress::new((), |_, _| {}),
    };
    let error = asking.write().await.unwrap_err();
    assert!(error.message.contains("no model"), "{}", error.message);
    assert!(stop.is_stopped());
    assert_eq!(*model.running.borrow(), 0);
}

/// A review's story, written in parts by a model that answers as given.
fn write_page(hunks: &[StoryHunk], ask: impl Fn(&str, &Value) -> Value) -> ReviewStoryDraft {
    let stop = StoryStop::default();
    let asking = Asking {
        brief: Brief {
            subject: Subject::Branch {
                name: "feature",
                base: "main",
            },
            told: &[],
            hunks,
            scores: None,
            ticket: None,
        },
        limits: LIMITS,
        ask: |question: Question<()>| {
            let answer = ask(&question.prompt, &question.schema);
            async move { Ok(answer) }
        },
        stop: &stop,
        progress: Progress::new((), |_, _| {}),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(asking.write()).unwrap()
}

/// A part's story: its hunks, each in a chapter of its own.
fn part_story(prompt: &str) -> Value {
    let chapters: Vec<Value> = lines_after(prompt, "## Hunk ")
        .map(|id| json!({ "title": id, "summary": "", "refs": [{ "hunk": id, "why": "w" }] }))
        .collect();
    json!({ "title": "", "explanation": "Part.", "unverified": ["Not run."], "chapters": chapters })
}

#[test]
fn a_page_has_diagrams_of_the_whole_change_linked_to_the_chapters_that_stay() {
    let hunks: Vec<StoryHunk> = (1..=60).map(|n| hunk(&format!("h{n}"), "+x")).collect();

    let draft = write_page(&hunks, |prompt, schema| {
        let asked = &schema["properties"];
        assert!(asked["unverified"].is_object());
        if !prompt.starts_with(COMPOSE_RULES) {
            assert!(asked["diagrams"].is_null(), "a part has none of its own");
            return part_story(prompt);
        }
        assert!(asked["diagrams"].is_object());
        assert!(prompt.contains("Not verified: Not run."));
        assert!(prompt.contains("\nh60 (section s60): "), "{prompt}");
        json!({
            "title": "Whole", "explanation": "Whole.", "unverified": ["Not run."],
            "chapters": [
                { "title": "None", "summary": "", "sections": ["s99"] },
                { "title": "Second", "summary": "", "sections": ["s2"] },
            ],
            "diagrams": [{
                "title": "How", "source": "version: 1",
                "shows": { "chapter": 1, "beats": [{ "beat": "b", "chapter": 0 }] },
                "parts": [{ "part": "p", "code": "h2" }],
            }],
        })
    });

    assert_eq!(draft.unverified, ["Not run."]);
    let [diagram] = &draft.diagrams[..] else {
        panic!("one diagram, not {:?}", draft.diagrams);
    };
    let shown = diagram.shows.chapter.unwrap() as usize;
    assert_eq!(draft.chapters[shown].title, "Second");
    assert!(diagram.shows.beats.is_empty(), "its chapter is empty");
}

#[test]
fn a_page_whose_parts_were_not_joined_still_says_what_nobody_verified() {
    let hunks: Vec<StoryHunk> = (1..=60).map(|n| hunk(&format!("h{n}"), "+x")).collect();
    let draft = write_page(&hunks, |prompt, _| {
        if prompt.starts_with(COMPOSE_RULES) {
            json!("nonsense")
        } else {
            part_story(prompt)
        }
    });
    assert_eq!(draft.chapters.len(), 60);
    assert_eq!(draft.unverified, ["Not run.", "Not run."]);
}

#[test]
fn only_a_page_asks_for_diagrams() {
    for (telling, has) in [(Telling::Walk, false), (Telling::Page, true)] {
        let ask = Ask::Story(telling);
        assert_eq!(ask.schema()["properties"]["diagrams"].is_object(), has);
        assert_eq!(preamble(ask, "").contains("# Flow specs"), has);
    }
}
