//! Execution-scoped gate sync/refresh subscriber and stale-gate submission guard.
//!
//! Replaces frontend `useGateChatSync` and `useGateChat` orchestration so gate-bound
//! conversations stay synchronized with Sacrum execution transitions even when closed
//! in the UI, revalidating waiting execution authority before acting and surfacing
//! blocks when stale or unreachable.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::catalog_sync::CatalogSyncEngine;
use crate::client::{ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeEvent};
use crate::gate::LocalChatGateBinding;
use crate::subscribers::patch_chat_catalog_record;

/// Result of verifying a specific gate execution against Sacrum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateAuthorityCheck {
    /// The execution is still waiting at the expected human_input gate.
    Waiting(Box<LocalChatGateBinding>),
    /// The workflow advanced past this execution (possibly to a new execution_id).
    Advanced {
        current_execution_id: Option<String>,
        run_status: String,
    },
    /// The execution is no longer waiting (completed, cancelled, or not found).
    NotWaiting { reason: String },
}

/// Reason a gate chat is blocked from submitting a gate resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GateBlockReason {
    ExecutionAdvanced {
        expected_execution_id: String,
        current_execution_id: Option<String>,
        run_status: String,
    },
    ExecutionNotWaiting {
        execution_id: String,
        reason: String,
    },
    AuthorityUnreachable {
        error: String,
    },
    MissingProjectId,
}

/// Current synchronization status of a gate-bound conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GateSyncStatus {
    Active {
        execution_id: String,
        attempt: u32,
    },
    Refreshed {
        previous_execution_id: String,
        current_execution_id: String,
        attempt: u32,
    },
    Blocked {
        execution_id: String,
        reason: GateBlockReason,
    },
}

/// Outcome returned when synchronizing a single bound gate conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateSyncOutcome {
    pub conversation_id: String,
    pub task_run_id: String,
    pub status: GateSyncStatus,
    pub binding: LocalChatGateBinding,
}

/// Authoritative Sacrum gate query interface.
///
/// Production implementations query Sacrum via `GraphqlClient`; headless tests
/// provide deterministic in-memory state machines.
#[async_trait]
pub trait GateAuthority: Send + Sync {
    /// Fetch the currently waiting human_input gate for `(project_id, task_run_id)`,
    /// optionally scoped to `step_id`.
    async fn fetch_waiting_gate(
        &self,
        project_id: &str,
        task_run_id: &str,
        step_id: Option<&str>,
    ) -> Result<Option<LocalChatGateBinding>, String>;

    /// Verify that `execution_id` is still the authoritative waiting execution
    /// for `(project_id, task_run_id)`.
    async fn verify_execution_waiting(
        &self,
        project_id: &str,
        task_run_id: &str,
        execution_id: &str,
    ) -> Result<GateAuthorityCheck, String>;
}

#[derive(Debug, Clone)]
struct BoundGateSession {
    conversation_id: String,
    backend_session_id: Option<String>,
    binding: LocalChatGateBinding,
    status: GateSyncStatus,
}

fn is_same_gate(a: &LocalChatGateBinding, b: &LocalChatGateBinding) -> bool {
    a.task_run_id == b.task_run_id
        && match (&a.step_id, &b.step_id) {
            (Some(sa), Some(sb)) => sa == sb,
            _ => a.step_name == b.step_name,
        }
}

/// Decoupled subscriber that keeps gate-bound conversations synchronized with
/// Sacrum execution transitions and enforces waiting-execution authority.
pub struct GateSyncSubscriber {
    authority: Arc<dyn GateAuthority>,
    catalog: Option<Arc<CatalogSyncEngine>>,
    sessions: Mutex<BTreeMap<String, BoundGateSession>>,
}

impl GateSyncSubscriber {
    pub fn new(authority: Arc<dyn GateAuthority>, catalog: Option<Arc<CatalogSyncEngine>>) -> Self {
        Self {
            authority,
            catalog,
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    fn lock_sessions(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, BoundGateSession>> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Register or update a gate-bound conversation. Works whether or not a
    /// live backend session or UI client is currently attached.
    pub fn register_gate_chat(
        &self,
        conversation_id: impl Into<String>,
        backend_session_id: Option<String>,
        binding: LocalChatGateBinding,
    ) {
        let conversation_id = conversation_id.into();
        let attempt = binding.revision.as_ref().map_or(1, |r| r.attempt);
        let status = GateSyncStatus::Active {
            execution_id: binding.execution_id.clone(),
            attempt,
        };
        let entry = BoundGateSession {
            conversation_id: conversation_id.clone(),
            backend_session_id,
            binding: binding.clone(),
            status: status.clone(),
        };
        self.lock_sessions().insert(conversation_id.clone(), entry);
        self.persist_gate_catalog(&conversation_id, &binding, &status);
    }

    /// Update the live backend session ID for a tracked gate conversation
    /// (pass `None` when the session is closed/idle).
    pub fn set_backend_session(&self, conversation_id: &str, backend_session_id: Option<String>) {
        if let Some(entry) = self.lock_sessions().get_mut(conversation_id) {
            entry.backend_session_id = backend_session_id;
        }
    }

    /// Current gate sync status for a conversation.
    pub fn status(&self, conversation_id: &str) -> Option<GateSyncStatus> {
        self.lock_sessions()
            .get(conversation_id)
            .map(|entry| entry.status.clone())
    }

    /// Current gate binding for a conversation.
    pub fn binding(&self, conversation_id: &str) -> Option<LocalChatGateBinding> {
        self.lock_sessions()
            .get(conversation_id)
            .map(|entry| entry.binding.clone())
    }

    /// Synchronize all gate-bound conversations for `task_run_id` against Sacrum.
    ///
    /// If a gate was rejected and looped back to a new `execution_id`, refreshes
    /// the binding, issues `ChatRuntimeCommand::RefreshGate` to any live backend
    /// session, and updates catalog state. If the execution advanced or Sacrum
    /// is unreachable, marks the conversation as `Blocked`.
    pub async fn sync_run(
        &self,
        task_run_id: &str,
        client: Option<&dyn ChatRuntimeClient>,
    ) -> Vec<GateSyncOutcome> {
        let targets: Vec<BoundGateSession> = self
            .lock_sessions()
            .values()
            .filter(|s| s.binding.task_run_id == task_run_id)
            .cloned()
            .collect();

        let mut outcomes = Vec::with_capacity(targets.len());
        for target in targets {
            let outcome = self.sync_single(target, client).await;
            outcomes.push(outcome);
        }
        outcomes
    }

    async fn sync_single(
        &self,
        target: BoundGateSession,
        client: Option<&dyn ChatRuntimeClient>,
    ) -> GateSyncOutcome {
        let Some(project_id) = target
            .binding
            .project_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        else {
            return self.blocked_outcome(target, GateBlockReason::MissingProjectId);
        };

        let step_id = target.binding.step_id.as_ref().map(|s| s.to_string());
        match self
            .authority
            .fetch_waiting_gate(project_id, &target.binding.task_run_id, step_id.as_deref())
            .await
        {
            Ok(Some(waiting)) if is_same_gate(&waiting, &target.binding) => {
                self.apply_waiting_gate(target, waiting, client).await
            }
            Ok(other_waiting) => {
                let reason = GateBlockReason::ExecutionAdvanced {
                    expected_execution_id: target.binding.execution_id.clone(),
                    current_execution_id: other_waiting.map(|g| g.execution_id),
                    run_status: "advanced".to_owned(),
                };
                self.blocked_outcome(target, reason)
            }
            Err(error) => {
                self.blocked_outcome(target, GateBlockReason::AuthorityUnreachable { error })
            }
        }
    }

    async fn apply_waiting_gate(
        &self,
        target: BoundGateSession,
        waiting: LocalChatGateBinding,
        client: Option<&dyn ChatRuntimeClient>,
    ) -> GateSyncOutcome {
        let attempt = waiting.revision.as_ref().map_or(1, |r| r.attempt);
        let status = if waiting.execution_id != target.binding.execution_id {
            if let (Some(client), Some(backend_id)) = (client, target.backend_session_id.as_deref())
            {
                let _ = client
                    .send_command(ChatRuntimeCommand::RefreshGate {
                        backend_session_id: backend_id.to_owned(),
                        gate: waiting.clone(),
                    })
                    .await;
            }
            GateSyncStatus::Refreshed {
                previous_execution_id: target.binding.execution_id.clone(),
                current_execution_id: waiting.execution_id.clone(),
                attempt,
            }
        } else {
            GateSyncStatus::Active {
                execution_id: waiting.execution_id.clone(),
                attempt,
            }
        };
        self.update_session_state(&target.conversation_id, &waiting, &status);
        GateSyncOutcome {
            conversation_id: target.conversation_id,
            task_run_id: waiting.task_run_id.clone(),
            status,
            binding: waiting,
        }
    }

    fn blocked_outcome(
        &self,
        target: BoundGateSession,
        reason: GateBlockReason,
    ) -> GateSyncOutcome {
        let status = GateSyncStatus::Blocked {
            execution_id: target.binding.execution_id.clone(),
            reason,
        };
        self.update_session_state(&target.conversation_id, &target.binding, &status);
        GateSyncOutcome {
            conversation_id: target.conversation_id,
            task_run_id: target.binding.task_run_id.clone(),
            status,
            binding: target.binding,
        }
    }

    fn record_block(
        &self,
        conversation_id: &str,
        binding: &LocalChatGateBinding,
        execution_id: &str,
        reason: GateBlockReason,
    ) -> GateBlockReason {
        let status = GateSyncStatus::Blocked {
            execution_id: execution_id.to_owned(),
            reason: reason.clone(),
        };
        self.update_session_state(conversation_id, binding, &status);
        reason
    }

    /// Revalidate waiting execution authority with Sacrum before allowing a
    /// gate submission. Blocks stale submissions once the workflow advances
    /// or when Sacrum authorization cannot be confirmed.
    pub async fn authorize_gate_submission(
        &self,
        conversation_id: &str,
        execution_id: &str,
    ) -> Result<LocalChatGateBinding, GateBlockReason> {
        let target = self
            .lock_sessions()
            .get(conversation_id)
            .cloned()
            .ok_or_else(|| GateBlockReason::ExecutionNotWaiting {
                execution_id: execution_id.to_owned(),
                reason: "Conversation is not bound to a gate".to_owned(),
            })?;

        let Some(project_id) = target
            .binding
            .project_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        else {
            return Err(self.record_block(
                conversation_id,
                &target.binding,
                execution_id,
                GateBlockReason::MissingProjectId,
            ));
        };

        if target.binding.execution_id != execution_id {
            return Err(GateBlockReason::ExecutionAdvanced {
                expected_execution_id: execution_id.to_owned(),
                current_execution_id: Some(target.binding.execution_id.clone()),
                run_status: "superseded".to_owned(),
            });
        }

        let check = self
            .authority
            .verify_execution_waiting(project_id, &target.binding.task_run_id, execution_id)
            .await;
        self.evaluate_authority_check(conversation_id, &target.binding, execution_id, check)
    }

    fn evaluate_authority_check(
        &self,
        conversation_id: &str,
        binding: &LocalChatGateBinding,
        execution_id: &str,
        check: Result<GateAuthorityCheck, String>,
    ) -> Result<LocalChatGateBinding, GateBlockReason> {
        match check {
            Ok(GateAuthorityCheck::Waiting(authoritative)) => {
                let attempt = authoritative.revision.as_ref().map_or(1, |r| r.attempt);
                let status = GateSyncStatus::Active {
                    execution_id: authoritative.execution_id.clone(),
                    attempt,
                };
                self.update_session_state(conversation_id, &authoritative, &status);
                Ok(*authoritative)
            }
            Ok(GateAuthorityCheck::Advanced {
                current_execution_id,
                run_status,
            }) => Err(self.record_block(
                conversation_id,
                binding,
                execution_id,
                GateBlockReason::ExecutionAdvanced {
                    expected_execution_id: execution_id.to_owned(),
                    current_execution_id,
                    run_status,
                },
            )),
            Ok(GateAuthorityCheck::NotWaiting { reason }) => Err(self.record_block(
                conversation_id,
                binding,
                execution_id,
                GateBlockReason::ExecutionNotWaiting {
                    execution_id: execution_id.to_owned(),
                    reason,
                },
            )),
            Err(error) => Err(self.record_block(
                conversation_id,
                binding,
                execution_id,
                GateBlockReason::AuthorityUnreachable { error },
            )),
        }
    }

    /// React to runtime stream events (e.g. session close/init) without
    /// coupling core conversation actors to Sacrum.
    pub fn handle_runtime_event(&self, _event: &ChatRuntimeEvent) {
        // Gate authority is driven by Sacrum transitions and explicit revalidation;
        // runtime events do not override Sacrum state.
    }

    fn update_session_state(
        &self,
        conversation_id: &str,
        binding: &LocalChatGateBinding,
        status: &GateSyncStatus,
    ) {
        if let Some(entry) = self.lock_sessions().get_mut(conversation_id) {
            entry.binding = binding.clone();
            entry.status = status.clone();
        }
        self.persist_gate_catalog(conversation_id, binding, status);
    }

    fn persist_gate_catalog(
        &self,
        conversation_id: &str,
        binding: &LocalChatGateBinding,
        status: &GateSyncStatus,
    ) {
        let Some(catalog) = &self.catalog else {
            return;
        };
        let project_id = binding
            .project_id
            .as_deref()
            .unwrap_or("default")
            .to_owned();
        let mut patch = Map::new();
        patch.insert(
            "gate".to_owned(),
            serde_json::to_value(binding).unwrap_or(Value::Null),
        );
        patch.insert(
            "gate_sync_status".to_owned(),
            serde_json::to_value(status).unwrap_or(Value::Null),
        );
        patch_chat_catalog_record(
            catalog,
            &project_id,
            conversation_id,
            patch,
            chrono::Utc::now().to_rfc3339(),
        );
    }
}
