//! Workspaces made and removed with real Git, over generated histories of two
//! tasks, the remote, the agents and daemons that are killed.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hegel::{HealthCheck, TestCase, generators as gs};
use tokio::runtime::Runtime;
use vertebrae_core::TaskId;
use vertebrae_daemon::workspaces::{Workspace, WorkspaceError, Workspaces};
use vertebrae_test_executables::fake_executable;

#[path = "support/git.rs"]
mod support;

use support::git;

const TASKS: [&str; 2] = [
    "aaaaaaaa-0000-4000-8000-000000000001",
    "bbbbbbbb-0000-4000-8000-000000000002",
];
const WAIT: Duration = Duration::from_secs(20);

/// Where a daemon is killed while it prepares a workspace.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Fetch,
    Checkout,
    Hook,
}

/// A remote, and a clone named `app` whose Git can be held up at each stage.
struct Lab {
    dir: tempfile::TempDir,
}

impl Lab {
    fn new() -> Self {
        let lab = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let root = lab.dir.path();
        git(root, &["init", "-q", "--bare", "-b", "main", "remote"]);
        git(root, &["clone", "-q", "remote", "writer"]);
        let writer = root.join("writer");
        std::fs::write(writer.join(".gitattributes"), "slow.txt filter=slow\n").unwrap();
        std::fs::write(writer.join("slow.txt"), "slow\n").unwrap();
        std::fs::create_dir(writer.join("package")).unwrap();
        std::fs::write(writer.join("package/a.txt"), "a\n").unwrap();
        git(&writer, &["checkout", "-q", "-B", "main"]);
        git(&writer, &["add", "."]);
        git(&writer, &["commit", "-q", "-m", "first"]);
        git(&writer, &["push", "-q", "origin", "main"]);

        git(root, &["clone", "-q", "remote", "app"]);
        let pack = format!("{}; git-upload-pack", lab.wait_at(Stage::Fetch));
        let smudge = format!("{}; cat", lab.wait_at(Stage::Checkout));
        git(&lab.app(), &["config", "remote.origin.uploadpack", &pack]);
        git(&lab.app(), &["config", "filter.slow.smudge", &smudge]);
        let hooks = lab.dir.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        fake_executable(&hooks, "post-checkout", &lab.wait_at(Stage::Hook)).unwrap();
        git(
            &lab.app(),
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        lab
    }

    fn wait_at(&self, stage: Stage) -> String {
        format!(
            "if [ -e '{0}' ]; then : > '{1}'; while [ -e '{0}' ]; do sleep 0.02; done; fi",
            self.gate(stage).display(),
            self.reached().display()
        )
    }

    fn gate(&self, stage: Stage) -> PathBuf {
        self.dir.path().join(format!("{stage:?}"))
    }

    fn reached(&self) -> PathBuf {
        self.dir.path().join("reached")
    }

    /// The main checkout, as the workspaces name it.
    fn app(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join("app")
    }

    fn worktree(&self, task: usize) -> PathBuf {
        self.app().with_file_name(name(task))
    }

    fn push(&self, message: &str) {
        let writer = self.dir.path().join("writer");
        git(&writer, &["commit", "-q", "--allow-empty", "-m", message]);
        git(&writer, &["push", "-q", "origin", "main"]);
    }

    fn remote_tip(&self) -> String {
        git(&self.dir.path().join("remote"), &["rev-parse", "main"])
    }

    /// As a daemon that knows nothing of earlier requests.
    async fn prepare(&self, task: usize) -> Result<Workspace, WorkspaceError> {
        Workspaces::default()
            .prepare(&self.app(), id(task), Vec::new())
            .await
    }

    async fn remove(&self, task: usize) -> Result<PathBuf, WorkspaceError> {
        Workspaces::default().remove(&self.app(), id(task)).await
    }

    /// Start a daemon that prepares a workspace, and kill it at `stage`. Git
    /// is held there until the gate is gone. False if it never got there.
    fn kill_at(&self, stage: Stage, task: usize) -> bool {
        let _ = std::fs::remove_file(self.reached());
        std::fs::write(self.gate(stage), "").unwrap();
        let app = self.app();
        let daemon = runtime();
        let request = daemon.spawn(async move {
            let workspaces = Workspaces::default();
            workspaces.prepare(&app, id(task), Vec::new()).await
        });

        let deadline = Instant::now() + WAIT;
        while !self.reached().exists() && !request.is_finished() {
            assert!(Instant::now() < deadline, "never reached {stage:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        daemon.shutdown_background();

        self.reached().exists()
    }

    fn open(&self, stage: Stage) {
        std::fs::remove_file(self.gate(stage)).unwrap();
    }

    /// What is the developer's: where the main checkout is, its files, and
    /// every branch but those of the workspaces.
    fn developers(&self) -> Vec<String> {
        let refs = [
            "for-each-ref",
            "--exclude=refs/vertebrae",
            "--exclude=refs/heads/app-*",
            "--exclude=refs/remotes/origin/app-*",
            "--format=%(refname) %(objectname)",
        ];

        vec![
            git(&self.app(), &["symbolic-ref", "HEAD"]),
            git(&self.app(), &["status", "--porcelain"]),
            git(&self.app(), &refs),
        ]
    }
}

fn id(task: usize) -> TaskId {
    TASKS[task].parse().unwrap()
}

fn name(task: usize) -> String {
    format!("app-{}", &TASKS[task][..8])
}

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn branches(lab: &Lab) -> String {
    let args = ["for-each-ref", "--format=%(refname)", "refs/heads/app-*"];
    git(&lab.app(), &args)
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Push,
    Network,
    Prepare(usize),
    /// Twice for each task, at once.
    PrepareAll,
    Kill(Stage, usize),
    Edit(usize),
    Commit(usize),
    Publish(usize),
    /// The user deletes the worktree's directory.
    Delete(usize),
    Remove(usize),
}

/// What is expected of a task that has a workspace.
#[derive(Clone, Debug)]
struct Expected {
    base: String,
    tip: String,
    /// Whether the agent can work in it: it was handed out and not deleted.
    there: bool,
    dirty: bool,
    published: bool,
}

impl Expected {
    fn new(base: String) -> Self {
        Self {
            tip: base.clone(),
            base,
            there: false,
            dirty: false,
            published: true,
        }
    }
}

fn check(lab: &Lab, task: usize, made: &Workspace, expected: &Expected) {
    assert_eq!(made.base, expected.base);
    assert_eq!(made.branch, name(task));
    assert_eq!(made.path, lab.worktree(task));
    assert_eq!(git(&made.path, &["rev-parse", "HEAD"]), expected.tip);
    let head = git(&made.path, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(head, made.branch);
    let changes = git(&made.path, &["status", "--porcelain"]);
    assert_eq!(changes.is_empty(), !expected.dirty, "{changes}");
    let slow = std::fs::read_to_string(made.path.join("slow.txt")).unwrap();
    assert_eq!(slow, "slow\n");
}

fn follow(history: Vec<Action>) {
    let lab = Lab::new();
    let daemon = runtime();
    let remote = lab.dir.path().join("remote");
    let away = lab.dir.path().join("away");
    let developers = lab.developers();
    let mut online = true;
    let mut tip = lab.remote_tip();
    let mut expected: [Option<Expected>; 2] = [None, None];

    for (step, action) in history.into_iter().enumerate() {
        match action {
            Action::Push if online => {
                lab.push(&format!("step {step}"));
                tip = lab.remote_tip();
            }
            Action::Push => {}
            Action::Network => {
                let (from, to) = if online {
                    (&remote, &away)
                } else {
                    (&away, &remote)
                };
                std::fs::rename(from, to).unwrap();
                online = !online;
            }
            Action::Prepare(_) | Action::PrepareAll => {
                let asked = match action {
                    Action::Prepare(task) => vec![task],
                    _ => vec![0, 1, 0, 1],
                };
                let made = daemon.block_on(futures::future::join_all(
                    asked.iter().map(|task| lab.prepare(*task)),
                ));

                for (task, made) in asked.into_iter().zip(made) {
                    if expected[task].is_none() && !online {
                        assert!(matches!(made, Err(WorkspaceError::Unavailable(_))));
                        assert!(!lab.worktree(task).exists());
                        continue;
                    }
                    let expected = expected[task].get_or_insert_with(|| Expected::new(tip.clone()));
                    expected.there = true;
                    check(&lab, task, &made.unwrap(), expected);
                }
            }
            Action::Kill(stage, task) => {
                let killed = lab.kill_at(stage, task);
                lab.open(stage);

                let there = expected[task].as_ref().is_some_and(|task| task.there);
                let reaches = match stage {
                    // Git asks for the remote before it finds it gone.
                    Stage::Fetch => expected[task].is_none(),
                    Stage::Checkout | Stage::Hook => !there && (expected[task].is_some() || online),
                };
                assert_eq!(killed, reaches, "step {step} {action:?}");
                if stage != Stage::Fetch && killed {
                    expected[task].get_or_insert_with(|| Expected::new(tip.clone()));
                } else if !killed && (online || expected[task].is_some()) {
                    // The request was done before it came to that stage.
                    expected[task]
                        .get_or_insert_with(|| Expected::new(tip.clone()))
                        .there = true;
                }
            }
            Action::Edit(task) | Action::Commit(task) | Action::Delete(task) => {
                let path = lab.worktree(task);
                let Some(task) = expected[task].as_mut().filter(|task| task.there) else {
                    continue;
                };
                match action {
                    Action::Edit(_) => {
                        std::fs::write(path.join("new.txt"), format!("{step}")).unwrap();
                        task.dirty = true;
                    }
                    Action::Commit(_) => {
                        git(&path, &["add", "."]);
                        let message = format!("step {step}");
                        git(&path, &["commit", "-q", "--allow-empty", "-m", &message]);
                        task.tip = git(&path, &["rev-parse", "HEAD"]);
                        (task.dirty, task.published) = (false, false);
                    }
                    _ => {
                        std::fs::remove_dir_all(&path).unwrap();
                        (task.dirty, task.there) = (false, false);
                    }
                }
            }
            Action::Publish(task) => {
                if let Some(expected) = expected[task].as_mut().filter(|_| online) {
                    git(&lab.app(), &["push", "-q", "origin", &name(task)]);
                    expected.published = true;
                }
            }
            Action::Remove(task) => {
                let removed = daemon.block_on(lab.remove(task));
                let keeps = expected[task]
                    .as_ref()
                    .is_some_and(|task| task.dirty || !task.published);
                if keeps {
                    assert!(matches!(removed, Err(WorkspaceError::Refused(_))));
                } else {
                    assert_eq!(removed, Ok(lab.worktree(task)));
                    assert!(!lab.worktree(task).exists());
                    expected[task] = None;
                }
            }
        }

        // Nothing committed or changed is ever gone.
        for (task, expected) in expected.iter().enumerate() {
            let listed = git(&lab.app(), &["branch", "--list", &name(task)]);
            assert_eq!(
                listed.is_empty(),
                expected.is_none(),
                "step {step} {action:?}"
            );
            let Some(expected) = expected else { continue };
            assert_eq!(git(&lab.app(), &["rev-parse", &name(task)]), expected.tip);
            if expected.dirty {
                assert!(lab.worktree(task).join("new.txt").exists());
            }
        }
        assert_eq!(lab.developers(), developers, "step {step} {action:?}");
    }
}

/// Three histories at once, each with a lab of its own.
#[hegel::test(test_cases = 4, suppress_health_check = [HealthCheck::TooSlow])]
fn a_workspace_keeps_its_base_and_its_work(tc: TestCase) {
    let mut actions = vec![
        Action::Push,
        Action::Push,
        Action::Network,
        Action::PrepareAll,
    ];
    for task in 0..TASKS.len() {
        actions.extend([
            Action::Prepare(task),
            Action::Prepare(task),
            Action::Kill(Stage::Fetch, task),
            Action::Kill(Stage::Checkout, task),
            Action::Kill(Stage::Hook, task),
            Action::Edit(task),
            Action::Commit(task),
            Action::Publish(task),
            Action::Delete(task),
            Action::Remove(task),
            Action::Remove(task),
        ]);
    }
    let history = gs::vecs(gs::sampled_from(actions)).min_size(4).max_size(14);
    let histories: Vec<Vec<Action>> = (0..3).map(|_| tc.draw(&history)).collect();

    std::thread::scope(|scope| {
        for history in histories {
            scope.spawn(|| follow(history));
        }
    });
}

/// Every state, whatever the generator draws.
#[test]
fn a_workspace_goes_through_every_state() {
    use Action::{Commit, Delete, Edit, Kill, Network, Prepare, PrepareAll, Publish, Push, Remove};

    follow(vec![
        Network,
        Kill(Stage::Fetch, 0),
        Prepare(0),
        Network,
        Kill(Stage::Fetch, 0),
        Push,
        Kill(Stage::Checkout, 0),
        Push,
        Kill(Stage::Hook, 0),
        Network,
        Prepare(1),
        Prepare(0),
        Network,
        PrepareAll,
        Edit(0),
        Remove(0),
        Prepare(0),
        Commit(0),
        Remove(0),
        Delete(0),
        Remove(0),
        Kill(Stage::Checkout, 0),
        Prepare(0),
        Publish(0),
        Remove(0),
        Push,
        Prepare(0),
        Remove(1),
    ]);
}

/// Each request is a daemon of its own, and all of them move the same ref from
/// the tip fetched before to the new one.
#[test]
fn daemons_that_fetch_a_moved_tip_at_once_all_get_it() {
    use Action::{PrepareAll, Push, Remove};

    let round = [PrepareAll, Push, Remove(0), Remove(1)];
    let mut history = round.repeat(4);
    history.push(PrepareAll);

    follow(history);
}

/// Git may still write after its daemon was killed.
#[test]
fn a_request_waits_for_what_a_killed_daemon_left_running() {
    let lab = Lab::new();
    assert!(lab.kill_at(Stage::Checkout, 0));
    std::fs::remove_file(lab.reached()).unwrap();

    runtime().block_on(async {
        let early = tokio::time::timeout(Duration::from_secs(1), lab.prepare(0)).await;
        assert!(early.is_err(), "{early:?}");
        assert!(!lab.reached().exists(), "a second checkout began");

        lab.open(Stage::Checkout);
        let made = tokio::time::timeout(WAIT, lab.prepare(0)).await.unwrap();
        check(&lab, 0, &made.unwrap(), &Expected::new(lab.remote_tip()));
    });
}

/// Killed between writing the two refs, and before Git wrote anything.
#[tokio::test]
async fn a_record_alone_is_enough_to_go_on() {
    let lab = Lab::new();
    let base = lab.remote_tip();
    git(&lab.app(), &["fetch", "-q"]);
    let record = format!("refs/vertebrae/workspaces/{}/{}", TASKS[0], name(0));
    git(&lab.app(), &["update-ref", &record, &base]);
    lab.push("later");

    let made = lab.prepare(0).await.unwrap();
    check(&lab, 0, &made, &Expected::new(base));
}

#[tokio::test(flavor = "multi_thread")]
async fn giving_up_does_not_stop_work_that_has_begun() {
    let lab = Lab::new();
    std::fs::write(lab.gate(Stage::Checkout), "").unwrap();
    let given_up = tokio::time::timeout(WAIT, async {
        tokio::select! {
            made = lab.prepare(0) => panic!("{made:?}"),
            () = async {
                while !lab.reached().exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } => {}
        }
    });
    given_up.await.unwrap();
    let base = lab.remote_tip();
    lab.push("later");
    lab.open(Stage::Checkout);

    let made = lab.prepare(0).await.unwrap();
    check(&lab, 0, &made, &Expected::new(base));
}

fn refusal<T: std::fmt::Debug>(result: Result<T, WorkspaceError>) -> String {
    match result {
        Err(WorkspaceError::Refused(reason)) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn what_someone_else_made_is_not_taken() {
    let lab = Lab::new();
    git(&lab.app(), &["branch", &name(0)]);
    refusal(lab.prepare(0).await);
    assert_eq!(lab.remove(0).await, Ok(lab.worktree(0)));
    assert_eq!(branches(&lab), format!("refs/heads/{}", name(0)));

    std::fs::create_dir(lab.worktree(1)).unwrap();
    refusal(lab.prepare(1).await);
    assert_eq!(branches(&lab), format!("refs/heads/{}", name(0)));

    // Another task whose ID begins the same.
    let lab = Lab::new();
    lab.prepare(0).await.unwrap();
    let twin = "aaaaaaaa-1111-4000-8000-000000000001".parse().unwrap();
    let workspaces = Workspaces::default();
    refusal(workspaces.prepare(&lab.app(), twin, Vec::new()).await);

    // Another worktree the task was given.
    let other = lab.dir.path().join("other");
    let assigned = vec![other.clone()];
    refusal(
        workspaces
            .prepare(&lab.app(), id(0), assigned.clone())
            .await,
    );
    refusal(workspaces.prepare(&lab.app(), id(1), assigned).await);
    // One prepared at another location, which keeps it at the same path.
    let elsewhere = vec![lab.worktree(1)];
    refusal(workspaces.prepare(&lab.app(), id(1), elsewhere).await);
    assert_eq!(branches(&lab), format!("refs/heads/{}", name(0)));

    let own = vec![lab.worktree(0)];
    let made = workspaces.prepare(&lab.app(), id(0), own).await.unwrap();
    assert_eq!(made.path, lab.worktree(0));
}

#[tokio::test]
async fn work_git_would_overlook_is_not_removed() {
    let lab = Lab::new();
    let path = lab.prepare(0).await.unwrap().path;
    git(&lab.app(), &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(path.join("new.txt"), "new").unwrap();
    refusal(lab.remove(0).await);
    assert!(path.join("new.txt").exists());
    std::fs::remove_file(path.join("new.txt")).unwrap();

    git(&path, &["checkout", "-q", "--detach"]);
    git(&path, &["commit", "-q", "--allow-empty", "-m", "detached"]);
    let commit = git(&path, &["rev-parse", "HEAD"]);
    refusal(lab.remove(0).await);
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), commit);
}

#[tokio::test]
async fn a_moved_worktree_is_still_the_workspace() {
    let lab = Lab::new();
    let path = lab.prepare(0).await.unwrap().path;
    let moved = path.with_file_name("moved");
    let args = [path.to_str().unwrap(), moved.to_str().unwrap()];
    git(&lab.app(), &["worktree", "move", args[0], args[1]]);

    assert_eq!(lab.prepare(0).await.unwrap().path, moved);
    assert_eq!(lab.remove(0).await, Ok(moved.clone()));
    assert!(!moved.exists());
}

#[tokio::test]
async fn a_project_may_be_part_of_its_repository_or_have_none() {
    let lab = Lab::new();
    let workspaces = Workspaces::default();
    let part = lab.app().join("package");
    let made = workspaces.prepare(&part, id(0), Vec::new()).await.unwrap();
    assert_eq!(made.path, lab.worktree(0));

    // From inside a worktree it is beside the main checkout too.
    let other = workspaces.prepare(&made.path, id(1), Vec::new()).await;
    assert_eq!(other.unwrap().path, lab.worktree(1));

    let plain = tempfile::tempdir().unwrap();
    for directory in [plain.path(), &plain.path().join("missing")] {
        let made = workspaces.prepare(directory, id(0), Vec::new()).await;
        assert!(matches!(made, Err(WorkspaceError::NoRepository(_))));
    }
    assert!(is_empty(plain.path()));
}

fn is_empty(directory: &Path) -> bool {
    directory.read_dir().unwrap().next().is_none()
}
