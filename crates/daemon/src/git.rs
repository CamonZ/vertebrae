//! The user's own `git`, for what needs their credentials, hooks and
//! filters: asking and fetching remotes, and adding and removing worktrees.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::task::JoinHandle;
use vertebrae_chat_runtime::shell_environment::user_shell_environment;

/// Kept of what a command prints; the rest is read and dropped.
const MESSAGE_LIMIT: u64 = 64 * 1024;
/// How long a failed command's message may take to arrive.
const MESSAGE_WAIT: Duration = Duration::from_secs(1);

const LOCK_POLL: Duration = Duration::from_millis(50);

/// Variables that would point a command at another repository, such as those
/// a Git hook runs with.
pub(crate) const REPOSITORY_VARIABLES: [&str; 15] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

/// Run `git` in `directory`; the error is what it said went wrong. Never
/// prompts, and is killed at `limit`.
pub(crate) async fn run<I: IntoIterator<Item = A>, A: AsRef<OsStr>>(
    directory: &Path,
    limit: Duration,
    args: I,
) -> Result<(), String> {
    execute(directory, limit, args, Stdio::null(), Stdio::null())
        .await
        .map(drop)
}

/// Wait for the lock `name` in `directory`, which other daemons on the same
/// repository take too. It is free again once the file is dropped.
pub(crate) async fn lock(directory: &Path, name: &str) -> std::io::Result<File> {
    std::fs::create_dir_all(directory)?;
    // Never deleted: whoever waits has to wait for the same file.
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(directory.join(format!("{name}.lock")))?;

    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => tokio::time::sleep(LOCK_POLL).await,
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
}

/// Like `run`, with `lock` as git's input. What git starts inherits it, so the
/// lock stays taken until they are all done, also when this process is gone.
/// Hooks do not get git's input.
pub(crate) async fn run_locked<I: IntoIterator<Item = A>, A: AsRef<OsStr>>(
    directory: &Path,
    limit: Duration,
    args: I,
    lock: &File,
) -> Result<(), String> {
    let lock = lock
        .try_clone()
        .map_err(|error| format!("could not share the lock with git: {error}"))?;

    execute(directory, limit, args, lock.into(), Stdio::null())
        .await
        .map(drop)
}

/// Like `run`, for a command whose first 64 KiB of output are wanted. It must
/// run no hook: one could keep the output open after git is done.
pub(crate) async fn output<I: IntoIterator<Item = A>, A: AsRef<OsStr>>(
    directory: &Path,
    limit: Duration,
    args: I,
) -> Result<String, String> {
    let printed = execute(directory, limit, args, Stdio::null(), Stdio::piped()).await?;

    tokio::time::timeout(MESSAGE_WAIT, printed)
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| "git did not finish its output".to_owned())
}

/// Run `git` until it exits. What it printed may still be arriving.
async fn execute<I: IntoIterator<Item = A>, A: AsRef<OsStr>>(
    directory: &Path,
    limit: Duration,
    args: I,
    stdin: Stdio,
    stdout: Stdio,
) -> Result<JoinHandle<String>, String> {
    let path = tokio::task::spawn_blocking(|| user_shell_environment().path)
        .await
        .unwrap_or_default();
    let mut command = Command::new("git");
    for variable in REPOSITORY_VARIABLES {
        command.env_remove(variable);
    }
    if !path.is_empty() {
        // Credential helpers and Git LFS are found on the user's own PATH.
        command.env("PATH", path);
    }
    let mut child = command
        .arg("-C")
        .arg(directory)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("could not run git: {error}"))?;
    // Read on its own: a hook may leave a process behind that keeps stderr
    // open long after git is done.
    let said = tokio::spawn(read(child.stderr.take()));
    let printed = tokio::spawn(read(child.stdout.take()));

    match tokio::time::timeout(limit, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(printed),
        Ok(Ok(_)) => {
            let said = tokio::time::timeout(MESSAGE_WAIT, said).await;
            Err(reason(&said.ok().and_then(Result::ok).unwrap_or_default()))
        }
        Ok(Err(error)) => Err(format!("could not run git: {error}")),
        Err(_) => {
            if let Err(error) = child.kill().await {
                tracing::warn!(%error, "could not stop git");
            }
            Err(format!("git took longer than {} seconds", limit.as_secs()))
        }
    }
}

async fn read(stream: Option<impl AsyncRead + Unpin>) -> String {
    let Some(stream) = stream else {
        return String::new();
    };
    let mut kept = Vec::new();
    let mut limited = stream.take(MESSAGE_LIMIT);
    let _ = limited.read_to_end(&mut kept).await;
    let _ = tokio::io::copy(&mut limited.into_inner(), &mut tokio::io::sink()).await;

    String::from_utf8_lossy(&kept).into_owned()
}

/// The line that says why, without any credentials in its URLs.
fn reason(said: &str) -> String {
    let mut lines = said.lines().map(str::trim).filter(|line| !line.is_empty());
    let line = lines
        .clone()
        .find_map(|line| {
            line.strip_prefix("fatal: ")
                .or_else(|| line.strip_prefix("error: "))
        })
        .or_else(|| lines.next_back())
        .unwrap_or("git failed without a message");

    without_credentials(line)
}

fn without_credentials(line: &str) -> String {
    line.split_inclusive(char::is_whitespace)
        .map(|word| {
            let Some((scheme, rest)) = word.split_once("://") else {
                return word.to_owned();
            };
            let host = rest.find('/').unwrap_or(rest.len());
            match rest[..host].rfind('@') {
                Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
                None => word.to_owned(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_is_gits_own_and_carries_no_credentials() {
        let said = "Preparing worktree\nfatal: unable to access 'https://me:s3cret@example.com/a@b.git/': no\nhint: x\n";
        assert_eq!(
            reason(said),
            "unable to access 'https://example.com/a@b.git/': no"
        );
        assert_eq!(reason("hook says no\n\n"), "hook says no");
        assert_eq!(reason(""), "git failed without a message");
    }
}
