//! Dual-peer daemon host: always-on `LocalHost` and enrollment-gated `WorkflowHost`.
//!
//! `LocalHost` hosts `vertebrae-chat-runtime` unconditionally behind the
//! daemon-lifetime lock file. `WorkflowHost` runs the Sacrum `DaemonSupervisor`
//! independently when enrolled; token expiry, Sacrum outages, or identity
//! retirement stop only `WorkflowHost` without exiting the daemon or disturbing
//! live chats.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use tokio::sync::{broadcast, watch};
use vertebrae_chat_intelligence::subscriber::ChatIntelligenceSubscriber;
use vertebrae_chat_runtime::{
    ChatRuntimeClient, InProcessChatRuntimeClient, LocalChatAnnotationStore, LocalChatEventSink,
    LocalChatSessionManager,
    store::{LegacyImportOptions, LocalChatStore, StoreError, import_legacy_data_dir},
};
#[cfg(unix)]
use vertebrae_chat_runtime::{
    PathAuthorizer, ProcessAncestryGuard, UdsChatRuntimeServer, UdsServerConfig, uds as chat_uds,
    uds::ReadinessSource,
};
#[cfg(unix)]
use vertebrae_installer::DaemonRelease;
use vertebrae_installer::ReleaseIdentity;
use vertebrae_project_registry::ProjectRegistry;

use crate::config::{ProjectEntry, load_projects};
use crate::host_lock::{DaemonHostLock, HostLockError, resolve_daemon_data_dir};
use crate::local_server::handlers::github::github_lookup;
use crate::renewal::ReenrollmentReason;
use crate::reviews::{
    BranchReviewChanged, EVENT_CAPACITY, EndConversation, Projects, ReviewService, Sessions,
    ask_through, find_through,
};

use crate::integration::IntegrationBranches;
use crate::resources::ResourceMonitor;
use crate::workspace_reads::WorkspaceReader;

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

fn registered_project(registry: &ProjectRegistry, project_id: &str) -> Option<ProjectEntry> {
    match load_projects(registry) {
        Ok(projects) => projects
            .into_iter()
            .find(|project| project.project_id == project_id),
        Err(error) => {
            tracing::warn!(%error, "projects not read");
            None
        }
    }
}

/// Always-on local peer hosting `crates/chat-runtime` and
/// `crates/chat-intelligence` subscribers.
pub struct LocalHost {
    catalog_worker: OnceLock<tokio::task::JoinHandle<()>>,
    intelligence_worker: OnceLock<tokio::task::JoinHandle<()>>,
    intelligence: Option<Arc<ChatIntelligenceSubscriber>>,
    review_worker: OnceLock<tokio::task::JoinHandle<()>>,
    reviews: Option<Arc<ReviewService>>,
    review_events: broadcast::Sender<BranchReviewChanged>,
    manager: Arc<LocalChatSessionManager>,
    client: InProcessChatRuntimeClient,
    store: Option<LocalChatStore>,
    integration: Arc<IntegrationBranches>,
    resources: Arc<ResourceMonitor>,
    /// Set once the whole daemon serves local clients.
    ready: Arc<OnceLock<ReleaseIdentity>>,
    #[cfg(unix)]
    ancestry_guard: ProcessAncestryGuard,
}

impl LocalHost {
    /// Boot `LocalHost` with default chat harnesses, annotation store, and
    /// SQLite local chat store rooted in `resolve_daemon_data_dir()`.
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self::in_data_dir(&resolve_daemon_data_dir()?)?)
    }

    /// Boot `LocalHost` with `local-chat.db` and `local-chat-annotations`
    /// rooted inside `data_dir` and live annotation events wired into
    /// `InProcessChatRuntimeClient`'s event broadcast and `ConversationStreamHub`.
    pub fn in_data_dir(data_dir: &Path) -> Result<Self, StoreError> {
        let registry = ProjectRegistry::in_data_dir(data_dir);
        Self::in_data_dir_with_projects(
            data_dir,
            Arc::new(move |project_id| registered_project(&registry, project_id)),
        )
    }

    /// [`Self::in_data_dir`], finding projects with `projects` instead of in
    /// the registry.
    pub fn in_data_dir_with_projects(
        data_dir: &Path,
        projects: Projects,
    ) -> Result<Self, StoreError> {
        let store = LocalChatStore::open_installation(data_dir)?;
        let report = import_legacy_data_dir(&store, &LegacyImportOptions::new(data_dir))?;
        if !report.quarantined.is_empty() {
            tracing::warn!(
                count = report.quarantined.len(),
                "Legacy chat records quarantined during migration"
            );
        }
        let deferred_sink: Arc<OnceLock<LocalChatEventSink>> = Arc::new(OnceLock::new());
        let annotation_sink = Self::deferred_event_sink(&deferred_sink);
        let annotation_store = LocalChatAnnotationStore::new(
            Ok(data_dir.join("local-chat-annotations")),
            annotation_sink,
        );
        let manager = LocalChatSessionManager::new()
            .with_annotation_store(annotation_store)
            .with_store(store.clone());
        let mut host = Self::with_manager(Arc::new(manager));
        host.store = Some(store.clone());
        let _ = deferred_sink.set(host.client.event_sink());
        let manager = Arc::clone(&host.manager);
        let end_conversation: EndConversation = Arc::new(move |id| {
            let manager = Arc::clone(&manager);
            Box::pin(async move { manager.close_conversation(&id).await })
        });
        let reviews = ReviewService::new(
            store.clone(),
            projects,
            find_through(github_lookup),
            Sessions {
                end: end_conversation,
                ask: ask_through(Arc::clone(&host.manager)),
                turns: host.manager.worktree_turns(),
            },
            host.review_events.clone(),
        );
        host.manager.keep_review_edits(reviews.edits());
        let intelligence = Arc::new(ChatIntelligenceSubscriber::with_defaults(Arc::new(store)));
        if tokio::runtime::Handle::try_current().is_ok() {
            let rx = host.client.subscribe_events();
            let _ = host
                .intelligence_worker
                .set(intelligence.spawn_event_loop(rx));
            let _ = host.review_worker.set(reviews.spawn_watcher());
        }
        host.intelligence = Some(intelligence);
        host.reviews = Some(reviews);
        Ok(host)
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
        // A fresh daemon must never reuse the previous host's replay cursors.
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;
        let client =
            InProcessChatRuntimeClient::with_epoch(Arc::clone(&manager), epoch).with_live_catalog();
        Self {
            catalog_worker: OnceLock::new(),
            intelligence_worker: OnceLock::new(),
            intelligence: None,
            review_worker: OnceLock::new(),
            reviews: None,
            review_events: broadcast::channel(EVENT_CAPACITY).0,
            manager,
            client,
            store: None,
            integration: Arc::default(),
            resources: Arc::default(),
            ready: Arc::new(OnceLock::new()),
            #[cfg(unix)]
            ancestry_guard: ProcessAncestryGuard::new(),
        }
    }

    /// Background chat-intelligence subscriber attached to `LocalHost`, if
    /// booted with a local SQLite store.
    pub fn intelligence(&self) -> Option<&Arc<ChatIntelligenceSubscriber>> {
        self.intelligence.as_ref()
    }

    /// Reviews of branches, if booted with a local SQLite store.
    pub fn reviews(&self) -> Option<&Arc<ReviewService>> {
        self.reviews.as_ref()
    }

    /// Reads for other machines, if booted with a local SQLite store.
    pub fn workspace_reader(&self) -> Option<Arc<WorkspaceReader>> {
        let store = self.store.clone()?;
        let annotations = self.manager.annotation_store()?.clone();
        Some(Arc::new(WorkspaceReader::new(store, annotations)))
    }

    /// The integration branches that all of this daemon fetches through.
    pub fn integration(&self) -> &Arc<IntegrationBranches> {
        &self.integration
    }

    /// What this daemon's steps use, shared with whoever must not disturb them.
    pub fn resources(&self) -> &Arc<ResourceMonitor> {
        &self.resources
    }

    pub fn subscribe_reviews(&self) -> broadcast::Receiver<BranchReviewChanged> {
        self.review_events.subscribe()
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

    /// Report this daemon as ready under `identity` to the updater's readiness
    /// probe. Call it once every local endpoint is up.
    pub fn mark_ready(&self, identity: ReleaseIdentity) {
        let _ = self.ready.set(identity);
    }

    /// The release answered to the readiness probe, with the schema the open
    /// store is really at.
    #[cfg(unix)]
    fn readiness(&self) -> ReadinessSource {
        let ready = Arc::clone(&self.ready);
        let store = self.store.clone();
        Arc::new(move || {
            let identity = ready.get().ok_or("vtb-daemon is still starting")?;
            let store = store.as_ref().ok_or("vtb-daemon has no chat store")?;
            let storage_schema = store.schema_version().map_err(|error| error.to_string())?;
            Ok(DaemonRelease {
                storage_schema,
                ..DaemonRelease::current(identity.clone())
            })
        })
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
            .with_path_authorizer(path_authorizer)
            .with_readiness(self.readiness());
        let server = UdsChatRuntimeServer::bind(self.client.clone(), config)?;
        self.catalog_worker
            .get_or_init(|| self.client.spawn_catalog_worker());
        if let Some(intelligence) = &self.intelligence {
            self.intelligence_worker
                .get_or_init(|| intelligence.spawn_event_loop(self.client.subscribe_events()));
        }
        if let Some(reviews) = &self.reviews {
            self.review_worker.get_or_init(|| reviews.spawn_watcher());
        }
        Ok(server)
    }

    /// Gracefully shut down `LocalHost`: stop accepting new turns, settle or
    /// interrupt active work under a bounded timeout, and close child processes.
    pub async fn shutdown(&self) {
        if let Some(worker) = self.catalog_worker.get() {
            worker.abort();
        }
        if let Some(worker) = self.intelligence_worker.get() {
            worker.abort();
        }
        if let Some(worker) = self.review_worker.get() {
            worker.abort();
        }
        if let Some(intelligence) = &self.intelligence {
            intelligence.shutdown();
        }
        self.manager.shutdown().await;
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
    /// Hold the writer lock throughout migration, before exposing either peer.
    pub fn start_in(data_dir: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let lock = DaemonHostLock::acquire_in(data_dir)?;
        let local_host = Arc::new(LocalHost::in_data_dir(data_dir)?);
        Ok(Self::with_lock(lock, local_host))
    }

    pub fn boot_in(data_dir: &Path, local_host: Arc<LocalHost>) -> Result<Self, HostLockError> {
        Ok(Self::with_lock(
            DaemonHostLock::acquire_in(data_dir)?,
            local_host,
        ))
    }

    pub fn boot(local_host: Arc<LocalHost>) -> Result<Self, HostLockError> {
        Ok(Self::with_lock(DaemonHostLock::acquire()?, local_host))
    }

    fn with_lock(lock: DaemonHostLock, local_host: Arc<LocalHost>) -> Self {
        let (workflow_state_tx, _) = watch::channel(WorkflowHostState::Unenrolled);
        Self {
            lock,
            local_host,
            workflow_state_tx,
        }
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
    use vertebrae_chat_runtime::store::LOCAL_CHAT_DB_FILENAME;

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
        let host = LocalHost::in_data_dir(temp_dir.path()).expect("boot");
        assert!(
            host.manager().has_annotation_store(),
            "LocalHost::in_data_dir() must attach LocalChatAnnotationStore so worktree_delta and file-history recording stay active"
        );
        assert!(
            host.manager().has_store(),
            "LocalHost::in_data_dir() must attach LocalChatStore so daemon-hosted sessions persist state"
        );
        assert!(
            host.intelligence().is_some(),
            "LocalHost::in_data_dir() must attach ChatIntelligenceSubscriber onto the daemon event stream"
        );
        assert!(
            temp_dir.path().join(LOCAL_CHAT_DB_FILENAME).exists(),
            "local-chat.db must be created inside data_dir"
        );

        let repo_dir = tempfile::tempdir().expect("repo tempdir");
        let mut git_cmd = std::process::Command::new("git");
        for var in [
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
            git_cmd.env_remove(var);
        }
        let git_status = git_cmd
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
        let host = LocalHost::in_data_dir(temp_dir.path()).expect("boot");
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
