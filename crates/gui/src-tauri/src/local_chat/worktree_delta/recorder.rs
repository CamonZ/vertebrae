//! Per-runtime recorder: turns root tool boundaries into checkpoint segments
//! and appends one `worktree_delta` annotation per completed root tool call
//! that changed the worktree.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::{mpsc, Notify};

use super::delta;
use crate::local_chat::{LocalChatAnnotation, LocalChatAnnotationStore};
use vertebrae_worktree_changes::git::{self, GitError, Limits, Snapshot};
use vertebrae_worktree_changes::patch::FileEntry;

pub(crate) const WORKTREE_DELTA_KIND: &str = "worktree_delta";

/// Which event pair delimits a root tool window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Boundary {
    /// `ToolCall` -> `ToolOutput`.
    ToolCall,
    /// First started `FileChange` -> terminal `FileChange` (Codex fileChange).
    FileChange,
}

#[derive(Debug)]
pub(crate) enum RecorderEvent {
    Started {
        tool_id: String,
        boundary: Boundary,
    },
    Finished {
        tool_id: String,
        boundary: Boundary,
    },
    /// Activity of a subagent stream, attributed to its spawning root tool.
    Child {
        parent_tool_id: Option<String>,
    },
    TurnStarted,
    TurnIdentity {
        turn_id: String,
    },
    Reply {
        turn_id: String,
        key: String,
    },
    TurnEnded,
    TurnCheckpoint {
        turn_id: String,
        completion: Option<tokio::sync::oneshot::Sender<()>>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RecorderConfig {
    pub(crate) settle_delay: Duration,
    pub(crate) settle_interval: Duration,
    pub(crate) settle_timeout: Duration,
    pub(crate) channel_capacity: usize,
    pub(crate) limits: Limits,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            settle_delay: Duration::from_millis(300),
            settle_interval: Duration::from_millis(100),
            settle_timeout: Duration::from_secs(3),
            channel_capacity: 512,
            limits: Limits::default(),
        }
    }
}

/// Shared between a recorder task and its tap. Deactivation waits for an
/// append in progress, so nothing is appended after a recorder is torn down.
#[derive(Debug)]
pub(crate) struct RecorderGate {
    terminal_turns: Mutex<HashSet<String>>,
    active: Mutex<bool>,
    overflowed: AtomicBool,
    /// Root tool starts queued but not yet processed; one ends a settle early.
    pending_starts: AtomicUsize,
    start_signal: Notify,
    #[cfg(test)]
    pub(crate) checkpoints: AtomicUsize,
    #[cfg(test)]
    pub(crate) idle_snapshot: Mutex<Option<Arc<Snapshot>>>,
}

impl RecorderGate {
    pub(crate) fn new() -> Self {
        Self {
            terminal_turns: Mutex::new(HashSet::new()),
            active: Mutex::new(true),
            overflowed: AtomicBool::new(false),
            pending_starts: AtomicUsize::new(0),
            start_signal: Notify::new(),
            #[cfg(test)]
            checkpoints: AtomicUsize::new(0),
            #[cfg(test)]
            idle_snapshot: Mutex::new(None),
        }
    }

    pub(super) fn accept_terminal(&self, turn: &str) -> bool {
        self.terminal_turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(turn.into())
    }

    pub(crate) fn start_queued(&self) {
        self.pending_starts.fetch_add(1, Ordering::AcqRel);
        self.start_signal.notify_one();
    }

    pub(crate) fn start_dequeued(&self) {
        let _ = self
            .pending_starts
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                count.checked_sub(1)
            });
    }

    pub(super) fn start_pending(&self) -> bool {
        self.pending_starts.load(Ordering::Acquire) > 0
    }

    pub(crate) fn can_publish_history(&self) -> bool {
        self.is_active() && !self.start_pending()
    }

    pub(crate) fn is_active(&self) -> bool {
        *self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn deactivate(&self) {
        *self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
    }

    /// Returns whether this is the first overflow since the recorder last
    /// reset, so the caller warns once per lost segment.
    pub(crate) fn mark_overflow(&self) -> bool {
        !self.overflowed.swap(true, Ordering::AcqRel)
    }

    fn take_overflow(&self) -> bool {
        self.overflowed.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn while_active<T>(&self, operation: impl FnOnce() -> T) -> Option<T> {
        let active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        active.then(operation)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClosedWindow {
    pub(crate) tool_id: String,
    pub(crate) aggregate: bool,
    pub(crate) overlapping: bool,
}

#[derive(Debug)]
struct Window {
    tool_id: String,
    boundary: Boundary,
    aggregate: bool,
    overlapping: bool,
}

/// Open root tool windows of one runtime.
#[derive(Debug, Default)]
pub(crate) struct Windows {
    open: Vec<Window>,
    finished: HashSet<String>,
    discarded: HashSet<String>,
}

impl Windows {
    /// Opens a window; returns `Some(true)` when it is the only open one and
    /// therefore needs a fresh baseline. Repeated starts are ignored.
    pub(crate) fn start(&mut self, tool_id: &str, boundary: Boundary) -> Option<bool> {
        if self.finished.contains(tool_id) || self.open.iter().any(|w| w.tool_id == tool_id) {
            return None;
        }
        self.open.push(Window {
            tool_id: tool_id.to_string(),
            boundary,
            aggregate: false,
            overlapping: false,
        });
        if self.open.len() > 1 {
            for window in &mut self.open {
                window.overlapping = true;
            }
        }
        Some(self.open.len() == 1)
    }

    pub(crate) fn finish(&mut self, tool_id: &str, boundary: Boundary) -> Option<ClosedWindow> {
        let position = self
            .open
            .iter()
            .position(|w| w.tool_id == tool_id && w.boundary == boundary)?;
        let window = self.open.remove(position);
        self.finished.insert(window.tool_id.clone());
        Some(ClosedWindow {
            tool_id: window.tool_id,
            aggregate: window.aggregate,
            overlapping: window.overlapping,
        })
    }

    /// Child activity marks its spawning window, or every open window when
    /// the parent is not an open root tool.
    pub(crate) fn child(&mut self, parent_tool_id: Option<&str>) {
        let parent =
            parent_tool_id.and_then(|parent| self.open.iter().position(|w| w.tool_id == parent));
        match parent {
            Some(index) => self.open[index].aggregate = true,
            None => self.open.iter_mut().for_each(|w| w.aggregate = true),
        }
    }

    /// Drops every open window; returns their tool ids.
    pub(crate) fn drop_all(&mut self) -> Vec<String> {
        self.open.drain(..).map(|window| window.tool_id).collect()
    }

    /// Branch-invalid windows and their late/repeated starts stay retired
    /// until the turn ends, just like completed tools.
    fn discard(&mut self, tool_id: Option<&str>) {
        let dropped = self.drop_all();
        self.finished.extend(dropped.iter().cloned());
        self.discarded.extend(dropped);
        if let Some(tool_id) = tool_id {
            self.finished.insert(tool_id.to_owned());
            self.discarded.insert(tool_id.to_owned());
        }
    }

    pub(crate) fn end_turn(&mut self) -> Vec<String> {
        self.finished.clear();
        self.discarded.clear();
        self.drop_all()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.open.is_empty()
    }
}

#[derive(Debug, Serialize)]
struct WorktreeDeltaPayload {
    worktree: String,
    base_head: Option<String>,
    head_changed: bool,
    aggregate: bool,
    overlapping: bool,
    patch: String,
    files: Vec<FileEntry>,
    review_post_images: std::collections::BTreeMap<String, String>,
}

pub(crate) struct Recorder {
    pub(crate) chat_session_id: String,
    pub(crate) worktree: PathBuf,
    pub(crate) intended_branch: String,
    pub(crate) store: LocalChatAnnotationStore,
    pub(crate) config: RecorderConfig,
    pub(crate) gate: Arc<RecorderGate>,
}

impl Recorder {
    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(crate) async fn run(self, mut events: mpsc::Receiver<RecorderEvent>) {
        // Capture the pre-tool baseline before potentially slow native watch
        // registration. Tool boundaries can already be queued during startup.
        let mut idle = self.snapshot().await.map(Arc::new).ok();
        let history_session = self.chat_session_id.clone();
        let history_worktree = self.worktree.clone();
        let history_store = self.store.clone();
        let history_snapshot = idle.clone();
        let history_limits = self.config.limits;
        let history_gate = self.gate.clone();
        let history = tokio::task::spawn_blocking(move || {
            crate::local_chat::file_history::HistoryRecorder::start_active(
                &history_session,
                &history_worktree,
                &history_store,
                history_snapshot.as_deref(),
                &history_limits,
                Some(&history_gate),
            )
        })
        .await
        .ok();
        let changed = Arc::new(Notify::new());
        let signal = changed.clone();
        // Poll registration alongside tool events: installing a recursive
        // watch must never hold up the recorder's boundary queue.
        let registration = crate::worktree_watch::subscribe(
            &self.worktree,
            Duration::from_millis(25),
            move || signal.notify_one(),
        );
        tokio::pin!(registration);
        let mut subscription = None;
        let mut windows = Windows::default();
        let mut checkpoint: Option<Arc<Snapshot>> = None;
        // Last observed state while no window is open. A provider can run a
        // tool within milliseconds of announcing it, before a snapshot taken
        // at the announcement completes, so the next window starts from this
        // one. Filesystem notifications refresh it during a turn, so edits
        // made between tools are absorbed rather than attributed, and it
        // carries a cut-short settle's end state, so nothing between two
        // tools is lost or doubled.
        let mut in_turn = true;
        loop {
            let event = tokio::select! {
                biased;
                event = events.recv() => event,
                registered = &mut registration, if subscription.is_none() => {
                    match registered {
                        Ok(watch) => subscription = Some(watch),
                        Err(error) => {
                            self.gate.deactivate();
                            log::warn!("[WORKTREE_DELTA] cannot watch {}; recording disabled: {}", self.worktree.display(), error.message);
                            break;
                        }
                    }
                    // Close the registration gap without replacing a tool's
                    // baseline with edits it may already have made.
                    if windows.is_empty() {
                        self.refresh_idle(&mut idle).await;
                    }
                    continue;
                }
                () = changed.notified(), if in_turn && windows.is_empty() => {
                    self.refresh_idle(&mut idle).await;
                    continue;
                }
            };
            let Some(event) = event else {
                break;
            };
            if !self.gate.is_active() {
                break;
            }
            if self.gate.take_overflow() {
                // Boundaries were lost: discard the backlog with every open
                // window rather than attribute a segment to the wrong tool.
                let dropped = windows.drop_all();
                checkpoint = None;
                idle = None;
                while let Ok(event) = events.try_recv() {
                    if matches!(event, RecorderEvent::Started { .. }) {
                        self.gate.start_dequeued();
                    }
                }
                log::debug!(
                    "[WORKTREE_DELTA] dropped open windows {dropped:?} after a recorder overflow"
                );
                continue;
            }
            match event {
                RecorderEvent::Started { tool_id, boundary } => {
                    self.gate.start_dequeued();
                    // A branch can switch without any file notification (even
                    // when both branches name the same commit). Never hand a
                    // previous branch's idle checkpoint into a new window.
                    if !self.branch_matches().await {
                        log::info!("[WORKTREE_DELTA] skipping tool {tool_id}: branch mismatch or unreadable branch");
                        windows.discard(Some(&tool_id));
                        checkpoint = None;
                        idle = None;
                        continue;
                    }
                    let opened = windows.start(&tool_id, boundary);
                    log::info!(
                        "[WORKTREE_DELTA] start tool={tool_id} boundary={boundary:?} opened={opened:?} worktree={}",
                        self.worktree.display()
                    );
                    if opened == Some(true) {
                        checkpoint = match idle.take() {
                            Some(snapshot) => Some(snapshot),
                            None => self.snapshot().await.map(Arc::new).ok(),
                        };
                        if checkpoint.is_none() {
                            windows.discard(Some(&tool_id));
                        }
                    }
                }
                RecorderEvent::Finished { tool_id, boundary } => {
                    let Some(window) = windows.finish(&tool_id, boundary) else {
                        log::info!(
                            "[WORKTREE_DELTA] finish tool={tool_id} boundary={boundary:?}: no matching open window"
                        );
                        if windows.is_empty() && windows.discarded.contains(&tool_id) {
                            // A retired tool can still write after returning to
                            // the intended branch. Notifications may lag behind
                            // the next start, so never hand that stale idle
                            // checkpoint into the next legitimate tool.
                            idle = None;
                        }
                        continue;
                    };
                    // A tool that left the worktree as it found it needs no
                    // settle: one snapshot equal to the checkpoint ends it.
                    let mut observed = match &checkpoint {
                        Some(_) => self.end_snapshot(checkpoint.clone()).await.ok(),
                        None => None,
                    };
                    let (end, cut_short, unchanged) = match (&checkpoint, observed.take()) {
                        (Some(start), Some(now)) if now.agrees_with(start) => {
                            (Ok(Arc::new(now)), false, true)
                        }
                        (_, observed) => {
                            let settled = self.settle(observed, checkpoint.clone()).await;
                            let cut_short = matches!(settled, Ok((_, true)));
                            (
                                settled.map(|(snapshot, _)| Arc::new(snapshot)),
                                cut_short,
                                false,
                            )
                        }
                    };
                    log::info!(
                        "[WORKTREE_DELTA] finish tool={tool_id} boundary={boundary:?} baseline={} unchanged={unchanged} cut_short={cut_short}",
                        checkpoint.is_some()
                    );
                    if let Err(error) = &end {
                        log::warn!(
                            "[WORKTREE_DELTA] skipping tool {tool_id}: could not snapshot {}: {error}",
                            self.worktree.display()
                        );
                    }
                    if end.is_err() {
                        windows.discard(None);
                        checkpoint = None;
                        idle = None;
                        continue;
                    }
                    match (checkpoint.take(), &end) {
                        (Some(_), Ok(_)) if unchanged => {}
                        (Some(start), Ok(end)) => self.record(window, start, end.clone()).await,
                        (None, Ok(_)) => log::warn!(
                            "[WORKTREE_DELTA] skipping tool {tool_id}: no baseline for {}",
                            self.worktree.display()
                        ),
                        (_, Err(_)) => {}
                    }
                    if windows.is_empty() {
                        checkpoint = None;
                        idle = end.ok();
                    } else {
                        checkpoint = end.ok();
                    }
                }
                RecorderEvent::Child { parent_tool_id } => windows.child(parent_tool_id.as_deref()),
                RecorderEvent::Reply { turn_id, key } => {
                    if let Some(history) = &history {
                        history.record_reply(&turn_id, key);
                    }
                }
                RecorderEvent::TurnStarted | RecorderEvent::TurnIdentity { .. } => {
                    if let RecorderEvent::TurnIdentity { turn_id } = &event {
                        if let Some(history) = history.as_ref() {
                            let history = history.clone();
                            let turn_id = turn_id.clone();
                            let store = self.store.clone();
                            let gate = self.gate.clone();
                            if let Err(error) = tokio::task::spawn_blocking(move || {
                                history.record_origin_checked(&turn_id, &store, || gate.is_active())
                            })
                            .await
                            {
                                log::warn!("[CHAT_HISTORY] origin task failed: {error}");
                            }
                        }
                    }
                    in_turn = true;
                    if windows.is_empty() {
                        idle = self.snapshot().await.map(Arc::new).ok();
                    }
                }
                RecorderEvent::TurnEnded | RecorderEvent::TurnCheckpoint { .. } => {
                    let (history_turn, completion) = match event {
                        RecorderEvent::TurnCheckpoint {
                            turn_id,
                            completion,
                        } => (Some(turn_id), completion),
                        _ => (None, None),
                    };
                    if let (Some(turn), Some(history)) = (history_turn.as_ref(), history.as_ref()) {
                        if history.contains_turn(turn, &self.store) {
                            if let Some(completion) = completion {
                                let _ = completion.send(());
                            }
                            continue;
                        }
                    }
                    let dropped = windows.end_turn();
                    log::info!("[WORKTREE_DELTA] turn ended; dropped open windows {dropped:?}");
                    checkpoint = None;
                    in_turn = false;
                    idle = self.snapshot().await.map(Arc::new).ok();
                    let mut historical = idle.clone();
                    // A boundary is an observation, not a filesystem lock.
                    // Refuse a visibly changing state rather than assemble
                    // a historical file from inconsistent observations.
                    if history_turn.is_some() && !self.gate.start_pending() {
                        let verified = self.snapshot().await.map(Arc::new).ok();
                        if !idle
                            .as_ref()
                            .zip(verified.as_ref())
                            .is_some_and(|(a, b)| a.agrees_with(b))
                        {
                            historical = None;
                        }
                    }
                    if let (Some(turn_id), Some(history)) = (history_turn, history.as_ref()) {
                        let history = history.clone();
                        let snapshot = if self.gate.start_pending()
                            || completion
                                .as_ref()
                                .is_some_and(tokio::sync::oneshot::Sender::is_closed)
                        {
                            None
                        } else {
                            historical
                        };
                        let store = self.store.clone();
                        let gate = self.gate.clone();
                        if let Err(error) = tokio::task::spawn_blocking(move || {
                            history.capture_checked(&turn_id, &store, snapshot.as_deref(), || {
                                gate.can_publish_history()
                                    && !completion
                                        .as_ref()
                                        .is_some_and(tokio::sync::oneshot::Sender::is_closed)
                            });
                            if let Some(completion) = completion {
                                let _ = completion.send(());
                            }
                        })
                        .await
                        {
                            log::warn!("[CHAT_HISTORY] capture task failed: {error}");
                        }
                    }
                    if !dropped.is_empty() {
                        log::debug!(
                            "[WORKTREE_DELTA] dropped windows {dropped:?} still open at turn end"
                        );
                    }
                }
            }
        }
        if let Some(subscription) = subscription {
            subscription.stop().await;
        }
        let dropped = windows.drop_all();
        if !dropped.is_empty() {
            log::debug!("[WORKTREE_DELTA] recorder stopped with open windows {dropped:?}");
        }
    }

    async fn refresh_idle(&self, idle: &mut Option<Arc<Snapshot>>) {
        if self.gate.start_pending() || !self.gate.is_active() {
            return;
        }
        let fresh = self.snapshot().await.map(Arc::new).ok();
        // A start queued meanwhile may already have changed the worktree:
        // preserve the earlier baseline rather than absorb that tool's edits.
        if !self.gate.start_pending() && self.gate.is_active() {
            *idle = fresh;
            #[cfg(test)]
            {
                *self.gate.idle_snapshot.lock().unwrap() = idle.clone();
            }
        }
    }

    async fn branch_matches(&self) -> bool {
        let worktree = self.worktree.clone();
        let intended = self.intended_branch.clone();
        tokio::task::spawn_blocking(move || {
            git::branch(&worktree).is_ok_and(|branch| branch.as_deref() == Some(intended.as_str()))
        })
        .await
        .unwrap_or(false)
    }

    async fn snapshot(&self) -> Result<Snapshot, GitError> {
        let worktree = self.worktree.clone();
        let limits = self.config.limits;
        let intended_branch = self.intended_branch.clone();
        let result = tokio::task::spawn_blocking(move || {
            git::snapshot(&worktree, &limits, &intended_branch)
        })
        .await
        .unwrap_or_else(|error| Err(GitError::Task(error.to_string())));
        #[cfg(test)]
        {
            self.gate.checkpoints.fetch_add(1, Ordering::AcqRel);
        }
        if let Err(error) = &result {
            log::warn!(
                "[WORKTREE_DELTA] could not checkpoint {}: {error}",
                self.worktree.display()
            );
        }
        result
    }

    // End observations keep all candidate sides up to the total cache-byte
    // budget. The idle baseline's path budget must not force a late disk read
    // or discard an otherwise renderable newly added file.
    async fn end_snapshot(&self, start: Option<Arc<Snapshot>>) -> Result<Snapshot, GitError> {
        let worktree = self.worktree.clone();
        let mut limits = self.config.limits;
        limits.cache_paths = limits.status_entries;
        let intended = self.intended_branch.clone();

        tokio::task::spawn_blocking(move || {
            git::snapshot_since(&worktree, &limits, &intended, start.as_deref())
        })
        .await
        .unwrap_or_else(|error| Err(GitError::Task(error.to_string())))
    }

    /// Wait, then re-snapshot until two consecutive snapshots agree or the
    /// settle timeout passes; the last snapshot wins. `observed` is a snapshot
    /// taken as the tool finished. A queued root tool start ends the settle at
    /// once, and the segment then closes at the newest snapshot taken before
    /// that start: the starting tool may already be writing, and its first
    /// writes belong to it. Returns whether it was cut short.
    async fn settle(
        &self,
        observed: Option<Snapshot>,
        start: Option<Arc<Snapshot>>,
    ) -> Result<(Snapshot, bool), GitError> {
        let deadline = tokio::time::Instant::now() + self.config.settle_timeout;
        let mut last = match observed {
            Some(snapshot) => snapshot,
            None => self.end_snapshot(start.clone()).await?,
        };
        if !self.wait_unless_started(self.config.settle_delay).await {
            return Ok((last, true));
        }
        while tokio::time::Instant::now() < deadline && self.gate.is_active() {
            if !self.wait_unless_started(self.config.settle_interval).await {
                return Ok((last, true));
            }
            let next = self.end_snapshot(start.clone()).await?;
            if self.gate.start_pending() {
                return Ok((last, true));
            }
            if next.agrees_with(&last) {
                return Ok((next, false));
            }
            last = next;
        }
        Ok((last, false))
    }

    /// Sleep for `duration`; returns false as soon as a root tool start is
    /// queued.
    async fn wait_unless_started(&self, duration: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + duration;
        loop {
            if self.gate.start_pending() {
                return false;
            }
            let signal = self.gate.start_signal.notified();
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => return !self.gate.start_pending(),
                () = signal => {}
            }
        }
    }

    async fn record(&self, window: ClosedWindow, start: Arc<Snapshot>, end: Arc<Snapshot>) {
        let worktree = self.worktree.clone();
        let limits = self.config.limits;
        let store = self.store.clone();
        let gate = self.gate.clone();
        let chat_session_id = self.chat_session_id.clone();
        let tool_id = window.tool_id.clone();
        let intended_branch = self.intended_branch.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            if start.branch != intended_branch
                || end.branch != intended_branch
                || git::branch(&worktree)?.as_deref() != Some(intended_branch.as_str())
            {
                return Ok(None);
            }
            let delta = delta::compute(&worktree, &start, &end, &limits)?;
            if delta.files.is_empty() {
                return Ok(None);
            }
            let payload = WorktreeDeltaPayload {
                worktree: worktree.to_string_lossy().into_owned(),
                base_head: delta.base_head,
                head_changed: delta.head_changed,
                aggregate: window.aggregate,
                overlapping: window.overlapping,
                patch: delta.patch,
                files: delta.files,
                review_post_images: delta.review_post_images,
            };
            let payload = serde_json::to_value(payload)
                .map_err(|error| GitError::Malformed(error.to_string()))?;
            let annotation = LocalChatAnnotation::new(
                chat_session_id,
                window.tool_id,
                WORKTREE_DELTA_KIND,
                payload,
            );
            if git::branch(&worktree)?.as_deref() != Some(intended_branch.as_str()) {
                return Ok(None);
            }
            Ok(gate.while_active(|| store.append(annotation)))
        })
        .await
        .unwrap_or_else(|error| Err(GitError::Task(error.to_string())));
        match outcome {
            Ok(Some(Ok(()))) => {
                log::info!("[WORKTREE_DELTA] recorded annotation for tool {tool_id}")
            }
            Ok(Some(Err(error))) => {
                log::warn!("[WORKTREE_DELTA] could not record tool {tool_id}: {error}")
            }
            Ok(None) => {
                log::info!("[WORKTREE_DELTA] tool {tool_id}: no change or recorder stopped")
            }
            Err(error) => log::warn!(
                "[WORKTREE_DELTA] skipping tool {tool_id} in {}: {error}",
                self.worktree.display()
            ),
        }
    }
}

#[cfg(test)]
mod properties;
