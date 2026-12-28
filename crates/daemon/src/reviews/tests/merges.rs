//! What a review shows once its branch is merged.

use vertebrae_review_engine::github::{
    BranchMerge, BranchPr, GithubPrState, GithubPullRequest, PrBranch,
};
use vertebrae_worktree_changes::outline::{ChangeArea, ChangeSize};

use super::*;

pub(super) type Prs = Arc<Mutex<HashMap<String, BranchPr>>>;

pub(super) fn find(prs: &Prs) -> FindPr {
    let prs = Arc::clone(prs);
    Arc::new(move |_, branch| {
        let found = prs.lock().unwrap().get(&branch.name).cloned();
        Box::pin(std::future::ready(found))
    })
}

pub(super) fn no_prs() -> FindPr {
    find(&Prs::default())
}

const MERGED_AT: &str = "2026-12-28T10:00:00Z";
const SHOWN_AT: &str = "2026-12-28T10:00:00.000000Z";

fn pull_request(head: &str, base: &str) -> BranchPr {
    BranchPr::Found {
        host: "github.com".into(),
        pr: Box::new(GithubPullRequest {
            owner: "example".into(),
            repo: "demo".into(),
            number: 7,
            title: "Feature".into(),
            state: GithubPrState::Merged,
            head_ref: "feature".into(),
            head_repo: None,
            base_ref: "main".into(),
            url: String::new(),
            author: None,
            updated_at: None,
        }),
        head: head.into(),
        merged: Some(BranchMerge {
            at: MERGED_AT.into(),
            base: base.into(),
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Method {
    Commit,
    Squash,
    Rebase,
}

const METHODS: [Method; 3] = [Method::Commit, Method::Squash, Method::Rebase];

impl World {
    /// `feature` with two commits, checked out at the returned path.
    fn with_commits() -> (Self, PathBuf) {
        let world = Self::new();
        let path = world.root().join("work");
        git(
            &world.app(),
            &["worktree", "add", "-q", path.to_str().unwrap(), "feature"],
        );
        write(&path, "a.rs", "fn a() -> u32 {\n    2\n}\n");
        commit(&path, "one");
        write(&path, "b.rs", "fn b() {}\n");
        commit(&path, "two");
        (world, path)
    }

    /// Merge `feature` into `main`, which moves on after it.
    fn merge(&self, method: Method) {
        let app = self.app();
        match method {
            Method::Commit => {
                git(&app, &["merge", "-q", "--no-ff", "-m", "merge", "feature"]);
            }
            Method::Squash => {
                git(&app, &["merge", "-q", "--squash", "feature"]);
                commit(&app, "squashed");
            }
            Method::Rebase => {
                // Another committer, or the commits would be the same ones.
                write(&app, "between.txt", "between\n");
                commit(&app, "between");
                git(&app, &["cherry-pick", "main..feature"]);
            }
        }
        write(&app, "later.txt", "later\n");
        commit(&app, "later");
    }

    /// Take the branch and its checkout away.
    fn drop_feature(&self, path: &Path) {
        let app = self.app();
        git(&app, &["worktree", "remove", path.to_str().unwrap()]);
        git(&app, &["branch", "-q", "-D", "feature"]);
    }

    fn says(&self, head: &str, base: &str) {
        let pr = pull_request(head, base);
        self.prs.lock().unwrap().insert("feature".into(), pr);
    }

    async fn detail(&self) -> BranchReviewDetail {
        let review = self.open("feature").await.unwrap().review;
        self.service.get(review.id).await.unwrap()
    }

    /// What the review tells without a story is what `with_commits` made.
    async fn assert_outline(&self, detail: &BranchReviewDetail, case: &str) {
        let revision = detail.review.revision.id.clone();
        let read = self.service.changes(revision).await.unwrap();
        assert_eq!(read.changes.files.len(), 2, "{case}");
        let Outline {
            commits,
            commits_left_out,
            size,
            areas,
        } = read.outline;

        let subjects: Vec<_> = commits.iter().map(|commit| &commit.subject).collect();
        assert_eq!(subjects, ["one", "two"], "{case}");
        assert_eq!(commits_left_out, 0, "{case}");
        let expected = ChangeSize {
            files: 2,
            chunks: 2,
            additions: 2,
            deletions: 1,
        };
        assert_eq!(size, expected, "{case}");
        let top = ChangeArea {
            path: String::new(),
            size: expected,
        };
        assert_eq!(areas, [top], "{case}");
    }
}

fn paths(detail: &BranchReviewDetail) -> Vec<&str> {
    detail
        .chunks
        .iter()
        .map(|chunk| chunk.path.as_str())
        .collect()
}

fn head_of(directory: &Path, name: &str) -> String {
    git(directory, &["rev-parse", name])
}

#[tokio::test]
async fn merging_an_open_review_changes_nothing_but_that_it_is_merged() {
    for method in METHODS {
        let (world, _) = World::with_commits();
        world
            .discuss("feature", "b.rs", ReviewThreadSide::Right, 1, "fn b() {}")
            .await
            .unwrap();
        let before = world.detail().await;
        let read = before.chunks[0].fingerprint.clone();
        world
            .service
            .set_reviewed(before.review.id.clone(), read, true)
            .await
            .unwrap();
        world
            .report(
                &before.review,
                "code review",
                vec![findings::at("k", "b.rs", 1)],
            )
            .await
            .unwrap();
        let before = world.detail().await;
        assert_eq!(before.review.merged, None);

        let watcher = tokio::spawn(watcher::watch(
            Arc::clone(&world.service),
            Duration::from_millis(50),
            Duration::from_millis(50),
        ));
        world.merge(method);
        let id = before.review.id.clone();
        settle(|| {
            let review = world.service.store.review(&id).unwrap().unwrap();
            review.merged.is_some()
        })
        .await;
        watcher.abort();

        let after = world.detail().await;
        assert!(after.review.merged.as_ref().unwrap().at.is_some());
        assert_eq!(after.review.revision, before.review.revision, "{method:?}");
        assert_eq!(after.chunks, before.chunks);
        assert_eq!(after.reviewed, before.reviewed);
        assert_eq!(after.discussions, before.discussions);
        assert_eq!(after.findings, before.findings);
        assert_eq!(after.review.reviewed_count, 1);
    }
}

#[tokio::test]
async fn a_branch_merged_earlier_opens_on_what_it_changed() {
    for method in METHODS {
        let (world, path) = World::with_commits();
        world.merge(method);

        let detail = world.detail().await;
        assert_eq!(paths(&detail), ["a.rs", "b.rs"], "{method:?}");
        assert!(detail.review.merged.is_some());
        world.assert_outline(&detail, &format!("{method:?}")).await;

        // It went on after the merge.
        write(&path, "c.rs", "fn c() {}\n");
        commit(&path, "three");
        let detail = world.detail().await;
        assert_eq!(paths(&detail), ["c.rs"], "{method:?}");
        assert_eq!(detail.review.merged, None);
    }
}

#[tokio::test]
async fn a_review_a_merge_had_emptied_shows_its_changes_again() {
    let (world, _) = World::with_commits();
    let before = world.detail().await;
    world.merge(Method::Commit);
    // As the last version left it.
    let head = head_of(&world.app(), "feature");
    let empty = Capture {
        merge_base: head.clone(),
        head,
        snapshot: None,
        omitted: Vec::new(),
    };
    let empty = revision(&world.app(), &before.review.id, empty).unwrap();
    let now = timestamp(Utc::now());
    world
        .service
        .store
        .add_review_revision(&before.review.id, &empty, &now)
        .unwrap();

    let detail = world.detail().await;
    assert_eq!(detail.chunks, before.chunks);
    assert!(detail.review.merged.is_some());
}

#[tokio::test]
async fn a_branch_without_changes_is_not_merged() {
    let world = World::new();
    write(&world.app(), "later.txt", "later\n");
    commit(&world.app(), "later");

    let detail = world.detail().await;
    assert_eq!((detail.chunks.len(), detail.review.merged), (0, None));
}

/// Its commits are still on the remote, as a pull request's are.
#[tokio::test]
async fn a_merged_branch_that_is_gone_is_reviewed_without_a_checkout() {
    for method in METHODS {
        for fetched in [true, false] {
            let (world, path) = World::with_commits();
            let (app, origin) = (world.app(), world.root().join("origin.git"));
            let base = head_of(&app, "main");
            let head = head_of(&app, "feature");
            git(&app, &["push", "-q", "origin", "feature:refs/pull/7/head"]);
            git(
                &origin,
                &["config", "uploadpack.allowAnySHA1InWant", "true"],
            );
            world.merge(method);
            world.drop_feature(&path);
            if !fetched {
                git(&app, &["reflog", "expire", "--expire=now", "--all"]);
                git(&app, &["gc", "-q", "--prune=now"]);
            }
            let before = world.traces();
            assert_eq!(world.open("feature").await.unwrap_err().code(), "not_found");
            assert_eq!(world.traces(), before);

            world.says(&head, &base);
            let opened = world.open("feature").await.unwrap();
            assert_eq!(opened.worktree, None);
            let detail = world.detail().await;
            assert_eq!(paths(&detail), ["a.rs", "b.rs"], "{method:?} {fetched}");
            world
                .assert_outline(&detail, &format!("{method:?} {fetched}"))
                .await;
            assert_eq!(detail.review.merged.unwrap().at.unwrap(), SHOWN_AT);
            assert!(!git(&app, &["branch"]).contains("feature"));
        }
    }
}

#[tokio::test]
async fn a_branch_deleted_on_the_remote_is_read_from_the_last_fetch() {
    let (world, path) = World::with_commits();
    let (app, origin) = (world.app(), world.root().join("origin.git"));
    git(&app, &["push", "-q", "origin", "feature"]);
    world.merge(Method::Squash);
    world.drop_feature(&path);
    git(&origin, &["branch", "-q", "-D", "feature"]);

    let detail = world.detail().await;
    assert_eq!(paths(&detail), ["a.rs", "b.rs"]);
    assert!(detail.review.merged.is_some());
}

#[tokio::test]
async fn what_is_shown_stays_when_the_branch_is_deleted_after_its_merge() {
    let (world, path) = World::with_commits();
    let before = world.detail().await;
    world.merge(Method::Squash);
    world.drop_feature(&path);

    let detail = world.detail().await;
    assert_eq!(detail.review.revision, before.review.revision);
    assert!(detail.review.merged.is_some());
}

#[tokio::test]
async fn commits_that_cannot_be_found_are_said_to_be_missing() {
    let world = World::new();
    let base = head_of(&world.app(), "main");
    let gone = "1".repeat(40);
    world.says(&gone, &base);

    let detail = world.detail().await;
    assert!(detail.chunks.is_empty());
    let merged = detail.review.merged.unwrap();
    assert!(merged.commits_missing);
    assert_eq!(merged.at.unwrap(), SHOWN_AT);

    // Without a branch to show either, there is nothing to make a review of.
    world.service.delete(detail.review.id).await.unwrap();
    git(&world.app(), &["worktree", "prune"]);
    world.drop_feature(&world.root().join("atlas-feature"));
    let before = world.traces();
    let error = world.open("feature").await.unwrap_err();
    assert_eq!(error.code(), "not_found");
    assert!(error.to_string().contains("commits cannot be found"));
    assert_eq!(world.traces(), before);
}

/// Squashed with other edits, so that Git's history does not show it.
#[tokio::test]
async fn a_pull_request_read_for_the_page_marks_the_review_merged() {
    let (mut world, _) = World::with_commits();
    let before = world.detail().await;
    let (base, head) = (
        head_of(&world.app(), "main"),
        head_of(&world.app(), "feature"),
    );
    git(&world.app(), &["merge", "-q", "--squash", "feature"]);
    write(&world.app(), "b.rs", "fn other() {}\n");
    commit(&world.app(), "squashed otherwise");
    world.announced();
    assert_eq!(world.detail().await.review.merged, None);

    let asked = [PrBranch {
        name: "feature".into(),
        remote: None,
        pr: None,
    }];
    let found = [pull_request(&head, &base)];
    world.service.learn_merges(PROJECT, &asked, &found);

    assert_eq!(world.change().await, BranchReviewChange::Updated);
    let detail = world.detail().await;
    assert_eq!(detail.chunks, before.chunks);
    assert_eq!(detail.review.merged.unwrap().at.unwrap(), SHOWN_AT);
}

#[tokio::test]
async fn a_revision_whose_commits_are_gone_says_so() {
    let (world, _) = World::with_commits();
    let detail = world.detail().await;
    let lost = NewRevision {
        id: "lost".into(),
        capture: Capture {
            merge_base: "1".repeat(40),
            ..detail.review.revision.capture
        },
        chunks: Vec::new(),
    };
    let now = timestamp(Utc::now());
    let store = &world.service.store;
    store
        .add_review_revision(&detail.review.id, &lost, &now)
        .unwrap();

    let error = world.service.changes("lost".into()).await.unwrap_err();
    assert_eq!(error.code(), "not_found");
    assert!(error.to_string().contains("no longer in this repository"));
}
