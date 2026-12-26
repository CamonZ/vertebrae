//! Local chat permission bridge for agent approval prompts.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[cfg(unix)]
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

use vertebrae_core::session::{
    ApprovalCategory, ControlDecision, ControlRequest, ControlRequestEnvelope, ControlResolution,
    HarnessError, QuestionAnswer, ResolutionSource,
};

use crate::events::{PermissionDismissedEvent, PermissionRequestEvent};
#[cfg(unix)]
use crate::events::{UserQuestion, UserQuestionOption};
use crate::gate::LocalChatGateBinding;
use crate::store::{LocalChatStore, PendingPermissionRecord};

pub(crate) const ASK_USER_QUESTION_TOOL: &str = "AskUserQuestion";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionBridgeError {
    NotFound(String),
    Unavailable,
    Invalid(String),
    Internal(String),
}

/// Reason a pending permission or user question was failed closed without
/// user approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum FailClosedCause {
    Timeout,
    Interrupted,
    SessionReplaced,
    ProviderDisconnected,
}

impl FailClosedCause {
    pub fn default_message(self) -> &'static str {
        match self {
            Self::Timeout => "Permission request timed out",
            Self::Interrupted => "Turn interrupted",
            Self::SessionReplaced => "Session generation was replaced",
            Self::ProviderDisconnected => "Provider session disconnected",
        }
    }

    pub fn status_str(self) -> &'static str {
        match self {
            Self::Timeout => "failed_closed_timeout",
            Self::Interrupted => "failed_closed_interrupted",
            Self::SessionReplaced => "failed_closed_session_replaced",
            Self::ProviderDisconnected => "failed_closed_provider_disconnected",
        }
    }
}

/// Tagged discriminated union for permission and user-question resolutions.
///
/// Prevents invalid combinations of decision behavior and payload fields at
/// compile time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PermissionResolution {
    AllowOnce,
    AllowModified {
        updated_input: serde_json::Value,
    },
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    AnswerQuestions {
        answers: serde_json::Map<String, serde_json::Value>,
    },
    FailedClosed {
        cause: FailClosedCause,
    },
}

/// Alias for callers referring to the typed decision enum.
pub type PermissionDecision = PermissionResolution;

impl PermissionResolution {
    pub fn is_approval(&self) -> bool {
        matches!(
            self,
            Self::AllowOnce | Self::AllowModified { .. } | Self::AnswerQuestions { .. }
        )
    }

    pub fn status_str(&self) -> &'static str {
        match self {
            Self::AllowOnce | Self::AllowModified { .. } | Self::AnswerQuestions { .. } => {
                "resolved_allow"
            }
            Self::Deny { .. } => "resolved_deny",
            Self::FailedClosed { cause } => cause.status_str(),
        }
    }

    pub fn to_local_decision(
        &self,
        original_input: Option<&serde_json::Value>,
    ) -> LocalPermissionDecision {
        match self {
            Self::AllowOnce => LocalPermissionDecision {
                behavior: "allow".to_string(),
                message: None,
                updated_input: None,
            },
            Self::AllowModified { updated_input } => LocalPermissionDecision {
                behavior: "allow".to_string(),
                message: None,
                updated_input: Some(updated_input.clone()),
            },
            Self::Deny { reason } => LocalPermissionDecision {
                behavior: "deny".to_string(),
                message: reason.clone(),
                updated_input: None,
            },
            Self::AnswerQuestions { answers } => {
                let mut updated = serde_json::Map::new();
                if let Some(questions) = original_input.and_then(|v| v.get("questions")) {
                    updated.insert("questions".to_string(), questions.clone());
                }
                updated.insert(
                    "answers".to_string(),
                    serde_json::Value::Object(answers.clone()),
                );
                LocalPermissionDecision {
                    behavior: "allow".to_string(),
                    message: None,
                    updated_input: Some(serde_json::Value::Object(updated)),
                }
            }
            Self::FailedClosed { cause } => LocalPermissionDecision {
                behavior: "deny".to_string(),
                message: Some(cause.default_message().to_string()),
                updated_input: None,
            },
        }
    }

    pub fn from_local_decision(
        decision: LocalPermissionDecision,
        is_question: bool,
    ) -> Result<Self, String> {
        if decision.behavior != "allow" {
            return Ok(Self::Deny {
                reason: decision.message,
            });
        }
        if is_question {
            let answers = decision
                .updated_input
                .as_ref()
                .and_then(|v| v.get("answers"))
                .and_then(serde_json::Value::as_object)
                .cloned()
                .ok_or_else(|| {
                    "AskUserQuestion updatedInput requires an answers object".to_string()
                })?;
            return Ok(Self::AnswerQuestions { answers });
        }
        match decision.updated_input {
            Some(updated_input) => Ok(Self::AllowModified { updated_input }),
            None => Ok(Self::AllowOnce),
        }
    }
}

/// Reconnectable snapshot of a pending permission or user-question prompt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PendingPermissionEntry {
    pub permission_id: String,
    pub conversation_id: String,
    pub generation: u64,
    pub turn_id: Option<String>,
    pub event: PermissionRequestEvent,
    pub created_at: String,
}

#[cfg(unix)]
const MAX_UNIX_SOCKET_PATH_BYTES: usize = 100;
#[cfg(unix)]
const PERMISSION_SOCKET_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LocalPermissionDecision {
    pub behavior: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_input: Option<serde_json::Value>,
}

#[cfg(unix)]
#[derive(Debug, Deserialize)]
struct PermissionSocketRequest {
    request_id: String,
    tool_name: String,
    tool_use_id: String,
    #[serde(default)]
    input: serde_json::Value,
}

struct PendingPermission {
    session_id: String,
    conversation_id: String,
    generation: u64,
    turn_id: Option<String>,
    tool_name: String,
    input: serde_json::Value,
    event: PermissionRequestEvent,
    created_at: String,
    response_tx: std::sync::mpsc::Sender<LocalPermissionDecision>,
}

struct PendingHarnessControl {
    session_id: String,
    conversation_id: String,
    generation: u64,
    turn_id: Option<String>,
    request: ControlRequestEnvelope,
    event: PermissionRequestEvent,
    created_at: String,
    response_tx: tokio::sync::oneshot::Sender<LocalPermissionDecision>,
}

struct PendingHarnessControlCleanup {
    request_id: String,
    bridge: PermissionBridge,
}

impl Drop for PendingHarnessControlCleanup {
    fn drop(&mut self) {
        let removed = self
            .bridge
            .pending_harness_controls
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(&self.request_id));
        if let Some(removed) = removed {
            let resolution = PermissionResolution::FailedClosed {
                cause: FailClosedCause::ProviderDisconnected,
            };
            self.bridge.persist_resolved_in_store(
                &self.request_id,
                &removed.conversation_id,
                removed.generation,
                removed.turn_id.as_deref(),
                &removed.event,
                &removed.created_at,
                &resolution,
            );
            self.bridge.broadcast_dismissal(
                self.request_id.clone(),
                removed.conversation_id,
                removed.generation,
                resolution,
            );
        }
    }
}

#[cfg(unix)]
fn required_nonempty_string(
    record: &serde_json::Map<String, serde_json::Value>,
    field: &str,
    context: &str,
) -> Result<String, String> {
    record
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| format!("{context} requires a non-empty {field}"))
}

#[cfg(unix)]
fn parse_ask_user_question_input(input: &serde_json::Value) -> Result<Vec<UserQuestion>, String> {
    let questions = input
        .get("questions")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "AskUserQuestion input must contain a questions array".to_string())?;
    if questions.is_empty() {
        return Err("AskUserQuestion questions must not be empty".to_string());
    }

    questions
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let ctx = format!("AskUserQuestion question {}", index + 1);
            let record = value
                .as_object()
                .ok_or_else(|| format!("{ctx} must be an object"))?;
            let options = record
                .get("options")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| format!("{ctx} must contain an options array"))?
                .iter()
                .enumerate()
                .map(|(opt_index, option)| {
                    let opt_ctx = format!("{ctx} option {}", opt_index + 1);
                    let option = option
                        .as_object()
                        .ok_or_else(|| format!("{opt_ctx} must be an object"))?;
                    Ok(UserQuestionOption {
                        label: required_nonempty_string(option, "label", &opt_ctx)?,
                        description: required_nonempty_string(option, "description", &opt_ctx)?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;

            Ok(UserQuestion {
                question: required_nonempty_string(record, "question", &ctx)?,
                header: required_nonempty_string(record, "header", &ctx)?,
                options,
                multi_select: match record.get("multiSelect") {
                    None => false,
                    Some(value) => value
                        .as_bool()
                        .ok_or_else(|| format!("{ctx} requires boolean multiSelect"))?,
                },
            })
        })
        .collect()
}

fn validate_ask_user_question_decision(
    original_input: &serde_json::Value,
    decision: &LocalPermissionDecision,
) -> Result<(), String> {
    if decision.behavior != "allow" {
        return Ok(());
    }
    let updated = decision
        .updated_input
        .as_ref()
        .ok_or_else(|| "AskUserQuestion allow decision requires updatedInput".to_string())?;
    if updated.get("questions") != original_input.get("questions") {
        return Err(
            "AskUserQuestion updatedInput must preserve the original questions".to_string(),
        );
    }
    let answers = updated
        .get("answers")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "AskUserQuestion updatedInput requires an answers object".to_string())?;
    let questions = original_input
        .get("questions")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "AskUserQuestion original input has no questions array".to_string())?;
    for question in questions {
        let text = question
            .get("question")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "AskUserQuestion question text is missing".to_string())?;
        if !answers.get(text).is_some_and(serde_json::Value::is_string) {
            return Err(format!(
                "AskUserQuestion answer for exact question text {text:?} must be a string"
            ));
        }
    }
    Ok(())
}

type DismissalListener = Arc<dyn Fn(PermissionDismissedEvent) + Send + Sync>;

#[derive(Clone)]
pub struct PermissionBridge {
    pending_permissions: Arc<Mutex<HashMap<String, PendingPermission>>>,
    pending_harness_controls: Arc<Mutex<HashMap<String, PendingHarnessControl>>>,
    /// Gate chats by backend session ID. Their bound submission command is
    /// approved without prompting, whichever harness asks.
    gate_bindings: Arc<Mutex<HashMap<String, LocalChatGateBinding>>>,
    /// Mapping from backend_session_id to canonical conversation_id (chat_session_id).
    session_conversations: Arc<Mutex<HashMap<String, String>>>,
    /// Current generation per conversation_id (starts at 1).
    generations: Arc<Mutex<HashMap<String, u64>>>,
    /// Optional SQLite WAL store for durable pending_permissions persistence.
    store: Arc<Mutex<Option<Arc<LocalChatStore>>>>,
    /// Broadcast channel for permission resolution/cancellation/timeout dismissals.
    dismissal_tx: tokio::sync::broadcast::Sender<PermissionDismissedEvent>,
    /// Synchronous dismissal listeners (e.g. `InProcessChatRuntimeClient`).
    dismissal_listeners: Arc<Mutex<Vec<DismissalListener>>>,
    /// Optional timeout for pending permission requests (fails closed on expiry).
    request_timeout: Option<std::time::Duration>,
}

impl Default for PermissionBridge {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(unix)]
pub(crate) struct PermissionSocketGuard {
    path: std::path::PathBuf,
    directory: std::path::PathBuf,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(unix)]
impl PermissionSocketGuard {
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(unix)]
impl Drop for PermissionSocketGuard {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Err(err) = std::fs::remove_file(&self.path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "Failed to remove vtb-gate permission socket {:?}: {}",
                    self.path,
                    err
                );
            }
        }
        if let Err(err) = std::fs::remove_dir(&self.directory) {
            if err.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "Failed to remove vtb-gate permission socket directory {:?}: {}",
                    self.directory,
                    err
                );
            }
        }
    }
}

impl PermissionBridge {
    pub fn new() -> Self {
        let (dismissal_tx, _) = tokio::sync::broadcast::channel(256);
        Self {
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
            pending_harness_controls: Arc::new(Mutex::new(HashMap::new())),
            gate_bindings: Arc::new(Mutex::new(HashMap::new())),
            session_conversations: Arc::new(Mutex::new(HashMap::new())),
            generations: Arc::new(Mutex::new(HashMap::new())),
            store: Arc::new(Mutex::new(None)),
            dismissal_tx,
            dismissal_listeners: Arc::new(Mutex::new(Vec::new())),
            request_timeout: None,
        }
    }

    pub fn register_dismissal_listener(
        &self,
        listener: Arc<dyn Fn(PermissionDismissedEvent) + Send + Sync>,
    ) {
        if let Ok(mut listeners) = self.dismissal_listeners.lock() {
            listeners.push(listener);
        }
    }

    pub fn with_store(store: Arc<LocalChatStore>) -> Self {
        let bridge = Self::new();
        bridge.set_store(store);
        bridge
    }

    pub fn set_store(&self, store: Arc<LocalChatStore>) {
        if let Ok(mut guard) = self.store.lock() {
            *guard = Some(store);
        }
    }

    pub fn with_request_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.request_timeout = Some(timeout);
        self
    }

    pub fn subscribe_dismissals(
        &self,
    ) -> tokio::sync::broadcast::Receiver<PermissionDismissedEvent> {
        self.dismissal_tx.subscribe()
    }

    /// Resolve `session_or_conversation_id` to its bound canonical
    /// `conversation_id`, falling back to the input itself when unbound.
    pub fn conversation_id_for_session(&self, session_or_conversation_id: &str) -> String {
        self.session_conversations
            .lock()
            .ok()
            .and_then(|map| map.get(session_or_conversation_id).cloned())
            .unwrap_or_else(|| session_or_conversation_id.to_string())
    }

    /// Bind `backend_session_id` to `conversation_id` (`chat_session_id`).
    /// If `conversation_id` already had a previous session, advances its
    /// generation and fails closed any pending permissions from earlier
    /// generations with [`FailClosedCause::SessionReplaced`].
    pub fn bind_session_conversation(
        &self,
        backend_session_id: &str,
        conversation_id: &str,
    ) -> u64 {
        let already_had_session = {
            let mut gens = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if gens.contains_key(conversation_id) {
                true
            } else {
                gens.insert(conversation_id.to_string(), 1);
                false
            }
        };
        let generation = if already_had_session {
            self.advance_generation(conversation_id)
        } else {
            1
        };
        if let Ok(mut map) = self.session_conversations.lock() {
            map.insert(backend_session_id.to_string(), conversation_id.to_string());
        }
        generation
    }

    pub fn current_generation(&self, conversation_id: &str) -> u64 {
        let canonical = self.conversation_id_for_session(conversation_id);
        self.generations
            .lock()
            .ok()
            .and_then(|gens| gens.get(&canonical).copied())
            .unwrap_or(1)
    }

    /// Advance the session generation for `conversation_id` and fail closed
    /// any pending permissions from previous generations so approvals can
    /// never be replayed into a replacement session.
    pub fn advance_generation(&self, conversation_id: &str) -> u64 {
        let canonical = self.conversation_id_for_session(conversation_id);
        let new_gen = {
            let mut gens = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = gens.entry(canonical.clone()).or_insert(1);
            *entry += 1;
            *entry
        };
        self.fail_pending_permissions_for_session_with_cause(
            &canonical,
            FailClosedCause::SessionReplaced,
            FailClosedCause::SessionReplaced.default_message(),
        );
        new_gen
    }

    /// Return all currently pending permissions for `conversation_id` at the
    /// active generation, ordered by creation timestamp.
    pub fn list_pending_permissions(&self, conversation_id: &str) -> Vec<PendingPermissionEntry> {
        let canonical = self.conversation_id_for_session(conversation_id);
        let active_gen = self.current_generation(&canonical);
        let mut entries = Vec::new();
        if let Ok(pending) = self.pending_permissions.lock() {
            for (permission_id, item) in pending.iter() {
                if (item.conversation_id == canonical || item.session_id == conversation_id)
                    && item.generation == active_gen
                {
                    entries.push(PendingPermissionEntry {
                        permission_id: permission_id.clone(),
                        conversation_id: item.conversation_id.clone(),
                        generation: item.generation,
                        turn_id: item.turn_id.clone(),
                        event: item.event.clone(),
                        created_at: item.created_at.clone(),
                    });
                }
            }
        }
        if let Ok(pending) = self.pending_harness_controls.lock() {
            for (permission_id, item) in pending.iter() {
                if (item.conversation_id == canonical || item.session_id == conversation_id)
                    && item.generation == active_gen
                {
                    entries.push(PendingPermissionEntry {
                        permission_id: permission_id.clone(),
                        conversation_id: item.conversation_id.clone(),
                        generation: item.generation,
                        turn_id: item.turn_id.clone(),
                        event: item.event.clone(),
                        created_at: item.created_at.clone(),
                    });
                }
            }
        }
        entries.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.permission_id.cmp(&b.permission_id))
        });
        entries
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_pending_in_store(
        &self,
        permission_id: &str,
        conversation_id: &str,
        generation: u64,
        turn_id: Option<&str>,
        event: &PermissionRequestEvent,
        created_at: &str,
    ) {
        let store = self.store.lock().ok().and_then(|guard| guard.clone());
        let Some(store) = store else {
            return;
        };
        let payload_json = serde_json::to_value(event).unwrap_or_else(|_| serde_json::json!({}));
        let record = PendingPermissionRecord {
            permission_id: permission_id.to_string(),
            conversation_id: conversation_id.to_string(),
            generation,
            turn_id: turn_id.map(ToOwned::to_owned),
            payload_json,
            status: "pending".to_string(),
            created_at: created_at.to_string(),
            resolved_at: None,
        };
        if let Err(err) = store.upsert_pending_permission(&record) {
            log::warn!(
                "Failed SQLite persistence for pending permission {permission_id} (conversation {conversation_id}): {err}"
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_resolved_in_store(
        &self,
        permission_id: &str,
        conversation_id: &str,
        generation: u64,
        turn_id: Option<&str>,
        event: &PermissionRequestEvent,
        created_at: &str,
        resolution: &PermissionResolution,
    ) {
        let store = self.store.lock().ok().and_then(|guard| guard.clone());
        let Some(store) = store else {
            return;
        };
        let payload_json = serde_json::to_value(event).unwrap_or_else(|_| serde_json::json!({}));
        let record = PendingPermissionRecord {
            permission_id: permission_id.to_string(),
            conversation_id: conversation_id.to_string(),
            generation,
            turn_id: turn_id.map(ToOwned::to_owned),
            payload_json,
            status: resolution.status_str().to_string(),
            created_at: created_at.to_string(),
            resolved_at: Some(chrono::Utc::now().to_rfc3339()),
        };
        if let Err(err) = store.upsert_pending_permission(&record) {
            log::warn!(
                "Failed SQLite resolution update for permission {permission_id} (conversation {conversation_id}): {err}"
            );
        }
    }

    fn broadcast_dismissal(
        &self,
        request_id: String,
        conversation_id: String,
        generation: u64,
        resolution: PermissionResolution,
    ) {
        let event = PermissionDismissedEvent {
            request_id,
            conversation_id,
            generation,
            resolution,
        };
        let _ = self.dismissal_tx.send(event.clone());
        let listeners = self
            .dismissal_listeners
            .lock()
            .map(|l| l.clone())
            .unwrap_or_default();
        for listener in listeners {
            listener(event.clone());
        }
    }

    /// Approve `session_id`'s submission for `gate` without prompting.
    pub(crate) fn bind_gate(&self, session_id: &str, gate: LocalChatGateBinding) {
        if let Ok(mut bindings) = self.gate_bindings.lock() {
            bindings.insert(session_id.to_string(), gate);
        }
    }

    /// Bind `gate` unless `session_id` is already bound to its execution.
    /// Returns whether the binding changed, so a duplicate refresh for the
    /// same waiting execution delivers nothing.
    pub(crate) fn rebind_gate(&self, session_id: &str, gate: LocalChatGateBinding) -> bool {
        let Ok(mut bindings) = self.gate_bindings.lock() else {
            return false;
        };
        if bindings
            .get(session_id)
            .is_some_and(|bound| bound.execution_id == gate.execution_id)
        {
            return false;
        }
        bindings.insert(session_id.to_string(), gate);
        true
    }

    pub(crate) fn unbind_gate(&self, session_id: &str) {
        if let Ok(mut bindings) = self.gate_bindings.lock() {
            bindings.remove(session_id);
        }
    }

    #[cfg(test)]
    pub(crate) fn has_gate_binding(&self, session_id: &str) -> bool {
        self.gate_bindings
            .lock()
            .is_ok_and(|bindings| bindings.contains_key(session_id))
    }

    fn gate_allows(&self, session_id: &str, command: &str) -> bool {
        self.gate_bindings.lock().is_ok_and(|bindings| {
            bindings
                .get(session_id)
                .is_some_and(|gate| gate.allows_command(command))
        })
    }

    pub(crate) fn pending_harness_control_count_for_session(&self, session_id: &str) -> usize {
        self.pending_harness_controls
            .lock()
            .map(|pending| {
                pending
                    .values()
                    .filter(|pending| pending.session_id == session_id)
                    .count()
            })
            .unwrap_or_default()
    }

    pub fn queue_harness_control_for_tests(
        &self,
        session_id: &str,
        request: ControlRequestEnvelope,
    ) -> tokio::sync::oneshot::Receiver<LocalPermissionDecision> {
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        let conversation_id = self.conversation_id_for_session(session_id);
        let generation = self.current_generation(&conversation_id);
        let event = harness_permission_event(session_id, &request).unwrap_or_else(|_| {
            PermissionRequestEvent {
                scope: None,
                question_presentation: None,
                request_id: request.request_id.to_string(),
                session_id: Some(session_id.to_string()),
                turn_id: request.turn_id.as_ref().map(ToString::to_string),
                thread_id: request.thread_id.as_ref().map(ToString::to_string),
                is_root: request.is_root.unwrap_or(true),
                tool_name: "Approval".to_string(),
                tool_use_id: request.request_id.to_string(),
                input: serde_json::json!({}),
                message: None,
                questions: None,
                input_error: None,
            }
        });
        let created_at = chrono::Utc::now().to_rfc3339();
        let turn_id = request.turn_id.as_ref().map(ToString::to_string);
        self.persist_pending_in_store(
            request.request_id.as_str(),
            &conversation_id,
            generation,
            turn_id.as_deref(),
            &event,
            &created_at,
        );
        self.pending_harness_controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                request.request_id.to_string(),
                PendingHarnessControl {
                    session_id: session_id.to_string(),
                    conversation_id,
                    generation,
                    turn_id,
                    request,
                    event,
                    created_at,
                    response_tx,
                },
            );
        response_rx
    }

    #[allow(clippy::too_many_lines)]
    pub async fn request_harness_control(
        &self,
        backend_session_id: &str,
        permission_emitter: Option<crate::harness::PermissionEventEmitter>,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        if requested_command(&request)
            .is_some_and(|command| self.gate_allows(backend_session_id, command))
        {
            return local_decision_to_control_resolution(&request, allow_decision(None));
        }
        let permission_emitter = permission_emitter.ok_or_else(|| {
            HarnessError::Control(
                "Permission event emitter is unavailable for a control request".into(),
            )
        })?;
        let request_id = request.request_id.to_string();
        let event = harness_permission_event(backend_session_id, &request)?;
        let conversation_id = self.conversation_id_for_session(backend_session_id);
        let generation = self.current_generation(&conversation_id);
        let turn_id = request.turn_id.as_ref().map(ToString::to_string);
        let created_at = chrono::Utc::now().to_rfc3339();
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        {
            let mut pending = self.pending_harness_controls.lock().map_err(|_| {
                HarnessError::Control("permission responder lock is poisoned".into())
            })?;
            if pending.contains_key(&request_id) {
                return Err(HarnessError::Control(format!(
                    "duplicate permission request id: {request_id}"
                )));
            }
            pending.insert(
                request_id.clone(),
                PendingHarnessControl {
                    session_id: backend_session_id.to_string(),
                    conversation_id: conversation_id.clone(),
                    generation,
                    turn_id: turn_id.clone(),
                    request: request.clone(),
                    event: event.clone(),
                    created_at: created_at.clone(),
                    response_tx,
                },
            );
        }
        self.persist_pending_in_store(
            &request_id,
            &conversation_id,
            generation,
            turn_id.as_deref(),
            &event,
            &created_at,
        );
        let _cleanup = PendingHarnessControlCleanup {
            request_id: request_id.clone(),
            bridge: self.clone(),
        };
        // Best-effort live broadcast: if no client is currently connected or
        // the emitter returns an error, the request remains pending in the
        // registry and SQLite WAL for reconnect discovery.
        if let Err(error) = permission_emitter(event.clone()) {
            log::debug!(
                "Permission request {request_id} queued without active live subscriber: {error}"
            );
        }
        let effective_timeout = request
            .timeout_ms
            .map(std::time::Duration::from_millis)
            .or(self.request_timeout);
        let mut response_rx = response_rx;
        let decision = match effective_timeout {
            Some(timeout) => match tokio::time::timeout(timeout, &mut response_rx).await {
                Ok(Ok(decision)) => decision,
                Ok(Err(_)) => {
                    return Err(HarnessError::Control(
                        "permission request was cancelled".to_string(),
                    ));
                }
                Err(_) => {
                    let removed = self
                        .pending_harness_controls
                        .lock()
                        .ok()
                        .and_then(|mut pending| pending.remove(&request_id));
                    if removed.is_some() {
                        let resolution = PermissionResolution::FailedClosed {
                            cause: FailClosedCause::Timeout,
                        };
                        self.persist_resolved_in_store(
                            &request_id,
                            &conversation_id,
                            generation,
                            turn_id.as_deref(),
                            &event,
                            &created_at,
                            &resolution,
                        );
                        self.broadcast_dismissal(
                            request_id,
                            conversation_id,
                            generation,
                            resolution.clone(),
                        );
                        resolution.to_local_decision(None)
                    } else {
                        response_rx.await.map_err(|_| {
                            HarnessError::Control("permission request was cancelled".to_string())
                        })?
                    }
                }
            },
            None => response_rx.await.map_err(|_| {
                HarnessError::Control("permission request was cancelled".to_string())
            })?,
        };
        local_decision_to_control_resolution(&request, decision)
    }

    #[cfg(unix)]
    fn bind_permission_socket(
        session_id: &str,
    ) -> Result<
        (
            std::path::PathBuf,
            std::path::PathBuf,
            std::os::unix::net::UnixListener,
        ),
        String,
    > {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        let path = Self::permission_socket_path(session_id);
        let path_len = path.as_os_str().as_bytes().len();
        if path_len >= MAX_UNIX_SOCKET_PATH_BYTES {
            return Err(format!(
                "permission socket path is {path_len} bytes; must be shorter than {MAX_UNIX_SOCKET_PATH_BYTES}: {:?}",
                path
            ));
        }

        let directory = path
            .parent()
            .ok_or_else(|| format!("permission socket path has no parent: {:?}", path))?
            .to_path_buf();
        Self::prepare_permission_socket_directory(&directory)?;
        if let Err(err) = std::fs::remove_file(&path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("failed to remove stale permission socket: {err}"));
            }
        }

        let listener = UnixListener::bind(&path)
            .map_err(|err| format!("failed to bind permission socket {:?}: {err}", path))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|err| format!("failed to set permission socket mode: {err}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|err| format!("failed to set permission socket nonblocking: {err}"))?;
        Ok((path, directory, listener))
    }

    #[cfg(unix)]
    pub(crate) fn start_socket(
        &self,
        session_id: &str,
        permission_emitter: crate::harness::PermissionEventEmitter,
    ) -> Result<PermissionSocketGuard, String> {
        let (path, directory, listener) = Self::bind_permission_socket(session_id)?;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let session_id_for_listener = session_id.to_string();
        let bridge = self.clone();

        std::thread::spawn(move || {
            while !stop_for_thread.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        let permission_emitter = permission_emitter.clone();
                        let session_id = session_id_for_listener.clone();
                        let bridge = bridge.clone();
                        std::thread::spawn(move || {
                            bridge.handle_permission_socket_connection(
                                stream,
                                session_id,
                                permission_emitter,
                            );
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(err) => {
                        log::error!("vtb-gate permission socket accept failed: {}", err);
                        break;
                    }
                }
            }
        });

        Ok(PermissionSocketGuard {
            path,
            directory,
            stop,
        })
    }

    #[cfg(unix)]
    fn permission_socket_path(session_id: &str) -> std::path::PathBuf {
        use std::os::unix::ffi::OsStrExt;

        let directory_name = format!("vtbg-{}", Self::short_socket_id(session_id));
        let temp_path = std::env::temp_dir().join(&directory_name).join("p.sock");
        if temp_path.as_os_str().as_bytes().len() < MAX_UNIX_SOCKET_PATH_BYTES {
            return temp_path;
        }

        std::path::PathBuf::from("/tmp")
            .join(directory_name)
            .join("p.sock")
    }

    #[cfg(unix)]
    fn short_socket_id(session_id: &str) -> String {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in session_id.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    #[cfg(unix)]
    fn prepare_permission_socket_directory(directory: &std::path::Path) -> Result<(), String> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

        match std::fs::symlink_metadata(directory) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(format!(
                        "permission socket directory must not be a symlink: {:?}",
                        directory
                    ));
                }
                if !metadata.is_dir() {
                    return Err(format!(
                        "permission socket directory path is not a directory: {:?}",
                        directory
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                builder.mode(0o700);
                if let Err(create_err) = builder.create(directory) {
                    if create_err.kind() != std::io::ErrorKind::AlreadyExists {
                        return Err(format!(
                            "failed to create permission socket directory {:?}: {create_err}",
                            directory
                        ));
                    }
                }
            }
            Err(err) => {
                return Err(format!(
                    "failed to inspect permission socket directory {:?}: {err}",
                    directory
                ));
            }
        }

        let metadata = std::fs::symlink_metadata(directory).map_err(|err| {
            format!(
                "failed to inspect permission socket directory {:?}: {err}",
                directory
            )
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(format!(
                "permission socket directory must be a real directory: {:?}",
                directory
            ));
        }
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).map_err(|err| {
            format!(
                "failed to set permission socket directory mode {:?}: {err}",
                directory
            )
        })
    }

    #[cfg(unix)]
    fn read_permission_socket_request(
        stream: &mut std::os::unix::net::UnixStream,
    ) -> Result<PermissionSocketRequest, String> {
        stream
            .set_nonblocking(false)
            .map_err(|err| format!("failed to make permission socket blocking: {err}"))?;
        stream
            .set_read_timeout(Some(PERMISSION_SOCKET_READ_TIMEOUT))
            .map_err(|err| format!("failed to set permission socket read timeout: {err}"))?;
        let reader_stream = stream
            .try_clone()
            .map_err(|err| format!("failed to clone permission socket stream: {err}"))?;
        let mut reader = std::io::BufReader::new(reader_stream);
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|err| format!("failed to read permission socket request: {err}"))?;
        if bytes == 0 {
            return Err("permission socket closed before a request was sent".to_string());
        }
        serde_json::from_str(line.trim_end())
            .map_err(|err| format!("invalid permission socket request: {err}"))
    }

    #[cfg(unix)]
    fn socket_permission_event(
        request: PermissionSocketRequest,
        session_id: String,
    ) -> PermissionRequestEvent {
        let (questions, input_error) = if request.tool_name == ASK_USER_QUESTION_TOOL {
            match parse_ask_user_question_input(&request.input) {
                Ok(questions) => (Some(questions), None),
                Err(error) => {
                    log::warn!(
                        "Malformed AskUserQuestion permission request {}: {}",
                        request.request_id,
                        error
                    );
                    (None, Some(error))
                }
            }
        } else {
            (None, None)
        };
        PermissionRequestEvent {
            scope: None,
            question_presentation: None,
            request_id: request.request_id,
            session_id: Some(session_id),
            turn_id: None,
            thread_id: None,
            is_root: true,
            message: Some(format!("{} needs approval", request.tool_name)),
            tool_name: request.tool_name,
            tool_use_id: request.tool_use_id,
            input: request.input,
            questions,
            input_error,
        }
    }

    #[cfg(unix)]
    fn handle_permission_socket_connection(
        &self,
        mut stream: std::os::unix::net::UnixStream,
        session_id: String,
        permission_emitter: crate::harness::PermissionEventEmitter,
    ) {
        let request = match Self::read_permission_socket_request(&mut stream) {
            Ok(request) => request,
            Err(message) => {
                let _ = Self::write_permission_socket_error(&mut stream, message);
                return;
            }
        };

        if request.tool_name == "Bash"
            && request
                .input
                .get("command")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|command| self.gate_allows(&session_id, command))
        {
            let decision = allow_decision(Some(request.input));
            if let Err(err) = Self::write_permission_socket_decision(&mut stream, &decision) {
                log::warn!("Failed to approve gate submission over the permission socket: {err}");
            }
            return;
        }

        let request_id = request.request_id.clone();
        let tool_name = request.tool_name.clone();
        let input = request.input.clone();
        let event = Self::socket_permission_event(request, session_id.clone());
        let (response_tx, response_rx) = std::sync::mpsc::channel();
        if let Err(message) = self.register_pending_request(
            &request_id,
            &session_id,
            &tool_name,
            &input,
            event.clone(),
            response_tx,
        ) {
            let _ = Self::write_permission_socket_error(&mut stream, message);
            return;
        }

        // Best-effort live broadcast: if no client is connected, keep the
        // request pending in the registry and SQLite WAL for reconnect.
        if let Err(err) = permission_emitter(event) {
            log::debug!(
                "Socket permission request {request_id} queued without active live subscriber: {err}"
            );
        }

        self.await_permission_socket_decision(&mut stream, &request_id, response_rx);
    }

    #[cfg(unix)]
    #[allow(clippy::too_many_lines)]
    fn await_permission_socket_decision(
        &self,
        stream: &mut std::os::unix::net::UnixStream,
        request_id: &str,
        response_rx: std::sync::mpsc::Receiver<LocalPermissionDecision>,
    ) {
        let _ = stream.set_nonblocking(true);
        let mut peer_probe = [0u8; 1];
        let started_at = std::time::Instant::now();
        loop {
            if let Some(timeout) = self.request_timeout {
                if started_at.elapsed() >= timeout {
                    if let Some(removed) = self.take_pending_socket_request(request_id) {
                        let resolution = PermissionResolution::FailedClosed {
                            cause: FailClosedCause::Timeout,
                        };
                        self.persist_resolved_in_store(
                            request_id,
                            &removed.conversation_id,
                            removed.generation,
                            removed.turn_id.as_deref(),
                            &removed.event,
                            &removed.created_at,
                            &resolution,
                        );
                        self.broadcast_dismissal(
                            request_id.to_string(),
                            removed.conversation_id,
                            removed.generation,
                            resolution.clone(),
                        );
                        let _ = stream.set_nonblocking(false);
                        let _ = Self::write_permission_socket_decision(
                            stream,
                            &resolution.to_local_decision(None),
                        );
                    }
                    return;
                }
            }
            match response_rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(decision) => {
                    let _ = stream.set_nonblocking(false);
                    if let Err(err) = Self::write_permission_socket_decision(stream, &decision) {
                        let _ = Self::write_permission_socket_error(
                            stream,
                            format!("failed to serialize permission decision: {err}"),
                        );
                    }
                    return;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    match std::io::Read::read(stream, &mut peer_probe) {
                        Ok(0) => {
                            if let Some(removed) = self.take_pending_socket_request(request_id) {
                                let resolution = PermissionResolution::FailedClosed {
                                    cause: FailClosedCause::ProviderDisconnected,
                                };
                                self.persist_resolved_in_store(
                                    request_id,
                                    &removed.conversation_id,
                                    removed.generation,
                                    removed.turn_id.as_deref(),
                                    &removed.event,
                                    &removed.created_at,
                                    &resolution,
                                );
                                self.broadcast_dismissal(
                                    request_id.to_string(),
                                    removed.conversation_id,
                                    removed.generation,
                                    resolution,
                                );
                            }
                            return;
                        }
                        Ok(_) => {}
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                            ) => {}
                        Err(_) => {
                            if let Some(removed) = self.take_pending_socket_request(request_id) {
                                let resolution = PermissionResolution::FailedClosed {
                                    cause: FailClosedCause::ProviderDisconnected,
                                };
                                self.persist_resolved_in_store(
                                    request_id,
                                    &removed.conversation_id,
                                    removed.generation,
                                    removed.turn_id.as_deref(),
                                    &removed.event,
                                    &removed.created_at,
                                    &resolution,
                                );
                                self.broadcast_dismissal(
                                    request_id.to_string(),
                                    removed.conversation_id,
                                    removed.generation,
                                    resolution,
                                );
                            }
                            return;
                        }
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = Self::write_permission_socket_error(
                        stream,
                        "permission request was cancelled".to_string(),
                    );
                    return;
                }
            }
        }
    }

    #[cfg(unix)]
    #[allow(clippy::too_many_arguments)]
    fn register_pending_request(
        &self,
        request_id: &str,
        session_id: &str,
        tool_name: &str,
        input: &serde_json::Value,
        event: PermissionRequestEvent,
        response_tx: std::sync::mpsc::Sender<LocalPermissionDecision>,
    ) -> Result<(), String> {
        let conversation_id = self.conversation_id_for_session(session_id);
        let generation = self.current_generation(&conversation_id);
        let turn_id = event.turn_id.clone();
        let created_at = chrono::Utc::now().to_rfc3339();
        {
            let mut pending = self
                .pending_permissions
                .lock()
                .map_err(|_| "permission responder lock is poisoned".to_string())?;
            if pending.contains_key(request_id) {
                return Err(format!("duplicate permission request id: {request_id}"));
            }
            pending.insert(
                request_id.to_string(),
                PendingPermission {
                    session_id: session_id.to_string(),
                    conversation_id: conversation_id.clone(),
                    generation,
                    turn_id: turn_id.clone(),
                    tool_name: tool_name.to_string(),
                    input: input.clone(),
                    event: event.clone(),
                    created_at: created_at.clone(),
                    response_tx,
                },
            );
        }
        self.persist_pending_in_store(
            request_id,
            &conversation_id,
            generation,
            turn_id.as_deref(),
            &event,
            &created_at,
        );
        Ok(())
    }

    #[cfg(unix)]
    fn take_pending_socket_request(&self, request_id: &str) -> Option<PendingPermission> {
        self.pending_permissions
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(request_id))
    }

    #[cfg(unix)]
    fn write_permission_socket_error(
        stream: &mut std::os::unix::net::UnixStream,
        message: String,
    ) -> std::io::Result<()> {
        Self::write_permission_socket_decision(
            stream,
            &LocalPermissionDecision {
                behavior: "deny".to_string(),
                message: Some(message),
                updated_input: None,
            },
        )
    }

    #[cfg(unix)]
    fn write_permission_socket_decision(
        stream: &mut std::os::unix::net::UnixStream,
        decision: &LocalPermissionDecision,
    ) -> std::io::Result<()> {
        let line = serde_json::to_string(decision).map_err(std::io::Error::other)?;
        stream.write_all(line.as_bytes())?;
        stream.write_all(b"\n")?;
        stream.flush()
    }

    /// Resolve a pending permission or user question using the typed
    /// [`PermissionResolution`] discriminated union. Enforces generation
    /// scoping, single-resolution, SQLite WAL persistence, and broadcast
    /// dismissal to all subscribers.
    #[allow(clippy::too_many_lines)]
    pub fn resolve_permission_decision(
        &self,
        request_id: &str,
        expected_generation: Option<u64>,
        resolution: PermissionResolution,
    ) -> Result<PermissionResolution, PermissionBridgeError> {
        // Try socket-based pending_permissions first.
        let maybe_socket_pending = {
            let mut pending = self.pending_permissions.lock().map_err(|_| {
                PermissionBridgeError::Internal("permission responder lock is poisoned".to_string())
            })?;
            if let Some(request) = pending.get(request_id) {
                let active_gen = self.current_generation(&request.conversation_id);
                if expected_generation.is_some_and(|g| g != request.generation)
                    || request.generation != active_gen
                {
                    return Err(PermissionBridgeError::Invalid(format!(
                        "stale permission generation for {request_id}"
                    )));
                }
                let local_decision = resolution.to_local_decision(Some(&request.input));
                if request.tool_name == ASK_USER_QUESTION_TOOL {
                    validate_ask_user_question_decision(&request.input, &local_decision)
                        .map_err(PermissionBridgeError::Invalid)?;
                }
                pending.remove(request_id).map(|p| (p, local_decision))
            } else {
                None
            }
        };

        if let Some((pending, local_decision)) = maybe_socket_pending {
            self.persist_resolved_in_store(
                request_id,
                &pending.conversation_id,
                pending.generation,
                pending.turn_id.as_deref(),
                &pending.event,
                &pending.created_at,
                &resolution,
            );
            let send_result = pending.response_tx.send(local_decision);
            self.broadcast_dismissal(
                request_id.to_string(),
                pending.conversation_id,
                pending.generation,
                resolution.clone(),
            );
            send_result.map_err(|_| PermissionBridgeError::Unavailable)?;
            return Ok(resolution);
        }

        // Otherwise resolve from harness controls.
        let (pending, local_decision) = {
            let mut pending_controls = self.pending_harness_controls.lock().map_err(|_| {
                PermissionBridgeError::Internal("permission responder lock is poisoned".into())
            })?;
            let request = pending_controls
                .get(request_id)
                .ok_or_else(|| PermissionBridgeError::NotFound(request_id.to_string()))?;
            let active_gen = self.current_generation(&request.conversation_id);
            if expected_generation.is_some_and(|g| g != request.generation)
                || request.generation != active_gen
            {
                return Err(PermissionBridgeError::Invalid(format!(
                    "stale permission generation for {request_id}"
                )));
            }
            let local_decision = resolution.to_local_decision(None);
            if matches!(request.request.request, ControlRequest::UserQuestion { .. }) {
                validate_harness_question_decision(&request.request, &local_decision)
                    .map_err(PermissionBridgeError::Invalid)?;
            }
            let removed = pending_controls
                .remove(request_id)
                .ok_or_else(|| PermissionBridgeError::NotFound(request_id.to_string()))?;
            (removed, local_decision)
        };
        self.persist_resolved_in_store(
            request_id,
            &pending.conversation_id,
            pending.generation,
            pending.turn_id.as_deref(),
            &pending.event,
            &pending.created_at,
            &resolution,
        );
        let send_result = pending.response_tx.send(local_decision);
        self.broadcast_dismissal(
            request_id.to_string(),
            pending.conversation_id,
            pending.generation,
            resolution.clone(),
        );
        send_result.map_err(|_| PermissionBridgeError::Unavailable)?;
        Ok(resolution)
    }

    pub fn resolve_permission_request(
        &self,
        request_id: &str,
        decision: LocalPermissionDecision,
    ) -> Result<serde_json::Value, PermissionBridgeError> {
        let is_question = {
            let socket_q = self.pending_permissions.lock().ok().and_then(|p| {
                p.get(request_id)
                    .map(|r| r.tool_name == ASK_USER_QUESTION_TOOL)
            });
            let harness_q = self.pending_harness_controls.lock().ok().and_then(|p| {
                p.get(request_id)
                    .map(|r| matches!(r.request.request, ControlRequest::UserQuestion { .. }))
            });
            socket_q.or(harness_q).unwrap_or(false)
        };
        // Preserve exact validation error for socket AskUserQuestion when
        // questions field is tampered with.
        if is_question && decision.behavior == "allow" {
            if let Ok(pending) = self.pending_permissions.lock() {
                if let Some(req) = pending.get(request_id) {
                    validate_ask_user_question_decision(&req.input, &decision)
                        .map_err(PermissionBridgeError::Invalid)?;
                }
            }
        }
        let resolution = PermissionResolution::from_local_decision(decision.clone(), is_question)
            .map_err(PermissionBridgeError::Invalid)?;
        self.resolve_permission_decision(request_id, None, resolution)?;
        serde_json::to_value(decision)
            .map_err(|err| PermissionBridgeError::Internal(err.to_string()))
    }

    #[allow(clippy::too_many_lines)]
    pub fn fail_pending_permissions_for_session_with_cause(
        &self,
        session_id: &str,
        cause: FailClosedCause,
        cancellation_message: impl Into<String>,
    ) {
        let cancellation_message = cancellation_message.into();
        let resolution = PermissionResolution::FailedClosed { cause };
        let pending_for_session = {
            let mut pending = match self.pending_permissions.lock() {
                Ok(pending) => pending,
                Err(_) => return,
            };
            let request_ids: Vec<String> = pending
                .iter()
                .filter(|(_request_id, pending)| {
                    pending.session_id == session_id || pending.conversation_id == session_id
                })
                .map(|(request_id, _pending)| request_id.clone())
                .collect();
            request_ids
                .into_iter()
                .filter_map(|request_id| pending.remove(&request_id).map(|p| (request_id, p)))
                .collect::<Vec<_>>()
        };

        for (request_id, pending) in pending_for_session {
            self.persist_resolved_in_store(
                &request_id,
                &pending.conversation_id,
                pending.generation,
                pending.turn_id.as_deref(),
                &pending.event,
                &pending.created_at,
                &resolution,
            );
            let _ = pending.response_tx.send(LocalPermissionDecision {
                behavior: "deny".to_string(),
                message: Some(cancellation_message.clone()),
                updated_input: None,
            });
            self.broadcast_dismissal(
                request_id,
                pending.conversation_id,
                pending.generation,
                resolution.clone(),
            );
        }

        let pending_controls = {
            let mut pending = match self.pending_harness_controls.lock() {
                Ok(pending) => pending,
                Err(_) => return,
            };
            let request_ids = pending
                .iter()
                .filter(|(_, pending)| {
                    pending.session_id == session_id || pending.conversation_id == session_id
                })
                .map(|(request_id, _)| request_id.clone())
                .collect::<Vec<_>>();
            request_ids
                .into_iter()
                .filter_map(|request_id| pending.remove(&request_id).map(|p| (request_id, p)))
                .collect::<Vec<_>>()
        };
        for (request_id, pending) in pending_controls {
            self.persist_resolved_in_store(
                &request_id,
                &pending.conversation_id,
                pending.generation,
                pending.turn_id.as_deref(),
                &pending.event,
                &pending.created_at,
                &resolution,
            );
            let _ = pending.response_tx.send(LocalPermissionDecision {
                behavior: "deny".into(),
                message: Some(cancellation_message.clone()),
                updated_input: None,
            });
            self.broadcast_dismissal(
                request_id,
                pending.conversation_id,
                pending.generation,
                resolution.clone(),
            );
        }
    }

    pub(crate) fn fail_pending_permissions_for_session(
        &self,
        session_id: &str,
        cancellation_message: impl Into<String>,
    ) {
        self.fail_pending_permissions_for_session_with_cause(
            session_id,
            FailClosedCause::ProviderDisconnected,
            cancellation_message,
        );
    }
}

type RequestParts = (
    String,
    String,
    serde_json::Value,
    Option<String>,
    Option<Vec<crate::events::UserQuestion>>,
);

fn user_question_event_parts(
    request_id: &str,
    questions: &[vertebrae_core::session::UserQuestion],
) -> RequestParts {
    let provider_questions = questions
        .iter()
        .map(|question| {
            serde_json::json!({
                "question": question.prompt,
                "header": question.header.as_deref().unwrap_or("Question"),
                "options": question.options.iter().map(|option| serde_json::json!({
                    "label": option.label,
                    "description": option.description.clone().unwrap_or_default(),
                })).collect::<Vec<_>>(),
                "multiSelect": question.multiple,
            })
        })
        .collect::<Vec<_>>();
    let ui_questions = questions
        .iter()
        .map(|question| crate::events::UserQuestion {
            question: question.prompt.clone(),
            header: question.header.clone().unwrap_or_else(|| "Question".into()),
            options: question
                .options
                .iter()
                .map(|option| crate::events::UserQuestionOption {
                    label: option.label.clone(),
                    description: option.description.clone().unwrap_or_default(),
                })
                .collect(),
            multi_select: question.multiple,
        })
        .collect();
    (
        ASK_USER_QUESTION_TOOL.into(),
        request_id.to_string(),
        serde_json::json!({ "questions": provider_questions }),
        Some("Claude needs an answer".into()),
        Some(ui_questions),
    )
}

fn approval_event_parts(
    request_id: &str,
    approval: &vertebrae_core::session::ApprovalRequest,
) -> RequestParts {
    let details = approval.details.as_ref();
    let tool_name = details
        .and_then(|d| d.get("tool_name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&approval.title)
        .to_string();
    let tool_use_id = details
        .and_then(|d| d.get("tool_use_id"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(request_id)
        .to_string();
    let input = details
        .and_then(|d| d.get("input"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    (
        tool_name,
        tool_use_id,
        input,
        Some(approval.title.clone()),
        None,
    )
}

fn harness_permission_event(
    backend_session_id: &str,
    request: &ControlRequestEnvelope,
) -> Result<crate::events::PermissionRequestEvent, HarnessError> {
    let (tool_name, tool_use_id, input, message, questions) = match &request.request {
        ControlRequest::Approval(approval) => {
            approval_event_parts(request.request_id.as_str(), approval)
        }
        ControlRequest::UserQuestion { questions } => {
            user_question_event_parts(request.request_id.as_str(), questions)
        }
        ControlRequest::PermissionGrant(_) => (
            "PermissionGrant".into(),
            request.request_id.to_string(),
            serde_json::json!({}),
            Some("Claude needs additional permissions".into()),
            None,
        ),
    };
    let presentation = request.presentation.as_ref();
    Ok(crate::events::PermissionRequestEvent {
        scope: None,
        question_presentation: presentation
            .and_then(|value| value.question_presentation)
            .map(|kind| match kind {
                vertebrae_core::session::QuestionPresentation::Approval => {
                    crate::events::QuestionPresentation::Approval
                }
                vertebrae_core::session::QuestionPresentation::FixedChoice => {
                    crate::events::QuestionPresentation::FixedChoice
                }
            }),
        request_id: request.request_id.to_string(),
        session_id: Some(backend_session_id.to_string()),
        turn_id: request.turn_id.as_ref().map(ToString::to_string),
        thread_id: request.thread_id.as_ref().map(ToString::to_string),
        is_root: request.is_root.unwrap_or(true),
        tool_name: presentation
            .and_then(|value| value.tool_name.clone())
            .unwrap_or(tool_name),
        tool_use_id: presentation
            .and_then(|value| value.tool_call_id.as_ref().map(ToString::to_string))
            .unwrap_or(tool_use_id),
        input: presentation
            .and_then(|value| value.input.clone())
            .unwrap_or(input),
        message: presentation
            .and_then(|value| value.message.clone())
            .or(message),
        questions,
        input_error: None,
    })
}

fn validate_harness_question_decision(
    request: &ControlRequestEnvelope,
    decision: &LocalPermissionDecision,
) -> Result<(), String> {
    if decision.behavior != "allow" {
        return Ok(());
    }
    let answers = decision
        .updated_input
        .as_ref()
        .and_then(|input| input.get("answers"))
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "AskUserQuestion updatedInput requires an answers object".to_string())?;
    let ControlRequest::UserQuestion { questions } = &request.request else {
        return Err("question validation received a non-question request".into());
    };
    for question in questions {
        let answer = answers
            .get(&question.prompt)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                format!(
                    "AskUserQuestion answer for exact question text {:?} must be a string",
                    question.prompt
                )
            })?;
        if !question.free_form && !question.options.iter().any(|option| option.label == answer) {
            return Err("Select one of the choices supplied by the agent.".into());
        }
    }
    Ok(())
}

/// An approval, optionally replacing the tool input.
fn allow_decision(updated_input: Option<serde_json::Value>) -> LocalPermissionDecision {
    LocalPermissionDecision {
        behavior: "allow".to_string(),
        message: None,
        updated_input,
    }
}

/// The shell command a command-execution approval would run: Codex reports
/// it in the request params, Claude in the tool input.
fn requested_command(request: &ControlRequestEnvelope) -> Option<&str> {
    let ControlRequest::Approval(approval) = &request.request else {
        return None;
    };
    if approval.category != ApprovalCategory::CommandExecution {
        return None;
    }
    let details = approval.details.as_ref();
    details
        .and_then(|details| details.get("command"))
        .or_else(|| details?.get("input")?.get("command"))
        .or_else(|| {
            request
                .presentation
                .as_ref()?
                .input
                .as_ref()?
                .get("command")
        })
        .and_then(serde_json::Value::as_str)
}

pub fn local_decision_to_control_resolution(
    request: &ControlRequestEnvelope,
    decision: LocalPermissionDecision,
) -> Result<ControlResolution, HarnessError> {
    let control_decision = if decision.behavior == "allow" {
        match &request.request {
            ControlRequest::UserQuestion { questions } => {
                let answers = decision
                    .updated_input
                    .as_ref()
                    .and_then(|input| input.get("answers"))
                    .and_then(serde_json::Value::as_object)
                    .ok_or_else(|| {
                        HarnessError::Control(
                            "AskUserQuestion updatedInput requires an answers object".into(),
                        )
                    })?;
                ControlDecision::QuestionsAnswered(
                    questions
                        .iter()
                        .map(|question| {
                            let answer = answers
                                .get(&question.prompt)
                                .and_then(serde_json::Value::as_str);
                            QuestionAnswer {
                                question_id: question.id.clone(),
                                selected_option_ids: if question.free_form {
                                    Vec::new()
                                } else {
                                    question
                                        .options
                                        .iter()
                                        .filter(|option| Some(option.label.as_str()) == answer)
                                        .map(|option| option.id.clone())
                                        .collect()
                                },
                                free_form: answer.filter(|_| question.free_form).map(str::to_owned),
                            }
                        })
                        .collect(),
                )
            }
            ControlRequest::Approval(_) | ControlRequest::PermissionGrant(_) => decision
                .updated_input
                .map(ControlDecision::Modified)
                .unwrap_or(ControlDecision::AllowOnce),
        }
    } else {
        ControlDecision::Deny
    };
    Ok(ControlResolution {
        request_id: request.request_id.clone(),
        source: ResolutionSource::Consumer,
        decision: Some(control_decision),
        message: decision.message,
    })
}

#[cfg(test)]
mod tests;
