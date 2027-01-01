use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::Notify;
use vertebrae_core::session::{
    CompletionStatus, EventCorrelation, EventId, EventSink, FileChangeEvent, HarnessEventPayloadV1,
    HarnessEventV1, StreamId, TextEvent, ToolCallEvent, ToolCallId, ToolOutputEvent, ToolStatus,
    TurnOutcome, UpdateSemantics,
};

use super::delta;
use vertebrae_worktree_changes::comparison::{
    load_comparison, ComparisonEndpoint, ComparisonRequest, WorktreeChanges,
};

/// What a view of a checkout loads for uncommitted work.
fn uncommitted(root: &Path) -> Result<WorktreeChanges, git::GitError> {
    load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Head),
            target: ComparisonEndpoint::WorkingTree,
            merge_base: false,
        },
    )
}
use super::recorder::{Phase, Progress};
use super::*;
use crate::annotations::MAX_ANNOTATION_LINE_BYTES;
use crate::harnesses::InteractiveSession;
use crate::worktree_watch::{spawn_worker_on, WorkerConfig};
use crate::{
    CreateLocalChatSessionInput, HarnessCreateSessionInput, LocalChatAnnotation,
    LocalChatEventSink, LocalChatHarness, LocalChatHarnessInfo, LocalChatHarnessKind,
    LocalChatRuntime, LocalChatSessionError, LocalChatSessionManager,
};
use vertebrae_worktree_changes::git::{self, Limits, Snapshot};
use vertebrae_worktree_changes::patch::FileStatus;

const CHAT: &str = "chat-1";
/// Ends a test that hangs; nothing else depends on it.
const WAIT: Duration = Duration::from_secs(20);
/// Longer than any timer of a recorder, on a paused clock.
const AGES: Duration = Duration::from_secs(60 * 60);

impl RecorderGate {
    /// Wait until the recorder's progress is as `reached` wants it.
    async fn until(&self, what: &str, reached: impl Fn(&Progress) -> bool) {
        let mut progress = self.progress.subscribe();
        let waited = tokio::time::timeout(WAIT, progress.wait_for(|now| reached(now))).await;
        assert!(
            waited.is_ok_and(|seen| seen.is_ok()),
            "not {what}: {:?}",
            self.progress.borrow().phase
        );
    }

    /// Wait until every event so far is handled, so that an open window has
    /// its baseline and a finished one its annotation.
    async fn caught_up(&self) {
        self.until("caught up", |now| {
            matches!(now.phase, Phase::Waiting { .. } | Phase::Stopped)
        })
        .await;
    }

    /// As `caught_up`, with the watch registered and the read after it done.
    async fn watching(&self) {
        self.until("watching", |now| {
            now.phase == Phase::Waiting { watching: true }
        })
        .await;
    }

    /// Wait for a phase that a tool which changed something goes through. A
    /// recorder that is done or gives up instead has missed it.
    async fn reached(&self, phase: Phase) {
        self.until("in the awaited phase", |now| {
            now.phase == phase || matches!(now.phase, Phase::Waiting { .. } | Phase::Stopped)
        })
        .await;
    }

    /// Nothing is recorded after this.
    async fn stopped(&self) {
        self.until("stopped", |now| now.phase == Phase::Stopped)
            .await;
    }

    async fn idle(&self, what: &str, holds: impl Fn(&Snapshot) -> bool) {
        self.until(what, |now| now.idle.as_deref().is_some_and(&holds))
            .await;
    }
}

/// Stands in for the system's file notifications, which can be late, merged
/// or missing. What is reported takes the same way to the recorder.
struct Reports {
    root: PathBuf,
    sender: mpsc::Sender<notify::Result<notify::Event>>,
}

impl Reports {
    async fn changed(&self, path: &str) {
        let event = notify::Event::new(notify::EventKind::Any).add_path(self.root.join(path));
        self.sender.send(Ok(event)).await.unwrap();
    }
}

impl RecordingTap {
    fn gate(&self) -> Arc<RecorderGate> {
        self.lock().as_ref().expect("a recorder").gate.clone()
    }

    /// Like `start` on the branch `main`, but told of changes by the test,
    /// once `registered` is done.
    fn start_reported(
        &self,
        worktree: &Path,
        store: LocalChatAnnotationStore,
        config: RecorderConfig,
        registered: impl Future<Output = ()> + Send + 'static,
    ) -> Reports {
        let target = (worktree.to_path_buf(), Some("main".into()));
        let (recorder, events) = self
            .activate(CHAT.into(), target, store, config)
            .expect("a branch");

        let (sender, receiver) = mpsc::channel(256);
        let changed = Arc::new(Notify::new());
        let signal = changed.clone();
        let watching = WorkerConfig {
            root: worktree.to_path_buf(),
            overflow: Default::default(),
            debounce: Duration::from_millis(25),
        };
        spawn_worker_on(
            &tokio::runtime::Handle::current(),
            watching,
            receiver,
            move || signal.notify_one(),
        );
        tokio::spawn(async move {
            let registration = async {
                registered.await;
                Ok(())
            };
            recorder.run_watching(events, &changed, registration).await;
            recorder.gate.enter(Phase::Stopped);
        });

        Reports {
            root: worktree.to_path_buf(),
            sender,
        }
    }
}

fn isolated_git() -> Command {
    let mut command = Command::new("git");
    for variable in [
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
    ] {
        command.env_remove(variable);
    }
    command
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = isolated_git();
    command.arg("-C").arg(dir).args(args);
    let output = command.output().expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn numbered(lines: usize) -> String {
    (1..=lines).map(|line| format!("line {line}\n")).collect()
}

/// A repository with a few committed files, canonicalized.
fn repo() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().canonicalize().unwrap();
    git(&path, &["init", "-q", "-b", "main"]);
    git(&path, &["config", "user.email", "test@example.com"]);
    git(&path, &["config", "user.name", "Test"]);
    git(&path, &["config", "commit.gpgsign", "false"]);
    write(&path, "edit.txt", numbered(10));
    write(&path, "remove.txt", "gone\n");
    write(&path, "move.txt", "moving content\nsecond line\n");
    write(&path, ".gitignore", "ignored/\n*.log\n");
    git(&path, &["add", "-A"]);
    git(&path, &["commit", "-q", "-m", "init"]);
    (dir, path)
}

fn write(root: &Path, path: &str, content: impl AsRef<[u8]>) {
    let full = root.join(path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(full, content).unwrap();
}

fn fast_config() -> RecorderConfig {
    RecorderConfig {
        settle_delay: Duration::from_millis(20),
        settle_interval: Duration::from_millis(20),
        settle_timeout: Duration::from_millis(500),
        channel_capacity: 512,
        limits: Limits::default(),
    }
}

fn store() -> (TempDir, LocalChatAnnotationStore) {
    let dir = TempDir::new().unwrap();
    let store = LocalChatAnnotationStore::new(
        Ok(dir.path().to_path_buf()),
        LocalChatEventSink::inert_for_tests(),
    );
    (dir, store)
}

fn event(
    backend: &str,
    sequence: u64,
    child: bool,
    parent: Option<&str>,
    payload: HarnessEventPayloadV1,
) -> HarnessEventV1 {
    let stream = if child {
        format!("local-chat:{backend}:thread:child")
    } else {
        format!("local-chat:{backend}")
    };
    HarnessEventV1 {
        event_id: EventId::new(format!("event-{sequence}")),
        stream_id: StreamId::new(stream),
        sequence,
        correlation: EventCorrelation {
            parent_tool_call_id: parent.map(ToolCallId::new),
            ..EventCorrelation::default()
        },
        timestamp: chrono::Utc::now(),
        semantics: UpdateSemantics::Snapshot,
        provider_sequence: None,
        payload,
    }
}

fn tool_call(id: &str, name: &str) -> HarnessEventPayloadV1 {
    HarnessEventPayloadV1::ToolCall(ToolCallEvent {
        summary: None,
        tool_call_id: ToolCallId::new(id),
        name: name.into(),
        input: json!({}),
        status: ToolStatus::Started,
    })
}

fn tool_output(id: &str) -> HarnessEventPayloadV1 {
    HarnessEventPayloadV1::ToolOutput(ToolOutputEvent {
        tool_call_id: ToolCallId::new(id),
        output: json!("ok"),
        status: ToolStatus::Completed,
        content_semantics: UpdateSemantics::Snapshot,
    })
}

fn file_change(id: &str, status: ToolStatus) -> HarnessEventPayloadV1 {
    HarnessEventPayloadV1::FileChange(FileChangeEvent {
        tool_call_id: Some(ToolCallId::new(id)),
        changes: Vec::new(),
        status,
    })
}

fn turn_finished() -> HarnessEventPayloadV1 {
    HarnessEventPayloadV1::TurnFinished(TurnOutcome {
        status: CompletionStatus::Completed,
        result_text: None,
        structured_output: None,
        usage: None,
        metrics: Default::default(),
        error: None,
    })
}

/// One runtime's projection feeding a recorder, the way a live Claude or
/// Codex session does.
struct Session {
    backend: String,
    interactive: Arc<InteractiveSession>,
    captured: Arc<std::sync::Mutex<Vec<crate::LocalChatEvent>>>,
    sequence: AtomicU64,
    store: LocalChatAnnotationStore,
    chat: String,
    tap: RecordingTap,
}

impl Session {
    fn new(backend: &str, chat: &str, tap: RecordingTap, store: LocalChatAnnotationStore) -> Self {
        let (event_sink, captured) = LocalChatEventSink::capturing_for_tests();
        let runtime = LocalChatRuntime::for_tests(event_sink, tap.clone());
        Self {
            backend: backend.into(),
            interactive: InteractiveSession::for_tests(&runtime, backend),
            captured,
            sequence: AtomicU64::new(0),
            store,
            chat: chat.into(),
            tap,
        }
    }

    /// A chat whose recorder is told of changes by the test.
    fn reported(
        worktree: &Path,
        store: LocalChatAnnotationStore,
        config: RecorderConfig,
    ) -> (Self, Reports) {
        let tap = RecordingTap::default();
        let reports = tap.start_reported(worktree, store.clone(), config, async {});
        (Self::new("backend-1", CHAT, tap, store), reports)
    }

    fn recording(worktree: &Path, store: LocalChatAnnotationStore, config: RecorderConfig) -> Self {
        let (session, _) = Self::reported(worktree, store, config);
        session
    }

    /// A chat whose recorder is told of changes by the system.
    fn native(worktree: &Path, store: LocalChatAnnotationStore) -> Self {
        let tap = RecordingTap::default();
        let target = (worktree.to_path_buf(), git::branch(worktree).unwrap());
        tap.start(CHAT.into(), target, store.clone(), fast_config());
        Self::new("backend-1", CHAT, tap, store)
    }

    async fn root(&self, payload: HarnessEventPayloadV1) {
        self.emit(false, None, payload).await;
    }

    async fn child(&self, parent: Option<&str>, payload: HarnessEventPayloadV1) {
        self.emit(true, parent, payload).await;
    }

    async fn emit(&self, child: bool, parent: Option<&str>, payload: HarnessEventPayloadV1) {
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        self.interactive
            .events
            .emit(event(&self.backend, sequence, child, parent, payload))
            .await
            .expect("chat events keep flowing");
    }

    /// Wait until the recorder, if there is one, handled every event so far.
    async fn caught_up(&self) {
        let gate = self.tap.lock().as_ref().map(|active| active.gate.clone());
        if let Some(gate) = gate {
            gate.caught_up().await;
        }
    }

    /// A root tool call that runs `work` between its call and its output.
    async fn tool(&self, id: &str, work: impl FnOnce()) {
        self.root(tool_call(id, "Bash")).await;
        self.caught_up().await;
        work();
        self.root(tool_output(id)).await;
    }

    /// A root tool call whose provider runs `work` the instant the call is
    /// announced, before the recorder can snapshot anything.
    async fn racing_tool(&self, id: &str, work: impl FnOnce()) {
        self.root(tool_call(id, "Edit")).await;
        work();
        self.caught_up().await;
        self.root(tool_output(id)).await;
    }

    fn annotations(&self) -> BTreeMap<String, LocalChatAnnotation> {
        self.store
            .load(&self.chat)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.kind == "worktree_delta")
            .map(|annotation| (annotation.tool_id.clone(), annotation))
            .collect()
    }

    async fn annotation(&self, tool_id: &str) -> Value {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            if let Some(annotation) = self.annotations().remove(tool_id) {
                assert_eq!(annotation.kind, "worktree_delta");
                assert_eq!(annotation.session_id, self.chat);
                return annotation.payload;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no annotation for {tool_id}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// A tool whose annotation proves every earlier event was processed.
    async fn sentinel(&self, worktree: &Path, name: &str) {
        self.tool(name, || write(worktree, &format!("{name}.sentinel"), name))
            .await;
        self.annotation(name).await;
    }

    fn assert_none(&self, tool_id: &str) {
        assert!(
            !self.annotations().contains_key(tool_id),
            "unexpected annotation for {tool_id}"
        );
    }
}

fn files(payload: &Value) -> Vec<Value> {
    payload["files"].as_array().unwrap().clone()
}

fn paths(payload: &Value) -> Vec<String> {
    files(payload)
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn shell_tool_records_modify_add_delete_and_plain_mv_as_an_applicable_patch() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());
    let head = git(&worktree, &["rev-parse", "HEAD"]);

    session
        .tool("toolu_1", || {
            write(
                &worktree,
                "edit.txt",
                numbered(10).replace("line 5\n", "line five\n"),
            );
            write(&worktree, "new.txt", "fresh\n");
            std::fs::remove_file(worktree.join("remove.txt")).unwrap();
            std::fs::rename(worktree.join("move.txt"), worktree.join("moved.txt")).unwrap();
        })
        .await;
    let payload = session.annotation("toolu_1").await;

    assert_eq!(
        payload["files"],
        json!([
            {"path": "edit.txt", "status": "modified"},
            {"path": "moved.txt", "old_path": "move.txt", "status": "renamed"},
            {"path": "new.txt", "status": "added"},
            {"path": "remove.txt", "status": "deleted"},
        ])
    );
    assert_eq!(payload["worktree"], json!(worktree.to_string_lossy()));
    assert_eq!(payload["base_head"], json!(head));
    assert_eq!(payload["head_changed"], json!(false));
    assert_eq!(payload["aggregate"], json!(false));
    assert_eq!(payload["overlapping"], json!(false));

    // The patch applies to the base commit and reproduces the worktree.
    let clone = TempDir::new().unwrap();
    git(
        clone.path(),
        &["clone", "-q", &worktree.to_string_lossy(), "."],
    );
    let patch_file = clone.path().join("delta.patch");
    std::fs::write(&patch_file, payload["patch"].as_str().unwrap()).unwrap();
    git(clone.path(), &["apply", "delta.patch"]);
    for path in ["edit.txt", "moved.txt", "new.txt"] {
        assert_eq!(
            std::fs::read(clone.path().join(path)).unwrap(),
            std::fs::read(worktree.join(path)).unwrap(),
            "{path}"
        );
    }
    assert!(!clone.path().join("remove.txt").exists());
    assert!(!clone.path().join("move.txt").exists());
}

#[tokio::test]
async fn later_tools_record_only_their_increment_reverts_and_no_ops() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());
    let first = numbered(10).replace("line 2\n", "line two\n");
    let second = first.replace("line 9\n", "line nine\n");

    session
        .tool("toolu_1", || write(&worktree, "edit.txt", &first))
        .await;
    session.annotation("toolu_1").await;
    session
        .tool("toolu_2", || write(&worktree, "edit.txt", &second))
        .await;
    let increment = session.annotation("toolu_2").await;
    session
        .tool("toolu_3", || write(&worktree, "edit.txt", numbered(10)))
        .await;
    let revert = session.annotation("toolu_3").await;
    session.tool("toolu_4", || {}).await;
    session.sentinel(&worktree, "sentinel").await;

    let increment = increment["patch"].as_str().unwrap();
    assert!(increment.contains("-line 9\n+line nine\n"));
    assert!(!increment.contains("line two"));
    let revert = revert["patch"].as_str().unwrap();
    assert!(revert.contains("-line two\n+line 2\n"));
    assert!(revert.contains("-line nine\n+line 9\n"));
    session.assert_none("toolu_4");
}

/// On a paused clock any timer of the recorder would have fired during
/// [`AGES`], and the clock stands still while Git reads.
#[tokio::test(start_paused = true)]
async fn idle_checkpoints_follow_filesystem_events_without_periodic_git_reads() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let (session, reports) = Session::reported(&worktree, store, fast_config());
    let gate = session.tap.gate();
    let count = || gate.progress.borrow().checkpoints;

    gate.watching().await;
    // The initial baseline, and the read once the watch is registered.
    assert_eq!(count(), 2);
    tokio::time::sleep(AGES).await;
    assert_eq!(count(), 2);

    for ignored in ["ignored/cache.bin", "noise.log"] {
        write(&worktree, ignored, "ignored");
        reports.changed(ignored).await;
    }
    tokio::time::sleep(AGES).await;
    assert_eq!(count(), 2);

    write(&worktree, "external.txt", "outside a tool");
    reports.changed("external.txt").await;
    gate.idle("aware of the edit", |idle| {
        idle.files.contains_key("external.txt")
    })
    .await;
    tokio::time::sleep(AGES).await;
    assert_eq!(count(), 3);

    session.tap.stop();
    gate.stopped().await;
    write(&worktree, "after-stop.txt", "outside the retired runtime");
    reports.changed("after-stop.txt").await;
    tokio::time::sleep(AGES).await;
    assert_eq!(count(), 3);
}

/// The system can report an edit late or never, so the file is edited until
/// the recorder notices.
#[tokio::test]
async fn an_idle_edit_on_disk_reaches_the_recorder() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::native(&worktree, store);
    let gate = session.tap.gate();
    gate.watching().await;

    let editing = async {
        let mut edits = tokio::time::interval(Duration::from_millis(250));
        let mut count = 0;
        loop {
            edits.tick().await;
            write(&worktree, "edit.txt", format!("edit {count}\n"));
            count += 1;
        }
    };
    let noticed = gate.idle("aware of an edit on disk", |idle| {
        matches!(idle.files.get("edit.txt"),
            Some(git::Side::Content { bytes, .. }) if bytes.starts_with(b"edit "))
    });
    tokio::select! {
        () = noticed => {}
        () = editing => {}
    }

    session.tap.stop();
    gate.stopped().await;
}

/// Registering the watch can take longer than a tool. Edits made before it is
/// done are seen once it is.
#[tokio::test]
async fn tools_that_run_while_the_watch_is_registered_are_attributed() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let tap = RecordingTap::default();
    let (registered, registration) = tokio::sync::oneshot::channel::<()>();
    let _reports = tap.start_reported(&worktree, store.clone(), fast_config(), async {
        registration.await.unwrap();
    });
    let gate = tap.gate();
    let session = Session::new("backend-1", CHAT, tap, store);

    let unwatched = |now: &Progress| now.phase == Phase::Waiting { watching: false };
    gate.until("waiting for the watch", unwatched).await;
    session.root(tool_call("early", "Edit")).await;
    write(&worktree, "early.txt", "early\n");
    gate.until("waiting for the watch", unwatched).await;
    session.root(tool_output("early")).await;
    assert_eq!(paths(&session.annotation("early").await), ["early.txt"]);

    gate.until("waiting for the watch", unwatched).await;
    write(&worktree, "by-hand.txt", "unreported\n");
    registered.send(()).unwrap();
    gate.watching().await;
    session
        .tool("later", || write(&worktree, "later.txt", "later\n"))
        .await;
    assert_eq!(paths(&session.annotation("later").await), ["later.txt"]);
}

#[tokio::test]
async fn existing_changes_idle_edits_and_ignored_files_are_never_attributed() {
    let (_repo, worktree) = repo();
    write(&worktree, "edit.txt", "dirty before recording\n");
    write(&worktree, "untracked.txt", "already here\n");
    let (_annotations, store) = store();
    let (session, reports) = Session::reported(&worktree, store, fast_config());

    session
        .tool("toolu_1", || {
            write(&worktree, "a.txt", "a\n");
            write(&worktree, "ignored/cache.bin", "x");
            write(&worktree, "debug.log", "noise\n");
        })
        .await;
    let first = session.annotation("toolu_1").await;

    // Between tool windows nothing is attributed.
    write(&worktree, "idle.txt", "idle edit\n");
    write(&worktree, "edit.txt", "edited while idle\n");
    reports.changed("idle.txt").await;
    reports.changed("edit.txt").await;
    let gate = session.tap.gate();
    gate.idle("aware of both edits", |idle| {
        idle.files.contains_key("idle.txt")
            && matches!(idle.files.get("edit.txt"),
                Some(git::Side::Content { bytes, .. }) if bytes.as_ref() == b"edited while idle\n")
    })
    .await;
    session
        .tool("toolu_2", || write(&worktree, "b.txt", "b\n"))
        .await;
    let second = session.annotation("toolu_2").await;

    assert_eq!(paths(&first), ["a.txt"]);
    assert_eq!(paths(&second), ["b.txt"]);
}

#[tokio::test]
async fn a_committing_tool_still_records_its_files_with_head_changed() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());
    let base = git(&worktree, &["rev-parse", "HEAD"]);

    session
        .tool("toolu_commit", || {
            write(
                &worktree,
                "edit.txt",
                numbered(10).replace("line 1\n", "line one\n"),
            );
            write(&worktree, "committed.txt", "new\n");
            git(&worktree, &["add", "-A"]);
            git(&worktree, &["commit", "-q", "-m", "tool commit"]);
        })
        .await;
    let payload = session.annotation("toolu_commit").await;

    assert_eq!(payload["head_changed"], json!(true));
    assert_eq!(payload["base_head"], json!(base));
    assert_eq!(paths(&payload), ["committed.txt", "edit.txt"]);
    assert!(payload["patch"]
        .as_str()
        .unwrap()
        .contains("-line 1\n+line one\n"));
}

#[tokio::test]
async fn binary_oversized_uncached_and_over_limit_files_become_markers() {
    let (_repo, worktree) = repo();
    write(&worktree, "cached.txt", "first dirty\n");
    write(&worktree, "uncached.txt", "second dirty\n");
    let (_annotations, store) = store();
    let mut config = fast_config();
    config.limits.cache_paths = 1;
    config.limits.patch_bytes = 300;
    let session = Session::recording(&worktree, store, config);

    session
        .tool("toolu_1", || {
            write(&worktree, "blob.bin", b"\x00\x01binary");
            write(&worktree, "huge.txt", "x".repeat(1024 * 1024 + 1));
            write(&worktree, "uncached.txt", "second dirty, changed\n");
            write(&worktree, "a-small.txt", "small\n");
            write(&worktree, "z-big.txt", "y\n".repeat(400));
        })
        .await;
    let payload = session.annotation("toolu_1").await;

    assert_eq!(
        payload["files"],
        json!([
            {"path": "a-small.txt", "status": "added"},
            {"path": "blob.bin", "status": "added", "marker": {"reason": "binary"}},
            {"path": "huge.txt", "status": "added", "marker": {"reason": "too_large"}},
            {"path": "uncached.txt", "status": "modified", "marker": {"reason": "baseline_unavailable"}},
            {"path": "z-big.txt", "status": "added", "marker": {"reason": "patch_limit"}},
        ])
    );
    let patch = payload["patch"].as_str().unwrap();
    assert!(patch.len() <= 300);
    assert!(patch.contains("+small\n"));
    let line = serde_json::to_vec(&session.annotations()["toolu_1"]).unwrap();
    assert!(line.len() < MAX_ANNOTATION_LINE_BYTES);
}

#[tokio::test]
async fn claude_message_with_two_tool_calls_attributes_each_change_with_overlap() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());

    session.root(tool_call("toolu_a", "Bash")).await;
    session.root(tool_call("toolu_b", "Edit")).await;
    session.caught_up().await;
    write(&worktree, "a.txt", "a\n");
    session.root(tool_output("toolu_a")).await;
    session.annotation("toolu_a").await;
    write(&worktree, "b.txt", "b\n");
    session.root(tool_output("toolu_b")).await;

    let a = session.annotation("toolu_a").await;
    let b = session.annotation("toolu_b").await;
    assert_eq!(paths(&a), ["a.txt"]);
    assert_eq!(paths(&b), ["b.txt"]);
    assert_eq!(a["overlapping"], json!(true));
    assert_eq!(b["overlapping"], json!(true));
}

#[tokio::test]
async fn spawn_tool_aggregates_subagent_changes_and_child_tools_get_nothing() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());

    session.root(tool_call("toolu_agent", "Agent")).await;
    session
        .child(Some("toolu_agent"), tool_call("toolu_child", "Write"))
        .await;
    session.caught_up().await;
    write(&worktree, "from-subagent.txt", "child\n");
    session
        .child(Some("toolu_agent"), tool_output("toolu_child"))
        .await;
    session
        .child(
            Some("toolu_agent"),
            HarnessEventPayloadV1::Text(TextEvent {
                text: "done".into(),
                completion_status: None,
            }),
        )
        .await;
    session.root(tool_output("toolu_agent")).await;
    let agent = session.annotation("toolu_agent").await;
    session.sentinel(&worktree, "sentinel").await;

    assert_eq!(agent["aggregate"], json!(true));
    assert_eq!(paths(&agent), ["from-subagent.txt"]);
    session.assert_none("toolu_child");
    assert_eq!(session.annotations().len(), 2);
}

#[tokio::test]
async fn codex_command_and_file_change_items_record_under_their_item_ids() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());
    let command = "exec-6f1c1c84-0d3e-4e83-9c43-6df1f3a1d1a1";
    let edit = "exec-0b5c2a51-7a35-4c0e-8d0f-3f8e1f2a9b77";

    session
        .tool(command, || write(&worktree, "command.txt", "ran\n"))
        .await;
    session.root(file_change(edit, ToolStatus::Started)).await;
    session.caught_up().await;
    write(&worktree, "patched.txt", "applied\n");
    session.root(file_change(edit, ToolStatus::Completed)).await;

    assert_eq!(paths(&session.annotation(command).await), ["command.txt"]);
    assert_eq!(paths(&session.annotation(edit).await), ["patched.txt"]);
}

#[tokio::test]
async fn windows_open_at_turn_end_are_dropped() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());

    session.root(tool_call("toolu_open", "Bash")).await;
    session.caught_up().await;
    write(&worktree, "interrupted.txt", "partial\n");
    session.root(turn_finished()).await;
    session.root(tool_output("toolu_open")).await;
    session.sentinel(&worktree, "sentinel").await;

    session.assert_none("toolu_open");
}

fn tree_state(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, u32)> {
    fn walk(root: &Path, path: &Path, out: &mut BTreeMap<PathBuf, (Vec<u8>, u32)>) {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path).unwrap();

            if metadata.is_dir() {
                walk(root, &path, out);
            } else {
                #[cfg(unix)]
                let mode = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode()
                };
                #[cfg(not(unix))]
                let mode = u32::from(metadata.permissions().readonly());

                let mut bytes = if metadata.is_symlink() {
                    std::fs::read_link(&path)
                        .unwrap()
                        .as_os_str()
                        .as_encoded_bytes()
                        .to_vec()
                } else {
                    std::fs::read(&path).unwrap()
                };

                let relative = path.strip_prefix(root).unwrap();
                if relative.starts_with(".git")
                    && path.file_name().is_some_and(|name| name == "index")
                {
                    bytes.extend_from_slice(
                        format!("{:?}", metadata.modified().unwrap()).as_bytes(),
                    );
                }

                out.insert(relative.to_owned(), (bytes, mode));
            }
        }
    }

    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    files
}

#[tokio::test]
async fn tools_and_changes_never_write_the_index_refs_objects_or_worktree_after_baseline_retention()
{
    let (_repo, root) = repo();
    let linked_dir = TempDir::new().unwrap();
    let linked = linked_dir.path().canonicalize().unwrap().join("linked");
    git(
        &root,
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
    );

    let long_ago = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);

    for worktree in [&root, &linked] {
        // Make index stat data stale so a refreshing status would rewrite it.
        std::fs::File::options()
            .write(true)
            .open(worktree.join("edit.txt"))
            .unwrap()
            .set_modified(long_ago)
            .unwrap();

        let (_annotations, store) = store();
        let session = Session::native(worktree, store);
        // Association setup intentionally retains a base commit with an
        // app-owned ref. Tool recording and Changes remain read-only after it.
        session.caught_up().await;
        let saved = session.store.load(CHAT).unwrap();
        assert!(saved.iter().any(|entry| entry.kind == "worktree_history"));
        let mut expected_root = tree_state(&root);
        let mut expected_linked = tree_state(&linked);

        session
            .tool("toolu_1", || {
                write(worktree, "edit.txt", "rewritten\n");
                write(worktree, "new/nested.txt", "nested\n");
                std::fs::remove_file(worktree.join("remove.txt")).unwrap();
            })
            .await;
        session.annotation("toolu_1").await;
        session
            .tool("toolu_2", || write(worktree, "edit.txt", numbered(10)))
            .await;
        session.annotation("toolu_2").await;

        // An open view shares the observer and must also stay read-only.
        uncommitted(worktree).unwrap();

        let expected = if worktree == &root {
            &mut expected_root
        } else {
            &mut expected_linked
        };
        let (bytes, mode) = expected.get_mut(Path::new("edit.txt")).unwrap();
        *bytes = numbered(10).into_bytes();
        let mode = *mode;
        expected.insert("new/nested.txt".into(), (b"nested\n".to_vec(), mode));
        expected.remove(Path::new("remove.txt"));

        assert_eq!(tree_state(&root), expected_root);
        assert_eq!(tree_state(&linked), expected_linked);

        // A status that refreshes the index would have been noticed.
        git(worktree, &["status"]);
        assert_ne!(
            (tree_state(&root), tree_state(&linked)),
            (expected_root, expected_linked)
        );
    }
}

#[tokio::test]
async fn missing_non_git_or_removed_worktrees_yield_nothing_and_chat_continues() {
    let (_annotations, store) = store();
    let plain = TempDir::new().unwrap();
    let session = Session::recording(plain.path(), store.clone(), fast_config());
    session
        .tool("toolu_plain", || write(plain.path(), "a.txt", "a\n"))
        .await;

    let (repo_dir, worktree) = repo();
    let removed = Session::recording(&worktree, store.clone(), fast_config());
    removed.root(tool_call("toolu_removed", "Bash")).await;
    removed.caught_up().await;
    drop(repo_dir);
    removed.root(tool_output("toolu_removed")).await;

    let (_other, live) = repo();
    let healthy = Session::recording(&live, store, fast_config());
    healthy.sentinel(&live, "sentinel").await;
    session.caught_up().await;
    removed.caught_up().await;

    session.assert_none("toolu_plain");
    removed.assert_none("toolu_removed");
    assert!(!session.captured.lock().unwrap().is_empty());
    assert!(!removed.captured.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn unreadable_files_are_marked_and_later_tools_record_normally() {
    use std::os::unix::fs::PermissionsExt;
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let (session, reports) = Session::reported(&worktree, store, fast_config());

    session
        .tool("toolu_1", || {
            write(&worktree, "secret.txt", "hidden\n");
            std::fs::set_permissions(
                worktree.join("secret.txt"),
                std::fs::Permissions::from_mode(0o000),
            )
            .unwrap();
        })
        .await;
    let payload = session.annotation("toolu_1").await;
    std::fs::set_permissions(
        worktree.join("secret.txt"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    reports.changed("secret.txt").await;
    let gate = session.tap.gate();
    gate.idle("aware of the permission change", |idle| {
        matches!(
            idle.files.get("secret.txt"),
            Some(git::Side::Content { .. })
        )
    })
    .await;
    session
        .tool("toolu_2", || write(&worktree, "later.txt", "ok\n"))
        .await;

    assert_eq!(
        payload["files"],
        json!([{"path": "secret.txt", "status": "added", "marker": {"reason": "unreadable"}}])
    );
    assert_eq!(paths(&session.annotation("toolu_2").await), ["later.txt"]);
}

#[tokio::test]
async fn a_full_channel_drops_the_backlog_and_later_tools_record() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let mut config = fast_config();
    config.channel_capacity = 1;
    let session = Session::recording(&worktree, store, config);
    let gate = session.tap.gate();

    session.root(tool_call("toolu_1", "Bash")).await;
    gate.caught_up().await;
    write(&worktree, "one.txt", "1\n");
    session.root(tool_output("toolu_1")).await;
    gate.reached(Phase::Settling).await;

    // The recorder shares this thread, so it cannot make room meanwhile.
    session.root(tool_call("toolu_2", "Bash")).await;
    write(&worktree, "two.txt", "2\n");
    session.root(tool_output("toolu_2")).await;
    session.root(tool_call("toolu_3", "Bash")).await;
    assert!(gate.overflowed(), "the channel was never full");

    assert_eq!(paths(&session.annotation("toolu_1").await), ["one.txt"]);
    gate.caught_up().await;
    assert!(!gate.overflowed());
    session
        .tool("toolu_4", || write(&worktree, "four.txt", "4\n"))
        .await;

    assert_eq!(paths(&session.annotation("toolu_4").await), ["four.txt"]);
    session.assert_none("toolu_2");
    session.assert_none("toolu_3");
}

#[tokio::test]
async fn append_failures_are_logged_and_recording_continues() {
    let (_repo, worktree) = repo();
    let annotations = TempDir::new().unwrap();
    let blocked = annotations.path().join("store");
    std::fs::write(&blocked, "not a directory").unwrap();
    let store =
        LocalChatAnnotationStore::new(Ok(blocked.clone()), LocalChatEventSink::inert_for_tests());
    let session = Session::recording(&worktree, store, fast_config());

    session
        .tool("toolu_1", || write(&worktree, "one.txt", "1\n"))
        .await;
    session.caught_up().await;
    std::fs::remove_file(&blocked).unwrap();
    session
        .tool("toolu_2", || write(&worktree, "two.txt", "2\n"))
        .await;

    assert_eq!(paths(&session.annotation("toolu_2").await), ["two.txt"]);
    session.assert_none("toolu_1");
}

#[tokio::test]
async fn stopping_discards_open_windows_and_late_results() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());
    let gate = session.tap.gate();

    session
        .tool("toolu_late", || write(&worktree, "late.txt", "late\n"))
        .await;
    gate.reached(Phase::Settling).await;
    session.tap.stop();
    session
        .tool("toolu_after", || write(&worktree, "after.txt", "after\n"))
        .await;
    gate.stopped().await;

    assert!(session.annotations().is_empty());
    assert_eq!(session.tap.worktree(), None);
}

/// Whether its tool is open, settling or done, a replaced recorder adds
/// nothing once it is replaced.
#[tokio::test]
async fn a_replaced_recorder_ends_wherever_it_was() {
    for moment in ["open", "settling", "recorded"] {
        let (_repo, worktree) = repo();
        let (_annotations, store) = store();
        let session = Session::recording(&worktree, store.clone(), fast_config());
        let replaced = session.tap.gate();

        session.root(tool_call("toolu_1", "Bash")).await;
        replaced.caught_up().await;
        write(&worktree, "one.txt", "1\n");
        if moment != "open" {
            session.root(tool_output("toolu_1")).await;
            replaced.reached(Phase::Settling).await;
        }
        if moment == "recorded" {
            session.annotation("toolu_1").await;
        }

        let target = (worktree.clone(), Some("main".into()));
        session.tap.start(CHAT.into(), target, store, fast_config());
        session.root(tool_output("toolu_1")).await;
        replaced.stopped().await;
        session.sentinel(&worktree, "sentinel").await;

        let recorded = session.annotations().contains_key("toolu_1");
        assert_eq!(recorded, moment == "recorded", "{moment}");
        assert_eq!(
            paths(&session.annotation("sentinel").await),
            ["sentinel.sentinel"],
            "{moment}"
        );
    }
}

struct IdleHarness;

#[async_trait]
impl LocalChatHarness for IdleHarness {
    fn kind(&self) -> LocalChatHarnessKind {
        LocalChatHarnessKind::Claude
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: LocalChatHarnessKind::Claude,
            label: "Claude".into(),
            available: true,
            unavailable_reason: None,
            default_model_id: None,
            models: Vec::new(),
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            speed_tiers: Vec::new(),
            permission_modes: None,
            personality_options: None,
            supports_resume: true,
        }
    }

    async fn create_session(
        &self,
        _input: HarnessCreateSessionInput,
        _runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn send_message(
        &self,
        _: &str,
        _: &str,
        _: crate::LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn close_session(&self, _: &str) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn interrupt_turn(&self, _: &str, _: Option<&str>) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn has_session(&self, _: &str) -> bool {
        true
    }
}

fn manager(store: &LocalChatAnnotationStore) -> LocalChatSessionManager {
    LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(IdleHarness)])
        .with_annotation_store(store.clone())
        .with_recorder_config_for_tests(fast_config())
}

fn input(
    backend: &str,
    chat: &str,
    project: &Path,
    worktree: Option<&Path>,
) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        discussion: false,
        harness: LocalChatHarnessKind::Claude,
        backend_session_id: backend.into(),
        chat_session_id: chat.into(),
        project_id: None,
        recording_worktree: worktree.map(|path| path.to_string_lossy().into_owned()),
        recording_branch: worktree.and_then(|path| git::branch(path).unwrap()),
        working_dir: Some(project.to_string_lossy().into_owned()),
        initial_prompt: None,
        provider_resume_id: None,
        model_id: None,
        reasoning_effort: None,
        speed_tier: None,
        permission_mode: None,
        personality: None,
        provider_id: None,
        gate: None,
        review: None,
        edit: false,
    }
}

/// Start a runtime through the manager and return its projection.
async fn start(
    manager: &LocalChatSessionManager,
    store: &LocalChatAnnotationStore,
    input: CreateLocalChatSessionInput,
) -> Session {
    let runtime = LocalChatRuntime::inert_for_tests();
    let tap = runtime.recording();
    let (backend, chat) = (
        input.backend_session_id.clone(),
        input.chat_session_id.clone(),
    );
    manager
        .create_session_with_runtime(input, runtime)
        .await
        .unwrap();
    Session::new(&backend, &chat, tap, store.clone())
}

#[tokio::test]
async fn concurrent_sessions_record_their_own_worktrees_under_their_chat_ids() {
    let (_repo, project) = repo();
    let linked_dir = TempDir::new().unwrap();
    let linked = linked_dir.path().canonicalize().unwrap().join("linked");
    git(
        &project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            &linked.to_string_lossy(),
        ],
    );
    let (_annotations, store) = store();
    let manager = manager(&store);

    let main = start(
        &manager,
        &store,
        input("local-chat-a-1", "chat-a", &project, Some(&project)),
    )
    .await;
    let side = start(
        &manager,
        &store,
        input("local-chat-b-1", "chat-b", &project, Some(&linked)),
    )
    .await;
    main.tool("toolu_main", || write(&project, "main.txt", "main\n"))
        .await;
    side.tool("toolu_side", || write(&linked, "side.txt", "side\n"))
        .await;
    let main_payload = main.annotation("toolu_main").await;
    let side_payload = side.annotation("toolu_side").await;

    // A restarted runtime of chat-b keeps recording under chat-b.
    manager.close_session("local-chat-b-1").await.unwrap();
    let restarted = start(
        &manager,
        &store,
        input("local-chat-b-2", "chat-b", &project, Some(&linked)),
    )
    .await;
    restarted
        .tool("toolu_again", || write(&linked, "again.txt", "again\n"))
        .await;
    let again = restarted.annotation("toolu_again").await;

    assert_eq!(paths(&main_payload), ["main.txt"]);
    assert_eq!(main_payload["worktree"], json!(project.to_string_lossy()));
    assert_eq!(paths(&side_payload), ["side.txt"]);
    assert_eq!(side_payload["worktree"], json!(linked.to_string_lossy()));
    assert_eq!(paths(&again), ["again.txt"]);
    assert_eq!(
        main.annotations().keys().collect::<Vec<_>>(),
        ["toolu_main"]
    );
    assert_eq!(
        restarted.annotations().keys().collect::<Vec<_>>(),
        ["toolu_again", "toolu_side"]
    );
}

#[tokio::test]
async fn recording_target_contract_validates_switches_and_clears() {
    let (_repo, project) = repo();
    let (_elsewhere, foreign) = repo();
    let (_annotations, store) = store();
    let manager = manager(&store);
    let session = start(&manager, &store, input("backend-1", CHAT, &project, None)).await;

    // No target: nothing is recorded.
    session
        .tool("toolu_off", || write(&project, "off.txt", "off\n"))
        .await;
    let foreign_error = manager
        .set_recording_worktree(
            "backend-1",
            Some(foreign.to_string_lossy().into_owned()),
            Some("main".into()),
        )
        .await
        .unwrap_err();
    let unknown_error = manager
        .set_recording_worktree(
            "missing",
            Some(project.to_string_lossy().into_owned()),
            Some("main".into()),
        )
        .await
        .unwrap_err();
    manager
        .set_recording_worktree(
            "backend-1",
            Some(project.to_string_lossy().into_owned()),
            Some("main".into()),
        )
        .await
        .unwrap();
    session
        .tool("toolu_on", || write(&project, "on.txt", "on\n"))
        .await;
    session.annotation("toolu_on").await;

    // Changing the target drops the open window.
    session.root(tool_call("toolu_switched", "Bash")).await;
    session.caught_up().await;
    write(&project, "switched.txt", "switched\n");
    let switched = session.tap.gate();
    let linked_dir = TempDir::new().unwrap();
    let linked = linked_dir.path().canonicalize().unwrap().join("linked");
    git(
        &project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            &linked.to_string_lossy(),
        ],
    );
    manager
        .set_recording_worktree(
            "backend-1",
            Some(linked.to_string_lossy().into_owned()),
            Some("feature".into()),
        )
        .await
        .unwrap();
    session.root(tool_output("toolu_switched")).await;
    session.sentinel(&linked, "sentinel").await;

    // Clearing stops recording.
    let cleared = session.tap.gate();
    manager
        .set_recording_worktree("backend-1", None, None)
        .await
        .unwrap();
    session
        .tool("toolu_cleared", || write(&linked, "cleared.txt", "x\n"))
        .await;
    switched.stopped().await;
    cleared.stopped().await;

    assert!(matches!(
        foreign_error,
        LocalChatSessionError::InvalidRecordingWorktree(_)
    ));
    assert_eq!(
        unknown_error,
        LocalChatSessionError::SessionNotFound("missing".into())
    );
    assert_eq!(
        session.annotations().keys().collect::<Vec<_>>(),
        ["sentinel", "toolu_on"]
    );
}

#[tokio::test]
async fn close_close_all_and_shutdown_stop_recording() {
    let (_repo, project) = repo();
    let (_annotations, store) = store();
    let manager = manager(&store);

    let closed = start(
        &manager,
        &store,
        input("b-closed", "chat-closed", &project, Some(&project)),
    )
    .await;
    let closed_recorder = closed.tap.gate();
    manager.close_session("b-closed").await.unwrap();
    closed
        .tool("toolu_closed", || write(&project, "closed.txt", "x\n"))
        .await;

    let switched = start(
        &manager,
        &store,
        input("b-switch", "chat-switch", &project, Some(&project)),
    )
    .await;
    switched.root(tool_call("toolu_switch", "Bash")).await;
    switched.caught_up().await;
    let switched_recorder = switched.tap.gate();
    manager.close_all_sessions().await;
    write(&project, "switch.txt", "x\n");
    switched.root(tool_output("toolu_switch")).await;

    let shut = start(
        &manager,
        &store,
        input("b-shut", "chat-shut", &project, Some(&project)),
    )
    .await;
    let shut_recorder = shut.tap.gate();
    manager.shutdown().await;
    shut.tool("toolu_shut", || write(&project, "shut.txt", "x\n"))
        .await;
    for recorder in [closed_recorder, switched_recorder, shut_recorder] {
        recorder.stopped().await;
    }

    assert!(closed.annotations().is_empty());
    assert!(switched.annotations().is_empty());
    assert!(shut.annotations().is_empty());
}

#[tokio::test]
async fn an_invalid_create_target_leaves_recording_off_but_starts_the_chat() {
    let (_repo, project) = repo();
    let (_elsewhere, foreign) = repo();
    let (_annotations, store) = store();
    let manager = manager(&store);

    let session = start(
        &manager,
        &store,
        input("backend-1", CHAT, &project, Some(&foreign)),
    )
    .await;
    session
        .tool("toolu_1", || write(&foreign, "a.txt", "a\n"))
        .await;

    assert_eq!(session.tap.worktree(), None);
    assert!(manager.has_session("backend-1").await);
    assert!(session.annotations().is_empty());
}

#[tokio::test]
async fn a_tool_that_finishes_before_its_snapshot_is_still_attributed() {
    let (_repo, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store, fast_config());
    session.caught_up().await;

    session
        .racing_tool("toolu_1", || write(&worktree, "quick.txt", "quick\n"))
        .await;

    assert_eq!(paths(&session.annotation("toolu_1").await), ["quick.txt"]);
}

mod patch_roundtrip;
mod recorder_attribution;

mod branch_guard;

mod library_git;

async fn emit_history_replies(session: &Session) -> [HarnessEventV1; 2] {
    let mut replayed = [
        (Some("message"), "live-block", "replayed-block"),
        (None, "stable-item", "stable-item"),
    ]
    .map(|(message_id, live_item, replayed_item)| {
        let mut reply = event(
            "backend-1",
            1,
            false,
            None,
            HarnessEventPayloadV1::Text(TextEvent {
                text: "[edit.txt](edit.txt:1)".into(),
                completion_status: Some(CompletionStatus::Completed),
            }),
        );
        reply.correlation.turn_id = Some(vertebrae_core::session::TurnId::new("history-turn"));
        reply.correlation.thread_id = Some(vertebrae_core::session::ThreadId::new("thread"));
        reply.correlation.message_id = message_id.map(vertebrae_core::session::ItemId::new);
        reply.correlation.item_id = Some(vertebrae_core::session::ItemId::new(live_item));
        (reply, replayed_item)
    });

    for (reply, replayed_item) in &mut replayed {
        session
            .interactive
            .events
            .emit(reply.clone())
            .await
            .unwrap();

        reply.stream_id = StreamId::new("replay");
        reply.correlation.turn_id = None;
        reply.correlation.item_id = Some(vertebrae_core::session::ItemId::new(*replayed_item));
    }

    replayed.map(|(event, _)| event)
}

/// The clock is paused because the wait for a capture is limited to five
/// seconds. It stands still while a blocking thread reads or writes, so only a
/// recorder that waits for something else could run into the limit.
#[tokio::test(start_paused = true)]
async fn a_correlated_turn_terminal_persists_history_without_any_tool_call() {
    let (_dir, worktree) = repo();
    let (_annotations, store) = store();
    let session = Session::recording(&worktree, store.clone(), fast_config());
    session.caught_up().await;

    let mut started = event(
        "backend-1",
        0,
        false,
        None,
        HarnessEventPayloadV1::TurnStarted(vertebrae_core::session::TurnStarted {
            input_summary: None,
        }),
    );
    started.correlation.turn_id = Some(vertebrae_core::session::TurnId::new("history-turn"));
    session.interactive.events.emit(started).await.unwrap();

    write(&worktree, "edit.txt", "edited externally during turn\n");
    let mut replies = emit_history_replies(&session).await;

    let mut terminal = event("backend-1", 1, false, None, turn_finished());
    terminal.correlation.turn_id = Some(vertebrae_core::session::TurnId::new("history-turn"));
    session.interactive.events.emit(terminal).await.unwrap();

    let body = crate::file_history::read(&store, CHAT, "history-turn", "edit.txt").unwrap();
    assert!(
        matches!(body, vertebrae_worktree_changes::files::FileBody::Text { contents, .. }
        if contents == "edited externally during turn\n")
    );

    let entries = store.load(CHAT).unwrap();
    let captures = crate::file_history::ReplayCaptureIndex::new(&entries);
    let request = vertebrae_core::session::TranscriptReplayRequest {
        provider_resume_id: vertebrae_core::session::ProviderResumeId::new("thread"),
        stream_id: StreamId::new("replay"),
        project_path: None,
        created_at: None,
    };

    captures.attach(&request, &mut replies, None);
    assert!(replies.iter().all(|reply| reply
        .correlation
        .turn_id
        .as_ref()
        .is_some_and(|id| id.as_str() == "history-turn")));

    // A duplicate terminal after further edits must not rewrite that turn.
    write(&worktree, "edit.txt", "later edit\n");
    let mut duplicate = event("backend-1", 2, false, None, turn_finished());
    duplicate.correlation.turn_id = Some(vertebrae_core::session::TurnId::new("history-turn"));
    session.interactive.events.emit(duplicate).await.unwrap();

    let body = crate::file_history::read(&store, CHAT, "history-turn", "edit.txt").unwrap();
    assert!(
        matches!(body, vertebrae_worktree_changes::files::FileBody::Text { contents, .. }
        if contents == "edited externally during turn\n")
    );
}

#[tokio::test(start_paused = true)]
async fn terminal_wait_is_bounded_and_duplicates_do_not_wait_for_a_busy_recorder() {
    let tap = RecordingTap::default();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
    *tap.lock() = Some(ActiveRecorder {
        worktree: PathBuf::new(),
        intended_branch: "main".into(),
        sender,
        gate: Arc::new(RecorderGate::new()),
    });
    let first = tap.clone();
    let task = tokio::spawn(async move {
        first
            .forward(ForwardedEvent {
                payload: &turn_finished(),
                semantics: UpdateSemantics::Snapshot,
                is_root_stream: true,
                parent_tool_id: None,
                turn_id: Some("one"),
                reply: None,
            })
            .await;
    });
    let Some(RecorderEvent::TurnCheckpoint {
        completion: Some(receipt),
        ..
    }) = receiver.recv().await
    else {
        panic!("missing capture receipt")
    };
    // The recorder is deliberately held: another terminal must be filtered at
    // admission, rather than queue behind the first and incur a second wait.
    tap.forward(ForwardedEvent {
        payload: &turn_finished(),
        semantics: UpdateSemantics::Snapshot,
        is_root_stream: true,
        parent_tool_id: None,
        turn_id: Some("one"),
        reply: None,
    })
    .await;
    assert!(receiver.try_recv().is_err());
    tokio::time::advance(Duration::from_millis(4999)).await;
    assert!(!task.is_finished());
    tokio::time::advance(Duration::from_millis(1)).await;
    task.await.unwrap();
    assert!(receipt.is_closed());
}
