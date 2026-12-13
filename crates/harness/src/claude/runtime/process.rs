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
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn output_readers_apply_backpressure_at_capacity() {
        let mut child = Command::new("sh")
            .args([
                "-c",
                "i=0; while [ $i -lt 300 ]; do printf '%s\\n' line; i=$((i + 1)); done",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let output = spawn_output_readers(stdout, stderr);

        tokio::time::timeout(Duration::from_secs(1), async {
            while output.len() < OUTPUT_CHANNEL_CAPACITY {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("reader should fill its bounded queue");
        assert_eq!(output.len(), OUTPUT_CHANNEL_CAPACITY);

        drop(output);
        let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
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

        let release_writer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            drop(writer);
        });
        let spec = ClaudeCommandSpec {
            program: script,
            args: Vec::new(),
            current_dir: None,
            environment: Default::default(),
        };
        let mut child = spawn_process(&spec, false)
            .await
            .expect("the launcher should retry a transient executable-busy error");
        release_writer.await.unwrap();
        assert!(child.inner.wait().await.unwrap().success());
    }

    #[tokio::test]
    async fn reap_terminates_descendants_after_leader_exits() {
        let temp = TempDir::new().expect("temporary directory should be available");
        let marker = temp.path().join("descendant-survived");
        let script = format!(
            "trap '' TERM; (sleep 1; touch '{}') & exit 0",
            marker.display()
        );
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(script)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = command.spawn().expect("fixture process should start");

        let status = reap(&mut child, Duration::from_millis(250)).await;
        tokio::time::sleep(Duration::from_millis(1_200)).await;

        assert!(status.is_some(), "the provider child must be reaped");
        assert!(
            !marker.exists(),
            "a Claude helper process must not outlive its provider tree"
        );
    }
}
