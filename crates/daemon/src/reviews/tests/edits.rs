//! Edits asked for in discussions, made here by the test in place of an agent.

use serde_json::json;
use vertebrae_chat_runtime::store::{ReviewEditStatus, StoryMode};
use vertebrae_chat_runtime::worktree_turns::{EditOutcome, WorktreeHold};
use vertebrae_review_engine::review_findings::FindingStatus;

use super::*;
use crate::reviews::{EditUndo, ReviewEdit};

impl World {
    /// An edit that began: its ID, and its hold of the branch's files.
    async fn begin(&self, discussion: &str, path: &Path, request: &str) -> (String, WorktreeHold) {
        let edits = self.service.edits();
        let id = edits.asked(discussion, path, request).await.unwrap();
        let hold = self.turns.try_edit(path).expect("nobody else edits");
        edits.began(&id, path).await.unwrap();
        (id, hold)
    }

    /// A finished edit that wrote `contents` to `file`.
    async fn edit(&self, discussion: &str, path: &Path, file: &str, contents: &str) -> String {
        let (id, _hold) = self.begin(discussion, path, "Change it").await;
        write(path, file, contents);
        self.service.edits().ended(&id, EditOutcome::Done).await;
        id
    }

    async fn edits(&self, review_id: &str) -> Vec<ReviewEdit> {
        let detail = self.service.get(review_id.into()).await.unwrap();
        detail
            .discussions
            .into_iter()
            .flat_map(|discussion| discussion.edits)
            .collect()
    }

    async fn undo(&self, edit_id: &str) -> Option<String> {
        match self.service.undo_edit(edit_id.into()).await.unwrap() {
            EditUndo::Undone => None,
            EditUndo::Refused { reason } => Some(reason),
        }
    }

    /// `feature` with a story, and a discussion on its `fn a`.
    async fn discussed() -> (Self, PathBuf, ReviewRecord, String) {
        let (world, path) = Self::with_changes();
        let review = world.open_with_story().await.review;
        world.written(&review.id).await;
        let started = world
            .discuss("feature", "a.rs", ReviewThreadSide::Right, 2, "    10")
            .await;
        let id = started.unwrap().discussion.id;
        (world, path, review, id)
    }
}

fn read(directory: &Path, path: &str) -> String {
    fs::read_to_string(directory.join(path)).unwrap()
}

#[tokio::test]
async fn an_edit_is_shown_uncommitted_and_its_undo_restores_the_files() {
    let (mut world, path, review, discussion) = World::discussed().await;
    write(&path, "mine.txt", "mine\n");
    let before = read(&path, "a.rs");

    let edits = world.service.edits();
    let id = edits.asked(&discussion, &path, "Return 11").await.unwrap();
    assert_eq!(
        world.edits(&review.id).await[0].status,
        ReviewEditStatus::Waiting
    );
    let hold = world.turns.try_edit(&path).unwrap();
    edits.began(&id, &path).await.unwrap();
    write(&path, "a.rs", &before.replace("    10", "    11"));
    write(&path, "added.txt", "added\n");
    let running = world.open("feature").await.unwrap().review;
    let after = world.service.get(review.id.clone()).await.unwrap().review;
    assert_eq!(
        running.revision, after.revision,
        "no revision while it runs"
    );
    assert_eq!(
        world.edits(&review.id).await[0].status,
        ReviewEditStatus::Running
    );
    assert_eq!(
        world.undo(&id).await.unwrap(),
        "An agent is changing the branch's files. Undo once it is done."
    );
    world.announced();
    edits.ended(&id, EditOutcome::Done).await;
    drop(hold);
    assert_eq!(world.change().await, BranchReviewChange::Updated);

    let edit = world.edits(&review.id).await.remove(0);
    assert_eq!(edit.status, ReviewEditStatus::Done);
    assert_eq!(edit.request, "Return 11");
    assert_eq!(
        edit.files,
        ["a.rs", "added.txt"],
        "mine.txt was there before"
    );
    assert!(edit.uncommitted && !edit.undone);
    let changes = world.service.edit_changes(id.clone()).await.unwrap();
    let paths: Vec<_> = changes
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(paths, ["a.rs", "added.txt"]);

    // Committing it changes nothing about undoing it.
    commit(&path, "taken in");
    world.open("feature").await.unwrap();
    assert!(!world.edits(&review.id).await[0].uncommitted);
    assert_eq!(world.undo(&id).await, None);
    assert_eq!(read(&path, "a.rs"), before);
    assert!(!path.join("added.txt").exists());
    assert_eq!(read(&path, "mine.txt"), "mine\n");
    assert!(world.edits(&review.id).await[0].undone);
    assert_eq!(world.undo(&id).await.unwrap(), "There is nothing to undo");
}

#[tokio::test]
async fn an_undo_is_refused_with_its_reason_once_the_lines_changed() {
    let (world, path, review, discussion) = World::discussed().await;
    let before = read(&path, "a.rs");
    let edited = before.replace("    10", "    11");
    let id = world.edit(&discussion, &path, "a.rs", &edited).await;
    let since = edited.replace("    11", "    12");
    write(&path, "a.rs", &since);

    let reason = world.undo(&id).await.expect("refused");

    assert!(reason.contains("a.rs"), "{reason}");
    assert_eq!(read(&path, "a.rs"), since);
    assert!(!world.edits(&review.id).await[0].undone);

    // Lines it did not touch may have changed.
    write(&path, "a.rs", &edited.replace("    20", "    21"));
    assert_eq!(world.undo(&id).await, None);
    assert_eq!(read(&path, "a.rs"), before.replace("    20", "    21"));
}

#[tokio::test]
async fn a_failed_or_stopped_edit_says_what_it_left_and_can_be_undone() {
    let (world, path, review, discussion) = World::discussed().await;
    let before = read(&path, "a.rs");
    let failed = EditOutcome::Failed("no credit".into());

    for (count, outcome) in [failed, EditOutcome::Stopped].into_iter().enumerate() {
        let (id, hold) = world.begin(&discussion, &path, "Try").await;
        write(&path, "a.rs", &before.replace("    10", "    11"));
        world.service.edits().ended(&id, outcome.clone()).await;
        drop(hold);

        let edit = world.edits(&review.id).await.remove(count);
        let status = match outcome {
            EditOutcome::Failed(error) => ReviewEditStatus::Failed { error },
            _ => ReviewEditStatus::Stopped,
        };
        assert_eq!((edit.status, edit.files), (status, vec!["a.rs".into()]));
        assert_eq!(world.undo(&id).await, None);
        assert_eq!(read(&path, "a.rs"), before);
    }

    // One that left nothing says so.
    let (id, hold) = world.begin(&discussion, &path, "Try").await;
    world.service.edits().ended(&id, EditOutcome::Stopped).await;
    drop(hold);
    assert_eq!(world.edits(&review.id).await[2].files, [""; 0]);
    let none = world.service.edit_changes(id.clone()).await.unwrap_err();
    assert_eq!(none.code(), "not_found");
    assert_eq!(world.undo(&id).await.unwrap(), "There is nothing to undo");
}

#[tokio::test]
async fn an_edit_the_daemon_did_not_see_end_is_settled_by_the_next() {
    let (world, path, review, discussion) = World::discussed().await;
    let (_, hold) = world.begin(&discussion, &path, "Try").await;
    write(&path, "added.txt", "added\n");
    let edits = world.service.edits();
    edits.asked(&discussion, &path, "Then this").await.unwrap();
    drop(hold);

    let next = world.restarted();
    next.settle_edits().await;

    let edits = world.edits(&review.id).await;
    let said = |error: &str| ReviewEditStatus::Failed {
        error: error.into(),
    };
    assert_eq!(edits[0].status, said("Vertebrae stopped while it ran."));
    assert_eq!(edits[0].files, ["added.txt"]);
    assert_eq!(edits[1].status, said("Vertebrae stopped before it began."));
    assert_eq!(edits[1].files, [""; 0]);
}

#[tokio::test]
async fn the_story_takes_in_an_edit_and_its_undo() {
    let (world, path, review, discussion) = World::discussed().await;
    let written = world.model.asked();
    let changed = read(&path, "a.rs").replace("    10", "    11");
    let told = async || world.service.get(review.id.clone()).await.unwrap();

    let id = world.edit(&discussion, &path, "a.rs", &changed).await;
    assert_eq!(told().await.story.stale, None);
    let other = world.edit(&discussion, &path, "added.txt", "added\n").await;
    let detail = told().await;
    assert_eq!(detail.story.stale, None);
    let chapters = detail.told.unwrap().placement.chapters;
    let whys: Vec<_> = chapters
        .iter()
        .flat_map(|c| &c.chunks)
        .map(|c| c.why.clone())
        .collect();
    assert!(whys.contains(&"Change it".to_owned()), "{whys:?}");
    for edit in [id, other] {
        assert_eq!(world.undo(&edit).await, None);
        assert_eq!(told().await.story.stale, None);
    }
    assert_eq!(world.model.asked(), written, "no model was asked");

    // A change of no known reason still makes it stale, and an edit after it
    // does not hide that.
    write(&path, "b.txt", "b\n");
    world.open("feature").await.unwrap();
    assert!(told().await.story.stale.is_some());
    world.edit(&discussion, &path, "c.txt", "c\n").await;
    assert!(told().await.story.stale.is_some());
}

#[tokio::test]
async fn an_edit_made_while_the_story_is_written_is_in_it() {
    let (mut world, path, review, discussion) = World::discussed().await;
    *world.model.hangs.lock().unwrap() = true;
    let update = world
        .service
        .update_story(review.id.clone(), StoryMode::Rewrite, None);
    update.await.unwrap();
    world.edit(&discussion, &path, "added.txt", "added\n").await;
    // Discard the edit notifications while the writer is still paused.
    world.announced();
    *world.model.hangs.lock().unwrap() = false;

    // The writer announces completion after carrying the edit into the new story.
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    let detail = world.service.get(review.id.clone()).await.unwrap();
    assert_eq!(detail.story.status, crate::reviews::StoryStatus::Ready);

    assert_ne!(detail.story.title.as_deref(), Some("Story 1"), "a new one");
    assert_eq!(detail.story.stale, None);
}

#[tokio::test]
async fn a_finding_is_fixed_by_an_edit_and_open_again_once_undone_or_reported() {
    let (world, path, review, _) = World::discussed().await;
    let finding = json!({
        "key": "k", "kind": "behaviour", "severity": "high", "title": "Wrong number",
        "problem": "It breaks.", "path": "a.rs", "lines": { "start": 2, "end": 3 },
    });
    let review = world.service.get(review.id).await.unwrap().review;
    world
        .report(&review, "s", vec![finding.clone()])
        .await
        .unwrap();
    let status = async || world.findings(&review.id).await[0].finding.status.clone();
    let id = world.findings(&review.id).await[0].finding.id.clone();

    let fix = world
        .service
        .fix_finding(review.id.clone(), id.clone())
        .await
        .unwrap();
    let anchor = &fix.discussion.anchor;
    assert_eq!(
        (
            anchor.path.as_str(),
            anchor.range.start_line,
            anchor.range.line
        ),
        ("a.rs", 2, 3)
    );
    assert_eq!(anchor.code, "    10\n}");
    assert_eq!(
        anchor.finding.as_deref(),
        Some("Wrong number\n\nIt breaks.")
    );
    assert_eq!(fix.discussion.question, "Fix this: Wrong number");
    assert_eq!(status().await, FindingStatus::Open, "nothing is fixed yet");
    let discussion = fix.discussion.id;

    // A stopped edit, and one that changed nothing, fix nothing.
    let (stopped, hold) = world.begin(&discussion, &path, "Fix").await;
    write(&path, "half.txt", "half\n");
    world
        .service
        .edits()
        .ended(&stopped, EditOutcome::Stopped)
        .await;
    drop(hold);
    let same = read(&path, "a.rs");
    world.edit(&discussion, &path, "a.rs", &same).await;
    assert_eq!(status().await, FindingStatus::Open);

    let edited = same.replace("    10", "    11");
    let first = world.edit(&discussion, &path, "a.rs", &edited).await;
    let fixed = FindingStatus::Fixed {
        by: "an edit in its discussion".into(),
        note: None,
    };
    assert_eq!(status().await, fixed);
    let closed = world.service.fix_finding(review.id.clone(), id).await;
    assert_eq!(
        closed.unwrap_err().to_string(),
        "This finding is closed by now"
    );
    let second = world.edit(&discussion, &path, "more.txt", "more\n").await;
    assert_eq!(world.undo(&second).await, None);
    assert_eq!(status().await, fixed, "the first edit is still there");
    assert_eq!(world.undo(&first).await, None);
    assert_eq!(status().await, FindingStatus::Open);

    world.edit(&discussion, &path, "a.rs", &edited).await;
    assert_eq!(status().await, fixed);
    let now = world.open("feature").await.unwrap().review;
    world.report(&now, "s", vec![finding]).await.unwrap();
    assert_eq!(status().await, FindingStatus::Open);
}

#[tokio::test]
async fn a_finding_off_the_changes_cannot_be_fixed_in_a_discussion() {
    let (world, _, review, _) = World::discussed().await;
    let review = world.service.get(review.id).await.unwrap().review;
    let whole = json!({
        "key": "k", "kind": "other", "severity": "low", "title": "t", "problem": "p",
    });
    world.report(&review, "s", vec![whole]).await.unwrap();
    let id = world.findings(&review.id).await[0].finding.id.clone();

    let refused = world.service.fix_finding(review.id, id).await.unwrap_err();

    assert_eq!(refused.code(), "invalid");
}

#[tokio::test]
async fn an_edit_needs_the_branch_checked_out_and_at_rest() {
    let (world, path, review, discussion) = World::discussed().await;
    let edits = world.service.edits();
    let elsewhere = edits.asked(&discussion, &world.app(), "x").await;
    assert_eq!(
        elsewhere.unwrap_err(),
        "feature was checked out somewhere else meanwhile"
    );
    let gone = edits.asked("gone", &path, "x").await.unwrap_err();
    assert_eq!(gone, "This discussion was deleted");
    assert_eq!(world.edits(&review.id).await, []);

    // A file-changing step waits for the edit, and says so.
    let (id, hold) = world.begin(&discussion, &path, "x").await;
    let removal = world.service.remove_worktree(review.id.clone(), true).await;
    let WorktreeRemoval::Refused { reason } = removal.unwrap() else {
        panic!("removed under an edit");
    };
    let message = "An edit asked for in a discussion is changing its files.".to_owned();
    assert_eq!(reason, RemovalRefusal::Git { message });
    edits.ended(&id, EditOutcome::Done).await;
    drop(hold);

    git(&path, &["checkout", "-q", "--detach"]);
    let detached = edits.asked(&discussion, &path, "x").await.unwrap_err();
    assert_eq!(detached, "feature is not checked out");
}

#[tokio::test]
async fn deleting_a_discussion_leaves_what_its_edits_changed() {
    let (world, path, review, discussion) = World::discussed().await;
    let id = world.edit(&discussion, &path, "added.txt", "added\n").await;

    let deleted = world.service.delete_discussion(discussion).await;
    deleted.unwrap();

    assert_eq!(read(&path, "added.txt"), "added\n");
    assert_eq!(world.edits(&review.id).await, []);
    let undo = world.service.undo_edit(id).await.unwrap_err();
    assert_eq!(undo.to_string(), "This edit's discussion was deleted");
}
