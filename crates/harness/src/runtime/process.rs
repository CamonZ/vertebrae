//! Provider-neutral OS process-tree teardown.
//!
//! Adapters launch provider children in their own process group on Unix. This
//! module is the single SIGTERM / wait / SIGKILL / wait implementation those
//! adapters share.

use std::{process::ExitStatus, time::Duration};

use tokio::process::{Child, Command};

pub(crate) struct ProcessGuard {
    pub inner: Child,
}

impl ProcessGuard {
    pub fn take_pipes(
        &mut self,
        provider: &str,
    ) -> Result<
        (
            tokio::process::ChildStdin,
            tokio::process::ChildStdout,
            tokio::process::ChildStderr,
        ),
        vertebrae_core::session::HarnessError,
    > {
        let missing = |pipe| {
            vertebrae_core::session::HarnessError::Operation(format!(
                "{provider} process was spawned without piped {pipe}"
            ))
        };
        Ok((
            self.inner.stdin.take().ok_or_else(|| missing("stdin"))?,
            self.inner.stdout.take().ok_or_else(|| missing("stdout"))?,
            self.inner.stderr.take().ok_or_else(|| missing("stderr"))?,
        ))
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        signal_process_group(self.inner.id(), true);
    }
}

pub(crate) async fn spawn_in_process_group(command: &mut Command) -> std::io::Result<ProcessGuard> {
    command.kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);

    let inner = retry_while_busy(|| command.spawn()).await?;
    Ok(ProcessGuard { inner })
}

async fn retry_while_busy<T>(mut launch: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut retries = EXECUTABLE_BUSY_RETRIES;
    loop {
        match launch() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy && retries > 0 => {
                retries -= 1;
                tokio::time::sleep(EXECUTABLE_BUSY_RETRY_DELAY).await;
            }
            result => return result,
        }
    }
}

const EXECUTABLE_BUSY_RETRIES: usize = 10;
const EXECUTABLE_BUSY_RETRY_DELAY: Duration = Duration::from_millis(10);

/// Recent stderr lines kept to explain a provider failure.
const STDERR_TAIL_LINES: usize = 8;
/// Longest stderr line kept, in characters; longer lines are cut with `…`.
const STDERR_TAIL_LINE_CHARS: usize = 240;

/// The most recent non-blank provider stderr lines, bounded in count and
/// length so a chatty process cannot grow it.
#[derive(Debug, Default)]
pub(crate) struct StderrTail {
    lines: std::collections::VecDeque<String>,
}

impl StderrTail {
    pub(crate) fn push(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let mut kept: String = line.chars().take(STDERR_TAIL_LINE_CHARS).collect();
        if kept.len() < line.len() {
            kept.push('…');
        }
        if self.lines.len() == STDERR_TAIL_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(kept);
    }

    /// The kept lines, oldest first, or `None` if the provider wrote nothing.
    pub(crate) fn describe(&self) -> Option<String> {
        (!self.lines.is_empty()).then(|| Vec::from(self.lines.clone()).join(" | "))
    }
}

/// How to start tearing down a provider child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReapMode {
    /// Wait for a natural exit, then SIGKILL leftovers. If the wait times out,
    /// SIGTERM, wait, then SIGKILL.
    WaitThenSignal,
    /// SIGTERM immediately (or SIGKILL leftovers if the leader already exited).
    SignalFirst,
}

/// Result of bounding a child wait and signaling its process group.
#[derive(Debug)]
pub struct ReapOutcome {
    pub status: Option<ExitStatus>,
    /// True when the helper had to signal instead of observing a natural exit
    /// within `timeout`.
    pub forced: bool,
}

/// Signal a Unix process group. `pid` is the leader; a negative kill targets
/// the group created with `process_group(0)`. No-op when `pid` is missing.
pub fn signal_process_group(pid: Option<u32>, force: bool) {
    signal_process_group_inner(pid, force);
}

/// Reap `child` and every descendant in its process group.
pub async fn reap_process_tree(
    child: &mut Child,
    timeout: Duration,
    mode: ReapMode,
) -> ReapOutcome {
    let pid = child.id();
    match mode {
        ReapMode::WaitThenSignal => {
            if let Ok(Ok(status)) = tokio::time::timeout(timeout, child.wait()).await {
                signal_process_group(pid, true);
                return ReapOutcome {
                    status: Some(status),
                    forced: false,
                };
            }
        }
        ReapMode::SignalFirst => {
            if let Ok(Some(status)) = child.try_wait() {
                signal_process_group(pid, true);
                return ReapOutcome {
                    status: Some(status),
                    forced: false,
                };
            }
        }
    }

    signal_process_group(pid, false);
    kill_leader_if_needed(child);
    let status = tokio::time::timeout(timeout, child.wait())
        .await
        .ok()
        .and_then(Result::ok);
    signal_process_group(pid, true);
    let status = if status.is_none() {
        kill_leader_if_needed(child);
        tokio::time::timeout(timeout, child.wait())
            .await
            .ok()
            .and_then(Result::ok)
    } else {
        status
    };
    ReapOutcome {
        status,
        forced: true,
    }
}

#[cfg(not(unix))]
fn kill_leader_if_needed(child: &mut Child) {
    let _ = child.start_kill();
}

#[cfg(unix)]
fn kill_leader_if_needed(_child: &mut Child) {}

#[cfg(unix)]
fn signal_process_group_inner(pid: Option<u32>, force: bool) {
    let Some(pid) = pid else {
        return;
    };
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    let result = unsafe { libc::kill(-(pid as libc::pid_t), signal) };
    if result == -1 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            log::warn!("failed to signal process group pid={pid} force={force}: {error}");
        }
    }
}

#[cfg(not(unix))]
fn signal_process_group_inner(_pid: Option<u32>, _force: bool) {}

#[cfg(all(test, unix))]
mod tests {
    use std::process::Stdio;
    use std::time::Duration;

    use tempfile::TempDir;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, BufReader},
        process::Command,
        time::timeout,
    };

    use super::*;
    use crate::test_support::WATCHDOG;

    /// However long the program stays busy, a launch is tried every 10 ms and
    /// given up after 100 ms.
    #[tokio::test(start_paused = true)]
    async fn a_busy_program_is_retried_within_a_fixed_budget() {
        for busy_attempts in 0..=12 {
            let started = tokio::time::Instant::now();
            let mut attempts = 0;
            let launched = retry_while_busy(|| {
                attempts += 1;
                if attempts > busy_attempts {
                    Ok(attempts)
                } else {
                    Err(std::io::ErrorKind::ExecutableFileBusy.into())
                }
            })
            .await;

            let retries = busy_attempts.min(10);
            assert_eq!(attempts, retries + 1);
            assert_eq!(
                started.elapsed(),
                Duration::from_millis(10) * retries as u32
            );
            match launched {
                Ok(attempt) => assert_eq!(attempt, busy_attempts + 1),
                Err(error) => {
                    assert!(busy_attempts > 10);
                    assert_eq!(error.kind(), std::io::ErrorKind::ExecutableFileBusy);
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_or_non_executable_program_fails_without_a_retry() {
        let temp = TempDir::new().unwrap();
        let plain = temp.path().join("plain");
        std::fs::write(&plain, "#!/bin/sh\nexit 0\n").unwrap();
        for (program, kind) in [
            (temp.path().join("missing"), std::io::ErrorKind::NotFound),
            (plain, std::io::ErrorKind::PermissionDenied),
        ] {
            let started = tokio::time::Instant::now();
            let result = spawn_in_process_group(&mut Command::new(&program)).await;
            assert_eq!(result.err().map(|error| error.kind()), Some(kind));
            // A retry would sleep, which moves the paused clock.
            assert_eq!(started.elapsed(), Duration::ZERO);
        }
    }

    #[tokio::test]
    async fn reap_terminates_descendants_after_leader_exits() {
        let mut command = Command::new("sh");
        command
            .args([
                "-c",
                "trap '' TERM; (echo ready; exec sleep 600) & read -r _; exit 0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut guard = spawn_in_process_group(&mut command).await.unwrap();
        let mut output = BufReader::new(guard.inner.stdout.take().unwrap());

        let mut ready = String::new();
        timeout(WATCHDOG, output.read_line(&mut ready))
            .await
            .expect("the descendant never started")
            .unwrap();
        assert_eq!(ready, "ready\n");

        // Lets the leader exit, which the reaper waits for.
        drop(guard.inner.stdin.take());
        let outcome = reap_process_tree(&mut guard.inner, WATCHDOG, ReapMode::WaitThenSignal).await;

        assert!(
            outcome.status.is_some_and(|status| status.success()),
            "the provider child must be reaped"
        );
        assert!(!outcome.forced, "the leader exits by itself");

        // The descendant holds this pipe open for as long as it lives.
        timeout(WATCHDOG, output.read_to_end(&mut Vec::new()))
            .await
            .expect("a helper process must not outlive its provider tree")
            .unwrap();
    }
}

#[cfg(test)]
mod stderr_tail_tests {
    use hegel::{
        TestCase,
        generators::{self as gs, Generator},
    };

    use super::*;

    /// For any stream of stderr lines, the tail is exactly the last
    /// non-blank lines in order, each trimmed and cut to the character bound.
    #[hegel::test(test_cases = 300)]
    fn keeps_the_most_recent_bounded_lines(tc: TestCase) {
        let lines: Vec<String> = tc.draw(
            gs::vecs(gs::one_of(vec![
                gs::text().max_size(STDERR_TAIL_LINE_CHARS + 40).boxed(),
                gs::sampled_from(vec![String::new(), "   ".into(), "ok".into()]).boxed(),
            ]))
            .max_size(3 * STDERR_TAIL_LINES),
        );
        let mut tail = StderrTail::default();
        for line in &lines {
            tail.push(line);
        }

        let expected: Vec<String> = lines
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .map(
                |line| match line.char_indices().nth(STDERR_TAIL_LINE_CHARS) {
                    Some((cut, _)) => format!("{}…", &line[..cut]),
                    None => line.to_owned(),
                },
            )
            .collect();
        let expected = &expected[expected.len().saturating_sub(STDERR_TAIL_LINES)..];
        assert_eq!(Vec::from(tail.lines.clone()), expected);
        assert_eq!(
            tail.describe(),
            (!expected.is_empty()).then(|| expected.join(" | "))
        );
    }
}
