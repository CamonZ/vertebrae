#![cfg(unix)]
//! Worked examples for `docs/rust-test-timing.md`. Copy the pattern into your
//! suite and adapt it; nothing here is meant to be shared.

use std::{fmt::Debug, process::Stdio, time::Duration};

use hegel::{TestCase, generators as gs};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::{oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};
use vertebrae_harness::runtime::{ReapMode, reap_process_tree, signal_process_group};

/// Only ends a test that hangs. No assertion depends on its length.
const WATCHDOG: Duration = Duration::from_secs(30);

/// Waits for a state, or says which one it last saw.
async fn until<T: Debug>(
    state: &mut watch::Receiver<T>,
    limit: Duration,
    what: &str,
    reached: impl FnMut(&T) -> bool,
) -> Result<(), String> {
    let missed = match timeout(limit, state.wait_for(reached)).await {
        Ok(Ok(_)) => return Ok(()),
        Ok(Err(_)) => "its source ended".to_string(),
        Err(_) => format!("gave up after {limit:?}"),
    };

    Err(format!(
        "waiting for {what}: {missed}; last seen: {:?}",
        *state.borrow()
    ))
}

/// A child and its descendants, killed when the owner is dropped for any
/// reason, including a failed assertion.
struct Tree {
    leader: Child,
}

impl Drop for Tree {
    fn drop(&mut self) {
        signal_process_group(self.leader.id(), true);
    }
}

/// What a process tree printed. Every process in the tree holds the write end
/// of the pipe, so `reader` ends once all of them have exited.
struct Output {
    lines: watch::Receiver<Vec<String>>,
    reader: JoinHandle<()>,
}

impl Output {
    async fn wait_for(&mut self, line: &str) {
        until(&mut self.lines, WATCHDOG, line, |lines| {
            lines.iter().any(|seen| seen == line)
        })
        .await
        .unwrap_or_else(|missed| panic!("{missed}"));
    }

    async fn assert_all_exited(self) {
        timeout(WATCHDOG, self.reader)
            .await
            .expect("a process outlived its owner")
            .unwrap();
    }
}

fn spawn_tree(script: &str) -> (Tree, Output) {
    let mut leader = Command::new("sh")
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // An inherited stderr would let a leaked process hang the whole run.
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut printed = BufReader::new(leader.stdout.take().unwrap()).lines();

    let (publish, lines) = watch::channel(Vec::new());
    let reader = tokio::spawn(async move {
        while let Some(line) = printed.next_line().await.unwrap() {
            publish.send_modify(|lines| lines.push(line));
        }
    });

    (Tree { leader }, Output { lines, reader })
}

/// Controlled time: the clock is paused and moves only when every task waits,
/// so each instant is exact and the watchdog costs no real time.
#[hegel::test]
fn a_bounded_wait_ends_at_the_event_or_at_its_limit(tc: TestCase) {
    let gaps = tc.draw(gs::vecs(gs::integers::<u64>().min_value(0).max_value(20)).max_size(8));
    let wanted = tc.draw(gs::integers::<usize>().min_value(0).max_value(gaps.len()));

    // Events fall on even milliseconds and the limit on an odd one: no ties.
    let limit = 2 * tc.draw(gs::integers::<u64>().min_value(0).max_value(80)) + 1;
    let times: Vec<u64> = gaps
        .iter()
        .scan(0, |now, gap| {
            *now += 2 * gap;
            Some(*now)
        })
        .collect();
    let reached_at = wanted.checked_sub(1).map_or(0, |last| times[last]);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    runtime.block_on(async {
        let started = Instant::now();
        let (count, mut counted) = watch::channel(0);
        let source = tokio::spawn(async move {
            for gap in gaps {
                sleep(Duration::from_millis(2 * gap)).await;
                count.send_modify(|count| *count += 1);
            }
            count.closed().await;
        });

        let limit_time = Duration::from_millis(limit);
        let waited = until(&mut counted, limit_time, "the events", |&count| {
            count >= wanted
        })
        .await;

        if reached_at < limit {
            assert_eq!(waited, Ok(()));
            assert_eq!(started.elapsed(), Duration::from_millis(reached_at));
        } else {
            let seen = times.iter().filter(|&&time| time < limit).count();
            let error =
                format!("waiting for the events: gave up after {limit_time:?}; last seen: {seen}");
            assert_eq!(waited, Err(error));
            assert_eq!(started.elapsed(), limit_time);
        }

        drop(counted);
        source.await.unwrap();
    });
}

/// Process cleanup: the leader stops when asked, its descendant refuses to.
#[tokio::test]
async fn a_finished_test_leaves_no_descendant() {
    let (mut tree, mut output) =
        spawn_tree("(trap '' TERM; echo descendant ready; exec sleep 600) & wait");
    output.wait_for("descendant ready").await;

    let outcome = reap_process_tree(&mut tree.leader, WATCHDOG, ReapMode::SignalFirst).await;

    assert!(outcome.forced);
    assert!(outcome.status.is_some(), "the leader was not reaped");
    output.assert_all_exited().await;
}

/// Watchdog diagnostics: a test that gives up says how far it got, and its
/// processes still end.
#[tokio::test]
async fn a_watchdog_failure_says_what_it_saw_and_leaves_no_process() {
    let (tree, mut output) = spawn_tree("sleep 600 & echo connecting; wait");
    output.wait_for("connecting").await;

    // "ready" never comes, so however slow the machine is this limit is reached.
    let mut lines = output.lines.clone();
    let failing_test = tokio::spawn(async move {
        let _tree = tree;
        until(&mut lines, Duration::from_millis(10), "ready", |lines| {
            lines.iter().any(|line| line == "ready")
        })
        .await
        .unwrap_or_else(|missed| panic!("{missed}"));
    });

    let panic = failing_test.await.unwrap_err().into_panic();
    let message = panic.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("waiting for ready: gave up after 10ms"),
        "{message}"
    );
    assert!(
        message.contains(r#"last seen: ["connecting"]"#),
        "{message}"
    );
    output.assert_all_exited().await;
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cancelled {
    BeforeItRuns,
    WhileItWaits,
    AsItFinishes,
}

/// Cancellation: each moment is reached through a signal, never a delay, and
/// the task is joined before the result is checked.
#[tokio::test]
async fn a_cancelled_owner_leaves_no_process_at_any_moment() {
    for moment in [
        Cancelled::BeforeItRuns,
        Cancelled::WhileItWaits,
        Cancelled::AsItFinishes,
    ] {
        let (mut tree, mut output) = spawn_tree("sleep 600 & echo ready; wait");
        output.wait_for("ready").await;

        let (running, is_running) = oneshot::channel();
        let (finish, finished) = oneshot::channel::<()>();
        let owner = tokio::spawn(async move {
            running.send(()).unwrap();
            let _ = finished.await;
            reap_process_tree(&mut tree.leader, WATCHDOG, ReapMode::SignalFirst).await
        });

        // This runtime has one thread: the owner first runs at the next await.
        if moment != Cancelled::BeforeItRuns {
            timeout(WATCHDOG, is_running).await.unwrap().unwrap();
        }
        if moment == Cancelled::AsItFinishes {
            finish.send(()).unwrap();
            // Lets the cleanup begin. Either result below is right.
            tokio::task::yield_now().await;
        }
        owner.abort();

        let ended = timeout(WATCHDOG, owner).await.unwrap();
        match ended {
            Ok(outcome) => {
                assert_eq!(moment, Cancelled::AsItFinishes);
                assert!(outcome.status.is_some());
            }
            Err(error) => assert!(error.is_cancelled(), "{moment:?}: {error}"),
        }
        output.assert_all_exited().await;
    }
}
