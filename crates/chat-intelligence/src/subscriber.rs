//! Decoupled background chat-intelligence subscriber for `vtb-daemon`.
//!
//! Subscribes to `crates/chat-runtime`'s `ChatRuntimeEvent` stream, drives
//! turn-end attention and tool-activity classification through the verified
//! [`ClassifierCoordinator`] state machine, bounds global in-flight inference
//! concurrency, rejects stale turns and manual overrides, cancels cleanly on
//! session close, and persists results through `LocalChatStore` without
//! requiring the GUI to stay open.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, Semaphore};
use tokio::task::{AbortHandle, JoinHandle};
use vertebrae_chat_runtime::{
    store::LocalChatStore, ChatRuntimeEvent, LocalChatEvent, LocalChatSessionEndEvent,
    LocalChatTextEvent, LocalChatToolCallEvent, LocalChatTurnStartedEvent,
};
use vertebrae_project_registry::ProjectRegistry;
use vertebrae_sacrum_client::VertebraeConfigFile;

use crate::association::{resolve_chat_association, AssociationInput, AssociationResult};
use crate::attention::{self, TurnAttention};
use crate::state_machine::{
    ClassifierCoordinator, ClassifierEffect, ClassifierEvent, ClassifierState,
};
use crate::tool_activity::{self, Classification, MAX_PERSISTED_CLASSIFICATIONS};
use crate::IntelligenceError;

pub const CLASSIFICATIONS_SIDECAR_KIND: &str = "chat_classifications";
pub const ASSOCIATIONS_SIDECAR_KIND: &str = "chat_associations";

/// Configuration for [`ChatIntelligenceSubscriber`].
#[derive(Debug, Clone)]
pub struct IntelligenceConfig {
    pub max_in_flight: usize,
    pub debounce: Duration,
    pub max_persisted_classifications: usize,
}

impl Default for IntelligenceConfig {
    fn default() -> Self {
        Self {
            max_in_flight: 2,
            debounce: Duration::from_millis(150),
            max_persisted_classifications: MAX_PERSISTED_CLASSIFICATIONS,
        }
    }
}

/// Manual user selection overriding background association inference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualAssociationOverride {
    pub entity_id: Option<String>,
    pub worktree_path: Option<String>,
}

/// Injectable inference backend for production (`DefaultIntelligenceBackend`)
/// and deterministic tests.
#[async_trait]
pub trait IntelligenceBackend: Send + Sync {
    async fn classify_attention(
        &self,
        turn_key: &str,
        message: &str,
        persisted: &[Classification],
    ) -> Result<attention::Judgement, IntelligenceError>;

    async fn classify_tool_operations(
        &self,
        commands: Vec<String>,
        persisted: &[Classification],
    ) -> Result<(Vec<Vec<String>>, Vec<Classification>), IntelligenceError>;

    async fn resolve_association(
        &self,
        input: AssociationInput,
    ) -> Result<AssociationResult, IntelligenceError>;
}

/// Default production backend backed by shared `VertebraeConfigFile` settings.
pub struct DefaultIntelligenceBackend {
    projects: ProjectRegistry,
}

impl DefaultIntelligenceBackend {
    async fn load_config() -> Result<VertebraeConfigFile, IntelligenceError> {
        tokio::task::spawn_blocking(vertebrae_sacrum_client::load_config_file)
            .await
            .map_err(|_| IntelligenceError::new("Could not load decision settings."))?
            .map_err(|_| IntelligenceError::new("Could not load decision settings."))
    }
}

#[async_trait]
impl IntelligenceBackend for DefaultIntelligenceBackend {
    async fn classify_attention(
        &self,
        turn_key: &str,
        message: &str,
        persisted: &[Classification],
    ) -> Result<attention::Judgement, IntelligenceError> {
        attention::validate_turn_key(turn_key)?;
        let config = Self::load_config().await?;
        let fp = attention::fingerprint(&config)?;
        let judge = match attention::decision_judge(&config) {
            Ok(judge) => judge,
            Err(error) => {
                tracing::warn!(
                    target: attention::LOG_TARGET,
                    event = "fallback",
                    reason = %attention::failure(&error)
                );
                None
            }
        };
        Ok(attention::judge_turn(
            judge.as_ref().map(|j| j as &dyn attention::TurnJudge),
            &fp,
            (turn_key, message),
            persisted,
            true,
        )
        .await)
    }

    async fn classify_tool_operations(
        &self,
        commands: Vec<String>,
        persisted: &[Classification],
    ) -> Result<(Vec<Vec<String>>, Vec<Classification>), IntelligenceError> {
        tool_activity::validate_commands(&commands)?;
        let _admission = tool_activity::try_acquire_admission()?;
        let config = Self::load_config().await?;
        tool_activity::classify_durable(config, commands, persisted.to_vec()).await
    }

    async fn resolve_association(
        &self,
        input: AssociationInput,
    ) -> Result<AssociationResult, IntelligenceError> {
        resolve_chat_association(&self.projects, input).await
    }
}

struct SessionSlot {
    coordinator: Arc<ClassifierCoordinator>,
    turn_seq: u64,
    latest_assistant_text: String,
    pending_tool_commands: Vec<String>,
    pending_job: Option<TurnClassificationJob>,
    debounce_task: Option<AbortHandle>,
    in_flight_task: Option<AbortHandle>,
}

impl SessionSlot {
    fn new() -> Self {
        Self {
            coordinator: Arc::new(ClassifierCoordinator::new(1)),
            turn_seq: 0,
            latest_assistant_text: String::new(),
            pending_tool_commands: Vec::new(),
            pending_job: None,
            debounce_task: None,
            in_flight_task: None,
        }
    }

    fn abort_all_tasks(&mut self) {
        self.pending_job = None;
        if let Some(handle) = self.debounce_task.take() {
            handle.abort();
        }
        if let Some(handle) = self.in_flight_task.take() {
            handle.abort();
        }
    }
}

/// Decoupled daemon subscriber attaching association, tool-activity, and
/// turn-attention classifiers onto `crates/chat-runtime`'s event stream.
pub struct ChatIntelligenceSubscriber {
    store: Arc<LocalChatStore>,
    backend: Arc<dyn IntelligenceBackend>,
    config: IntelligenceConfig,
    concurrency: Arc<Semaphore>,
    sessions: Mutex<BTreeMap<String, SessionSlot>>,
}

impl ChatIntelligenceSubscriber {
    pub fn new(
        store: Arc<LocalChatStore>,
        backend: Arc<dyn IntelligenceBackend>,
        config: IntelligenceConfig,
    ) -> Self {
        let permits = config.max_in_flight.max(1);
        Self {
            store,
            backend,
            config,
            concurrency: Arc::new(Semaphore::new(permits)),
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn with_defaults(store: Arc<LocalChatStore>) -> Self {
        let projects = store.project_registry();
        Self::new(
            store,
            Arc::new(DefaultIntelligenceBackend { projects }),
            IntelligenceConfig::default(),
        )
    }

    fn lock_sessions(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, SessionSlot>> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Snapshot of the classifier state machine for a session, if tracked.
    pub fn session_state(&self, session_id: &str) -> Option<ClassifierState> {
        self.lock_sessions()
            .get(session_id)
            .map(|slot| slot.coordinator.state())
    }

    /// Read persisted classifications for `session_id` from `LocalChatStore`.
    pub fn persisted_classifications(&self, session_id: &str) -> Vec<Classification> {
        let Ok(rows) = self
            .store
            .list_catalog_sidecars(CLASSIFICATIONS_SIDECAR_KIND)
        else {
            return Vec::new();
        };
        rows.into_iter()
            .find(|(key, _)| key == session_id)
            .and_then(|(_, val)| serde_json::from_value::<Vec<Classification>>(val).ok())
            .unwrap_or_default()
    }

    /// Read persisted manual/inferred association override for `session_id`.
    pub fn persisted_association(&self, session_id: &str) -> Option<ManualAssociationOverride> {
        let rows = self
            .store
            .list_catalog_sidecars(ASSOCIATIONS_SIDECAR_KIND)
            .ok()?;
        rows.into_iter()
            .find(|(key, _)| key == session_id)
            .and_then(|(_, val)| serde_json::from_value::<ManualAssociationOverride>(val).ok())
    }

    /// Record a manual user override (ticket/worktree selection), fencing any
    /// in-flight background inference from overwriting it.
    pub fn record_manual_override(
        &self,
        session_id: &str,
        override_value: ManualAssociationOverride,
    ) {
        let (state, effects) = {
            let mut guard = self.lock_sessions();
            let slot = guard
                .entry(session_id.to_owned())
                .or_insert_with(SessionSlot::new);
            let (state, effects) = slot.coordinator.apply(ClassifierEvent::ManualOverride);
            if state.phase != crate::state_machine::ClassifierPhase::Inferring {
                slot.pending_job = None;
                if let Some(handle) = slot.debounce_task.take() {
                    handle.abort();
                }
            }
            (state, effects)
        };
        if state.closed {
            return;
        }
        if effects
            .iter()
            .any(|e| matches!(e, ClassifierEffect::PersistManualOverride { .. }))
        {
            let now = chrono::Utc::now().to_rfc3339();
            if let Ok(value) = serde_json::to_value(&override_value) {
                let _ = self.store.set_catalog_sidecar(
                    ASSOCIATIONS_SIDECAR_KIND,
                    session_id,
                    &value,
                    &now,
                );
            }
        }
    }

    /// Mark a session closed/tombstoned and cancel any in-flight classifier
    /// task immediately. Zero writes will occur after this call.
    pub fn close_session(&self, session_id: &str) {
        let mut guard = self.lock_sessions();
        let slot = guard
            .entry(session_id.to_owned())
            .or_insert_with(SessionSlot::new);
        let (_, _) = slot.coordinator.apply(ClassifierEvent::SessionClosed);
        slot.abort_all_tasks();
    }

    /// Cancel all in-flight classifier tasks across every session on shutdown.
    pub fn shutdown(&self) {
        let mut guard = self.lock_sessions();
        for slot in guard.values_mut() {
            let (_, _) = slot.coordinator.apply(ClassifierEvent::SessionClosed);
            slot.abort_all_tasks();
        }
    }

    /// Handle a single `ChatRuntimeEvent` from `crates/chat-runtime`.
    pub fn handle_runtime_event(self: &Arc<Self>, event: &ChatRuntimeEvent) {
        let ChatRuntimeEvent::LocalChat(local_event) = event else {
            return;
        };
        match local_event {
            LocalChatEvent::TurnStarted(started) => self.on_turn_started(started),
            LocalChatEvent::Text(text) => self.on_text(text),
            LocalChatEvent::ToolCall(call) => self.on_tool_call(call),
            LocalChatEvent::End(end) => self.on_turn_end(end),
            LocalChatEvent::Init(_)
            | LocalChatEvent::Title(_)
            | LocalChatEvent::SteeringInput(_)
            | LocalChatEvent::DeliveredInput(_)
            | LocalChatEvent::ToolResult(_)
            | LocalChatEvent::FileChange(_)
            | LocalChatEvent::Usage(_)
            | LocalChatEvent::Error(_)
            | LocalChatEvent::Warning(_)
            | LocalChatEvent::Compaction(_)
            | LocalChatEvent::BackgroundWork(_)
            | LocalChatEvent::BackgroundRoster(_)
            | LocalChatEvent::Annotation(_) => {}
        }
    }

    fn on_turn_started(&self, started: &LocalChatTurnStartedEvent) {
        if !started.is_root {
            return;
        }
        let mut guard = self.lock_sessions();
        let slot = guard
            .entry(started.backend_session_id.clone())
            .or_insert_with(SessionSlot::new);
        if slot.coordinator.state().closed {
            return;
        }
        slot.turn_seq = slot.turn_seq.saturating_add(1);
        slot.latest_assistant_text.clear();
        slot.pending_tool_commands.clear();
        slot.pending_job = None;
        if let Some(handle) = slot.debounce_task.take() {
            handle.abort();
        }
        let turn_seq = slot.turn_seq;
        let _ = slot
            .coordinator
            .apply(ClassifierEvent::TurnEvent { turn_seq });
    }

    fn on_text(&self, text: &LocalChatTextEvent) {
        if !text.is_root {
            return;
        }
        let mut guard = self.lock_sessions();
        let slot = guard
            .entry(text.backend_session_id.clone())
            .or_insert_with(SessionSlot::new);
        if slot.coordinator.state().closed {
            return;
        }
        if text.is_partial {
            slot.latest_assistant_text.push_str(&text.text);
        } else {
            slot.latest_assistant_text = text.text.clone();
        }
    }

    fn on_tool_call(&self, call: &LocalChatToolCallEvent) {
        if !call.is_root {
            return;
        }
        let Some(command) = extract_shell_command(&call.tool_name, &call.input) else {
            return;
        };
        let mut guard = self.lock_sessions();
        let slot = guard
            .entry(call.backend_session_id.clone())
            .or_insert_with(SessionSlot::new);
        if slot.coordinator.state().closed {
            return;
        }
        if slot.pending_tool_commands.len() < 16 {
            slot.pending_tool_commands.push(command);
        }
    }

    fn on_turn_end(self: &Arc<Self>, end: &LocalChatSessionEndEvent) {
        if !end.is_root || end.is_error {
            return;
        }
        let session_id = end.backend_session_id.clone();
        let schedule_turn_seq = {
            let mut guard = self.lock_sessions();
            let slot = guard
                .entry(session_id.clone())
                .or_insert_with(SessionSlot::new);
            let mut state = slot.coordinator.state();
            if state.closed {
                return;
            }
            if slot.turn_seq == 0 || state.latest_turn_seq < slot.turn_seq {
                slot.turn_seq = slot.turn_seq.max(1);
                let (next, _) = slot.coordinator.apply(ClassifierEvent::TurnEvent {
                    turn_seq: slot.turn_seq,
                });
                state = next;
            }
            if state.phase == crate::state_machine::ClassifierPhase::Superseded
                && state.pending_turn_seq == slot.turn_seq
            {
                let (next, _) = slot
                    .coordinator
                    .apply(ClassifierEvent::ResumePendingDebounce);
                state = next;
            }
            let message = if slot.latest_assistant_text.trim().is_empty() {
                end.result.clone()
            } else {
                slot.latest_assistant_text.clone()
            };
            let commands = std::mem::take(&mut slot.pending_tool_commands);
            slot.pending_job = Some(TurnClassificationJob {
                session_id: session_id.clone(),
                coordinator: Arc::clone(&slot.coordinator),
                turn_seq: slot.turn_seq,
                turn_key: end.turn_id.clone(),
                message,
                commands,
            });
            if state.phase == crate::state_machine::ClassifierPhase::Debouncing {
                if let Some(handle) = slot.debounce_task.take() {
                    handle.abort();
                }
                Some(slot.turn_seq)
            } else {
                None
            }
        };

        if let Some(turn_seq) = schedule_turn_seq {
            self.spawn_debounce_task(session_id, turn_seq);
        }
    }

    fn spawn_debounce_task(self: &Arc<Self>, session_id: String, expected_turn_seq: u64) {
        let mut guard = self.lock_sessions();
        let Some(slot) = guard.get_mut(&session_id) else {
            return;
        };
        if slot.coordinator.state().closed
            || slot
                .pending_job
                .as_ref()
                .is_none_or(|job| job.turn_seq != expected_turn_seq)
        {
            return;
        }
        let subscriber = Arc::clone(self);
        let task_session = session_id;
        let handle = tokio::spawn(async move {
            subscriber
                .run_debounced_classification(task_session, expected_turn_seq)
                .await;
        });
        if let Some(previous) = slot.debounce_task.replace(handle.abort_handle()) {
            previous.abort();
        }
    }

    fn claim_pending_job(
        &self,
        session_id: &str,
        expected_turn_seq: u64,
    ) -> Option<(TurnClassificationJob, u64, u64)> {
        let mut guard = self.lock_sessions();
        let slot = guard.get_mut(session_id)?;
        if slot.coordinator.state().closed {
            return None;
        }
        if slot
            .pending_job
            .as_ref()
            .is_none_or(|job| job.turn_seq != expected_turn_seq)
        {
            return None;
        }
        let (_, effects) = slot.coordinator.apply(ClassifierEvent::DebounceFired);
        let (active_turn_seq, active_gen) = extract_start_inference(&effects)?;
        if active_turn_seq != expected_turn_seq {
            return None;
        }
        let job = slot.pending_job.take()?;
        slot.in_flight_task = slot.debounce_task.take();
        Some((job, active_turn_seq, active_gen))
    }

    async fn run_debounced_classification(
        self: Arc<Self>,
        session_id: String,
        expected_turn_seq: u64,
    ) {
        if !self.config.debounce.is_zero() {
            tokio::time::sleep(self.config.debounce).await;
        }
        let Ok(_permit) = self.concurrency.clone().acquire_owned().await else {
            return;
        };
        let Some((job, active_turn_seq, active_gen)) =
            self.claim_pending_job(&session_id, expected_turn_seq)
        else {
            return;
        };

        let (any_ok, additions) = self
            .collect_turn_additions(&job.session_id, &job.turn_key, &job.message, job.commands)
            .await;

        let finish_event = if any_ok {
            ClassifierEvent::InferenceFinished {
                turn_seq: active_turn_seq,
                generation: active_gen,
            }
        } else {
            ClassifierEvent::InferenceFailed {
                turn_seq: active_turn_seq,
                generation: active_gen,
            }
        };

        let (should_persist, next_turn_to_schedule) =
            self.complete_in_flight(&job.session_id, &job.coordinator, finish_event);
        if should_persist && !additions.is_empty() {
            self.persist_classifications(&job.session_id, additions);
        }
        if let Some(next_turn_seq) = next_turn_to_schedule {
            self.spawn_debounce_task(job.session_id, next_turn_seq);
        }
    }

    fn complete_in_flight(
        &self,
        session_id: &str,
        coordinator: &ClassifierCoordinator,
        finish_event: ClassifierEvent,
    ) -> (bool, Option<u64>) {
        let mut guard = self.lock_sessions();
        let (final_state, finish_effects) = coordinator.apply(finish_event);
        let should_persist = !final_state.closed
            && finish_effects
                .iter()
                .any(|e| matches!(e, ClassifierEffect::PersistInferenceResult { .. }));
        let Some(slot) = guard.get_mut(session_id) else {
            return (should_persist, None);
        };
        slot.in_flight_task = None;
        let next_turn = if !final_state.closed
            && final_state.phase == crate::state_machine::ClassifierPhase::Superseded
            && final_state.pending_turn_seq > 0
            && slot
                .pending_job
                .as_ref()
                .is_some_and(|pending| pending.turn_seq == final_state.pending_turn_seq)
        {
            let _ = slot
                .coordinator
                .apply(ClassifierEvent::ResumePendingDebounce);
            Some(final_state.pending_turn_seq)
        } else {
            None
        };
        (should_persist, next_turn)
    }

    async fn collect_turn_additions(
        &self,
        session_id: &str,
        turn_key: &str,
        message: &str,
        commands: Vec<String>,
    ) -> (bool, Vec<Classification>) {
        let persisted = self.persisted_classifications(session_id);
        let mut additions = Vec::new();
        let mut any_ok = false;

        if !turn_key.is_empty() && !message.trim().is_empty() {
            if let Ok(judgement) = self
                .backend
                .classify_attention(turn_key, message, &persisted)
                .await
            {
                any_ok = true;
                if let Some(record) = judgement.store {
                    additions.push(record);
                }
                let _ = judgement.attention == TurnAttention::NeedsYou;
            }
        }

        if !commands.is_empty() {
            if let Ok((_, tool_additions)) = self
                .backend
                .classify_tool_operations(commands, &persisted)
                .await
            {
                any_ok = true;
                additions.extend(tool_additions);
            }
        }

        (any_ok, additions)
    }

    fn persist_classifications(&self, session_id: &str, additions: Vec<Classification>) {
        let existing = self.persisted_classifications(session_id);
        let merged = tool_activity::merge_classifications(
            &existing,
            additions,
            self.config.max_persisted_classifications,
        );
        let now = chrono::Utc::now().to_rfc3339();
        let _ = self.store.set_catalog_sidecar(
            CLASSIFICATIONS_SIDECAR_KIND,
            session_id,
            &json!(merged),
            &now,
        );
    }

    /// Spawn a background Tokio task consuming `ChatRuntimeEvent` until the
    /// channel closes.
    pub fn spawn_event_loop(
        self: &Arc<Self>,
        mut rx: broadcast::Receiver<ChatRuntimeEvent>,
    ) -> JoinHandle<()> {
        let subscriber = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => subscriber.handle_runtime_event(&event),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }
}

struct TurnClassificationJob {
    session_id: String,
    coordinator: Arc<ClassifierCoordinator>,
    turn_seq: u64,
    turn_key: String,
    message: String,
    commands: Vec<String>,
}

fn extract_start_inference(effects: &[ClassifierEffect]) -> Option<(u64, u64)> {
    effects.iter().find_map(|effect| match effect {
        ClassifierEffect::StartInference {
            turn_seq,
            generation,
        } => Some((*turn_seq, *generation)),
        ClassifierEffect::ScheduleDebounce { .. }
        | ClassifierEffect::BackpressureDeferred { .. }
        | ClassifierEffect::PersistInferenceResult { .. }
        | ClassifierEffect::PersistManualOverride { .. }
        | ClassifierEffect::DropStaleResult { .. }
        | ClassifierEffect::DropClosedResult { .. }
        | ClassifierEffect::CancelInFlight => None,
    })
}

fn extract_shell_command(tool_name: &str, raw_input: &str) -> Option<String> {
    if !matches!(tool_name, "Bash" | "bash" | "exec_command" | "shell") {
        return None;
    }
    let parsed: Value = serde_json::from_str(raw_input).ok()?;
    let cmd = parsed
        .get("command")
        .or_else(|| parsed.get("cmd"))
        .and_then(Value::as_str)?
        .trim();
    if cmd.is_empty() || cmd.len() > 4096 {
        return None;
    }
    Some(cmd.to_owned())
}
