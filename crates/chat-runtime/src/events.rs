use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use crate::annotations::LocalChatAnnotationEvent;
use crate::harness::LocalChatHarnessKind;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSpeedTierStatus {
    pub requested: Option<String>,
    pub active: Option<String>,
    pub eligible: bool,
    pub available: bool,
    pub diagnostic: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSessionInitEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    pub provider_resume_id: Option<String>,
    pub model: String,
    pub tools: Vec<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub speed_tier_status: Option<LocalChatSpeedTierStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSessionTitleEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatTextEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub text: String,
    pub is_partial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub completion_status: Option<String>,
    pub parent_tool_use_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub item_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSteeringInputEvent {
    pub backend_session_id: String,
    pub turn_id: String,
    pub input_id: String,
    pub content: String,
    pub observed_at: String,
}

/// The provider started the turn of a message the daemon handed it. This comes
/// just before the turn's `TurnStarted`, where the message belongs in the chat.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatDeliveredInputEvent {
    pub backend_session_id: String,
    pub request_id: String,
    pub turn_id: String,
    pub content: String,
    /// It waited in the daemon's queue, so whoever sent it may be gone.
    pub queued: bool,
    pub observed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatTurnStartedEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    pub is_root: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatToolCallEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub tool_id: String,
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub summary: Option<String>,
    pub input: String,
    pub parent_tool_use_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatToolResultEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub tool_id: String,
    pub result: String,
    pub is_error: bool,
    pub parent_tool_use_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatFileChange {
    pub path: String,
    pub kind: String,
    pub diff: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatFileChangeEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub tool_id: String,
    pub status: String,
    pub changes: Vec<LocalChatFileChange>,
    pub parent_tool_use_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSessionUsageEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub model: String,
    pub context_tokens: u32,
    pub context_window: u32,
    /// Cumulative thread token total, distinct from the current request's
    /// context utilization above.
    pub thread_total_tokens: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSessionEndEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    pub is_root: bool,
    pub duration_ms: u32,
    pub cost_usd: f64,
    pub num_turns: u32,
    pub result: String,
    pub is_error: bool,
    pub context_tokens: u32,
    pub context_window: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub completion_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSessionErrorEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub item_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatSessionWarningEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub warning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatCompactionEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub pre_tokens: Option<u32>,
}

/// Not tied to the foreground turn: it can arrive between turns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatBackgroundWorkEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    pub event_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    pub work_id: String,
    pub generation: u32,
    /// `command` or `other`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub provider_kind: Option<String>,
    /// `running`, `completed`, `failed`, `cancelled` or `unknown`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub progress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub launch_tool_id: Option<String>,
    /// RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub error: Option<String>,
    /// RFC 3339.
    pub observed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatBackgroundRosterEntry {
    pub work_id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub provider_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub description: Option<String>,
}

/// Every background task the provider reports as running; replaces the last.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatBackgroundRosterEvent {
    pub backend_session_id: String,
    pub harness: LocalChatHarnessKind,
    pub event_id: String,
    /// Work first seen in this roster belongs to this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    pub work: Vec<LocalChatBackgroundRosterEntry>,
    pub observed_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "event_kind", content = "data", rename_all = "snake_case")]
pub enum LocalChatEvent {
    Init(LocalChatSessionInitEvent),
    Title(LocalChatSessionTitleEvent),
    TurnStarted(LocalChatTurnStartedEvent),
    SteeringInput(LocalChatSteeringInputEvent),
    DeliveredInput(LocalChatDeliveredInputEvent),
    Text(LocalChatTextEvent),
    ToolCall(LocalChatToolCallEvent),
    ToolResult(LocalChatToolResultEvent),
    FileChange(LocalChatFileChangeEvent),
    Usage(LocalChatSessionUsageEvent),
    End(LocalChatSessionEndEvent),
    Error(LocalChatSessionErrorEvent),
    Warning(LocalChatSessionWarningEvent),
    Compaction(LocalChatCompactionEvent),
    BackgroundWork(Box<LocalChatBackgroundWorkEvent>),
    BackgroundRoster(LocalChatBackgroundRosterEvent),
    Annotation(LocalChatAnnotationEvent),
}

impl LocalChatEvent {
    /// Session identifier associated with this event.
    pub fn session_id(&self) -> &str {
        match self {
            LocalChatEvent::Init(e) => &e.backend_session_id,
            LocalChatEvent::Title(e) => &e.backend_session_id,
            LocalChatEvent::SteeringInput(e) => &e.backend_session_id,
            LocalChatEvent::DeliveredInput(e) => &e.backend_session_id,
            LocalChatEvent::TurnStarted(e) => &e.backend_session_id,
            LocalChatEvent::Text(e) => &e.backend_session_id,
            LocalChatEvent::ToolCall(e) => &e.backend_session_id,
            LocalChatEvent::ToolResult(e) => &e.backend_session_id,
            LocalChatEvent::FileChange(e) => &e.backend_session_id,
            LocalChatEvent::Usage(e) => &e.backend_session_id,
            LocalChatEvent::End(e) => &e.backend_session_id,
            LocalChatEvent::Error(e) => &e.backend_session_id,
            LocalChatEvent::Warning(e) => &e.backend_session_id,
            LocalChatEvent::Compaction(e) => &e.backend_session_id,
            LocalChatEvent::BackgroundWork(e) => &e.backend_session_id,
            LocalChatEvent::BackgroundRoster(e) => &e.backend_session_id,
            LocalChatEvent::Annotation(e) => &e.session_id,
        }
    }

    #[cfg(test)]
    pub fn tauri_event_name(&self) -> &'static str {
        match self {
            LocalChatEvent::Init(_) => "local-chat-session-init-event",
            LocalChatEvent::Title(_) => "local-chat-session-title-event",
            LocalChatEvent::SteeringInput(_) => "local-chat-steering-input-event",
            LocalChatEvent::DeliveredInput(_) => "local-chat-delivered-input-event",
            LocalChatEvent::TurnStarted(_) => "local-chat-turn-started-event",
            LocalChatEvent::Text(_) => "local-chat-text-event",
            LocalChatEvent::ToolCall(_) => "local-chat-tool-call-event",
            LocalChatEvent::ToolResult(_) => "local-chat-tool-result-event",
            LocalChatEvent::FileChange(_) => "local-chat-file-change-event",
            LocalChatEvent::Usage(_) => "local-chat-session-usage-event",
            LocalChatEvent::End(_) => "local-chat-session-end-event",
            LocalChatEvent::Error(_) => "local-chat-session-error-event",
            LocalChatEvent::Warning(_) => "local-chat-session-warning-event",
            LocalChatEvent::Compaction(_) => "local-chat-compaction-event",
            LocalChatEvent::BackgroundWork(_) => "local-chat-background-work-event",
            LocalChatEvent::BackgroundRoster(_) => "local-chat-background-roster-event",
            LocalChatEvent::Annotation(_) => "local-chat-annotation-event",
        }
    }
}

/// Most events a sink keeps back for a session standing by.
const HELD_EVENTS: usize = 256;

pub type LocalChatEventEmitter = Arc<dyn Fn(LocalChatEvent) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
pub struct LocalChatEventSink {
    emitter: Option<LocalChatEventEmitter>,
    /// Events kept back while their session stands by; `None` inside once
    /// released, and absent for a sink that never held any.
    held: Option<Arc<Mutex<Option<VecDeque<LocalChatEvent>>>>>,
    #[cfg(test)]
    captured_events: Option<Arc<Mutex<Vec<LocalChatEvent>>>>,
    #[cfg(test)]
    delivery_error: Option<String>,
}

impl LocalChatEventSink {
    pub fn from_emitter(emitter: LocalChatEventEmitter) -> Self {
        Self {
            emitter: Some(emitter),
            held: None,
            #[cfg(test)]
            captured_events: None,
            #[cfg(test)]
            delivery_error: None,
        }
    }

    pub fn inert() -> Self {
        Self {
            emitter: None,
            held: None,
            #[cfg(test)]
            captured_events: None,
            #[cfg(test)]
            delivery_error: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn inert_for_tests() -> Self {
        Self::inert()
    }

    #[cfg(test)]
    pub(crate) fn capturing_for_tests() -> (Self, Arc<Mutex<Vec<LocalChatEvent>>>) {
        let captured_events = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                emitter: None,
                held: None,
                captured_events: Some(captured_events.clone()),
                delivery_error: None,
            },
            captured_events,
        )
    }

    #[cfg(test)]
    pub(crate) fn failing_for_tests(error: &str) -> Self {
        Self {
            emitter: None,
            held: None,
            captured_events: None,
            delivery_error: Some(error.to_string()),
        }
    }

    /// This sink, keeping its events back until [`Self::release`]. A session
    /// standing by has no chat to show them in yet.
    pub(crate) fn holding(mut self) -> Self {
        self.held = Some(Arc::new(Mutex::new(Some(VecDeque::new()))));
        self
    }

    /// Delivers the events kept back, in the order they were emitted, and
    /// every later one as it is emitted. Does nothing on a sink that holds
    /// none.
    pub(crate) fn release(&self) {
        let Some(held) = &self.held else {
            return;
        };
        // Locked while delivering, so an event emitted meanwhile follows
        // the ones kept back.
        let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
        for event in held.take().into_iter().flatten() {
            let _ = self.deliver(event);
        }
    }

    pub fn emit(&self, event: LocalChatEvent) {
        let _ = self.try_emit(event);
    }

    pub(crate) fn try_emit(&self, event: LocalChatEvent) -> Result<(), String> {
        match self.keep(event) {
            Some(event) => self.deliver(event),
            None => Ok(()),
        }
    }

    /// Keeps `event` back while events are held, else hands it back for
    /// delivery, which happens with nothing locked.
    fn keep(&self, event: LocalChatEvent) -> Option<LocalChatEvent> {
        let Some(held) = &self.held else {
            return Some(event);
        };
        let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(kept) = held.as_mut() else {
            return Some(event);
        };
        // A session standing by has had no turn; this many events means
        // something is wrong with it, and the oldest go.
        if kept.len() == HELD_EVENTS {
            kept.pop_front();
        }
        kept.push_back(event);
        None
    }

    fn deliver(&self, event: LocalChatEvent) -> Result<(), String> {
        #[cfg(test)]
        if let Some(captured_events) = &self.captured_events {
            captured_events
                .lock()
                .expect("local chat event capture lock poisoned")
                .push(event.clone());
        }

        #[cfg(test)]
        if let Some(error) = &self.delivery_error {
            return Err(error.clone());
        }

        let Some(emitter) = &self.emitter else {
            return Ok(());
        };

        emitter(event)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UserQuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UserQuestion {
    pub question: String,
    pub header: String,
    pub options: Vec<UserQuestionOption>,
    pub multi_select: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum QuestionPresentation {
    Approval,
    FixedChoice,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PermissionRequestEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub scope: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub question_presentation: Option<QuestionPresentation>,
    pub request_id: String,
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub is_root: bool,
    pub tool_name: String,
    pub tool_use_id: String,
    pub input: serde_json::Value,
    pub message: Option<String>,
    #[serde(default)]
    pub questions: Option<Vec<UserQuestion>>,
    #[serde(default)]
    pub input_error: Option<String>,
}

/// Broadcast to all connected clients when a pending permission or user
/// question is resolved, cancelled, timed out, or failed closed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PermissionDismissedEvent {
    pub request_id: String,
    pub conversation_id: String,
    pub generation: u64,
    pub resolution: crate::permissions::PermissionResolution,
}

#[cfg(test)]
mod tests;
