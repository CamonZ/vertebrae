//! Fetching integration branches from real remotes, over generated histories
//! of the remote, the network and the developer.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::time::Duration;

use hegel::{HealthCheck, TestCase, generators as gs};
use tokio::sync::watch;
use tokio::task::JoinSet;
use vertebrae_daemon::integration::{
    Freshness, IntegrationBranches, PR_TARGET, Relation, Tip, Unknown,
};
use vertebrae_test_executables::fake_executable;

#[path = "support/git.rs"]
mod support;

use support::git;

const BRANCHES: [&str; 2] = ["main", "develop"];
const LONG: Duration = Duration::from_secs(3600);
const WAIT: Duration = Duration::from_secs(20);
const PUSHES: usize = 12;

struct Lab {
    dir: tempfile::TempDir,
    branches: Arc<IntegrationBranches>,
}

impl Lab {
    /// A clone of a remote with two branches, the first its default.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let lab = Self {
            dir,
            branches: Arc::default(),
        };
        let remote = lab.remote();
        std::fs::create_dir(&remote).unwrap();
        // Git lists loose refs by reading a directory. On btrfs that can miss a
        // ref that is replaced meanwhile, so the remote would lack its branch.
        let format = "--ref-format=reftable";
        git(
            &remote,
            &["init", "-q", "--bare", format, "-b", BRANCHES[0]],
        );
        for branch in BRANCHES {
            lab.push(branch, "first", false);
        }
        git(lab.dir.path(), &["clone", "-q", "remote", "checkout"]);
        std::fs::write(lab.checkout().join("work.txt"), "committed").unwrap();
        git(&lab.checkout(), &["add", "work.txt"]);
        git(&lab.checkout(), &["commit", "-q", "-m", "local"]);
        lab
    }

    fn remote(&self) -> PathBuf {
        self.dir.path().join("remote")
    }

    fn checkout(&self) -> PathBuf {
        self.dir.path().join("checkout")
    }

    /// Commit to the remote's branch, or replace all of it.
    fn push(&self, branch: &str, message: &str, rewrite: bool) -> String {
        let remote = self.remote();
        let reference = format!("refs/heads/{branch}");
        let tree = git(&remote, &["hash-object", "-w", "-t", "tree", "/dev/null"]);
        let old = git(
            &remote,
            &["for-each-ref", "--format=%(objectname)", &reference],
        );
        let mut args = vec!["commit-tree", &tree, "-m", message];
        if !rewrite && !old.is_empty() {
            args.extend(["-p", &old]);
        }
        let new = git(&remote, &args);
        git(&remote, &["update-ref", &reference, &new]);
        new
    }

    fn remote_tip(&self, branch: &str) -> String {
        git(
            &self.remote(),
            &["rev-parse", &format!("refs/heads/{branch}")],
        )
    }

    async fn fetch(&self) -> Result<Tip, Unknown> {
        self.branches.fetch(&self.checkout()).await
    }

    async fn freshness(&self, max_age: Duration) -> Freshness {
        self.branches.freshness(&self.checkout(), max_age).await
    }
}

/// Everything in the repository that is the developer's: files, index, `HEAD`,
/// configuration, and every ref but the daemon's own.
fn developers(checkout: &Path) -> Vec<Vec<u8>> {
    let refs = git(
        checkout,
        &[
            "for-each-ref",
            "--exclude=refs/vertebrae",
            "--format=%(refname) %(objectname)",
        ],
    );
    let files = [
        "work.txt",
        "untracked.txt",
        ".git/index",
        ".git/HEAD",
        ".git/config",
        ".git/FETCH_HEAD",
        ".git/logs/HEAD",
    ];

    files
        .iter()
        .map(|file| std::fs::read(checkout.join(file)).unwrap_or_default())
        .chain([refs.into_bytes()])
        .collect()
}

/// Git's own count of what only `head` and only `tip` have.
fn counted(checkout: &Path, head: &str, tip: &str) -> Relation {
    let range = format!("{head}...{tip}");
    let counts = git(checkout, &["rev-list", "--left-right", "--count", &range]);
    let (ahead, behind) = counts.split_once('\t').unwrap();

    match (ahead.parse().unwrap(), behind.parse().unwrap()) {
        (0, 0) => Relation::Fresh,
        (ahead, 0) => Relation::Ahead { ahead },
        (0, behind) => Relation::Behind { behind },
        (ahead, behind) => Relation::Diverged { ahead, behind },
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Push(usize),
    Rewrite(usize),
    /// Make a branch the remote's default.
    Default(usize),
    /// Configure a branch as the target, or none.
    Target(Option<usize>),
    Network,
    Commit,
    /// Leave staged, changed and untracked work.
    Dirty,
    /// Check out what the remote had at the last fetch.
    CatchUp,
    Fetch,
    /// Look again without asking the remote, if it was asked before.
    Look,
}

#[derive(Default)]
struct Expected {
    offline: bool,
    default: usize,
    target: Option<usize>,
    /// The last outcome for the default branch and for each target.
    outcomes: [Option<Result<String, ()>>; 3],
}

async fn follow(history: Vec<Action>) {
    let lab = Lab::new();
    let checkout = lab.checkout();
    let away = lab.dir.path().join("away");
    let mut expected = Expected::default();

    for (step, action) in history.into_iter().enumerate() {
        let message = format!("step {step}");
        let mut max_age = None;
        match action {
            Action::Push(_) | Action::Rewrite(_) | Action::Default(_) if expected.offline => {}
            Action::Push(n) => drop(lab.push(BRANCHES[n], &message, false)),
            Action::Rewrite(n) => drop(lab.push(BRANCHES[n], &message, true)),
            Action::Default(n) => {
                let head = format!("refs/heads/{}", BRANCHES[n]);
                git(&lab.remote(), &["symbolic-ref", "HEAD", &head]);
                expected.default = n;
            }
            Action::Target(target) => {
                let value = target.map_or("unset", |n| BRANCHES[n]);
                match target {
                    Some(_) => git(&checkout, &["config", PR_TARGET, value]),
                    None if expected.target.is_some() => {
                        git(&checkout, &["config", "--unset", PR_TARGET])
                    }
                    None => String::new(),
                };
                expected.target = target;
            }
            Action::Network => {
                let (from, to) = match expected.offline {
                    true => (&away, &lab.remote()),
                    false => (&lab.remote(), &away),
                };
                std::fs::rename(from, to).unwrap();
                expected.offline = !expected.offline;
            }
            Action::Commit => {
                let args = ["commit", "-q", "--allow-empty", "--only", "-m", &message];
                git(&checkout, &args);
            }
            Action::Dirty => {
                std::fs::write(checkout.join("work.txt"), &message).unwrap();
                git(&checkout, &["add", "work.txt"]);
                std::fs::write(checkout.join("work.txt"), "not staged").unwrap();
                std::fs::write(checkout.join("untracked.txt"), &message).unwrap();
            }
            Action::CatchUp => {
                let slot = expected.target.map_or(0, |n| n + 1);
                if let Some(Ok(tip)) = &expected.outcomes[slot] {
                    git(&checkout, &["update-ref", "--no-deref", "HEAD", tip]);
                }
            }
            Action::Fetch => max_age = Some(Duration::ZERO),
            Action::Look => max_age = Some(LONG),
        }
        let Some(max_age) = max_age else { continue };

        let branch = BRANCHES[expected.target.unwrap_or(expected.default)];
        let outcome = &mut expected.outcomes[expected.target.map_or(0, |n| n + 1)];
        if outcome.is_none() || max_age.is_zero() {
            *outcome = Some(match expected.offline {
                true => Err(()),
                false => Ok(lab.remote_tip(branch)),
            });
        }

        let before = developers(&checkout);
        let seen = lab.freshness(max_age).await;
        assert_eq!(developers(&checkout), before, "step {step} {action:?}");

        match (seen, outcome.as_ref().unwrap()) {
            (Ok(position), Ok(tip)) => {
                let head = git(&checkout, &["rev-parse", "HEAD"]);
                assert_eq!(&position.tip.revision, tip, "step {step}");
                assert_eq!(position.relation, counted(&checkout, &head, tip));
                assert_eq!(position.head, head);
                if max_age.is_zero() {
                    assert_eq!(position.tip.branch, branch);
                }
            }
            (Err(Unknown::NotFetched(_)), Err(())) => {}
            (seen, expected) => panic!("step {step}: {seen:?} but expected {expected:?}"),
        }
    }
}

fn block_on(work: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(work);
}

#[hegel::test(test_cases = 25, suppress_health_check = [HealthCheck::TooSlow])]
fn freshness_follows_the_remote_and_touches_nothing_else(tc: TestCase) {
    let actions = vec![
        Action::Push(0),
        Action::Push(1),
        Action::Rewrite(0),
        Action::Rewrite(1),
        Action::Default(0),
        Action::Default(1),
        Action::Target(None),
        Action::Target(Some(0)),
        Action::Target(Some(1)),
        Action::Network,
        Action::Commit,
        Action::Dirty,
        Action::CatchUp,
        Action::Fetch,
        Action::Fetch,
        Action::Fetch,
        Action::Look,
        Action::Look,
    ];
    let history = tc.draw(gs::vecs(gs::sampled_from(actions)).min_size(4).max_size(20));

    block_on(follow(history));
}

/// Every state, whatever the generator draws.
#[test]
fn a_dirty_checkout_goes_through_every_state() {
    block_on(follow(vec![
        Action::Dirty,
        Action::Fetch,
        Action::CatchUp,
        Action::Look,
        Action::Push(0),
        Action::Look,
        Action::Fetch,
        Action::Commit,
        Action::Fetch,
        Action::Network,
        Action::Look,
        Action::Fetch,
        Action::Look,
        Action::Network,
        Action::Look,
        Action::Default(1),
        Action::Fetch,
        Action::Rewrite(1),
        Action::Fetch,
        Action::Target(Some(0)),
        Action::Look,
    ]));
}

/// While the remote moves on, every caller gets a tip the remote had after it
/// asked. Nobody relies on a fetch that was under way already.
#[hegel::test(test_cases = 8, suppress_health_check = [HealthCheck::TooSlow])]
fn a_tip_is_never_older_than_its_request(tc: TestCase) {
    // How many pushes each caller sees land before it asks.
    let starts = gs::vecs(gs::integers::<usize>().max_value(PUSHES))
        .min_size(2)
        .max_size(8);
    let starts: Vec<usize> = tc.draw(starts);

    block_on(async move {
        let lab = Arc::new(Lab::new());
        let (landed, tips) = watch::channel(vec![lab.remote_tip("main")]);

        let mut callers = JoinSet::new();
        for start in starts {
            let (lab, mut tips) = (Arc::clone(&lab), tips.clone());
            callers.spawn(async move {
                tips.wait_for(|tips| tips.len() > start).await.unwrap();
                let least = tips.borrow().len() - 1;
                (least, lab.fetch().await.unwrap().revision)
            });
        }
        let pusher = tokio::task::spawn_blocking(move || {
            for number in 0..PUSHES {
                // Noted only once the remote has it.
                let tip = lab.push("main", &format!("push {number}"), false);
                landed.send_modify(|tips| tips.push(tip));
            }
        });

        let answers = tokio::time::timeout(WAIT * 3, callers.join_all())
            .await
            .expect("every caller is answered");
        pusher.await.unwrap();

        let tips = tips.borrow();
        for (least, tip) in answers {
            let at = tips.iter().position(|had| *had == tip);
            assert!(at.unwrap() >= least, "got {at:?}, asked after {least}");
        }
    });
}

/// One fetch has read the old tip when a push lands. Those who asked since then
/// do not get that tip, whether the push had landed when they asked or not.
#[tokio::test(flavor = "multi_thread")]
async fn a_push_during_a_fetch_reaches_everyone_who_asked_later() {
    let lab = Arc::new(Lab::new());
    let old = lab.remote_tip("main");

    // The first ask reads the tip, the second gets its commits.
    let fetching = hold_from(&lab, 2);
    let caller = Arc::clone(&lab);
    let before = tokio::spawn(async move { caller.fetch().await });
    until("the first fetch has read the tip", || {
        times_asked(&lab) == 2
    })
    .await;

    let (landing, push) = push_until_it_lands(&lab).await;
    // Polled once, it has asked.
    let mut during = pin!(lab.fetch());
    assert!(futures::poll!(&mut during).is_pending());

    drop(landing);
    let new = push.await.unwrap();
    let mut after = pin!(lab.fetch());
    assert!(futures::poll!(&mut after).is_pending());

    drop(fetching);
    let answers = async { tokio::join!(before, during, after) };
    let (before, during, after) = tokio::time::timeout(WAIT, answers).await.unwrap();
    assert_eq!(before.unwrap().unwrap().revision, old);
    assert_eq!(during.unwrap().revision, new);
    assert_eq!(after.unwrap().revision, new);
}

/// The remote has the old tip until the push lands, and never none.
#[tokio::test(flavor = "multi_thread")]
async fn a_push_that_has_not_landed_hides_no_tip() {
    let lab = Arc::new(Lab::new());
    let old = lab.remote_tip("main");

    let (landing, push) = push_until_it_lands(&lab).await;
    let during = tokio::time::timeout(WAIT, lab.fetch()).await.unwrap();
    assert_eq!(during.unwrap().revision, old);

    drop(landing);
    let new = push.await.unwrap();
    let after = tokio::time::timeout(WAIT, lab.fetch()).await.unwrap();
    assert_eq!(after.unwrap().revision, new);
}

#[tokio::test]
async fn a_fetch_is_repeated_once_it_is_too_old() {
    let lab = Lab::new();
    let first = lab.freshness(LONG).await.unwrap().tip.revision;
    let second = lab.push("main", "second", false);
    assert_eq!(lab.freshness(LONG).await.unwrap().tip.revision, first);

    let age = Duration::from_millis(50);
    tokio::time::sleep(age * 2).await;
    assert_eq!(lab.freshness(age).await.unwrap().tip.revision, second);
}

/// A file that holds up Git while it exists, also when a test fails: a runtime
/// waits for its blocking threads before it ends.
struct Gate(PathBuf);

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn until(what: &str, reached: impl Fn() -> bool) {
    let polling = async {
        while !reached() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let waited = tokio::time::timeout(WAIT, polling).await;
    assert!(waited.is_ok(), "never happened: {what}");
}

/// Pushes to `main`, up to where only the ref has yet to move.
async fn push_until_it_lands(lab: &Arc<Lab>) -> (Gate, tokio::task::JoinHandle<String>) {
    let gate = Gate(lab.dir.path().join("landing"));
    let ready = lab.dir.path().join("ready");
    std::fs::write(&gate.0, "").unwrap();
    let hook = format!(
        "if [ \"$1\" = prepared ]; then echo > '{}'; while [ -e '{}' ]; do sleep 0.02; done; fi",
        ready.display(),
        gate.0.display()
    );
    let hooks = lab.remote().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    fake_executable(&hooks, "reference-transaction", &hook).unwrap();

    let pusher = Arc::clone(lab);
    let push = tokio::task::spawn_blocking(move || pusher.push("main", "held", false));
    until("the push is about to land", || ready.exists()).await;

    (gate, push)
}

/// Holds up every `git ls-remote` and `git fetch` from the `first` one on while
/// the gate exists, after noting it in `asked`.
fn hold_from(lab: &Lab, first: usize) -> Gate {
    let (gate, asked) = (lab.dir.path().join("gate"), lab.dir.path().join("asked"));
    std::fs::write(&gate, "").unwrap();
    let pack = format!(
        "echo >> '{0}'; while [ -e '{1}' ] && [ $(wc -l < '{0}') -ge {first} ]; \
         do sleep 0.02; done; git-upload-pack",
        asked.display(),
        gate.display()
    );
    git(
        &lab.checkout(),
        &["config", "remote.origin.uploadpack", &pack],
    );
    Gate(gate)
}

fn times_asked(lab: &Lab) -> usize {
    std::fs::read(lab.dir.path().join("asked")).map_or(0, |lines| lines.len())
}

/// Has `fetch` ask the remote, which [`hold_from`] keeps from answering.
async fn until_held(lab: &Lab, mut fetch: Pin<&mut impl Future>) {
    tokio::time::timeout(WAIT, async {
        while times_asked(lab) == 0 {
            let pause = tokio::time::sleep(Duration::from_millis(5));
            assert!(futures::poll!(fetch.as_mut()).is_pending());
            pause.await;
        }
    })
    .await
    .expect("the remote was never asked");
}

#[tokio::test(flavor = "multi_thread")]
async fn those_who_wait_share_the_next_fetch_and_its_failure() {
    let lab = Lab::new();
    let gate = hold_from(&lab, 1);

    let mut first = pin!(lab.fetch());
    until_held(&lab, first.as_mut()).await;
    // Polled once, each has asked, which is before the next fetch can start.
    let mut waiting: Vec<_> = (0..4).map(|_| Box::pin(lab.fetch())).collect();
    for waiter in &mut waiting {
        assert!(futures::poll!(waiter).is_pending());
    }
    drop(gate);

    first.await.unwrap();
    for shared in futures::future::join_all(waiting).await {
        shared.unwrap();
    }
    // Each fetch asks twice: for the tip and for its commits.
    assert_eq!(times_asked(&lab), 4);

    std::fs::rename(lab.remote(), lab.dir.path().join("away")).unwrap();
    assert!(matches!(lab.fetch().await, Err(Unknown::NotFetched(_))));
    let seen = lab.freshness(LONG).await;
    assert!(matches!(seen, Err(Unknown::NotFetched(_))), "{seen:?}");
}

/// The remote is gone between saying what its tip is and sending it.
#[tokio::test(flavor = "multi_thread")]
async fn a_tip_that_did_not_arrive_is_no_tip() {
    let lab = Lab::new();
    lab.fetch().await.unwrap();
    lab.push("main", "never arrives", false);
    let asked = lab.dir.path().join("asked");
    let pack = format!(
        "test ! -e '{0}' || exit 1; echo > '{0}'; git-upload-pack",
        asked.display()
    );
    git(
        &lab.checkout(),
        &["config", "remote.origin.uploadpack", &pack],
    );

    let fetched = lab.fetch().await;
    assert!(asked.exists());
    assert!(
        matches!(fetched, Err(Unknown::NotFetched(_))),
        "{fetched:?}"
    );
}

/// A caller that gives up leaves the turn to the next one.
#[tokio::test(flavor = "multi_thread")]
async fn giving_up_does_not_block_the_next_caller() {
    let lab = Lab::new();
    let gate = hold_from(&lab, 1);
    let mut given_up = Box::pin(lab.fetch());
    until_held(&lab, given_up.as_mut()).await;
    drop(given_up);

    let mut next = pin!(lab.fetch());
    assert!(futures::poll!(&mut next).is_pending());
    drop(gate);
    let tip = tokio::time::timeout(WAIT, next).await.unwrap();
    assert_eq!(tip.unwrap().revision, lab.remote_tip("main"));
}

#[tokio::test]
async fn without_a_remote_or_a_repository_nothing_is_known() {
    let lab = Lab::new();
    git(&lab.checkout(), &["remote", "remove", "origin"]);
    assert!(matches!(lab.fetch().await, Err(Unknown::NoTarget(_))));

    let missing = lab.dir.path().join("missing");
    let fetched = lab.branches.fetch(&missing).await;
    assert!(matches!(fetched, Err(Unknown::NoTarget(_))));

    // Its setting names a branch the remote does not have.
    let lab = Lab::new();
    git(&lab.checkout(), &["config", PR_TARGET, "gone"]);
    assert!(matches!(lab.fetch().await, Err(Unknown::NotFetched(_))));
}

/// `git push --force-with-lease` still refuses to drop commits that the
/// developer has not seen, although the daemon fetched them.
#[tokio::test]
async fn a_lease_is_not_renewed_behind_the_developers_back() {
    let lab = Lab::new();
    let unseen = lab.push("main", "a colleague's", false);
    assert_eq!(lab.fetch().await.unwrap().revision, unseen);

    let push = support::command(&lab.checkout())
        .args(["push", "-q", "--force-with-lease", "origin", "HEAD:main"])
        .output()
        .unwrap();
    assert!(!push.status.success());
    assert_eq!(lab.remote_tip("main"), unseen);
}
