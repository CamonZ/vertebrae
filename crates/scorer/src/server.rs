//! The scorer's lifecycle: win the start race, listen, serve connections
//! and feed the model one unit at a time, then exit once idle.

use crate::queue::ClientId;
use crate::state::State;
use std::{
    fs::{self, File, OpenOptions},
    future,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    pin::Pin,
    sync::mpsc as sync_mpsc,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::{UnixListener, UnixStream},
    sync::mpsc,
    task::JoinSet,
    time::{Instant, Sleep},
};
use vertebrae_code_scoring::{
    scorer,
    wire::{self, ReadError, Rejection, Request, Response, MAX_FRAME_BYTES},
    Job, Outcome,
};

pub const IDLE: Duration = Duration::from_secs(300);
pub const CAPACITY: usize = 4096;
/// How long a starting scorer waits for an exiting one to let go.
const LOCK_WAIT: Duration = Duration::from_secs(2);
/// Requests read but not yet handled, across connections; a reader waits
/// for room.
const EVENTS: usize = 64;
/// Responses a client may leave unread before it is disconnected.
const OUTBOX: usize = 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Config {
    pub data_dir: PathBuf,
    pub idle: Duration,
    pub capacity: usize,
}

impl Config {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            idle: IDLE,
            capacity: CAPACITY,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    /// Served until idle: no client, nothing queued, for the idle timeout.
    Idle,
    AlreadyRunning,
}

/// Reports one unit's outcome, in the order units arrived.
pub type Done = Box<dyn FnMut(Outcome) + Send>;

enum Event {
    Request {
        client: ClientId,
        request: Request,
    },
    /// A frame the connection could not read as a request.
    Refused {
        client: ClientId,
        rejection: Rejection,
    },
    Disconnected(ClientId),
}

/// Runs out `idle` once armed; never while disarmed. Armed only while
/// the scorer is idle, so it measures one unbroken idle stretch.
type IdleTimer = Option<Pin<Box<Sleep>>>;

async fn elapsed(timer: &mut IdleTimer) {
    match timer {
        Some(sleep) => sleep.await,
        None => future::pending().await,
    }
}

/// Serves the scorer of `config.data_dir` until it is idle. `worker` runs
/// on its own thread and owns the model: it reads each unit from its
/// receiver, one at a time, and reports its outcome through `Done` before
/// the next arrives; it returns once the receiver ends.
#[expect(
    clippy::cognitive_complexity,
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn run<W>(config: Config, worker: W) -> io::Result<Exit>
where
    W: FnOnce(sync_mpsc::Receiver<Job>, Done) + Send + 'static,
{
    let directory = scorer::directory(&config.data_dir);
    fs::create_dir_all(&directory)?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;

    let Some(lock) = lock(&directory).await? else {
        return Ok(Exit::AlreadyRunning);
    };

    let socket = scorer::socket_path(&config.data_dir);
    let listener = listen(&socket)?;
    tracing::info!(socket = %socket.display(), "scorer listening");

    let (jobs, units) = sync_mpsc::channel();
    // One unit runs at a time, so one outcome is ever in flight.
    let (done, mut outcomes) = mpsc::channel(1);
    let model = std::thread::Builder::new()
        .name("vtb-scorer-model".into())
        .spawn(move || {
            worker(
                units,
                Box::new(move |outcome| {
                    let _ = done.blocking_send(outcome);
                }),
            )
        })?;

    let (events, mut requests) = mpsc::channel(EVENTS);
    let mut connections = JoinSet::new();
    let mut state = State::new(config.capacity);
    let mut idle_timer: IdleTimer = None;
    let mut next_client = 0;

    let exit = loop {
        // The state starts nothing while the model reads a unit.
        if let Some(job) = state.start() {
            if jobs.send(job).is_err() {
                break Err(worker_stopped(&mut state));
            }
        }

        if !state.is_idle() {
            idle_timer = None;
        } else if idle_timer.is_none() {
            idle_timer = Some(Box::pin(tokio::time::sleep(config.idle)));
        }

        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let client = ClientId(next_client);
                    next_client += 1;

                    let (outbox, inbox) = mpsc::channel(OUTBOX);
                    state.connect(client, outbox);
                    connections.spawn(connection(client, stream, inbox, events.clone()));
                }
                Err(error) => {
                    tracing::warn!(%error, "scorer could not accept a connection");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
            Some(event) = requests.recv() => match event {
                Event::Request { client, request } => state.request(client, request),
                Event::Refused { client, rejection } => state.refuse(client, rejection),
                Event::Disconnected(client) => state.disconnect(client),
            },
            outcome = outcomes.recv() => match outcome {
                Some(outcome) => state.finish(outcome),
                None => break Err(worker_stopped(&mut state)),
            },
            Some(ended) = connections.join_next(), if !connections.is_empty() => {
                if let Err(error) = ended {
                    tracing::warn!(%error, "scorer connection task failed");
                }
            }
            () = elapsed(&mut idle_timer) => break Ok(Exit::Idle),
        }
    };

    // Stop intake first: a client connecting now finds no scorer and starts
    // one, which waits for this one's lock.
    if let Err(error) = fs::remove_file(&socket) {
        tracing::warn!(%error, "scorer socket not removed");
    }
    drop(listener);
    connections.shutdown().await;

    drop(jobs);
    let joined = tokio::task::spawn_blocking(move || model.join()).await;
    if joined.map_or(true, |joined| joined.is_err()) {
        tracing::warn!("the model worker panicked");
    }

    drop(lock);
    tracing::info!(?exit, "scorer stopped");

    exit
}

/// Replaces a socket left by a scorer that did not exit cleanly; the lock
/// says none is serving it.
fn listen(socket: &Path) -> io::Result<UnixListener> {
    match fs::remove_file(socket) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }

    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;

    Ok(listener)
}

fn worker_stopped(state: &mut State) -> io::Error {
    state.finish(Outcome::Unavailable("the model worker stopped".into()));

    io::Error::other("the model worker stopped")
}

/// The data directory's scorer lock, holding this process's id, unless
/// another scorer keeps it past [`LOCK_WAIT`].
async fn lock(directory: &Path) -> io::Result<Option<File>> {
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("scorer.lock"))?;

    let deadline = Instant::now() + LOCK_WAIT;
    while fs2::FileExt::try_lock_exclusive(&file).is_err() {
        if Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    file.set_len(0)?;
    writeln!(file, "{}", std::process::id())?;

    Ok(Some(file))
}

/// One client: its frames become events and its responses are written in
/// order. The connection ends when the writer does: once the state lets
/// the client go (it hung up, or left its outbox full) and every response
/// is written, or when a write fails or stalls. Either way the state hears
/// that the client is gone, which cancels its jobs.
async fn connection(
    client: ClientId,
    stream: UnixStream,
    mut inbox: mpsc::Receiver<Response>,
    events: mpsc::Sender<Event>,
) {
    let (mut read, mut write) = stream.into_split();
    let gone = events.clone();

    let reader = async move {
        loop {
            let event = match wire::read_frame(&mut read).await {
                Ok(Some(bytes)) => match wire::decode_request(&bytes) {
                    Ok(request) => Event::Request { client, request },
                    Err(rejection) => Event::Refused { client, rejection },
                },
                Ok(None) => break,
                // The rest of the stream cannot be framed: refuse and hang up.
                Err(ReadError::TooLarge(bytes)) => {
                    let rejection = Rejection::FrameTooLarge {
                        bytes,
                        limit: MAX_FRAME_BYTES,
                    };
                    let _ = events.send(Event::Refused { client, rejection }).await;
                    break;
                }
                Err(ReadError::Io(error)) => {
                    tracing::debug!(%error, %client, "scorer connection read failed");
                    break;
                }
            };

            if events.send(event).await.is_err() {
                break;
            }
        }

        let _ = events.send(Event::Disconnected(client)).await;

        // The writer finishes what the state already sent.
        future::pending::<()>().await;
    };

    let writer = async move {
        while let Some(response) = inbox.recv().await {
            let frame = match wire::encode_response(&response) {
                Ok(frame) => frame,
                Err(error) => {
                    tracing::warn!(%error, %client, "scorer response not sent");
                    break;
                }
            };

            match tokio::time::timeout(WRITE_TIMEOUT, write.write_all(&frame)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
    };

    tokio::select! {
        () = reader => {}
        () = writer => {}
    }

    let _ = gone.send(Event::Disconnected(client)).await;
}
