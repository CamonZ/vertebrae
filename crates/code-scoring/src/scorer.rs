//! Scoring through the scorer process (`vtb-scorer`), the one process that
//! loads the model: [`Client::score`] plugs into
//! `vertebrae_worktree_changes::scores::score` as its model call.
//!
//! The scorer listens on [`socket_path`] under the data directory, in a
//! directory only the user can open. A client that finds no scorer there
//! starts one and waits for it to listen; when several start at once, one
//! wins and the rest exit. Each score is one connection carrying one job,
//! so dropping the call's future disconnects and cancels it, and a scorer
//! with no connections left can exit once idle. A scorer that exits between
//! accepting a connection and answering is retried, since scoring the same
//! job again is harmless.

use crate::wire::{
    self, FrameTooLarge, ModelVersion, Priority, ReadError, Rejection, Request, Response,
    ResponseError, Units,
};
use crate::{Job, Outcome};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs, io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::UnixStream,
    process::{Child, Command},
    time::Instant,
};

const START_TIMEOUT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(20);
const ATTEMPTS: usize = 3;

/// The longest socket path macOS accepts, without its trailing NUL.
const MAX_SOCKET_PATH_BYTES: usize = 103;

/// The scorer's private directory under `data_dir`: its lock, log and socket.
pub fn directory(data_dir: &Path) -> PathBuf {
    data_dir.join("scorer")
}

/// The scorer's socket, in [`directory`] unless that path is too long to bind.
/// The fallback is a short directory of its own for each `data_dir`.
pub fn socket_path(data_dir: &Path) -> PathBuf {
    let preferred = directory(data_dir).join("scorer.sock");
    if preferred.as_os_str().len() <= MAX_SOCKET_PATH_BYTES {
        return preferred;
    }

    let digest = Sha256::digest(data_dir.as_os_str().as_bytes());
    let key: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Path::new("/tmp")
        .join(format!("vtb-scorer-{key}"))
        .join("scorer.sock")
}

/// Whether the socket of `data_dir` is safe to use. Its fallback directory
/// sits in `/tmp`, where another user could have created it first.
pub fn socket_is_trusted(data_dir: &Path) -> bool {
    let socket = socket_path(data_dir);
    let Some(parent) = socket.parent() else {
        return false;
    };
    if parent == directory(data_dir) {
        return true;
    }

    match (fs::symlink_metadata(parent), fs::metadata(data_dir)) {
        (Ok(parent), Ok(data)) => {
            parent.is_dir() && parent.uid() == data.uid() && parent.mode() & 0o077 == 0
        }
        _ => false,
    }
}

/// Sends jobs to the scorer of `data_dir`, starting `program` (a
/// `vtb-scorer` executable, run as `program --data-dir <data_dir>`) when
/// none is listening.
#[derive(Debug, Clone)]
pub struct Client {
    data_dir: PathBuf,
    program: PathBuf,
    priority: Priority,
    start_timeout: Duration,
}

/// Why a score went unanswered; it becomes [`Outcome::Unavailable`], or
/// [`Incompatible`] when no job of this client could be answered.
#[derive(Debug)]
enum ClientError {
    Spawn { program: PathBuf, source: io::Error },
    ExitedBeforeListening(ExitStatus),
    StartTimeout(Duration),
    JobTooLarge(FrameTooLarge),
    ResponseTooLarge(u32),
    Protocol(ResponseError),
    Refused(Rejection),
    KeptClosing,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn { program, source } => {
                write!(f, "could not start {}: {source}", program.display())
            }
            Self::ExitedBeforeListening(status) => {
                write!(f, "the scorer exited before listening ({status})")
            }
            Self::StartTimeout(timeout) => {
                write!(f, "the scorer did not listen within {timeout:?}")
            }
            Self::JobTooLarge(error) => write!(f, "the job is too large for the scorer: {error}"),
            Self::ResponseTooLarge(bytes) => write!(f, "the scorer sent a {bytes}-byte frame"),
            Self::Protocol(error) => error.fmt(f),
            Self::Refused(rejection) => rejection.fmt(f),
            Self::KeptClosing => {
                f.write_str("the scorer kept closing the connection before answering")
            }
        }
    }
}

impl ClientError {
    fn incompatible(&self) -> bool {
        matches!(
            self,
            Self::Refused(Rejection::UnsupportedVersion { .. } | Rejection::ModelMismatch { .. })
                | Self::Protocol(ResponseError::UnsupportedVersion(_))
        )
    }
}

/// The listening scorer cannot score for this client at all: it speaks
/// another protocol version or scores with another model, so every job
/// would fail alike until a matching scorer runs.
#[derive(Debug)]
pub struct Incompatible(ClientError);

impl fmt::Display for Incompatible {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Incompatible {}

enum Exchange {
    Answered(Outcome),
    /// The scorer closed the connection first; another may answer.
    Disconnected,
    Failed(ClientError),
}

impl Client {
    pub fn new(
        data_dir: impl Into<PathBuf>,
        program: impl Into<PathBuf>,
        priority: Priority,
    ) -> Self {
        Self {
            data_dir: data_dir.into(),
            program: program.into(),
            priority,
            start_timeout: START_TIMEOUT,
        }
    }

    pub async fn score(&self, job: Job) -> Outcome {
        self.try_score(job)
            .await
            .unwrap_or_else(|error| Outcome::Unavailable(error.to_string()))
    }

    /// [`Self::score`], failing instead when the scorer could answer no job
    /// of this client; any other failure is the job's
    /// [`Outcome::Unavailable`].
    pub async fn try_score(&self, job: Job) -> Result<Outcome, Incompatible> {
        match self.submit(job).await {
            Ok(outcome) => Ok(outcome),
            Err(error) if error.incompatible() => Err(Incompatible(error)),
            Err(error) => Ok(Outcome::Unavailable(error.to_string())),
        }
    }

    async fn submit(&self, job: Job) -> Result<Outcome, ClientError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);

        let frame = wire::encode_request(&Request::Submit {
            job: NEXT.fetch_add(1, Ordering::Relaxed).to_string().into(),
            priority: self.priority,
            model: ModelVersion::pinned(),
            units: Units::one(job),
        })
        .map_err(ClientError::JobTooLarge)?;

        for _ in 0..ATTEMPTS {
            match self.exchange(&frame).await {
                Exchange::Answered(outcome) => return Ok(outcome),
                Exchange::Disconnected => continue,
                Exchange::Failed(error) => return Err(error),
            }
        }

        Err(ClientError::KeptClosing)
    }

    async fn exchange(&self, frame: &[u8]) -> Exchange {
        let mut stream = match self.connect().await {
            Ok(stream) => stream,
            Err(error) => return Exchange::Failed(error),
        };

        if stream.write_all(frame).await.is_err() {
            return Exchange::Disconnected;
        }

        loop {
            let bytes = match wire::read_frame(&mut stream).await {
                Ok(Some(bytes)) => bytes,
                Ok(None) | Err(ReadError::Io(_)) => return Exchange::Disconnected,
                Err(ReadError::TooLarge(bytes)) => {
                    return Exchange::Failed(ClientError::ResponseTooLarge(bytes))
                }
            };

            match wire::decode_response(&bytes) {
                Ok(Response::Result { outcome, .. }) => return Exchange::Answered(outcome),
                Ok(Response::Error(rejection)) => {
                    return Exchange::Failed(ClientError::Refused(rejection))
                }
                // This client never cancels; a stray acknowledgement says nothing.
                Ok(Response::Cancelled { .. }) => {}
                Err(error) => return Exchange::Failed(ClientError::Protocol(error)),
            }
        }
    }

    async fn connect(&self) -> Result<UnixStream, ClientError> {
        let socket = socket_path(&self.data_dir);

        if let Some(stream) = self.dial(&socket).await {
            return Ok(stream);
        }

        // Its own process group, so signals meant for the caller's terminal
        // job do not reach it: the scorer outlives its starter and exits
        // once idle.
        let mut child = Command::new(&self.program)
            .arg("--data-dir")
            .arg(&self.data_dir)
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|source| ClientError::Spawn {
                program: self.program.clone(),
                source,
            })?;

        match self.listening(&socket, &mut child).await {
            Ok(stream) => {
                tokio::spawn(async move {
                    match child.wait().await {
                        Ok(status) if !status.success() => {
                            tracing::debug!(%status, "scorer exited")
                        }
                        Ok(_) => {}
                        Err(error) => tracing::debug!(%error, "scorer exit not observed"),
                    }
                });

                Ok(stream)
            }
            Err(error) => {
                let _ = child.start_kill();
                let _ = child.wait().await;

                Err(error)
            }
        }
    }

    async fn dial(&self, socket: &Path) -> Option<UnixStream> {
        if !socket_is_trusted(&self.data_dir) {
            return None;
        }
        UnixStream::connect(socket).await.ok()
    }

    /// Waits for the started `child`, or the scorer that beat it, to listen.
    async fn listening(&self, socket: &Path, child: &mut Child) -> Result<UnixStream, ClientError> {
        let deadline = Instant::now() + self.start_timeout;

        loop {
            tokio::time::sleep(POLL).await;

            if let Some(stream) = self.dial(socket).await {
                return Ok(stream);
            }

            // A started scorer that lost the race to another exits cleanly;
            // the winner is about to listen.
            if let Ok(Some(status)) = child.try_wait() {
                if !status.success() {
                    return Err(ClientError::ExitedBeforeListening(status));
                }
            }

            if Instant::now() >= deadline {
                return Err(ClientError::StartTimeout(self.start_timeout));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;
    use vertebrae_test_executables::fake_executable;

    /// Only ends a test that hangs.
    const WATCHDOG: Duration = Duration::from_secs(30);

    /// The process id a fake scorer writes as a line once it runs.
    async fn started(pid: &Path) -> String {
        loop {
            match fs::read_to_string(pid) {
                Ok(line) if line.ends_with('\n') => return line.trim().to_owned(),
                _ => tokio::time::sleep(POLL).await,
            }
        }
    }

    /// A started scorer that never listens is killed and reaped once the
    /// start timeout passes, not left running.
    #[tokio::test]
    async fn a_scorer_that_never_listens_is_stopped() {
        let temp = tempfile::tempdir().unwrap();
        let script = "echo $$ > \"$2/pid\"\nexec sleep 60\n";
        let program = fake_executable(temp.path(), "hangs", script).unwrap();

        let mut client = Client::new(temp.path(), &program, Priority::Interactive);
        let start_timeout = 2 * WATCHDOG;
        client.start_timeout = start_timeout;
        let job = crate::Source::new("src/lib.rs", "fn a() {}\n")
            .file()
            .unwrap();

        let scoring = tokio::spawn(async move { client.score(job).await });
        let pid = timeout(WATCHDOG, started(&temp.path().join("pid")))
            .await
            .expect("the scorer never started");

        // The client checks its timeout after each poll.
        tokio::time::pause();
        tokio::time::sleep(start_timeout + 2 * POLL).await;
        tokio::time::resume();

        let outcome = timeout(WATCHDOG, scoring).await.unwrap().unwrap();
        assert!(
            matches!(outcome, Outcome::Unavailable(ref why) if why.contains("did not listen")),
            "{outcome:?}"
        );

        let alive = std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "the hung scorer {pid} still runs");
    }
}
