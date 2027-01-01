//! Clients start the scorer on demand and it exits once idle, across real
//! processes: the `fake-scorer` binary is the scorer with a fake model that
//! exits after 400 ms idle and records each instance that serves.

use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, net::UnixStream, time::timeout};
use vertebrae_code_scoring::{
    scorer::{self, Client},
    wire::{self, ModelVersion, Priority, Request, Units},
    HunkLines, Job, Outcome, Source,
};
use vertebrae_syntax::semantic::LineSpan;

const LIMIT: Duration = Duration::from_secs(30);

/// Three times the fake scorer's idle timeout. The scorer must survive it, so
/// a longer wait under load cannot fail the test.
const PAST_IDLE: Duration = Duration::from_millis(1200);

fn client(data_dir: &Path, priority: Priority) -> Client {
    Client::new(data_dir, env!("CARGO_BIN_EXE_fake-scorer"), priority)
}

/// A hunk job; a title with `fake-hold:<name>;` keeps the fake model busy from
/// [`running`] until [`release`].
fn job(title: &str) -> Job {
    Source::new("README.md", "text\n").hunk(
        title.into(),
        &[],
        HunkLines {
            old: None,
            new: Some(LineSpan { start: 1, end: 1 }),
        },
        "+text\n",
    )
}

async fn running(data_dir: &Path, name: &str) {
    let marker = data_dir.join(format!("{name}.running"));
    wait_until(&format!("{name} runs"), || marker.exists()).await;
}

fn release(data_dir: &Path, name: &str) {
    std::fs::write(data_dir.join(format!("{name}.release")), "").unwrap();
}

/// Process ids, in serving order.
fn served(data_dir: &Path) -> Vec<u32> {
    std::fs::read_to_string(data_dir.join("served"))
        .unwrap_or_default()
        .lines()
        .map(|line| line.parse().unwrap())
        .collect()
}

fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .unwrap()
        .success()
}

async fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();

    while !done() {
        assert!(start.elapsed() < LIMIT, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn scored_with_key(outcome: &Outcome, job: &Job) -> bool {
    matches!(outcome, Outcome::Scored(scores) if scores.gguf_sha256 == job.key())
}

/// Clients racing to start the scorer end with one serving process; it
/// stays while a client is connected or a unit is running, exits after
/// the idle timeout once neither holds, and a later request starts a new
/// one.
#[tokio::test(flavor = "multi_thread")]
async fn racing_clients_share_one_scorer_that_exits_when_idle() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path();
    let jobs: Vec<Job> = (0..6)
        .map(|i| job(&format!("fake-hold:racing; title {i}")))
        .collect();

    let racing: Vec<_> = jobs
        .iter()
        .enumerate()
        .map(|(i, job)| {
            let priority = if i % 2 == 0 {
                Priority::Interactive
            } else {
                Priority::Background
            };

            let (client, job) = (client(data_dir, priority), job.clone());
            tokio::spawn(async move { client.score(job).await })
        })
        .collect();

    // Connects while a unit runs, so the scorer cannot go idle first.
    let socket = scorer::socket_path(data_dir);
    running(data_dir, "racing").await;
    let held = UnixStream::connect(&socket).await.unwrap();
    release(data_dir, "racing");

    let outcomes = timeout(LIMIT, join_all(racing)).await.unwrap();

    for (outcome, job) in outcomes.iter().zip(&jobs) {
        assert!(scored_with_key(outcome, job), "{outcome:?}");
    }

    let [pid] = served(data_dir)[..] else {
        panic!("one scorer served: {:?}", served(data_dir));
    };

    let lock = std::fs::read_to_string(scorer::directory(data_dir).join("scorer.lock")).unwrap();
    assert_eq!(lock.trim(), pid.to_string());

    // A connected client, even an idle one, keeps it up past the timeout.
    tokio::time::sleep(PAST_IDLE).await;
    assert!(alive(pid), "exited with a client connected");

    // So does a running unit whose client has gone.
    let submit = wire::encode_request(&Request::Submit {
        job: "slow".into(),
        priority: Priority::Background,
        model: ModelVersion::pinned(),
        units: Units::one(job("fake-hold:slow;")),
    })
    .unwrap();

    let mut stream = UnixStream::connect(&socket).await.unwrap();
    stream.write_all(&submit).await.unwrap();
    // A hang-up cancels a unit that is still queued.
    running(data_dir, "slow").await;

    drop(stream);
    drop(held);
    tokio::time::sleep(PAST_IDLE).await;
    // A scorer that gives up waits for its model, so its process alone says little.
    assert!(socket.exists(), "stopped serving with a unit running");
    assert!(alive(pid), "exited with a unit running");
    release(data_dir, "slow");

    wait_until("the idle scorer exits", || !alive(pid)).await;
    assert!(!socket.exists(), "an exited scorer leaves no socket");

    let again = job("again");
    let outcome = timeout(
        LIMIT,
        client(data_dir, Priority::Background).score(again.clone()),
    )
    .await
    .unwrap();
    assert!(scored_with_key(&outcome, &again), "{outcome:?}");

    let restarted = served(data_dir);
    assert_eq!(restarted.len(), 2, "{restarted:?}");
    assert_ne!(restarted[1], pid);

    wait_until("the restarted scorer exits", || !alive(restarted[1])).await;
}

/// A program that cannot start is reported, not waited on.
#[tokio::test]
async fn a_scorer_that_cannot_start_is_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let missing = Client::new(
        temp.path(),
        temp.path().join("missing"),
        Priority::Interactive,
    );

    let outcome = timeout(LIMIT, missing.score(job("t"))).await.unwrap();
    assert!(
        matches!(outcome, Outcome::Unavailable(ref why) if why.contains("could not start")),
        "{outcome:?}"
    );

    let failing = Client::new(temp.path(), "/usr/bin/false", Priority::Interactive);

    let outcome = timeout(LIMIT, failing.score(job("t"))).await.unwrap();
    assert!(
        matches!(outcome, Outcome::Unavailable(ref why) if why.contains("exited before listening")),
        "{outcome:?}"
    );
}

async fn join_all(tasks: Vec<tokio::task::JoinHandle<Outcome>>) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    for task in tasks {
        outcomes.push(task.await.unwrap());
    }

    outcomes
}
