//! Reviews and their revisions in `local-chat.db`.

use rusqlite::Connection;
use tempfile::TempDir;
use vertebrae_chat_runtime::store::{
    ConversationRecord, LocalChatStore, NewReview, NewRevision, RevisionHolder,
    CURRENT_SCHEMA_VERSION,
};
use vertebrae_review_engine::review_story::ReviewStoryPr;
use vertebrae_syntax::semantic::LineSpan;
use vertebrae_worktree_changes::capture::{Capture, OmittedFile};
use vertebrae_worktree_changes::chunks::ChangeChunk;

fn store(dir: &TempDir) -> LocalChatStore {
    LocalChatStore::open(dir.path().join("local-chat.db")).unwrap()
}

fn new_review(id: &str, project: &str, branch: &str) -> NewReview {
    NewReview {
        id: id.into(),
        project_id: project.into(),
        branch: branch.into(),
        base: "refs/heads/main".into(),
        ticket_id: Some("ticket".into()),
        pr: Some(ReviewStoryPr {
            owner: "o".into(),
            repo: "r".into(),
            number: 7,
        }),
    }
}

fn new_revision(id: &str) -> NewRevision {
    let chunk = |path: &str, lines| ChangeChunk {
        path: path.into(),
        fingerprint: format!("{id}-{path}"),
        scope: "fn a".into(),
        lines,
    };
    NewRevision {
        id: id.into(),
        capture: Capture {
            merge_base: "base".into(),
            head: format!("head-{id}"),
            snapshot: Some(format!("snapshot-{id}")),
            omitted: vec![OmittedFile {
                path: "large".into(),
                size: 9,
            }],
        },
        chunks: vec![
            chunk("z.rs", Some(LineSpan { start: 3, end: 5 })),
            chunk("a.rs", None),
        ],
    }
}

fn at(second: u32) -> String {
    format!("2026-12-27T00:00:{second:02}.000000Z")
}

#[test]
fn a_review_and_its_chunks_survive_reopening_the_database() {
    let dir = TempDir::new().unwrap();
    let new = new_review("r1", "p", "feature");
    let first = new_revision("v1");
    let created = store(&dir).create_review(&new, &first, &at(1)).unwrap();

    let store = store(&dir);

    assert_eq!(created.pr, new.pr);
    assert_eq!(created.revision.capture, first.capture);
    assert_eq!(
        (created.revision.number, created.revision.chunk_count),
        (1, 2)
    );
    assert_eq!(store.review("r1").unwrap(), Some(created.clone()));
    assert_eq!(
        store.review_of_branch("p", "feature").unwrap(),
        Some(created)
    );
    assert_eq!(store.review_chunks("v1").unwrap(), first.chunks);
}

#[test]
fn a_second_review_of_a_branch_is_refused_whole() {
    let dir = TempDir::new().unwrap();
    let store = store(&dir);
    let create = |id, project, branch, revision| {
        store.create_review(
            &new_review(id, project, branch),
            &new_revision(revision),
            &at(1),
        )
    };
    create("r1", "p", "feature", "v1").unwrap();

    assert!(create("r2", "p", "feature", "v2").is_err());
    assert_eq!(store.review("r2").unwrap(), None);
    assert!(store.review_chunks("v2").unwrap().is_empty());

    create("r3", "p", "other", "v3").unwrap();
    create("r4", "q", "feature", "v4").unwrap();
    assert_eq!(store.reviews(Some("p")).unwrap().len(), 2);
    assert_eq!(store.reviews(None).unwrap().len(), 3);
}

#[test]
fn reviews_are_listed_by_their_latest_revision() {
    let dir = TempDir::new().unwrap();
    let store = store(&dir);
    for (id, second) in [("r1", 1), ("r2", 2)] {
        let revision = new_revision(&format!("{id}-first"));
        store
            .create_review(&new_review(id, "p", id), &revision, &at(second))
            .unwrap();
    }
    let updated = store
        .add_review_revision("r1", &new_revision("r1-second"), &at(3))
        .unwrap()
        .unwrap();

    let listed = store.reviews(Some("p")).unwrap();

    assert_eq!(updated.revision.number, 2);
    assert_eq!(updated.updated_at, at(3));
    assert_eq!(listed[0], updated);
    assert_eq!(listed[1].id, "r2");
    assert!(store
        .add_review_revision("gone", &new_revision("x"), &at(4))
        .unwrap()
        .is_none());
}

#[test]
fn the_database_refuses_to_change_a_revision() {
    let dir = TempDir::new().unwrap();
    store(&dir)
        .create_review(&new_review("r", "p", "b"), &new_revision("v"), &at(1))
        .unwrap();
    let conn = Connection::open(dir.path().join("local-chat.db")).unwrap();

    for change in [
        "UPDATE review_revisions SET head = 'other'",
        "UPDATE review_chunks SET fingerprint = 'other'",
    ] {
        let error = conn.execute(change, []).unwrap_err().to_string();
        assert!(error.contains("never changes"), "{error}");
    }
}

#[test]
fn pruning_keeps_the_current_held_and_recently_replaced_revisions() {
    let dir = TempDir::new().unwrap();
    let store = store(&dir);
    store
        .create_review(&new_review("r", "p", "b"), &new_revision("v1"), &at(1))
        .unwrap();
    for number in 2..=5 {
        store
            .add_review_revision("r", &new_revision(&format!("v{number}")), &at(number))
            .unwrap();
    }
    let kept = || -> Vec<u32> {
        let revisions = store.review_revisions("r").unwrap();
        revisions.iter().map(|revision| revision.number).collect()
    };
    store
        .hold_review_revision("v1", RevisionHolder::Story("s"))
        .unwrap();
    store
        .hold_review_revision("v1", RevisionHolder::Finding("f"))
        .unwrap();
    assert!(store
        .hold_review_revision("gone", RevisionHolder::Discussion("d"))
        .is_err());

    // 3 was replaced at second 4, 4 at second 5.
    store.prune_review_revisions("r", &at(4)).unwrap();
    assert_eq!(kept(), [1, 4, 5]);

    store
        .release_review_revisions(RevisionHolder::Story("s"))
        .unwrap();
    store.prune_review_revisions("r", &at(59)).unwrap();
    assert_eq!(kept(), [1, 5], "the finding still refers to it");

    store
        .release_review_revisions(RevisionHolder::Finding("f"))
        .unwrap();
    store.prune_review_revisions("r", &at(59)).unwrap();
    assert_eq!(kept(), [5]);
    assert!(store.review_chunks("v1").unwrap().is_empty());
}

#[test]
fn deleting_a_review_takes_its_revisions_even_when_held() {
    let dir = TempDir::new().unwrap();
    let store = store(&dir);
    store
        .create_review(&new_review("r", "p", "b"), &new_revision("v"), &at(1))
        .unwrap();
    store
        .hold_review_revision("v", RevisionHolder::Discussion("d"))
        .unwrap();

    assert!(store.delete_review("r").unwrap());
    assert!(!store.delete_review("r").unwrap());
    assert!(store.review_revisions("r").unwrap().is_empty());
    assert!(store.review_chunks("v").unwrap().is_empty());
}

/// The v3 schema had no review tables; its conversations and drafts stay.
#[test]
fn a_version_3_database_opens_with_its_conversations() {
    let dir = TempDir::new().unwrap();
    let mut conversation = ConversationRecord::new("chat", "claude", at(1));
    conversation.title = Some("Kept".into());
    store(&dir).upsert_conversation(&conversation).unwrap();
    let conn = Connection::open(dir.path().join("local-chat.db")).unwrap();
    conn.execute_batch(
        "DROP TABLE review_marks;
         DROP TABLE review_revision_holders;
         DROP TABLE review_chunks;
         DROP TABLE review_revisions;
         DROP TABLE reviews;
         PRAGMA user_version = 3;",
    )
    .unwrap();
    drop(conn);

    let store = store(&dir);

    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(
        store.get_conversation("chat").unwrap().unwrap().title,
        conversation.title
    );
    store
        .create_review(&new_review("r", "p", "b"), &new_revision("v"), &at(2))
        .unwrap();
}

#[test]
fn a_version_4_database_opens_with_its_reviews() {
    let dir = TempDir::new().unwrap();
    let created = store(&dir)
        .create_review(&new_review("r", "p", "b"), &new_revision("v"), &at(1))
        .unwrap();
    let conn = Connection::open(dir.path().join("local-chat.db")).unwrap();
    conn.execute_batch("DROP TABLE review_marks; PRAGMA user_version = 4;")
        .unwrap();
    drop(conn);

    let store = store(&dir);

    assert_eq!(store.review("r").unwrap(), Some(created));
    assert!(store.set_review_mark("r", "v-a.rs", true).unwrap());
}

#[test]
fn marks_belong_to_one_review_and_count_only_current_chunks() {
    let dir = TempDir::new().unwrap();
    let store = store(&dir);
    for (id, branch) in [("r1", "one"), ("r2", "two")] {
        let revision = new_revision(&format!("{id}-v1"));
        store
            .create_review(&new_review(id, "p", branch), &revision, &at(1))
            .unwrap();
    }
    let counted = |id: &str| store.review(id).unwrap().unwrap().reviewed_count;

    assert!(store.set_review_mark("r1", "r1-v1-a.rs", true).unwrap());
    assert!(!store.set_review_mark("r1", "r1-v1-a.rs", true).unwrap());
    assert_eq!((counted("r1"), counted("r2")), (1, 0));

    // The chunk goes and comes back.
    store
        .add_review_revision("r1", &new_revision("v2"), &at(2))
        .unwrap();
    assert_eq!(counted("r1"), 0);
    assert_eq!(store.review_marks("r1").unwrap(), ["r1-v1-a.rs"]);
    let mut back = new_revision("v3");
    back.chunks = new_revision("r1-v1").chunks;
    store.add_review_revision("r1", &back, &at(3)).unwrap();
    assert_eq!(counted("r1"), 1);

    assert!(store.set_review_mark("r1", "r1-v1-a.rs", false).unwrap());
    assert_eq!(counted("r1"), 0);

    store.set_review_mark("r1", "r1-v1-a.rs", true).unwrap();
    store.delete_review("r1").unwrap();
    assert!(store.review_marks("r1").unwrap().is_empty());
    assert!(store.set_review_mark("r1", "r1-v1-a.rs", true).is_err());
}
