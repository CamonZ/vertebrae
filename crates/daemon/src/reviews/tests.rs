use std::collections::HashMap;
use std::fs;
use std::sync::Mutex;
use std::time::Duration;

use hegel::{HealthCheck, TestCase, generators as gs};

use vertebrae_review_engine::review_anchors::{DiscussedLines, ReviewLineRange};
use vertebrae_review_engine::review_threads::ReviewThreadSide;

use super::*;

mod edits;
mod findings;
mod merges;
mod remote;
mod scripts;
mod stories;
mod tickets;

const PROJECT: &str = "p1";
/// Not what the main checkout's directory is called.
const SLUG: &str = "atlas";

fn project_at(root: &Path) -> ProjectEntry {
    ProjectEntry {
        slug: SLUG.into(),
        project_id: PROJECT.into(),
        path: root.join("app").to_str().unwrap().into(),
    }
}

/// A project's main checkout on `main`, cloned from a remote holding
/// `main` and `remote-only`, with a local branch `feature`.
struct World {
    dir: tempfile::TempDir,
    service: Arc<ReviewService>,
    events: broadcast::Receiver<BranchReviewChanged>,
    /// The conversations whose live sessions were ended.
    ended: Arc<Mutex<Vec<String>>>,
    model: Arc<stories::Model>,
    turns: WorktreeTurns,
    /// The pull requests on GitHub, by branch.
    prs: merges::Prs,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let store = LocalChatStore::open(root.join("local-chat.db")).unwrap();
        let project = project_at(&root);
        let (events, receiver) = broadcast::channel(EVENT_CAPACITY);
        let ended = Arc::new(Mutex::new(Vec::new()));
        let ending = Arc::clone(&ended);
        let model = Arc::new(stories::Model::default());
        let turns = WorktreeTurns::default();
        let prs = merges::Prs::default();
        let world = Self {
            service: ReviewService::new(
                store,
                Arc::new(move |id| (id == PROJECT).then(|| project.clone())),
                merges::find(&prs),
                Sessions {
                    end: Arc::new(move |id| {
                        ending.lock().unwrap().push(id);
                        Box::pin(async {})
                    }),
                    ask: stories::ask(&model),
                    turns: turns.clone(),
                },
                events,
            ),
            ended,
            turns,
            prs,
            model,
            events: receiver,
            dir,
        };

        let app = world.app();
        fs::create_dir(&app).unwrap();
        git(&app, &["init", "-q", "-b", "main"]);
        git(&app, &["config", "user.email", "test@example.com"]);
        git(&app, &["config", "user.name", "Test"]);
        git(&app, &["config", "commit.gpgsign", "false"]);
        write(&app, "a.rs", "fn a() -> u32 {\n    1\n}\n");
        commit(&app, "base");
        git(&root, &["clone", "-q", "--bare", "app", "origin.git"]);
        git(&root.join("origin.git"), &["branch", "remote-only"]);
        git(&app, &["remote", "add", "origin", "../origin.git"]);
        git(&app, &["branch", "feature"]);
        world
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn app(&self) -> PathBuf {
        self.root().join("app")
    }

    async fn open(&self, branch: &str) -> Result<BranchReview, ReviewError> {
        let request = OpenReviewRequest {
            branch: branch.into(),
            ..OpenReviewRequest::default()
        };
        self.service.open(PROJECT.into(), request).await
    }

    /// The service of another daemon over the same data.
    fn restarted(&self) -> Arc<ReviewService> {
        let project = project_at(&self.root());

        ReviewService::new(
            LocalChatStore::open(self.root().join("local-chat.db")).unwrap(),
            Arc::new(move |_| Some(project.clone())),
            merges::find(&self.prs),
            Sessions {
                end: Arc::new(|_| Box::pin(async {})),
                ask: stories::ask(&self.model),
                turns: self.turns.clone(),
            },
            broadcast::channel(EVENT_CAPACITY).0,
        )
    }

    /// The review of `branch` as of now, asked about lines of its last
    /// revision that read `code`.
    async fn discuss(
        &self,
        branch: &str,
        path: &str,
        side: ReviewThreadSide,
        start_line: u32,
        code: &str,
    ) -> Result<ReviewDiscussion, ReviewError> {
        let review = self.open(branch).await.unwrap().review;
        let chunks = self.service.get(review.id.clone()).await.unwrap().chunks;
        let anchor = ReviewDiscussionAnchor {
            revision_id: review.revision.id,
            path: path.into(),
            side,
            range: ReviewLineRange {
                start_line,
                line: start_line + code.lines().count() as u32 - 1,
            },
            code: code.into(),
            chunk: chunks[0].fingerprint.clone(),
            reason: None,
            finding: None,
        };

        self.service
            .start_discussion(review.id, anchor, "Why?".into())
            .await
    }

    /// Where the review's discussions are once it follows its branch.
    async fn placed(&self, branch: &str) -> Vec<Option<(String, u32, u32)>> {
        let review = self.open(branch).await.unwrap().review;
        let detail = self.service.get(review.id).await.unwrap();
        detail
            .discussions
            .into_iter()
            .map(|discussion| {
                discussion
                    .lines
                    .map(|DiscussedLines { path, range }| (path, range.start_line, range.line))
            })
            .collect()
    }

    /// Everything an open could leave behind.
    fn traces(&self) -> (String, String, Vec<String>, usize) {
        let mut entries: Vec<String> = fs::read_dir(self.root())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.starts_with("local-chat.db"))
            .collect();
        entries.sort();
        (
            git(&self.app(), &["worktree", "list", "--porcelain"]),
            git(
                &self.app(),
                &["for-each-ref", "refs/heads", "refs/vertebrae"],
            ),
            entries,
            self.service.store.reviews(None).unwrap().len(),
        )
    }

    /// The changes announced and not yet read.
    fn announced(&mut self) -> Vec<BranchReviewChanged> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    /// The next change announced, within a few seconds.
    async fn change(&mut self) -> BranchReviewChange {
        tokio::time::timeout(Duration::from_secs(20), self.events.recv())
            .await
            .expect("no change was announced")
            .unwrap()
            .change
    }
}

fn git(directory: &Path, args: &[&str]) -> String {
    let mut command = std::process::Command::new("git");
    for variable in super::git::REPOSITORY_VARIABLES {
        command.env_remove(variable);
    }
    let output = command
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim_end().into()
}

fn write(directory: &Path, path: &str, contents: &str) {
    fs::write(directory.join(path), contents).unwrap();
}

fn commit(directory: &Path, message: &str) {
    git(directory, &["add", "-A"]);
    git(directory, &["commit", "-q", "--allow-empty", "-m", message]);
}

fn path_of(opened: &BranchReview) -> PathBuf {
    PathBuf::from(&opened.worktree.as_ref().unwrap().path)
}

#[tokio::test]
async fn a_branch_already_checked_out_is_reviewed_where_it_is() {
    let world = World::new();
    let linked = world.root().join("elsewhere");
    git(
        &world.app(),
        &["worktree", "add", "-q", linked.to_str().unwrap(), "feature"],
    );
    let before = git(&world.app(), &["worktree", "list", "--porcelain"]);

    let main = world.open("main").await.unwrap();
    assert!(main.worktree.as_ref().unwrap().main);
    assert_eq!(path_of(&main), world.app());
    let feature = world.open("feature").await.unwrap();
    assert!(!feature.worktree.as_ref().unwrap().main);
    assert_eq!(path_of(&feature), linked);

    let after = git(&world.app(), &["worktree", "list", "--porcelain"]);
    assert_eq!(after, before);
}

#[tokio::test]
async fn a_branch_checked_out_nowhere_gets_a_worktree_beside_the_main_checkout() {
    let world = World::new();

    let opened = world.open("feature").await.unwrap();

    assert_eq!(path_of(&opened), world.root().join("atlas-feature"));
    assert_eq!(
        git(&path_of(&opened), &["branch", "--show-current"]),
        "feature"
    );
    assert_eq!(opened.review.base, "refs/heads/main");
    assert_eq!(opened.review.revision.number, 1);
}

#[tokio::test]
async fn a_tickets_worktree_is_named_after_the_slug_once() {
    let world = World::new();

    for (branch, directory) in [
        ("ticket/7765cee8-title", "atlas-7765cee8"),
        ("atlas-55009ce4", "atlas-55009ce4"),
        ("atlas-plain", "atlas-plain"),
    ] {
        git(&world.app(), &["branch", branch]);
        let opened = world.open(branch).await.unwrap();
        assert_eq!(path_of(&opened), world.root().join(directory));

        let made = world.traces();
        let again = world.open(branch).await.unwrap();
        assert_eq!(path_of(&again), path_of(&opened));
        assert_eq!(world.traces(), made);
    }
}

#[tokio::test]
async fn a_worktree_named_after_the_directory_is_kept() {
    let world = World::new();
    let old = world.root().join("app-7765cee8");
    git(
        &world.app(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "ticket/7765cee8-title",
            old.to_str().unwrap(),
        ],
    );

    let opened = world.open("ticket/7765cee8-title").await.unwrap();

    assert_eq!(path_of(&opened), old);
    assert!(!world.root().join("atlas-7765cee8").exists());
}

#[tokio::test]
async fn a_branch_only_on_the_remote_is_fetched_and_made_local() {
    let world = World::new();
    let theirs = git(
        &world.root().join("origin.git"),
        &["rev-parse", "remote-only"],
    );

    let opened = world.open("remote-only").await.unwrap();

    let path = path_of(&opened);
    assert_eq!(path, world.root().join("atlas-remote-only"));
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), theirs);
    assert_eq!(
        git(&path, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/remote-only"
    );
}

#[tokio::test]
async fn a_worktree_whose_directory_is_gone_is_made_again() {
    let world = World::new();
    let first = world.open("feature").await.unwrap();
    fs::remove_dir_all(path_of(&first)).unwrap();

    let again = world.open("feature").await.unwrap();

    assert_eq!(again.review.id, first.review.id);
    assert!(path_of(&again).join("a.rs").exists());
}

#[tokio::test]
async fn a_worktree_made_again_is_announced_without_the_watcher() {
    let mut world = World::new();
    let first = world.open("feature").await.unwrap();
    let path = path_of(&first);
    world
        .service
        .remove_worktree(first.review.id.clone(), false)
        .await
        .unwrap();
    assert!(!path.exists());
    world.announced();

    let again = world.open("feature").await.unwrap();

    assert_eq!(again.review, first.review);
    assert_eq!(path_of(&again), world.root().join("atlas-feature"));
    let updated = BranchReviewChanged {
        project_id: PROJECT.into(),
        review_id: first.review.id,
        change: BranchReviewChange::Updated,
    };
    assert_eq!(world.announced(), [updated]);

    world.open("feature").await.unwrap();
    assert_eq!(world.announced(), [], "nothing changed");
}

#[tokio::test]
async fn a_worktree_made_again_with_a_new_revision_is_announced_once() {
    let mut world = World::new();
    let first = world.open("feature").await.unwrap();
    let path = path_of(&first);
    write(&path, "new.txt", "new\n");
    commit(&path, "new");
    git(
        &world.app(),
        &["worktree", "remove", path.to_str().unwrap()],
    );
    world.announced();

    let again = world.open("feature").await.unwrap();

    assert_ne!(again.review.revision.number, first.review.revision.number);
    let changes: Vec<_> = world.announced().iter().map(|event| event.change).collect();
    assert_eq!(changes, [BranchReviewChange::Updated]);
}

#[tokio::test]
async fn opening_twice_at_once_makes_one_review() {
    let world = World::new();

    let (one, two) = tokio::join!(world.open("feature"), world.open("feature"));

    let (one, two) = (one.unwrap(), two.unwrap());
    assert_eq!(one, two);
    assert_eq!(world.service.list(PROJECT.into()).await.unwrap(), [one]);
}

#[tokio::test]
async fn uncommitted_work_is_in_the_revision_and_stays_as_it_was() {
    let world = World::new();
    let path = path_of(&world.open("feature").await.unwrap());
    write(&path, "a.rs", "fn a() -> u32 {\n    2\n}\n");
    write(&path, "staged.txt", "staged\n");
    git(&path, &["add", "staged.txt"]);
    write(&path, "untracked.txt", "untracked\n");
    let index = PathBuf::from(git(
        &path,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    ));
    let status = git(&path, &["status", "--porcelain"]);
    let before = fs::read(&index).unwrap();

    let review = world.open("feature").await.unwrap().review;

    assert_eq!(fs::read(&index).unwrap(), before);
    assert_eq!(git(&path, &["status", "--porcelain"]), status);
    assert_eq!(review.revision.number, 2);
    let snapshot = review.revision.capture.snapshot.unwrap();
    let held = |file: &str| git(&path, &["show", &format!("{snapshot}:{file}")]);
    assert_eq!(held("a.rs"), "fn a() -> u32 {\n    2\n}");
    assert_eq!(held("staged.txt"), "staged");
    assert_eq!(held("untracked.txt"), "untracked");

    let chunks = world.service.get(review.id).await.unwrap().chunks;
    let mut paths: Vec<_> = chunks.iter().map(|chunk| chunk.path.as_str()).collect();
    paths.dedup();
    assert_eq!(paths, ["a.rs", "staged.txt", "untracked.txt"]);
    assert!(chunks.iter().all(|chunk| !chunk.fingerprint.is_empty()));
}

#[tokio::test]
async fn a_failed_fetch_leaves_nothing_behind() {
    let world = World::new();
    let before = world.traces();

    let error = world.open("nowhere").await.unwrap_err();
    assert_eq!(error.code(), "not_found", "{error}");
    fs::rename(world.root().join("origin.git"), world.root().join("away")).unwrap();
    let error = world.open("remote-only").await.unwrap_err();
    assert_eq!(error.code(), "fetch_failed", "{error}");
    fs::rename(world.root().join("away"), world.root().join("origin.git")).unwrap();

    assert_eq!(world.traces(), before);
}

fn listed(branches: &[ReviewBranch]) -> Vec<&str> {
    branches.iter().map(|branch| branch.name.as_str()).collect()
}

#[tokio::test]
async fn fetching_brings_new_remote_branches_and_drops_deleted_ones() {
    let world = World::new();
    let origin = world.root().join("origin.git");
    let before = world.service.branches(PROJECT.into()).await.unwrap();
    assert_eq!(listed(&before.local), ["feature", "main"]);
    assert_eq!((listed(&before.remote), before.fetched_at), (vec![], None));
    let app = world.app();
    write(&app, "a.rs", "not committed\n");
    let here = || {
        (
            git(&app, &["for-each-ref", "refs/heads"]),
            git(&app, &["symbolic-ref", "HEAD"]),
            git(&app, &["status", "--porcelain"]),
            fs::read_to_string(app.join("a.rs")).unwrap(),
        )
    };
    let untouched = here();

    let fetched = world.service.fetch_branches(PROJECT.into()).await.unwrap();
    assert_eq!(here(), untouched);
    // `main` is on the remote too, and listed once.
    assert_eq!(listed(&fetched.local), ["feature", "main"]);
    assert_eq!(listed(&fetched.remote), ["remote-only"]);
    assert_eq!(fetched.remote[0].remote.as_deref(), Some("origin"));
    assert!(fetched.fetched_at.is_some());

    git(&origin, &["branch", "-m", "remote-only", "renamed"]);
    let again = world.service.fetch_branches(PROJECT.into()).await.unwrap();
    assert_eq!(listed(&again.remote), ["renamed"]);
    assert_eq!(listed(&again.local), ["feature", "main"]);
    let opened = world.open("renamed").await.unwrap();
    assert!(path_of(&opened).exists());
}

#[tokio::test]
async fn a_failed_fetch_keeps_the_list_and_when_it_was_fetched() {
    let world = World::new();
    let fetched = world.service.fetch_branches(PROJECT.into()).await.unwrap();
    fs::rename(world.root().join("origin.git"), world.root().join("away")).unwrap();

    let error = world
        .service
        .fetch_branches(PROJECT.into())
        .await
        .unwrap_err();

    assert_eq!(error.code(), "fetch_failed", "{error}");
    assert!(
        error.to_string().starts_with("Could not fetch from origin"),
        "{error}"
    );
    assert_eq!(
        world.service.branches(PROJECT.into()).await.unwrap(),
        fetched
    );
}

#[tokio::test]
async fn a_branch_is_measured_against_its_reviews_base() {
    let world = World::new();
    git(&world.app(), &["checkout", "-q", "feature"]);
    write(&world.app(), "b.txt", "b\n");
    commit(&world.app(), "b");
    write(&world.app(), "c.txt", "c\n");
    let measure = || {
        world
            .service
            .measure_branch(PROJECT.into(), "feature".into(), None)
    };

    let size = measure().await.unwrap();
    assert_eq!((size.files, size.uncommitted), (2, 1));

    let request = OpenReviewRequest {
        branch: "feature".into(),
        base: Some("feature".into()),
        ..OpenReviewRequest::default()
    };
    world.service.open(PROJECT.into(), request).await.unwrap();
    let size = measure().await.unwrap();
    assert_eq!((size.files, size.uncommitted), (1, 1));
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_checkout_leaves_nothing_behind() {
    let world = World::new();
    let before = world.traces();
    let hooks = world.app().join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    let script = "echo the hook says no >&2\nexit 1\n";
    vertebrae_test_executables::fake_executable(&hooks, "post-checkout", script).unwrap();
    // Whatever the user's own configuration says.
    git(
        &world.app(),
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );

    for branch in ["feature", "remote-only"] {
        let error = world.open(branch).await.unwrap_err();
        assert_eq!(error.code(), "checkout_failed");
        assert!(error.to_string().contains("the hook says no"), "{error}");
        assert_eq!(world.traces(), before);
    }
}

#[tokio::test]
async fn a_review_that_cannot_be_recorded_leaves_nothing_behind() {
    let world = World::new();
    let app = world.app();
    // Nothing in common with the base: the checkout works, the capture fails.
    git(&app, &["checkout", "-q", "--orphan", "unrelated"]);
    commit(&app, "unrelated");
    git(&app, &["checkout", "-q", "main"]);
    let before = world.traces();

    let error = world.open("unrelated").await.unwrap_err();

    assert_eq!(error.code(), "unavailable", "{error}");
    assert_eq!(world.traces(), before);
}

#[tokio::test]
async fn what_cannot_be_reviewed_is_refused_before_anything_is_made() {
    let world = World::new();
    let before = world.traces();
    let open = |project: &str, branch: &str, base: Option<&str>, remote: Option<&str>| {
        let request = OpenReviewRequest {
            branch: branch.into(),
            base: base.map(Into::into),
            remote: remote.map(Into::into),
            ..OpenReviewRequest::default()
        };
        world.service.open(project.into(), request)
    };

    for (outcome, code) in [
        (open(PROJECT, "a..b", None, None).await, "invalid"),
        (open(PROJECT, "-f", None, None).await, "invalid"),
        (
            open(PROJECT, "feature", Some("gone"), None).await,
            "invalid",
        ),
        (open("p2", "feature", None, None).await, "not_found"),
        (
            open(PROJECT, "remote-only", None, Some("fork")).await,
            "not_found",
        ),
    ] {
        assert_eq!(outcome.unwrap_err().code(), code);
    }
    for error in [
        world.service.get("gone".into()).await.unwrap_err(),
        world.service.delete("gone".into()).await.unwrap_err(),
    ] {
        assert_eq!(error.code(), "not_found");
    }
    assert_eq!(world.traces(), before);
}

#[tokio::test]
async fn deleting_a_review_keeps_its_worktree_and_drops_its_snapshots() {
    let mut world = World::new();
    let opened = world.open("feature").await.unwrap();
    assert_eq!(world.change().await, BranchReviewChange::Opened);
    write(&path_of(&opened), "new.txt", "new\n");

    world
        .service
        .delete(opened.review.id.clone())
        .await
        .unwrap();

    assert_eq!(world.change().await, BranchReviewChange::Deleted);
    assert!(path_of(&opened).join("new.txt").exists());
    assert_eq!(git(&world.app(), &["for-each-ref", "refs/vertebrae"]), "");
    let next = world.open("feature").await.unwrap();
    assert_ne!(next.review.id, opened.review.id);
    assert_eq!(path_of(&next), path_of(&opened));
}

#[tokio::test]
async fn removing_a_worktree_with_uncommitted_work_needs_confirming() {
    let world = World::new();
    let opened = world.open("feature").await.unwrap();
    let (id, path) = (opened.review.id.clone(), path_of(&opened));
    write(&path, "new.txt", "new\n");
    let remove = |discard| world.service.remove_worktree(id.clone(), discard);

    assert_eq!(
        remove(false).await.unwrap(),
        WorktreeRemoval::Refused {
            reason: RemovalRefusal::UncommittedWork {
                paths: vec!["new.txt".into()],
                total: 1
            }
        }
    );
    assert!(path.join("new.txt").exists());

    git(&world.app(), &["worktree", "lock", path.to_str().unwrap()]);
    let refused = remove(true).await.unwrap();
    assert!(
        matches!(&refused, WorktreeRemoval::Refused { reason: RemovalRefusal::Git { message } } if message.contains("lock")),
        "{refused:?}"
    );
    git(
        &world.app(),
        &["worktree", "unlock", path.to_str().unwrap()],
    );

    assert_eq!(remove(true).await.unwrap(), WorktreeRemoval::Removed);
    assert!(!path.exists());
    assert_eq!(remove(false).await.unwrap(), WorktreeRemoval::Removed);
    let left = world.service.get(id).await.unwrap();
    assert_eq!(left.worktree, None);
    assert_eq!(left.review.revision.capture.snapshot, None);
}

#[tokio::test]
async fn the_main_checkout_is_never_removed() {
    let world = World::new();
    let id = world.open("main").await.unwrap().review.id;

    assert_eq!(
        world.service.remove_worktree(id, true).await.unwrap(),
        WorktreeRemoval::Refused {
            reason: RemovalRefusal::MainCheckout
        }
    );
    assert!(world.app().join("a.rs").exists());
}

#[tokio::test]
async fn a_review_outlives_its_branch() {
    let world = World::new();
    let opened = world.open("feature").await.unwrap();
    let path = path_of(&opened);
    git(
        &world.app(),
        &["worktree", "remove", path.to_str().unwrap()],
    );
    git(&world.app(), &["branch", "-q", "-D", "feature"]);

    let review = opened.review.clone();
    let refreshed = world.service.refresh_in_turn(&world.app(), review).await;
    assert_eq!(refreshed.unwrap(), opened.review);
    let again = world.open("feature").await.unwrap();

    assert_eq!(again.review, opened.review);
    assert_eq!(again.worktree, None);
    assert!(!path.exists());
}

#[tokio::test]
async fn a_rebase_under_way_makes_no_revision() {
    let world = World::new();
    let opened = world.open("feature").await.unwrap();
    let path = path_of(&opened);
    write(&path, "b.txt", "b\n");
    commit(&path, "b");
    let review = world.open("feature").await.unwrap().review;
    git(
        &path,
        &[
            "-c",
            "sequence.editor=echo break >",
            "rebase",
            "-q",
            "-i",
            "main",
        ],
    );

    let during = world.open("feature").await.unwrap();

    assert!(during.worktree.unwrap().rebasing);
    assert_eq!(during.review, review);
    assert_eq!(
        world
            .service
            .remove_worktree(review.id.clone(), true)
            .await
            .unwrap(),
        WorktreeRemoval::Refused {
            reason: RemovalRefusal::Rebasing
        }
    );
}

#[tokio::test]
async fn the_watcher_follows_commits_edits_and_worktrees() {
    let mut world = World::new();
    let opened = world.open("feature").await.unwrap();
    assert_eq!(world.change().await, BranchReviewChange::Opened);
    let (id, path) = (opened.review.id.clone(), path_of(&opened));
    let watcher = tokio::spawn(watcher::watch(
        Arc::clone(&world.service),
        Duration::from_millis(100),
        Duration::from_millis(100),
    ));
    let current = || world.service.store.review(&id).unwrap().unwrap().revision;

    write(&path, "new.txt", "new\n");
    commit(&path, "new");
    let head = git(&path, &["rev-parse", "HEAD"]);
    settle(|| current().capture.head == head).await;

    write(&path, "new.txt", "newer\n");
    settle(|| current().capture.snapshot.is_some()).await;
    git(&path, &["checkout", "-q", "new.txt"]);
    settle(|| current().capture.snapshot.is_none()).await;

    world.announced();
    git(
        &world.app(),
        &["worktree", "remove", path.to_str().unwrap()],
    );
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    watcher.abort();
}

async fn settle(done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the watcher did not notice");
}

#[tokio::test]
async fn marks_survive_a_restart_on_a_branch_with_no_pr() {
    let mut world = World::new();
    let opened = world.open("feature").await.unwrap();
    assert_eq!(opened.review.pr, None);
    assert_eq!(world.change().await, BranchReviewChange::Opened);
    write(&path_of(&opened), "new.txt", "new\n");
    let review = world.open("feature").await.unwrap().review;
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    let detail = world.service.get(review.id.clone()).await.unwrap();
    let fingerprint = detail.chunks[0].fingerprint.clone();

    let mark = world
        .service
        .set_reviewed(review.id.clone(), fingerprint.clone(), true);
    mark.await.unwrap();
    assert_eq!(world.change().await, BranchReviewChange::Updated);

    let detail = world.restarted().get(review.id).await.unwrap();
    assert_eq!(detail.reviewed, [fingerprint]);
    assert_eq!(detail.review.reviewed_count, 1);
}

#[tokio::test]
async fn only_a_fingerprint_of_a_known_review_can_be_marked() {
    let world = World::new();
    let id = world.open("feature").await.unwrap().review.id;
    let mark = |id: &str, fingerprint: &str| {
        world
            .service
            .set_reviewed(id.into(), fingerprint.into(), true)
    };

    let error = mark(&id, "a.rs").await.unwrap_err();
    assert_eq!(error.code(), "invalid");
    let error = mark("gone", "0123456789abcdef").await.unwrap_err();
    assert_eq!(error.code(), "not_found");
}

#[tokio::test]
async fn a_revisions_changes_are_its_chunks_and_outlive_the_worktree() {
    let world = World::new();
    let opened = world.open("feature").await.unwrap();
    let path = path_of(&opened);
    write(&path, "a.rs", "fn a() -> u32 {\n    2\n}\n");
    write(&path, "image.bin", "\0");
    let review = world.open("feature").await.unwrap().review;
    git(
        &world.app(),
        &["worktree", "remove", "--force", path.to_str().unwrap()],
    );

    let read = world.service.changes(review.revision.id.clone()).await;

    let read = read.unwrap();
    assert_eq!(read.root, world.app().to_str().unwrap());
    let walked: Vec<_> = read
        .changes
        .files
        .iter()
        .flat_map(vertebrae_worktree_changes::walk::steps)
        .map(|step| step.fingerprint)
        .collect();
    let chunks = world.service.get(review.id).await.unwrap().chunks;
    let recorded: Vec<_> = chunks.into_iter().map(|chunk| chunk.fingerprint).collect();
    assert_eq!(recorded.len(), 2);
    assert_eq!(walked, recorded);
    let error = world.service.changes("gone".into()).await.unwrap_err();
    assert_eq!(error.code(), "not_found");
}

/// Three lines far enough apart to be a chunk each, and a binary file.
const PLACES: usize = 4;

#[derive(Debug, Clone)]
enum Reading {
    /// Give a place this content; 0 is what the base has.
    Edit(usize, u8),
    Commit,
    Rebase,
    Mark(usize, bool),
}

fn reading(tc: &TestCase) -> Reading {
    match tc.draw(gs::integers::<u8>().max_value(9)) {
        0..=3 => Reading::Edit(index(tc, PLACES), content(tc)),
        4..=7 => Reading::Mark(index(tc, PLACES), tc.draw(gs::weighted_booleans(0.8))),
        8 => Reading::Commit,
        _ => Reading::Rebase,
    }
}

fn index(tc: &TestCase, len: usize) -> usize {
    tc.draw(gs::integers::<usize>().max_value(len - 1))
}

/// What a place can hold.
fn content(tc: &TestCase) -> u8 {
    tc.draw(gs::integers::<u8>().max_value(2))
}

/// The text file with its places' contents, under `above` lines from main.
fn text(above: usize, contents: &[u8; PLACES]) -> String {
    let upstream = (0..above).map(|line| format!("upstream {line}\n"));
    let own = (0..45).map(|line| match (line % 15, contents[line / 15]) {
        (10, content @ 1..) => format!("place {} content {content}\n", line / 15),
        _ => format!("line {line}\n"),
    });
    upstream.chain(own).collect()
}

fn write_places(path: &Path, above: usize, contents: &[u8; PLACES]) {
    write(path, "places.txt", &text(above, contents));
    write(path, "z.bin", &format!("\0{}", contents[PLACES - 1]));
}

#[hegel::test(test_cases = 16, suppress_health_check = [HealthCheck::TooSlow])]
fn exactly_the_chunks_whose_content_was_read_are_reviewed(tc: hegel::TestCase) {
    let steps = tc.draw(
        gs::vecs(hegel::compose!(|tc| { reading(tc) }))
            .min_size(1)
            .max_size(13),
    );

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let world = World::new();
        let (mut above, mut contents) = (0, [0; PLACES]);
        write_places(&world.app(), above, &contents);
        commit(&world.app(), "places");
        git(&world.app(), &["branch", "-f", "feature", "main"]);
        let path = path_of(&world.open("feature").await.unwrap());
        // Every place and content read, whatever is there now.
        let mut read = std::collections::HashSet::new();

        for step in steps {
            let before = world.open("feature").await.unwrap().review;
            let chunks = world.service.get(before.id.clone()).await.unwrap().chunks;
            let shown: Vec<usize> = (0..PLACES).filter(|place| contents[*place] > 0).collect();
            match step {
                Reading::Edit(place, content) => {
                    contents[place] = content;
                    write_places(&path, above, &contents);
                }
                Reading::Commit => commit(&path, "change"),
                Reading::Rebase => {
                    commit(&path, "before rebasing");
                    above += 1;
                    write_places(&world.app(), above, &[0; PLACES]);
                    commit(&world.app(), "main moves");
                    git(&path, &["rebase", "-q", "main"]);
                }
                Reading::Mark(place, on) => {
                    if let Some(at) = shown.iter().position(|shown| *shown == place) {
                        let fingerprint = chunks[at].fingerprint.clone();
                        world
                            .service
                            .set_reviewed(before.id.clone(), fingerprint, on)
                            .await
                            .unwrap();
                        if on {
                            read.insert((place, contents[place]));
                        } else {
                            read.remove(&(place, contents[place]));
                        }
                    }
                }
            }

            let review = world.open("feature").await.unwrap().review;
            let detail = world.service.get(review.id.clone()).await.unwrap();
            let reviewed: Vec<bool> = detail
                .chunks
                .iter()
                .map(|chunk| detail.reviewed.contains(&chunk.fingerprint))
                .collect();
            let expected: Vec<bool> = (0..PLACES)
                .filter(|place| contents[*place] > 0)
                .map(|place| read.contains(&(place, contents[place])))
                .collect();
            assert_eq!(reviewed, expected);
            let count = expected.iter().filter(|read| **read).count();
            assert_eq!(review.reviewed_count as usize, count);
        }
    });
}

#[derive(Debug, Clone)]
enum Step {
    Open,
    Commit(u8),
    Edit(u8),
    Rebase,
    Delete,
}

fn step(tc: &TestCase) -> Step {
    let file = || tc.draw(gs::integers::<u8>().max_value(3));
    match tc.draw(gs::integers::<u8>().max_value(8)) {
        0..=2 => Step::Open,
        3..=4 => Step::Commit(file()),
        5..=6 => Step::Edit(file()),
        7 => Step::Rebase,
        _ => Step::Delete,
    }
}

/// Change the branch in its worktree the way a person would.
fn change(world: &World, path: &Path, step: &Step, count: usize) {
    match step {
        Step::Commit(file) => {
            write(path, &format!("{file}.txt"), &format!("{count}\n"));
            commit(path, "change");
        }
        Step::Edit(file) => write(path, &format!("{file}.txt"), &format!("edit {count}\n")),
        Step::Rebase => {
            write(&world.app(), "main.txt", &format!("{count}\n"));
            commit(&world.app(), "main moves");
            commit(path, "before rebasing");
            git(path, &["rebase", "-q", "main"]);
        }
        Step::Open | Step::Delete => {}
    }
}

type Kept = HashMap<String, (ReviewRevision, Vec<ChangeChunk>)>;

/// Every revision in the store, which must be as it was when first seen.
fn check(world: &World, seen: &mut Kept) {
    let store = &world.service.store;
    let reviews = store.reviews(None).unwrap();
    let mut branches: Vec<_> = reviews.iter().map(|review| &review.branch).collect();
    branches.sort();
    branches.dedup();
    assert_eq!(branches.len(), reviews.len(), "one review per branch");

    for review in &reviews {
        let revisions = store.review_revisions(&review.id).unwrap();
        assert_eq!(revisions.last(), Some(&review.revision));
        for revision in revisions {
            let chunks = store.review_chunks(&revision.id).unwrap();
            // Its files can still be read, whatever became of the branch.
            git(&world.app(), &["cat-file", "-e", revision.capture.tip()]);
            let now = (revision, chunks);
            let first = seen.entry(now.0.id.clone()).or_insert_with(|| now.clone());
            assert_eq!(*first, now, "a revision never changes");
        }
    }
}

#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn one_review_per_branch_and_revisions_never_change(tc: hegel::TestCase) {
    let steps = tc.draw(
        gs::vecs(hegel::compose!(|tc| {
            (
                tc.draw(gs::sampled_from(vec!["feature", "remote-only"])),
                step(tc),
            )
        }))
        .min_size(1)
        .max_size(11),
    );

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let world = World::new();
        let mut seen = Kept::new();
        let mut paths: HashMap<&str, PathBuf> = HashMap::new();

        for (count, (branch, step)) in steps.iter().enumerate() {
            if let Some(path) = paths.get(branch) {
                change(&world, path, step, count);
            }
            let existing = world
                .service
                .store
                .review_of_branch(PROJECT, branch)
                .unwrap();
            match (step, existing) {
                (Step::Delete, Some(review)) => {
                    world.service.delete(review.id).await.unwrap();
                    assert!(paths[branch].exists());
                }
                (Step::Delete, None) => {}
                (_, existing) => {
                    let opened = world.open(branch).await.unwrap();
                    paths.insert(branch, path_of(&opened));
                    if let Some(existing) = existing {
                        assert_eq!(opened.review.id, existing.id);
                    }
                    let head = git(&paths[branch], &["rev-parse", "HEAD"]);
                    assert_eq!(opened.review.revision.capture.head, head);
                }
            }
            check(&world, &mut seen);
        }
    });
}

const BODY: &str = "fn one() {\n    1;\n}\n\nfn two() {\n    2;\n    22;\n}\n";

#[tokio::test]
async fn a_discussion_follows_its_lines_and_is_listed_once_they_are_gone() {
    let world = World::new();
    let at = path_of(&world.open("feature").await.unwrap());
    write(&at, "b.rs", BODY);
    let started = world
        .discuss(
            "feature",
            "b.rs",
            ReviewThreadSide::Right,
            6,
            "    2;\n    22;",
        )
        .await
        .unwrap();
    let place = |path: &str, start: u32| vec![Some((path.to_owned(), start, start + 1))];
    assert_eq!(world.placed("feature").await, place("b.rs", 6));

    write(&at, "b.rs", &format!("// above\n{BODY}"));
    assert_eq!(world.placed("feature").await, place("b.rs", 7));
    commit(&at, "commit it");
    assert_eq!(world.placed("feature").await, place("b.rs", 7));
    fs::rename(at.join("b.rs"), at.join("c.rs")).unwrap();
    assert_eq!(world.placed("feature").await, place("c.rs", 7));

    write(&at, "c.rs", &BODY.replace("22;", "23;"));
    assert_eq!(world.placed("feature").await, [None]);
    fs::remove_file(at.join("c.rs")).unwrap();
    assert_eq!(world.placed("feature").await, [None]);
    let review = world.open("feature").await.unwrap().review;
    let listed = world.service.get(review.id).await.unwrap().discussions;
    assert_eq!(listed[0].discussion, started.discussion);

    // It never lost what it was about, so it finds it again.
    write(&at, "b.rs", BODY);
    assert_eq!(world.placed("feature").await, place("b.rs", 6));
}

#[tokio::test]
async fn a_discussion_of_a_removed_line_stays_on_the_old_side() {
    let world = World::new();
    let at = path_of(&world.open("feature").await.unwrap());
    write(&at, "a.rs", "fn a() -> u32 {\n    2\n}\n");
    world
        .discuss("feature", "a.rs", ReviewThreadSide::Left, 2, "    1")
        .await
        .unwrap();

    write(&at, "a.rs", "fn a() -> u32 {\n    3\n}\n");

    assert_eq!(
        world.placed("feature").await,
        [Some(("a.rs".to_owned(), 2, 2))]
    );
}

#[tokio::test]
async fn a_discussion_survives_a_restart_and_goes_with_its_review() {
    let mut world = World::new();
    let at = path_of(&world.open("feature").await.unwrap());
    write(&at, "b.rs", BODY);
    let first = world
        .discuss("feature", "b.rs", ReviewThreadSide::Right, 1, "fn one() {")
        .await
        .unwrap();
    let second = world
        .discuss("feature", "b.rs", ReviewThreadSide::Right, 5, "fn two() {")
        .await
        .unwrap();
    assert!(!world.announced().is_empty());
    let review = first.discussion.review_id.clone();

    let restarted = world.restarted().get(review.clone()).await.unwrap();
    assert_eq!(restarted.review.pr, None);
    assert_eq!(restarted.discussions, [first.clone(), second.clone()]);

    let id = first.discussion.id;
    world.service.delete_discussion(id.clone()).await.unwrap();
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    assert_eq!(*world.ended.lock().unwrap(), [id.clone()]);
    let left = world.service.get(review.clone()).await.unwrap().discussions;
    assert_eq!(left, [second.clone()]);
    assert!(matches!(
        world.service.delete_discussion(id).await,
        Err(ReviewError::NotFound(_))
    ));

    world.service.delete(review).await.unwrap();
    let id = second.discussion.id;
    assert_eq!(world.ended.lock().unwrap().last(), Some(&id));
    assert_eq!(world.service.store.review_discussion(&id).unwrap(), None);
}

#[tokio::test]
async fn only_lines_the_revision_holds_can_be_discussed() {
    let world = World::new();
    let at = path_of(&world.open("feature").await.unwrap());
    write(&at, "b.rs", BODY);

    for (path, line, code) in [
        ("b.rs", 1, "fn other() {"),
        ("b.rs", 90, "fn one() {"),
        ("none.rs", 1, "fn one() {"),
        ("../b.rs", 1, "fn one() {"),
    ] {
        let refused = world
            .discuss("feature", path, ReviewThreadSide::Right, line, code)
            .await;
        assert!(
            matches!(refused, Err(ReviewError::Invalid(_))),
            "{path}:{line} {refused:?}"
        );
    }
}
