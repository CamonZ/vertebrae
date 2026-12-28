//! The scorer served in process with a fake model, through its socket.

use std::{path::Path, sync::mpsc as sync_mpsc, time::Duration};
use tokio::{io::AsyncWriteExt, net::UnixStream, task::JoinHandle, time::timeout};
use vertebrae_code_scoring::{
    scorer::{self, Client},
    wire::{self, ModelVersion, Priority, Rejection, Request, Response, Units},
    HunkLines, Job, Outcome, Scores, Source,
};
use vertebrae_scorer::{run, Config, Exit};
use vertebrae_syntax::{
    intelligence::{EmbeddedProvider, MemorySnapshot},
    semantic::LineSpan,
};

const LIMIT: Duration = Duration::from_secs(20);

fn fake(job: &Job) -> Outcome {
    Outcome::Scored(Scores {
        gguf_sha256: job.key(),
        heads: Default::default(),
        ui_hidden_probes: vec![],
    })
}

/// A scorer whose model hands each job to the test and answers once the
/// test releases it.
struct Served {
    task: JoinHandle<std::io::Result<Exit>>,
    seen: sync_mpsc::Receiver<Job>,
    release: sync_mpsc::Sender<()>,
}

async fn serve(data_dir: &Path, capacity: usize) -> Served {
    let (seen_tx, seen) = sync_mpsc::channel();
    let (release, released) = sync_mpsc::channel::<()>();

    let mut config = Config::new(data_dir);
    config.idle = Duration::from_secs(1);
    config.capacity = capacity;

    let task = tokio::spawn(run(config, move |units, mut done| {
        for job in units {
            seen_tx.send(job.clone()).unwrap();

            if released.recv().is_err() {
                return;
            }

            done(fake(&job));
        }
    }));

    let socket = scorer::socket_path(data_dir);
    timeout(LIMIT, async {
        while UnixStream::connect(&socket).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the scorer listens");

    Served {
        task,
        seen,
        release,
    }
}

impl Served {
    /// Every client gone, the scorer exits once idle and takes its socket.
    async fn exits(self, data_dir: &Path) {
        drop(self.release);

        let exit = timeout(LIMIT, self.task).await.unwrap().unwrap().unwrap();
        assert_eq!(exit, Exit::Idle);
        assert!(!scorer::socket_path(data_dir).exists());
    }

    fn next_seen(&self) -> Job {
        self.seen.recv_timeout(LIMIT).unwrap()
    }
}

/// A client that must find the scorer listening: it can start nothing.
fn client(data_dir: &Path) -> Client {
    Client::new(data_dir, "/nonexistent/vtb-scorer", Priority::Interactive)
}

async fn send(stream: &mut UnixStream, frame: &[u8]) {
    stream.write_all(frame).await.unwrap();
}

async fn receive(stream: &mut UnixStream) -> Option<Response> {
    let bytes = timeout(LIMIT, wire::read_frame(stream))
        .await
        .unwrap()
        .unwrap()?;

    Some(wire::decode_response(&bytes).unwrap())
}

fn encode(request: &Request) -> Vec<u8> {
    wire::encode_request(request).unwrap()
}

fn submit(job: &str, units: Vec<Job>) -> Vec<u8> {
    encode(&Request::Submit {
        job: job.into(),
        priority: Priority::Background,
        model: ModelVersion::pinned(),
        units: Units::new(units).unwrap(),
    })
}

fn cancel(job: &str) -> Vec<u8> {
    encode(&Request::Cancel { job: job.into() })
}

/// `json` as a frame, for requests the typed encoder will not write.
fn raw(json: &str) -> Vec<u8> {
    let mut frame = (json.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(json.as_bytes());

    frame
}

/// Submits `job` and reports whether the queue took it: a cancel of
/// another job follows it, so its acknowledgement means the submit was
/// handled, refused (only for a full queue here) or not.
async fn accepted(stream: &mut UnixStream, name: &str, job: &Job) -> bool {
    send(stream, &submit(name, vec![job.clone()])).await;
    send(stream, &cancel("probe")).await;

    let accepted = match receive(stream).await {
        Some(Response::Cancelled { job }) if job.as_str() == "probe" => return true,
        Some(Response::Error(Rejection::QueueFull { job, .. })) => {
            assert_eq!(job.as_str(), name);
            false
        }
        other => panic!("unexpected {other:?}"),
    };

    assert_eq!(
        receive(stream).await,
        Some(Response::Cancelled {
            job: "probe".into()
        })
    );

    accepted
}

fn routed_jobs() -> Vec<Job> {
    let rust = "use std::sync::Mutex;\n\nfn run(lock: &Mutex<u32>) -> u32 {\n    *lock.lock().unwrap()\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn runs() {}\n}\n";
    let tests = "import { add } from './math';\ntest('adds', () => expect(add(1, 2)).toBe(3));\n";

    let mut paired = Source::new("src/math.test.ts", tests);
    let snapshot: MemorySnapshot = [
        ("src/math.test.ts", tests),
        (
            "src/math.ts",
            "export const add = (a: number, b: number) => a + b;\n",
        ),
    ]
    .into_iter()
    .collect();
    paired.find_subject(
        || Some(Box::new(snapshot)),
        &EmbeddedProvider::new(),
        &Default::default(),
    );

    let source = Source::new("src/run.rs", rust);
    let span = |start, end| LineSpan { start, end };

    [
        source.file(),
        source.diff("@@ -1 +1 @@\n+use std::sync::Mutex;\n".into()),
        source.function(span(3, 5)),
        source.function(span(10, 10)),
        source.block(span(1, 5)),
        Some(source.hunk(
            "Ticket".into(),
            &[],
            HunkLines {
                old: None,
                new: Some(span(3, 5)),
            },
            "+fn run() {}\n",
        )),
        paired.file(),
    ]
    .into_iter()
    .map(Option::unwrap)
    .collect()
}

/// Oracle: the fake model reads over the socket exactly the jobs routed in
/// process (passes, heads, gate and key), and each caller gets its job's
/// result back.
#[tokio::test(flavor = "multi_thread")]
async fn routed_jobs_reach_the_model_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let jobs = routed_jobs();
    let served = serve(temp.path(), 16).await;
    let client = client(temp.path());

    for job in jobs {
        let scoring = tokio::spawn({
            let (client, job) = (client.clone(), job.clone());
            async move { client.score(job).await }
        });

        let seen = tokio::task::block_in_place(|| served.next_seen());
        assert_eq!(seen, job);
        assert_eq!(seen.key(), job.key());

        served.release.send(()).unwrap();
        assert_eq!(timeout(LIMIT, scoring).await.unwrap().unwrap(), fake(&job));
    }

    served.exits(temp.path()).await;
}

/// An unknown version and an over-limit submit are refused, each as itself,
/// and the connection stays usable; a frame over the size limit is refused
/// and the connection closed.
#[tokio::test(flavor = "multi_thread")]
async fn refused_frames_say_why() {
    let temp = tempfile::tempdir().unwrap();
    let served = serve(temp.path(), 16).await;
    let mut stream = UnixStream::connect(scorer::socket_path(temp.path()))
        .await
        .unwrap();

    send(
        &mut stream,
        &raw(r#"{"version":9,"body":{"type":"cancel","job":"1"}}"#),
    )
    .await;
    assert_eq!(
        receive(&mut stream).await,
        Some(Response::Error(Rejection::UnsupportedVersion {
            found: 9,
            supported: wire::VERSION,
        }))
    );

    // `Units` refuses this many, so the frame is written by hand.
    let one = submit("2", vec![routed_jobs().remove(2)]);
    let json = std::str::from_utf8(&one[4..]).unwrap();
    let start = json.find("\"units\":[").unwrap() + "\"units\":[".len();
    let unit = &json[start..json.len() - "]}}".len()];
    let over = json.replacen(unit, &vec![unit; wire::MAX_UNITS + 1].join(","), 1);
    send(&mut stream, &raw(&over)).await;
    assert_eq!(
        receive(&mut stream).await,
        Some(Response::Error(Rejection::TooManyUnits {
            job: "2".into(),
            units: wire::MAX_UNITS + 1,
            limit: wire::MAX_UNITS,
        }))
    );

    send(&mut stream, &cancel("1")).await;
    assert_eq!(
        receive(&mut stream).await,
        Some(Response::Cancelled { job: "1".into() })
    );

    send(&mut stream, &(wire::MAX_FRAME_BYTES + 1).to_be_bytes()).await;
    assert_eq!(
        receive(&mut stream).await,
        Some(Response::Error(Rejection::FrameTooLarge {
            bytes: wire::MAX_FRAME_BYTES + 1,
            limit: wire::MAX_FRAME_BYTES,
        }))
    );
    assert_eq!(receive(&mut stream).await, None, "the connection closes");

    drop(stream);
    served.exits(temp.path()).await;
}

/// A full queue refuses at once rather than blocking, and a client that
/// disconnects takes its queued work with it: the model never reads it.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_queue_refuses_and_a_disconnect_cancels() {
    let temp = tempfile::tempdir().unwrap();
    let jobs = routed_jobs();
    let served = serve(temp.path(), 2).await;
    let socket = scorer::socket_path(temp.path());

    let mut first = UnixStream::connect(&socket).await.unwrap();
    let mut second = UnixStream::connect(&socket).await.unwrap();

    send(&mut first, &submit("running", vec![jobs[0].clone()])).await;
    assert_eq!(tokio::task::block_in_place(|| served.next_seen()), jobs[0]);
    assert!(accepted(&mut second, "queued", &jobs[1]).await);
    assert!(
        !accepted(&mut first, "over", &jobs[2]).await,
        "a full queue refuses"
    );

    // The second client leaves with its job queued, which frees its place:
    // once the first client's submit fits, the disconnect has cancelled it.
    drop(second);
    timeout(LIMIT, async {
        while !accepted(&mut first, "after", &jobs[3]).await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    served.release.send(()).unwrap();
    assert_eq!(
        receive(&mut first).await,
        Some(Response::Result {
            job: "running".into(),
            unit: 0,
            outcome: fake(&jobs[0]),
        })
    );

    let next = tokio::task::block_in_place(|| served.next_seen());
    assert_eq!(next, jobs[3], "the disconnected client's job never ran");

    served.release.send(()).unwrap();
    assert_eq!(
        receive(&mut first).await,
        Some(Response::Result {
            job: "after".into(),
            unit: 0,
            outcome: fake(&jobs[3]),
        })
    );

    drop(first);
    served.exits(temp.path()).await;
}

/// Two data directories too long for a socket each get a short one of their
/// own, and a client reaches the scorer of its own data directory.
#[tokio::test(flavor = "multi_thread")]
async fn long_data_directories_keep_separate_scorers() {
    let temp = tempfile::tempdir().unwrap();
    let [a, b] = ["a", "b"].map(|name| temp.path().join(name.repeat(120)));
    let sockets = [&a, &b].map(|data_dir| scorer::socket_path(data_dir));
    assert_ne!(sockets[0], sockets[1]);
    assert!(sockets.iter().all(|socket| socket.as_os_str().len() < 104));

    let served = serve(&a, 2).await;
    assert!(scorer::socket_is_trusted(&a));
    assert!(sockets[0].exists());
    assert!(!sockets[1].exists());

    std::fs::create_dir_all(&b).unwrap();
    let job = routed_jobs()[0].clone();
    served.release.send(()).unwrap();
    assert_eq!(client(&a).score(job.clone()).await, fake(&job));
    assert!(matches!(
        client(&b).score(job).await,
        Outcome::Unavailable(_)
    ));

    served.exits(&a).await;
    let _ = std::fs::remove_dir(sockets[0].parent().unwrap());
}

/// A fallback directory others can open is refused, not used.
#[tokio::test]
async fn an_open_fallback_directory_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("c".repeat(120));
    let socket = scorer::socket_path(&data_dir);
    let parent = socket.parent().unwrap();
    std::fs::create_dir_all(parent).unwrap();
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755)).unwrap();

    let refused = run(Config::new(&data_dir), |_, _| {}).await;
    let _ = std::fs::remove_dir(parent);

    assert_eq!(
        refused.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
}
