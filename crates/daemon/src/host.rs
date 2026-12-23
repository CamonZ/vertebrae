//! Dual-peer daemon host: always-on `LocalHost` and enrollment-gated `WorkflowHost`.
//!
//! `LocalHost` hosts `vertebrae-chat-runtime` unconditionally behind the
//! daemon-lifetime lock file. `WorkflowHost` runs the Sacrum `DaemonSupervisor`
//! independently when enrolled; token expiry, Sacrum outages, or identity
//! retirement stop only `WorkflowHost` without exiting the daemon or disturbing
//! live chats.

use std::path::Path;
use std::sync::Arc;

use tokio::sync::watch;
use vertebrae_chat_runtime::{InProcessChatRuntimeClient, LocalChatSessionManager};
#[cfg(unix)]
use vertebrae_chat_runtime::{
    PathAuthorizer, ProcessAncestryGuard, UdsChatRuntimeServer, UdsServerConfig, uds as chat_uds,
};

use crate::host_lock::{DaemonHostLock, HostLockError};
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
    /// Boot `LocalHost` with default chat harnesses.
    pub fn new() -> Self {
        Self::with_manager(Arc::new(LocalChatSessionManager::new()))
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
}
