//! Stories, written by a model that answers as each test says.

use std::sync::Mutex;

use serde_json::{Value, json};
use vertebrae_review_engine::review_story::told::Staleness;
use vertebrae_review_engine::review_story::{StoryError, StoryRunFailure};

use super::*;
use vertebrae_chat_runtime::store::StoryMode;

use crate::reviews::{AskModel, ModelRun, NewStory, StoryStatus};

#[derive(Default)]
pub(super) struct Model {
    /// Files it leaves out of its answers.
    leaves_out: Mutex<Vec<String>>,
    fails: Mutex<Option<String>>,
    /// While set, it does not answer.
    pub(super) hangs: Mutex<bool>,
    /// The prompts it was asked.
    asked: Mutex<Vec<String>>,
}

pub(super) fn ask(model: &Arc<Model>) -> AskModel {
    let model = Arc::clone(model);
    Arc::new(move |run| {
        let model = Arc::clone(&model);
        Box::pin(async move { model.answer(run).await })
    })
}

fn failure(message: &str) -> StoryRunFailure {
    StoryRunFailure::Final(StoryError {
        message: message.into(),
    })
}

impl Model {
    async fn answer(&self, run: ModelRun) -> Result<Value, StoryRunFailure> {
        assert!(run.working_dir.is_dir());
        let prompt = run.question.prompt;
        self.asked.lock().unwrap().push(prompt.clone());
        while *self.hangs.lock().unwrap() {
            tokio::select! {
                () = run.stop.stopped() => return Err(failure("stopped")),
                () = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
        if let Some(message) = &*self.fails.lock().unwrap() {
            return Err(failure(message));
        }

        let leaves_out = self.leaves_out.lock().unwrap().clone();
        let count = self.asked.lock().unwrap().len();
        let refs: Vec<Value> = prompt
            .split("\n## Hunk ")
            .skip(1)
            .filter(|hunk| {
                !leaves_out
                    .iter()
                    .any(|path| hunk.contains(&format!("File: {path}\n")))
            })
            .map(|hunk| hunk.lines().next().unwrap())
            .map(|id| json!({ "hunk": id, "chapter": 0, "why": format!("answer {count}") }))
            .collect();
        let is_fit = run.question.schema["properties"]["title"].is_null();
        Ok(match is_fit {
            true => json!({ "chapters": [{ "title": "More", "summary": "" }], "refs": refs }),
            false => json!({
                "title": format!("Story {count}"),
                "explanation": "It does this.",
                "chapters": [{ "title": "All", "summary": "", "refs": refs }],
                "unverified": ["Nobody ran it."],
                "diagrams": [{
                    "title": "How", "source": "version: 1",
                    "shows": { "chapter": 0, "beats": [{ "beat": "b", "chapter": 7 }] },
                    "parts": [{ "part": "p", "code": "h2" }, { "part": "q", "code": "h9" }],
                }],
            }),
        })
    }

    pub(super) fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    fn leave_out(&self, path: &str) {
        self.leaves_out.lock().unwrap().push(path.into());
    }
}

const TWO: &str = "fn a() -> u32 {\n    1\n}\n\n\n\n\n\n\n\nfn b() -> u32 {\n    2\n}\n";

impl World {
    /// `feature`, checked out with changes no review has seen yet.
    pub(super) fn with_changes() -> (Self, PathBuf) {
        let world = Self::new();
        write(&world.app(), "a.rs", TWO);
        commit(&world.app(), "two functions");
        git(&world.app(), &["branch", "-f", "feature", "main"]);
        let path = world.root().join("atlas-feature");
        git(
            &world.app(),
            &["worktree", "add", "-q", path.to_str().unwrap(), "feature"],
        );
        write(
            &path,
            "a.rs",
            &TWO.replace("    1", "    10").replace("    2", "    20"),
        );
        write(&path, "notes.txt", "notes\n");
        commit(&path, "feature");
        (world, path)
    }

    pub(super) async fn open_with_story(&self) -> BranchReview {
        let request = OpenReviewRequest {
            branch: "feature".into(),
            story: Some(NewStory::default()),
            ..OpenReviewRequest::default()
        };
        self.service.open(PROJECT.into(), request).await.unwrap()
    }

    /// The review once no story is being written. Its status alone does not
    /// tell: it changes before a write has taken in the latest edits.
    pub(super) async fn written(&self, id: &str) -> BranchReviewDetail {
        let mut changes = self.service.events.subscribe();
        let ended = async {
            while !self.service.writes.all_ended() {
                changes.recv().await.unwrap();
            }
        };
        tokio::time::timeout(WATCHDOG, ended)
            .await
            .expect("the story was not written");

        self.service.get(id.into()).await.unwrap()
    }

    async fn update(&self, id: &str, mode: StoryMode) -> BranchReviewDetail {
        let updated = self.service.update_story(id.into(), mode, None).await;
        updated.unwrap();
        self.written(id).await
    }
}

/// The paths told, left out and new; every chunk must be in one of them.
fn places(detail: &BranchReviewDetail) -> [Vec<&str>; 3] {
    let placement = &detail.told.as_ref().unwrap().placement;
    let told = placement.chapters.iter().flat_map(|c| &c.chunks);
    let told: Vec<u32> = told.map(|told| told.chunk).collect();
    let mut every = [&told[..], &placement.left_out, &placement.new].concat();
    every.sort_unstable();
    let count = u32::try_from(detail.chunks.len()).unwrap();
    assert_eq!(every, (0..count).collect::<Vec<_>>(), "each in one place");
    [&told, &placement.left_out, &placement.new].map(|at| {
        let path = |at: &u32| detail.chunks[*at as usize].path.as_str();
        at.iter().map(path).collect()
    })
}

#[tokio::test]
async fn creating_a_review_starts_its_story_and_the_review_is_there_meanwhile() {
    let (mut world, path) = World::with_changes();
    *world.model.hangs.lock().unwrap() = true;

    let opened = world.open_with_story().await;

    let writing = StoryStatus::Writing {
        mode: StoryMode::Rewrite,
    };
    assert_eq!(opened.story.status, writing);
    assert_eq!(path_of(&opened), path);
    let id = opened.review.id.clone();
    let detail = world.service.get(id.clone()).await.unwrap();
    assert_eq!((detail.chunks.len(), detail.told), (3, None));
    assert_eq!(world.change().await, BranchReviewChange::Opened);
    assert_eq!(world.change().await, BranchReviewChange::Updated);

    world.service.stop_story(id.clone()).await.unwrap();
    assert_eq!(world.written(&id).await.story.status, StoryStatus::None);
    *world.model.hangs.lock().unwrap() = false;
    world.announced();
    world.open_with_story().await;
    let detail = world.written(&id).await;
    assert_eq!(detail.story.status, StoryStatus::Ready);
    assert!(detail.story.title.unwrap().starts_with("Story"));
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    assert_eq!(world.change().await, BranchReviewChange::Updated);

    let asked = world.model.asked();
    let again = world.open_with_story().await;
    assert_eq!(again.story.status, StoryStatus::Ready);
    assert_eq!(world.model.asked(), asked, "it has one already");
}

#[tokio::test]
async fn opening_a_review_without_asking_for_a_story_asks_no_model() {
    let world = World::new();
    let made = world.open("feature").await.unwrap();
    let again = world.open("feature").await.unwrap();

    assert_eq!(made.story.status, StoryStatus::None);
    assert_eq!(again.story.status, StoryStatus::None);
    assert_eq!(world.model.asked(), 0);
}

#[tokio::test]
async fn a_rebase_that_changes_no_chunk_leaves_the_story_current() {
    let (world, path) = World::with_changes();
    let id = world.open_with_story().await.review.id;
    let before = world.written(&id).await;
    write(&world.app(), "main.txt", "main moves\n");
    commit(&world.app(), "main moves");
    git(&path, &["rebase", "-q", "main"]);

    world.open("feature").await.unwrap();
    let after = world.service.get(id).await.unwrap();

    assert_ne!(after.review.revision, before.review.revision);
    assert_eq!(after.story, before.story);
    assert_eq!(after.story.stale, None);
}

#[tokio::test]
async fn fitting_places_new_chunks_drops_gone_ones_and_rewrites_reasons() {
    let (world, path) = World::with_changes();
    world.model.leave_out("notes.txt");
    let id = world.open_with_story().await.review.id;
    let detail = world.written(&id).await;
    assert_eq!(
        places(&detail),
        [vec!["a.rs", "a.rs"], vec!["notes.txt"], vec![]]
    );
    assert_eq!(detail.story.stale, None, "left out is not new");
    let fingerprint = detail.chunks[0].fingerprint.clone();
    let mark = world
        .service
        .set_reviewed(id.clone(), fingerprint.clone(), true);
    mark.await.unwrap();

    // `a` changes, what was done to `b` is undone, and a file is added.
    write(&path, "a.rs", &TWO.replace("    1", "    11"));
    write(&path, "added.txt", "added\n");
    world.open("feature").await.unwrap();
    let detail = world.service.get(id.clone()).await.unwrap();
    let stale = Staleness {
        new: 1,
        changed: 1,
        gone: 1,
    };
    assert_eq!(detail.story.stale, Some(stale));
    let listed = world.service.list(PROJECT.into()).await.unwrap();
    assert_eq!(listed[0].story, detail.story);

    // The first writing asked about the file it left out twice.
    let asked = world.model.asked();
    let detail = world.update(&id, StoryMode::Fit).await;

    assert_eq!(world.model.asked(), asked + 1);
    assert_eq!(detail.story.stale, None);
    assert_eq!(detail.story.title.as_deref(), Some("Story 1"));
    assert_eq!(
        places(&detail),
        [vec!["a.rs", "added.txt"], vec!["notes.txt"], vec![]]
    );
    let chapters = detail.told.unwrap().placement.chapters;
    let whys = chapters.iter().flat_map(|chapter| &chapter.chunks);
    let whys: Vec<&str> = whys.map(|chunk| chunk.why.as_str()).collect();
    let answer = format!("answer {}", asked + 1);
    assert_eq!(whys, [&answer, &answer]);
    let prompt = world.model.asked.lock().unwrap()[asked].clone();
    assert!(
        prompt.contains("Already told in chapter 0. Its reason, written for older code: answer 1")
    );
    assert!(!prompt.contains("File: notes.txt"));
    assert_eq!(detail.reviewed, [fingerprint]);

    // Nothing to ask about when chunks only went.
    fs::remove_file(path.join("added.txt")).unwrap();
    let detail = world.update(&id, StoryMode::Fit).await;
    assert_eq!(places(&detail), [vec!["a.rs"], vec!["notes.txt"], vec![]]);
    assert_eq!((detail.story.stale, world.model.asked()), (None, asked + 1));
}

#[tokio::test]
async fn a_failed_or_interrupted_write_keeps_the_story_and_can_be_retried() {
    let (world, _) = World::with_changes();
    let id = world.open_with_story().await.review.id;
    let kept = world.written(&id).await.told;

    *world.model.fails.lock().unwrap() = Some("no such model".into());
    let failed = world.update(&id, StoryMode::Rewrite).await;
    let status = StoryStatus::Failed {
        mode: StoryMode::Rewrite,
        error: "no such model".into(),
    };
    assert_eq!((failed.story.status, &failed.told), (status, &kept));
    *world.model.fails.lock().unwrap() = None;

    *world.model.hangs.lock().unwrap() = true;
    let begin = world
        .service
        .update_story(id.clone(), StoryMode::Rewrite, None);
    begin.await.unwrap();
    let interrupted = world.restarted().get(id.clone()).await.unwrap();
    assert!(matches!(
        interrupted.story.status,
        StoryStatus::Failed { ref error, .. } if error.contains("interrupted")
    ));
    assert_eq!(interrupted.told, kept);
    *world.model.hangs.lock().unwrap() = false;

    let retried = world.update(&id, StoryMode::Rewrite).await;
    assert_eq!(retried.story.status, StoryStatus::Ready);
    assert_ne!(retried.told, kept);
}

#[tokio::test]
async fn a_story_needs_changes_and_a_checkout_and_goes_with_its_review() {
    let (world, path) = World::with_changes();
    let update = |id: &str| {
        world
            .service
            .update_story(id.into(), StoryMode::Rewrite, None)
    };
    let main = world.open("main").await.unwrap().review.id;
    assert_eq!(update(&main).await.unwrap_err().code(), "invalid");
    assert_eq!(update("gone").await.unwrap_err().code(), "not_found");

    *world.model.hangs.lock().unwrap() = true;
    let id = world.open_with_story().await.review.id;
    world.service.delete(id.clone()).await.unwrap();
    assert!(world.service.writes.all_ended());
    assert_eq!(update(&id).await.unwrap_err().code(), "not_found");

    let id = world.open("feature").await.unwrap().review.id;
    git(
        &world.app(),
        &["worktree", "remove", path.to_str().unwrap()],
    );
    assert_eq!(update(&id).await.unwrap_err().code(), "unavailable");
}

#[tokio::test]
async fn a_story_has_its_diagrams_linked_to_what_is_there_and_keeps_them_when_fitted() {
    let (world, path) = World::with_changes();
    let id = world.open_with_story().await.review.id;
    let detail = world.written(&id).await;
    let told = detail.told.unwrap();
    assert_eq!(told.unverified, ["Nobody ran it."]);
    let diagram = &told.placement.diagrams[0];
    assert_eq!(diagram.shows.chapter, Some(0));
    assert!(diagram.shows.beats.is_empty(), "there is no chapter 7");
    let parts: Vec<_> = diagram.parts.iter().map(|p| (&*p.part, p.code)).collect();
    assert_eq!(parts, [("p", 1)]);

    write(&path, "a.rs", &TWO.replace("    2", "    21"));
    let told = world.update(&id, StoryMode::Fit).await.told.unwrap();

    assert_eq!(told.unverified, ["Nobody ran it."]);
    let diagram = &told.placement.diagrams[0];
    assert_eq!(diagram.shows.chapter, Some(0));
    assert_eq!(diagram.parts[0].code, 0, "the same code, now changed");
}

/// Through Git and the database, with files the model leaves out.
#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn every_chunk_stays_in_one_place_through_edits_and_fits(tc: hegel::TestCase) {
    let rounds = tc.draw(
        gs::vecs(hegel::compose!(|tc| {
            (index(tc, PLACES), content(tc), tc.draw(gs::booleans()))
        }))
        .min_size(1)
        .max_size(6),
    );

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let (world, path) = World::with_changes();
        world.model.leave_out("z.bin");
        let mut contents = [1; PLACES];
        write_places(&path, 0, &contents);
        let id = world.open_with_story().await.review.id;
        assert_eq!(world.written(&id).await.story.stale, None);

        for (place, content, fits) in rounds {
            contents[place] = content;
            write_places(&path, 0, &contents);
            world.open("feature").await.unwrap();
            places(&world.service.get(id.clone()).await.unwrap());
            if fits {
                let detail = world.update(&id, StoryMode::Fit).await;
                let [_, _, new] = places(&detail);
                assert!(new.is_empty());
                assert_eq!(detail.story.stale, None);
            }
        }
    });
}
