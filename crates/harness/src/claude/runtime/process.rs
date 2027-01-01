use crate::runtime::process::{ProcessGuard, spawn_in_process_group};
use std::process::Stdio;

use crate::runtime::{ReapMode, reap_process_tree};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::mpsc,
};
use vertebrae_core::session::HarnessError;

use crate::claude::ClaudeCommandSpec;

/// Bounds in-memory provider output while the runtime is busy handling an
/// event sink or a control response. Reader tasks naturally apply backpressure
/// to the child process once this queue is full.
const OUTPUT_CHANNEL_CAPACITY: usize = 256;

pub(super) enum ProcessOutput {
    Stdout(String),
    Stderr(String),
    StdoutClosed,
    StderrClosed,
    ReadError(String),
}

pub(super) async fn spawn_process(
    spec: &ClaudeCommandSpec,
    piped_stdin: bool,
) -> Result<ProcessGuard, HarnessError> {
    let mut command = Command::new(&spec.program);
    command.args(&spec.args);
    if let Some(directory) = &spec.current_dir {
        command.current_dir(directory);
    }
    command.envs(&spec.environment);
    command
        .stdin(if piped_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_in_process_group(&mut command).await.map_err(|error| {
        HarnessError::Operation(format!(
            "failed to spawn Claude at {}: {error}",
            spec.program.display()
        ))
    })
}

pub(super) fn spawn_output_readers(
    stdout: tokio::process::ChildStdout,
    stderr: tokio::process::ChildStderr,
) -> mpsc::Receiver<ProcessOutput> {
    let (sender, receiver) = mpsc::channel(OUTPUT_CHANNEL_CAPACITY);
    tokio::spawn(read_output(
        stdout,
        sender.clone(),
        "stdout",
        ProcessOutput::Stdout,
        ProcessOutput::StdoutClosed,
    ));
    tokio::spawn(read_output(
        stderr,
        sender,
        "stderr",
        ProcessOutput::Stderr,
        ProcessOutput::StderrClosed,
    ));
    receiver
}

async fn read_output(
    reader: impl tokio::io::AsyncRead + Unpin,
    sender: mpsc::Sender<ProcessOutput>,
    name: &str,
    line: fn(String) -> ProcessOutput,
    closed: ProcessOutput,
) {
    let mut lines = BufReader::new(reader).lines();
    let terminal = loop {
        match lines.next_line().await {
            Ok(Some(text)) => {
                if sender.send(line(text)).await.is_err() {
                    return;
                }
            }
            Ok(None) => break closed,
            Err(error) => break ProcessOutput::ReadError(format!("{name}: {error}")),
        }
    };
    let _ = sender.send(terminal).await;
}

pub(super) async fn wait_then_reap(
    child: &mut Child,
    grace: std::time::Duration,
) -> (Option<std::process::ExitStatus>, bool) {
    let outcome = reap_process_tree(child, grace, ReapMode::WaitThenSignal).await;
    (outcome.status, outcome.forced)
}

pub(super) async fn reap(
    child: &mut Child,
    cleanup_timeout: std::time::Duration,
) -> Option<std::process::ExitStatus> {
    reap_process_tree(child, cleanup_timeout, ReapMode::SignalFirst)
        .await
        .status
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, pin::pin};

    use futures::poll;
    use tempfile::TempDir;
    use tokio::{io::AsyncReadExt, time::timeout};

    use super::*;
    use crate::test_support::{WATCHDOG, until};

    #[tokio::test]
    async fn output_readers_apply_backpressure_at_capacity() {
        const LINES: usize = 300;

        let mut child = Command::new("sh")
            .args([
                "-c",
                "i=0; while [ $i -lt 300 ]; do echo $i; i=$((i + 1)); done",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let mut output = spawn_output_readers(stdout, stderr);

        until("the reader to fill its queue", || {
            output.len() == OUTPUT_CHANNEL_CAPACITY
        })
        .await;

        let mut lines = Vec::new();
        timeout(WATCHDOG, async {
            while let Some(message) = output.recv().await {
                assert!(output.len() <= OUTPUT_CHANNEL_CAPACITY);
                if let ProcessOutput::Stdout(line) = message {
                    lines.push(line);
                }
            }
        })
        .await
        .expect("the readers stop at the end of the output");

        let expected: Vec<_> = (0..LINES).map(|line| line.to_string()).collect();
        assert_eq!(lines, expected);
        let status = timeout(WATCHDOG, child.wait()).await.unwrap().unwrap();
        assert!(status.success());
    }

    #[tokio::test]
    async fn spawn_retries_while_a_fixture_is_open_for_writing() {
        let temp = TempDir::new().unwrap();
        let script = temp.path().join("busy-fixture");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        let mut permissions = fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap();
        let writer = fs::OpenOptions::new().write(true).open(&script).unwrap();

        let spec = ClaudeCommandSpec {
            program: script,
            args: Vec::new(),
            current_dir: None,
            environment: Default::default(),
        };
        let mut launch = pin!(spawn_process(&spec, false));

        // Only Linux refuses to run the file. The launcher then waits to retry.
        let launched = match poll!(launch.as_mut()) {
            std::task::Poll::Ready(launched) => {
                assert!(!cfg!(target_os = "linux"), "the fixture was not busy");
                launched
            }
            std::task::Poll::Pending => {
                drop(writer);
                timeout(WATCHDOG, launch).await.unwrap()
            }
        };

        let mut child =
            launched.expect("the launcher should retry a transient executable-busy error");
        let status = timeout(WATCHDOG, child.inner.wait()).await.unwrap();
        assert!(status.unwrap().success());
    }

    #[tokio::test]
    async fn reap_terminates_descendants_after_leader_exits() {
        let mut command = Command::new("sh");
        command
            .args([
                "-c",
                "trap '' TERM; (echo ready; exec sleep 600 2>/dev/null) & exit 0",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut guard = spawn_in_process_group(&mut command).await.unwrap();
        let mut output = BufReader::new(guard.inner.stdout.take().unwrap());
        let mut leader_only = guard.inner.stderr.take().unwrap();

        let mut ready = String::new();
        timeout(WATCHDOG, async {
            output.read_line(&mut ready).await.unwrap();
            // The descendant closed its copy, so this ends when the leader exits.
            leader_only.read_to_end(&mut Vec::new()).await.unwrap();
        })
        .await
        .expect("the leader never exited");
        assert_eq!(ready, "ready\n");

        let status = reap(&mut guard.inner, WATCHDOG).await;
        assert!(status.is_some(), "the provider child must be reaped");

        // The descendant holds this pipe open for as long as it lives.
        timeout(WATCHDOG, output.read_to_end(&mut Vec::new()))
            .await
            .expect("a Claude helper process must not outlive its provider tree")
            .unwrap();
    }
}
