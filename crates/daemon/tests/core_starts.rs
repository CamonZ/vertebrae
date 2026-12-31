//! Cores started at the same time by the threads of one test process, as Cargo
//! runs the tests that use `spawn_core`. `model/SpawnBusy.tla` shows why Linux
//! refuses to launch a daemon that such a test wrote.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::sync::Barrier;
use std::time::Duration;

use hegel::{HealthCheck, TestCase, generators as gs};
use tokio::process::Child;

#[path = "support/core.rs"]
#[allow(dead_code, reason = "these cores have no checkouts")]
mod core;

use core::spawn_core;

const CORE: &str = "33333333-3333-3333-3333-333333333333";
/// Nothing listens there, so a core runs until it is stopped.
const NO_SACRUM: &str = "http://127.0.0.1:9";
const THREADS: usize = 8;
const WAIT: Duration = Duration::from_secs(10);

/// Each thread starts one core per entry. `true` stops it before the next start,
/// `false` leaves it running until the thread has started them all. At least
/// 10 * 8 * 2 = 160 cores start.
#[hegel::test(test_cases = 10, suppress_health_check = [HealthCheck::TooSlow])]
fn cores_started_in_parallel_run_the_built_daemon(tc: TestCase) {
    let threads: Vec<Vec<bool>> = tc.draw(
        gs::vecs(gs::vecs(gs::booleans()).min_size(2).max_size(4))
            .min_size(THREADS)
            .max_size(THREADS),
    );

    let ready = Barrier::new(THREADS);
    std::thread::scope(|scope| {
        for starts in &threads {
            let ready = &ready;
            scope.spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                ready.wait();
                runtime.block_on(start_cores(starts));
            });
        }
    });
}

async fn start_cores(starts: &[bool]) {
    let mut running = Vec::new();
    for &stop_first in starts {
        let home = tempfile::tempdir().unwrap();
        let daemon = spawn_core(home.path(), CORE, NO_SACRUM);
        runs_built_daemon(&daemon).await;

        if stop_first {
            stop(home, daemon).await;
        } else {
            running.push((home, daemon));
        }
    }

    for (home, daemon) in running {
        stop(home, daemon).await;
    }
}

/// The kernel resumes the spawning thread just before it swaps the executable.
async fn runs_built_daemon(daemon: &Child) {
    let executable = format!("/proc/{}/exe", daemon.id().unwrap());
    let built = Path::new(env!("CARGO_BIN_EXE_vtb-daemon"))
        .canonicalize()
        .unwrap();
    until("the built daemon to run", || {
        std::fs::read_link(&executable).unwrap() == built
    })
    .await;
}

async fn stop(home: tempfile::TempDir, mut daemon: Child) {
    assert_eq!(daemon.try_wait().unwrap(), None, "the core kept running");
    daemon.kill().await.unwrap();

    // Whatever the daemon launched starts in its directory too.
    let directory = home.path().canonicalize().unwrap();
    until("every process of the core to end", || is_idle(&directory)).await;
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    let reached = tokio::time::timeout(WAIT, reached).await;
    assert!(reached.is_ok(), "timed out waiting for {what}");
}

fn is_idle(directory: &Path) -> bool {
    !std::fs::read_dir("/proc").unwrap().any(|process| {
        let working_directory = process.unwrap().path().join("cwd");
        std::fs::read_link(working_directory).is_ok_and(|path| path.starts_with(directory))
    })
}
