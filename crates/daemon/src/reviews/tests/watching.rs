//! How the watcher keeps a review where its branch is.
//!
//! Which files were edited is told by the test, so that every step is certain.
//! Only `an_edit_on_disk_wakes_the_watcher` relies on the system to report it.

use tokio::task::JoinSet;

use super::watcher::Watcher;
use super::*;

/// Longer than any test runs.
const NEVER: Duration = Duration::from_secs(60 * 60);
const SOON: Duration = Duration::from_millis(50);

/// Ends a test that hangs; nothing else depends on it.
const WATCHDOG: Duration = Duration::from_secs(20);

const FILE: &str = "a.rs";

impl World {
    /// Change the branch while the watcher is not reading it, so that it sees
    /// all of the change or none.
    async fn between_looks(&self, change: impl FnOnce()) {
        let _turn = self.service.locks.turn(PROJECT, "feature").await;
        change();
    }

    fn revision(&self, review_id: &str) -> ReviewRevision {
        let review = self.service.store.review(review_id).unwrap();
        review.unwrap().revision
    }

    /// What [`FILE`] holds in a revision, uncommitted work included.
    fn recorded(&self, revision: &ReviewRevision) -> String {
        let file = format!("{}:{FILE}", revision.capture.tip());
        git(&self.app(), &["show", &file])
    }
}

async fn stop(mut watching: JoinSet<()>) {
    watching.abort_all();

    let ended = tokio::time::timeout(WATCHDOG, watching.join_next())
        .await
        .expect("the watcher did not stop")
        .unwrap();
    assert!(ended.unwrap_err().is_cancelled());
}

fn remove_worktree(world: &World, path: &Path) {
    let path = path.to_str().unwrap();
    git(&world.app(), &["worktree", "remove", "--force", path]);
}

#[tokio::test]
async fn the_watcher_follows_commits_edits_and_worktrees() {
    let mut world = World::new();
    let opened = world.open("feature").await.unwrap();
    assert_eq!(world.change().await, BranchReviewChange::Opened);
    let (id, path) = (opened.review.id.clone(), path_of(&opened));

    write(&path, FILE, "before the start");
    commit(&path, "before the start");
    let watcher = Watcher::new(Arc::clone(&world.service), NEVER);
    let edited = Arc::clone(&watcher.edited);
    let watching = JoinSet::from_iter([watcher.run(SOON)]);
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    assert_eq!(world.recorded(&world.revision(&id)), "before the start");

    world
        .between_looks(|| {
            write(&path, "new.txt", "new\n");
            commit(&path, "new");
        })
        .await;
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    let committed = world.revision(&id);
    let head = git(&path, &["rev-parse", "HEAD"]);
    assert_eq!(committed.capture.head, head);
    assert_eq!(committed.capture.snapshot, None);

    world
        .between_looks(|| {
            write(&path, FILE, "uncommitted");
            edited.add(&id);
        })
        .await;
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    let uncommitted = world.revision(&id);
    assert!(uncommitted.capture.snapshot.is_some());
    assert_eq!(world.recorded(&uncommitted), "uncommitted");

    world
        .between_looks(|| {
            git(&path, &["checkout", "-q", FILE]);
            edited.add(&id);
        })
        .await;
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    let reverted = world.revision(&id);
    assert_eq!(reverted.capture, committed.capture);

    world.between_looks(|| remove_worktree(&world, &path)).await;
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    assert_eq!(world.revision(&id), reverted);
    assert_eq!(world.service.get(id).await.unwrap().worktree, None);

    stop(watching).await;
    assert_eq!(world.announced(), []);
}

/// macOS can report an edit late or never, more so just after the watch began
/// or on a busy machine. So the file is edited until an edit is noticed.
#[tokio::test]
async fn an_edit_on_disk_wakes_the_watcher() {
    let mut world = World::new();
    let opened = world.open("feature").await.unwrap();
    assert_eq!(world.change().await, BranchReviewChange::Opened);
    let (id, path) = (opened.review.id.clone(), path_of(&opened));

    // Once this is announced, only a report can lead to another look.
    write(&path, FILE, "before the start");
    let service = Arc::clone(&world.service);
    let watching = JoinSet::from_iter([watcher::watch(service, NEVER, SOON)]);
    assert_eq!(world.change().await, BranchReviewChange::Updated);
    assert_eq!(world.recorded(&world.revision(&id)), "before the start");

    let noticed = async {
        let mut edits = tokio::time::interval(Duration::from_millis(250));
        for count in 0.. {
            tokio::select! {
                announced = world.events.recv() => return announced.unwrap().change,
                _ = edits.tick() => {
                    let text = format!("edit {count}");
                    world.between_looks(|| write(&path, FILE, &text)).await;
                }
            }
        }
        unreachable!("the edits never end")
    };
    let noticed = tokio::time::timeout(WATCHDOG, noticed).await;
    assert_eq!(
        noticed.expect("no edit was noticed"),
        BranchReviewChange::Updated
    );
    assert!(world.recorded(&world.revision(&id)).starts_with("edit "));

    stop(watching).await;
}

#[tokio::test]
async fn an_edit_while_the_review_is_busy_is_not_lost() {
    let mut world = World::new();
    let opened = world.open("feature").await.unwrap();
    assert_eq!(world.change().await, BranchReviewChange::Opened);
    let (id, path) = (opened.review.id.clone(), path_of(&opened));
    let mut watcher = Watcher::new(Arc::clone(&world.service), NEVER);

    for text in ["while it starts", "later"] {
        let before = world.revision(&id);
        let turn = world.service.locks.turn(PROJECT, "feature").await;
        watcher.look().await;
        write(&path, FILE, text);
        watcher.edited.add(&id);
        watcher.look().await;
        assert_eq!(world.announced(), []);
        assert_eq!(world.revision(&id), before);
        drop(turn);

        watcher.look().await;
        assert_eq!(world.change().await, BranchReviewChange::Updated);
        assert_eq!(world.recorded(&world.revision(&id)), text);
    }
}

#[derive(Debug, Clone, Copy)]
enum Event {
    Commit,
    Edit,
    Revert,
    RemoveWorktree,
    AddWorktree,
    Look,
    /// A look while something else has the review's turn.
    BusyLook,
}

/// What the branch holds, by the changes made to it.
#[derive(Debug, Clone, PartialEq)]
struct Branch {
    head: String,
    committed: String,
    uncommitted: Option<String>,
    checked_out: bool,
}

impl Branch {
    fn apply(&mut self, world: &World, path: &Path, event: Event, count: usize) {
        match (event, self.checked_out) {
            (Event::Commit, true) => {
                self.committed = format!("commit {count}");
                self.uncommitted = None;
                write(path, FILE, &self.committed);
                commit(path, "change");
                self.head = git(path, &["rev-parse", "HEAD"]);
            }
            (Event::Edit, true) => {
                let text = format!("edit {count}");
                write(path, FILE, &text);
                self.uncommitted = Some(text);
            }
            (Event::Revert, true) => {
                git(path, &["checkout", "-q", FILE]);
                self.uncommitted = None;
            }
            (Event::RemoveWorktree, true) => {
                remove_worktree(world, path);
                self.uncommitted = None;
                self.checked_out = false;
            }
            (Event::AddWorktree, false) => {
                let path = path.to_str().unwrap();
                git(&world.app(), &["worktree", "add", "-q", path, "feature"]);
                self.checked_out = true;
            }
            _ => {}
        }
    }

    fn holds(&self) -> (&str, Option<&str>) {
        (&self.head, self.uncommitted.as_deref())
    }
}

#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn a_look_brings_a_review_to_its_branch_and_announces_it_once(tc: hegel::TestCase) {
    let events = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            Event::Commit,
            Event::Edit,
            Event::Revert,
            Event::RemoveWorktree,
            Event::AddWorktree,
            Event::Look,
            Event::Look,
            Event::BusyLook,
        ]))
        .min_size(1)
        .max_size(14),
    );

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut world = World::new();
        let opened = world.open("feature").await.unwrap();
        world.announced();
        let (id, path) = (opened.review.id.clone(), path_of(&opened));
        let mut watcher = Watcher::new(Arc::clone(&world.service), NEVER);

        let mut branch = Branch {
            head: git(&path, &["rev-parse", "HEAD"]),
            committed: git(&path, &["show", &format!("HEAD:{FILE}")]),
            uncommitted: None,
            checked_out: true,
        };
        let mut recorded = branch.clone();
        let mut was_checked_out = None;

        // However it went, the last look is one that finds the review free.
        for (count, event) in events.into_iter().chain([Event::Look]).enumerate() {
            let before = world.revision(&id);
            match event {
                Event::Look => watcher.look().await,
                Event::BusyLook => {
                    let _turn = world.service.locks.turn(PROJECT, "feature").await;
                    watcher.look().await;
                }
                change => {
                    branch.apply(&world, &path, change, count);
                    watcher.edited.add(&id);
                }
            }
            let (now, announced) = (world.revision(&id), world.announced());

            if !matches!(event, Event::Look) {
                assert_eq!(now, before);
                assert_eq!(announced, []);
                continue;
            }

            let text = branch.uncommitted.as_ref().unwrap_or(&branch.committed);
            assert_eq!(now.capture.head, branch.head);
            assert_eq!(now.capture.snapshot.is_some(), branch.uncommitted.is_some());
            assert_eq!(world.recorded(&now), *text);

            let revised = branch.holds() != recorded.holds();
            let relocated = was_checked_out.is_some_and(|was| was != branch.checked_out);
            assert_eq!(now != before, revised);
            assert_eq!(announced.len(), usize::from(revised || relocated));
            assert!(
                announced
                    .iter()
                    .all(|event| event.change == BranchReviewChange::Updated)
            );

            was_checked_out = Some(branch.checked_out);
            recorded = branch.clone();
        }
    });
}
