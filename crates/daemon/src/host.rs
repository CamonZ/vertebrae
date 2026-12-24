//! Dual-peer daemon host: always-on `LocalHost` and enrollment-gated `WorkflowHost`.
//!
//! `LocalHost` hosts `vertebrae-chat-runtime` unconditionally behind the
//! daemon-lifetime lock file. `WorkflowHost` runs the Sacrum `DaemonSupervisor`
//! independently when enrolled; token expiry, Sacrum outages, or identity
//! retirement stop only `WorkflowHost` without exiting the daemon or disturbing
//! live chats.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use tokio::sync::watch;
use vertebrae_chat_runtime::{
    InProcessChatRuntimeClient, LocalChatAnnotationStore, LocalChatEventSink,
    LocalChatSessionManager,
    store::{LOCAL_CHAT_DB_FILENAME, LocalChatStore},
};
#[cfg(unix)]
use vertebrae_chat_runtime::{
    PathAuthorizer, ProcessAncestryGuard, UdsChatRuntimeServer, UdsServerConfig, uds as chat_uds,
};

use crate::host_lock::{DaemonHostLock, HostLockError, resolve_daemon_data_dir};
use crate::renewal::ReenrollmentReason;

/// Tagged state machine for the enrollment-gated `WorkflowHost` peer.
///
/// Matches `crates/daemon/model/HostOwnership.tla` 1-to-1 so holding an active
/// Sacrum connection/token handle while `Unenrolled` or `Retired` is
/// unrepresentable at compile time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowHostState {
    Unenrolled,
    Connecting {
        daemon_id: String,
    },
    Connected {
        daemon_id: String,
        endpoint: String,
    },
    AwaitingReenrollment {
        daemon_id: String,
        reason: ReenrollmentReason,
    },
    Retired {
        daemon_id: String,
    },
}

/// Pure events driving `WorkflowHostState` transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowHostEvent {
    EnrollmentLoaded {
        daemon_id: String,
    },
    Connected {
        endpoint: String,
    },
    Disconnected,
    NeedsReenrollment {
        reason: ReenrollmentReason,
    },
    IdentityRetired {
        daemon_id: String,
    },
    /// Explicit replacement enrollment (`vtb-daemon enroll --replace-existing`)
    /// with a new credential.
    Reenrolled {
        daemon_id: String,
    },
    /// `WorkflowHost` stopped (graceful shutdown or unexpected supervisor exit).
    Stopped,
}

impl WorkflowHostState {
    /// Returns true if a Sacrum connection or supervisor is currently active.
    pub fn has_active_connection(&self) -> bool {
        matches!(self, Self::Connecting { .. } | Self::Connected { .. })
    }

    /// Returns true only when `WorkflowHost` is connected and allowed to execute
    /// workflow steps.
    pub fn can_execute_workflows(&self) -> bool {
        matches!(self, Self::Connected { .. })
    }

    /// Returns true when the workflow identity has been retired.
    pub fn is_retired(&self) -> bool {
        matches!(self, Self::Retired { .. })
    }

    /// Returns the associated `daemon_id`, if any.
    pub fn daemon_id(&self) -> Option<&str> {
        match self {
            Self::Unenrolled => None,
            Self::Connecting { daemon_id }
            | Self::Connected { daemon_id, .. }
            | Self::AwaitingReenrollment { daemon_id, .. }
            | Self::Retired { daemon_id } => Some(daemon_id.as_str()),
        }
    }
}

/// Pure transition function for `WorkflowHostState` matching `HostOwnership.tla`.
pub fn workflow_host_step(state: WorkflowHostState, event: WorkflowHostEvent) -> WorkflowHostState {
    match (state, event) {
        (WorkflowHostState::Unenrolled, WorkflowHostEvent::EnrollmentLoaded { daemon_id }) => {
            WorkflowHostState::Connecting { daemon_id }
        }
        (
            WorkflowHostState::Connecting { daemon_id },
            WorkflowHostEvent::Connected { endpoint },
        ) => WorkflowHostState::Connected {
            daemon_id,
            endpoint,
        },
        (WorkflowHostState::Connected { daemon_id, .. }, WorkflowHostEvent::Disconnected) => {
            WorkflowHostState::Connecting { daemon_id }
        }
        (
            WorkflowHostState::Connecting { .. } | WorkflowHostState::Connected { .. },
            WorkflowHostEvent::Stopped,
        ) => WorkflowHostState::Unenrolled,
        (
            WorkflowHostState::Connecting { daemon_id }
            | WorkflowHostState::Connected { daemon_id, .. },
            WorkflowHostEvent::NeedsReenrollment { reason },
        ) => {
            if reason == ReenrollmentReason::IdentityRetired {
                WorkflowHostState::Retired { daemon_id }
            } else {
                WorkflowHostState::AwaitingReenrollment { daemon_id, reason }
            }
        }
        (
            WorkflowHostState::AwaitingReenrollment { .. },
            WorkflowHostEvent::Reenrolled { daemon_id },
        ) => WorkflowHostState::Connecting { daemon_id },
        (_, WorkflowHostEvent::IdentityRetired { daemon_id }) => {
            WorkflowHostState::Retired { daemon_id }
        }
        // Retired is terminal for workflow execution until a fresh daemon boot
        // or explicit administrative action; no connection or workflow can start
        // while Retired.
        (state, _) => state,
    }
}

/// Always-on local peer hosting `crates/chat-runtime`.
pub struct LocalHost {
    manager: Arc<LocalChatSessionManager>,
    client: InProcessChatRuntimeClient,
    #[cfg(unix)]
    ancestry_guard: ProcessAncestryGuard,
}

impl LocalHost {
    /// Boot `LocalHost` with default chat harnesses, annotation store, and
    /// SQLite local chat store rooted in `resolve_daemon_data_dir()`.
    pub fn new() -> Self {
        match resolve_daemon_data_dir() {
            Ok(data_dir) => Self::in_data_dir(&data_dir),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "Failed to resolve daemon data dir; falling back to default app data dir"
                );
                let deferred_sink: Arc<OnceLock<LocalChatEventSink>> = Arc::new(OnceLock::new());
                let annotation_sink = Self::deferred_event_sink(&deferred_sink);
                let annotation_store = LocalChatAnnotationStore::in_app_data_dir(annotation_sink);
                let mut manager =
                    LocalChatSessionManager::new().with_annotation_store(annotation_store);
                match LocalChatStore::open_default() {
                    Ok(store) => {
                        manager = manager.with_store(store);
                    }
                    Err(store_error) => {
                        tracing::warn!(
                            error = %store_error,
                            "Local chat SQLite store unavailable; continuing without persistence"
                        );
                    }
                }
                let host = Self::with_manager(Arc::new(manager));
                let _ = deferred_sink.set(host.client.event_sink());
                host
            }
        }
    }

    /// Boot `LocalHost` with `local-chat.db` and `local-chat-annotations`
    /// rooted inside `data_dir` and live annotation events wired into
    /// `InProcessChatRuntimeClient`'s event broadcast and `ConversationStreamHub`.
    pub fn in_data_dir(data_dir: &Path) -> Self {
        let deferred_sink: Arc<OnceLock<LocalChatEventSink>> = Arc::new(OnceLock::new());
        let annotation_sink = Self::deferred_event_sink(&deferred_sink);
        let annotation_store = LocalChatAnnotationStore::new(
            Ok(data_dir.join("local-chat-annotations")),
            annotation_sink,
        );
        let mut manager = LocalChatSessionManager::new().with_annotation_store(annotation_store);
        match LocalChatStore::open(data_dir.join(LOCAL_CHAT_DB_FILENAME)) {
            Ok(store) => {
                manager = manager.with_store(store);
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    data_dir = %data_dir.display(),
                    "Local chat SQLite store unavailable; continuing without persistence"
                );
            }
        }
        let host = Self::with_manager(Arc::new(manager));
        let _ = deferred_sink.set(host.client.event_sink());
        host
    }

    fn deferred_event_sink(deferred: &Arc<OnceLock<LocalChatEventSink>>) -> LocalChatEventSink {
        let deferred = Arc::clone(deferred);
        LocalChatEventSink::from_emitter(Arc::new(move |event| {
            if let Some(sink) = deferred.get() {
                sink.emit(event);
            }
            Ok(())
        }))
    }

    /// Boot `LocalHost` with an explicit `LocalChatSessionManager` (for custom
    /// startup capabilities or tests).
    pub fn with_manager(manager: Arc<LocalChatSessionManager>) -> Self {
        let client = InProcessChatRuntimeClient::new(Arc::clone(&manager));
        Self {
            manager,
            client,
            #[cfg(unix)]
            ancestry_guard: ProcessAncestryGuard::new(),
        }
    }

    /// Transport-agnostic client for local interactive conversations.
    pub fn client(&self) -> &InProcessChatRuntimeClient {
        &self.client
    }

    /// Underlying `LocalChatSessionManager`.
    pub fn manager(&self) -> &Arc<LocalChatSessionManager> {
        &self.manager
    }

    /// Shared peer-PID ancestry guard wired into the local UDS server so
    /// daemon-spawned agent/harness/script process groups can be registered.
    #[cfg(unix)]
    pub fn ancestry_guard(&self) -> &ProcessAncestryGuard {
        &self.ancestry_guard
    }

    /// Bind the per-user Unix domain socket server for `LocalHost` inside
    /// `<data_dir>/ipc/chat-runtime.sock` (`0o700` symlink-checked dir, `0o600` socket).
    #[cfg(unix)]
    pub fn bind_uds(
        &self,
        data_dir: &Path,
        path_authorizer: PathAuthorizer,
    ) -> std::io::Result<UdsChatRuntimeServer> {
        let socket_path = chat_uds::resolve_socket_path(data_dir);
        let config = UdsServerConfig::new(socket_path)
            .with_ancestry_guard(self.ancestry_guard.clone())
            .with_path_authorizer(path_authorizer);
        UdsChatRuntimeServer::bind(self.client.clone(), config)
    }

    /// Gracefully shut down `LocalHost`: stop accepting new turns, settle or
    /// interrupt active work under a bounded timeout, and close child processes.
    pub async fn shutdown(&self) {
        self.manager.shutdown().await;
    }
}

impl Default for LocalHost {
    fn default() -> Self {
        Self::new()
    }
}

/// Dual-peer daemon host owning the daemon-lifetime lock, always-on `LocalHost`,
/// and observable `WorkflowHostState`.
pub struct DaemonHost {
    lock: DaemonHostLock,
    local_host: Arc<LocalHost>,
    workflow_state_tx: watch::Sender<WorkflowHostState>,
}

impl DaemonHost {
    /// Acquire the daemon-lifetime lock in `data_dir` and boot `LocalHost`
    /// unconditionally.
    pub fn boot_in(data_dir: &Path, local_host: Arc<LocalHost>) -> Result<Self, HostLockError> {
        let lock = DaemonHostLock::acquire_in(data_dir)?;
        let (workflow_state_tx, _) = watch::channel(WorkflowHostState::Unenrolled);
        Ok(Self {
            lock,
            local_host,
            workflow_state_tx,
        })
    }

    /// Acquire the daemon-lifetime lock in the default/worktree data dir and
    /// boot `LocalHost` unconditionally.
    pub fn boot(local_host: Arc<LocalHost>) -> Result<Self, HostLockError> {
        let lock = DaemonHostLock::acquire()?;
        let (workflow_state_tx, _) = watch::channel(WorkflowHostState::Unenrolled);
        Ok(Self {
            lock,
            local_host,
            workflow_state_tx,
        })
    }

    /// Path to the held daemon-lifetime lock file.
    pub fn lock_path(&self) -> &Path {
        self.lock.path()
    }

    /// Always-on `LocalHost` peer.
    pub fn local_host(&self) -> &Arc<LocalHost> {
        &self.local_host
    }

    /// Current `WorkflowHostState`.
    pub fn workflow_state(&self) -> WorkflowHostState {
        self.workflow_state_tx.borrow().clone()
    }

    /// Subscribe to `WorkflowHostState` transitions.
    pub fn subscribe_workflow_state(&self) -> watch::Receiver<WorkflowHostState> {
        self.workflow_state_tx.subscribe()
    }

    /// Apply a `WorkflowHostEvent` transition and broadcast the new state.
    pub fn transition_workflow(&self, event: WorkflowHostEvent) -> WorkflowHostState {
        let current = self.workflow_state_tx.borrow().clone();
        let next = workflow_host_step(current, event);
        self.workflow_state_tx.send_replace(next.clone());
        next
    }

    /// Gracefully shut down `LocalHost` and release the daemon-lifetime lock.
    pub async fn shutdown(self) {
        self.local_host.shutdown().await;
        drop(self.lock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_host_state_transitions_enforce_retirement_invariant() {
        let state = WorkflowHostState::Unenrolled;
        assert!(!state.has_active_connection());
        assert!(!state.can_execute_workflows());

        let state = workflow_host_step(
            state,
            WorkflowHostEvent::EnrollmentLoaded {
                daemon_id: "d-1".to_string(),
            },
        );
        assert_eq!(
            state,
            WorkflowHostState::Connecting {
                daemon_id: "d-1".to_string()
            }
        );
        assert!(state.has_active_connection());
        assert!(!state.can_execute_workflows());

        let state = workflow_host_step(
            state,
            WorkflowHostEvent::Connected {
                endpoint: "https://sacrum.example.test".to_string(),
            },
        );
        assert!(state.can_execute_workflows());

        // Retiring immediately drops active connection and prevents further workflows.
        let state = workflow_host_step(
            state,
            WorkflowHostEvent::NeedsReenrollment {
                reason: ReenrollmentReason::IdentityRetired,
            },
        );
        assert!(state.is_retired());
        assert!(!state.has_active_connection());
        assert!(!state.can_execute_workflows());

        // Attempting to connect after retirement is ignored.
        let after_attempt = workflow_host_step(
            state.clone(),
            WorkflowHostEvent::Connected {
                endpoint: "https://sacrum.example.test".to_string(),
            },
        );
        assert_eq!(after_attempt, state);
        assert!(!after_attempt.can_execute_workflows());
    }

    #[test]
    fn workflow_host_recovers_from_non_retirement_reenrollment() {
        let state = WorkflowHostState::Connected {
            daemon_id: "d-1".to_string(),
            endpoint: "https://sacrum.example.test".to_string(),
        };
        let awaiting = workflow_host_step(
            state,
            WorkflowHostEvent::NeedsReenrollment {
                reason: ReenrollmentReason::Expired,
            },
        );
        assert!(!awaiting.has_active_connection());
        assert!(!awaiting.is_retired());

        let reconnecting = workflow_host_step(
            awaiting,
            WorkflowHostEvent::Reenrolled {
                daemon_id: "d-2".to_string(),
            },
        );
        assert_eq!(
            reconnecting,
            WorkflowHostState::Connecting {
                daemon_id: "d-2".to_string()
            }
        );
    }

    #[test]
    fn local_host_in_data_dir_isolates_stores_and_reads_worktree_history() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let host = LocalHost::in_data_dir(temp_dir.path());
        assert!(
            host.manager().has_annotation_store(),
            "LocalHost::in_data_dir() must attach LocalChatAnnotationStore so worktree_delta and file-history recording stay active"
        );
        assert!(
            host.manager().has_store(),
            "LocalHost::in_data_dir() must attach LocalChatStore so daemon-hosted sessions persist state"
        );
        assert!(
            temp_dir.path().join(LOCAL_CHAT_DB_FILENAME).exists(),
            "local-chat.db must be created inside data_dir"
        );

        let repo_dir = tempfile::tempdir().expect("repo tempdir");
        let git_status = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo_dir.path())
            .status()
            .expect("git init");
        assert!(git_status.success(), "git init must succeed");

        let store = host
            .manager()
            .annotation_store()
            .expect("annotation store attached");
        let annotation = vertebrae_chat_runtime::LocalChatAnnotation {
            session_id: "sess-history-1".to_string(),
            tool_id: String::new(),
            subject: Some(
                vertebrae_chat_runtime::annotations::AnnotationSubject::Turn("turn-1".to_string()),
            ),
            kind: "worktree_history".to_string(),
            payload: serde_json::json!({
                "version": 1,
                "epoch": "epoch-1",
                "repository": repo_dir.path(),
                "worktree": repo_dir.path(),
                "base_head": null,
                "state": "ready",
                "patch": "diff --git a/src/lib.rs b/src/lib.rs\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/src/lib.rs\n@@ -0,0 +1 @@\n+fn hello() {}\n",
                "files": [{
                    "path": "src/lib.rs",
                    "status": "added"
                }]
            }),
            recorded_at: "2026-12-23T00:00:00Z".to_string(),
        };
        store
            .append(annotation)
            .expect("append worktree_history annotation");

        let annotations_dir = temp_dir.path().join("local-chat-annotations");
        assert!(
            annotations_dir.exists(),
            "local-chat-annotations must be rooted inside data_dir"
        );

        match vertebrae_chat_runtime::file_history::read_for_view(
            store,
            "sess-history-1",
            "turn-1",
            "src/lib.rs",
        ) {
            vertebrae_chat_runtime::file_history::HistoryRead::File(
                vertebrae_worktree_changes::files::FileBody::Text { contents, .. },
            ) => {
                assert_eq!(contents, "fn hello() {}\n");
            }
            other => {
                panic!("expected readable worktree_history text file, got: {other:?}");
            }
        }
    }

    #[tokio::test]
    async fn local_host_annotation_store_streams_events_to_subscribers_and_uds() {
        use vertebrae_chat_runtime::{
            ChatRuntimeClient, ChatRuntimeEvent, LocalChatAnnotation, LocalChatEvent,
        };

        let temp_dir = tempfile::tempdir().expect("tempdir");
        let host = LocalHost::in_data_dir(temp_dir.path());
        let mut local_rx = host.client().subscribe_events();

        #[cfg(unix)]
        let (uds_server, _uds_client, mut uds_rx) = {
            let server = host
                .bind_uds(temp_dir.path(), PathAuthorizer::allow_all())
                .expect("bind local UDS server");
            let socket_path = chat_uds::resolve_socket_path(temp_dir.path());
            let uds_client = vertebrae_chat_runtime::UdsChatRuntimeClient::connect(&socket_path)
                .await
                .expect("connect UDS client");
            let rx = uds_client.subscribe_events();
            let _ = uds_client
                .query_snapshot(
                    vertebrae_chat_runtime::ChatRuntimeSnapshotQuery::ActiveConversations,
                )
                .await
                .expect("UDS handshake and event subscription ready");
            (server, uds_client, rx)
        };

        let store = host
            .manager()
            .annotation_store()
            .expect("annotation store attached");
        store
            .append(LocalChatAnnotation {
                session_id: "sess-live-1".to_string(),
                tool_id: "tool-1".to_string(),
                subject: None,
                kind: "worktree_delta".to_string(),
                payload: serde_json::json!({ "files": ["src/main.rs"] }),
                recorded_at: "2026-12-23T00:00:00Z".to_string(),
            })
            .expect("append annotation");

        let local_event = tokio::time::timeout(std::time::Duration::from_secs(2), local_rx.recv())
            .await
            .expect("timed out waiting for in-process annotation event")
            .expect("in-process event channel open");
        match local_event {
            ChatRuntimeEvent::LocalChat(LocalChatEvent::Annotation(ann)) => {
                assert_eq!(ann.session_id, "sess-live-1");
                assert_eq!(ann.annotation.tool_id, "tool-1");
                assert_eq!(ann.annotation.kind, "worktree_delta");
            }
            other => panic!("expected LocalChatEvent::Annotation, got {other:?}"),
        }

        #[cfg(unix)]
        {
            let uds_event = tokio::time::timeout(std::time::Duration::from_secs(2), uds_rx.recv())
                .await
                .expect("timed out waiting for UDS annotation event")
                .expect("UDS event channel open");
            match uds_event {
                ChatRuntimeEvent::LocalChat(LocalChatEvent::Annotation(ann)) => {
                    assert_eq!(ann.session_id, "sess-live-1");
                    assert_eq!(ann.annotation.tool_id, "tool-1");
                    assert_eq!(ann.annotation.kind, "worktree_delta");
                }
                other => panic!("expected UDS LocalChatEvent::Annotation, got {other:?}"),
            }
            uds_server.shutdown().await;
        }
    }
}
