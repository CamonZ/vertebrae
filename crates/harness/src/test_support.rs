//! Time and process evidence shared by the harness tests.
//! See `docs/rust-test-timing.md` for when to use which.

use std::{fs, path::Path, time::Duration};

/// Only ends a test that hangs. No assertion depends on its length.
pub(crate) const WATCHDOG: Duration = Duration::from_secs(30);

/// Waits for state that has no event to wait on.
pub(crate) async fn until(what: &str, reached: impl Fn() -> bool) {
    let wait = async {
        while !reached() {
            tokio::task::yield_now().await;
        }
    };

    tokio::time::timeout(WATCHDOG, wait)
        .await
        .unwrap_or_else(|_| panic!("gave up waiting for {what}"));
}

/// Moves the clock by `time` without waiting for it, and so ends every timer
/// due by then.
///
/// The clock first moves once no task can run, so timers that a task is about to
/// start count as well. Real I/O does not hold it back: bring the work to
/// the wait under test before calling this. Needs a current-thread runtime.
pub(crate) async fn pass(time: Duration) {
    tokio::time::pause();
    // Timers are rounded up to a millisecond.
    tokio::time::sleep(time + Duration::from_millis(2)).await;
    tokio::time::resume();
}

/// Lets every task run until it waits for something outside the runtime.
pub(crate) async fn settle() {
    pass(Duration::ZERO).await;
}

/// Replaces a file's contents one second after its last change.
///
/// Linux before 6.13 stamps files from a clock that ticks every few
/// milliseconds, so two quick writes of equal length can look like one.
pub(crate) fn rewrite(path: &Path, contents: impl AsRef<[u8]>) {
    let changed = fs::metadata(path).unwrap().modified().unwrap();
    fs::write(path, contents).unwrap();

    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(changed + Duration::from_secs(1)).unwrap();
}

#[cfg(unix)]
pub(crate) use lifeline::Lifeline;

#[cfg(unix)]
mod lifeline {
    use std::{
        fs::File,
        io::Read,
        path::{Path, PathBuf},
        process::Command,
        thread,
    };

    use tokio::{sync::oneshot, time::timeout};

    use super::WATCHDOG;

    /// Follows a process tree whose output belongs to the runtime under test.
    ///
    /// Every process in the tree inherits the write end of a named pipe, which
    /// therefore ends once all of them have exited.
    pub(crate) struct Lifeline {
        pipe: PathBuf,
        held: oneshot::Receiver<()>,
        ended: oneshot::Receiver<()>,
    }

    impl Lifeline {
        pub(crate) fn new(directory: &Path) -> Self {
            let pipe = directory.join("lifeline");
            let created = Command::new("mkfifo").arg(&pipe).status().unwrap();
            assert!(created.success());

            let (report_held, held) = oneshot::channel();
            let (report_ended, ended) = oneshot::channel();
            let source = pipe.clone();

            // Opening blocks until a process holds the other end, so this cannot
            // run on the runtime: a test that fails first would never finish.
            thread::spawn(move || {
                let mut lifeline = File::open(source).unwrap();
                let _ = report_held.send(());

                lifeline.read_to_end(&mut Vec::new()).unwrap();
                let _ = report_ended.send(());
            });

            Self { pipe, held, ended }
        }

        /// The shell command that makes a script and its children hold on.
        pub(crate) fn hold(&self) -> String {
            format!("exec 9>'{}'", self.pipe.display())
        }

        pub(crate) async fn held(&mut self) {
            timeout(WATCHDOG, &mut self.held)
                .await
                .expect("the process never started")
                .unwrap();
        }

        pub(crate) async fn all_exited(self) {
            timeout(WATCHDOG, self.ended)
                .await
                .expect("a process outlived its owner")
                .unwrap();
        }
    }
}
