//! Thin Tauri/specta adapter over `vertebrae_chat_runtime`.
//!
//! All interactive conversation execution, harnesses, per-conversation actors,
//! permissions, gate bindings, replay, annotations, file history, worktree
//! delta recording, and title inference live in `crates/chat-runtime` with zero
//! Tauri dependencies.

pub(crate) mod catalog_transport;
pub(crate) mod session_projection;
pub(crate) mod uds_bridge;

pub use uds_bridge::{DaemonChatRuntimeClient, DaemonConnectionState, DaemonConnectionStateEvent};

/// Non-persistent runtime strictly for one-shot structured runs (review stories)
/// and title inference. Never attaches `LocalChatStore` (`local-chat.db`) and
/// never hosts interactive chat sessions.
#[derive(Clone)]
pub struct StructuredRunRuntime {
    manager: Arc<LocalChatSessionManager>,
}

impl StructuredRunRuntime {
    pub fn new(manager: Arc<LocalChatSessionManager>) -> Self {
        Self { manager }
    }

    pub fn manager(&self) -> &Arc<LocalChatSessionManager> {
        &self.manager
    }
}

pub use vertebrae_chat_runtime::{
    acp_transcript, annotations, file_history, gate, harnesses, infer_session_title, permissions,
    replay, worktree_delta, ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput,
    ChatRuntimeEvent, ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery, ClaudeStartupCapabilities,
    CreateLocalChatSessionInput, InProcessChatRuntimeClient, InferLocalChatSessionTitleInput,
    InferLocalChatSessionTitleOutput, LocalChatAnnotation, LocalChatAnnotationStore,
    LocalChatEvent, LocalChatEventSink, LocalChatGateBinding, LocalChatHarnessCatalog,
    LocalChatHarnessKind, LocalChatSessionError, LocalChatSessionManager, LocalChatTurnSettings,
    RunActivity, RunProgress, RunProgressSink, RunStop, StructuredRunInput,
};
#[cfg(test)]
pub use vertebrae_chat_runtime::{events, LocalChatHarnessInfo};

use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use tauri::Emitter;
use tauri_specta::Event;

macro_rules! tauri_event_wrapper {
    ($name:ident) => {
        #[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
        #[serde(transparent)]
        pub struct $name(pub vertebrae_chat_runtime::$name);
    };
}

tauri_event_wrapper!(LocalChatSessionInitEvent);
tauri_event_wrapper!(LocalChatSessionTitleEvent);
tauri_event_wrapper!(LocalChatSteeringInputEvent);
tauri_event_wrapper!(LocalChatTurnStartedEvent);
tauri_event_wrapper!(LocalChatTextEvent);
tauri_event_wrapper!(LocalChatToolCallEvent);
tauri_event_wrapper!(LocalChatToolResultEvent);
tauri_event_wrapper!(LocalChatFileChangeEvent);
tauri_event_wrapper!(LocalChatSessionUsageEvent);
tauri_event_wrapper!(LocalChatSessionEndEvent);
tauri_event_wrapper!(LocalChatSessionErrorEvent);
tauri_event_wrapper!(LocalChatSessionWarningEvent);
tauri_event_wrapper!(LocalChatCompactionEvent);
tauri_event_wrapper!(LocalChatBackgroundWorkEvent);
tauri_event_wrapper!(LocalChatBackgroundRosterEvent);
tauri_event_wrapper!(LocalChatAnnotationEvent);

/// Emit a runtime `LocalChatEvent` onto a Tauri `AppHandle` using the exact
/// `tauri_specta` event names expected by the frontend.
pub(crate) fn emit_local_chat_event(
    app_handle: &tauri::AppHandle,
    event: &LocalChatEvent,
) -> Result<(), String> {
    let result = match event {
        LocalChatEvent::Init(payload) => {
            LocalChatSessionInitEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::Title(payload) => {
            LocalChatSessionTitleEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::SteeringInput(payload) => {
            LocalChatSteeringInputEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::TurnStarted(payload) => {
            LocalChatTurnStartedEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::Text(payload) => LocalChatTextEvent(payload.clone()).emit(app_handle),
        LocalChatEvent::ToolCall(payload) => {
            LocalChatToolCallEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::ToolResult(payload) => {
            LocalChatToolResultEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::FileChange(payload) => {
            LocalChatFileChangeEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::Usage(payload) => {
            LocalChatSessionUsageEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::End(payload) => LocalChatSessionEndEvent(payload.clone()).emit(app_handle),
        LocalChatEvent::Error(payload) => {
            LocalChatSessionErrorEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::Warning(payload) => {
            LocalChatSessionWarningEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::Compaction(payload) => {
            LocalChatCompactionEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::BackgroundWork(payload) => {
            LocalChatBackgroundWorkEvent((**payload).clone()).emit(app_handle)
        }
        LocalChatEvent::BackgroundRoster(payload) => {
            LocalChatBackgroundRosterEvent(payload.clone()).emit(app_handle)
        }
        LocalChatEvent::Annotation(payload) => {
            LocalChatAnnotationEvent(payload.clone()).emit(app_handle)
        }
    };
    result.map_err(|error| error.to_string())
}

/// Build a `LocalChatEventSink` that forwards runtime events directly to Tauri.
pub(crate) fn tauri_event_sink(app_handle: tauri::AppHandle) -> LocalChatEventSink {
    LocalChatEventSink::from_emitter(Arc::new(move |event| {
        emit_local_chat_event(&app_handle, &event)
    }))
}

#[allow(dead_code)]
/// Forward `ChatRuntimeClient::subscribe_events()` onto Tauri's `AppHandle`.
pub(crate) fn spawn_tauri_event_bridge(
    client: &InProcessChatRuntimeClient,
    app_handle: tauri::AppHandle,
) {
    let mut rx = client.subscribe_events();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ChatRuntimeEvent::LocalChat(event)) => {
                    if let Err(error) = emit_local_chat_event(&app_handle, &event) {
                        log::warn!("Failed to forward local chat event to Tauri: {error}");
                    }
                }
                Ok(ChatRuntimeEvent::PermissionRequest(event)) => {
                    if let Err(error) = app_handle.emit("permission-request-event", &event) {
                        log::warn!(
                            "Failed to forward permission request '{}' to Tauri: {error}",
                            event.request_id
                        );
                    }
                }
                Ok(ChatRuntimeEvent::PermissionDismissed(event)) => {
                    if let Err(error) = app_handle.emit("permission-dismissed-event", &event) {
                        log::warn!(
                            "Failed to forward permission dismissal '{}' to Tauri: {error}",
                            event.request_id
                        );
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    log::warn!("Tauri chat event bridge lagged by {skipped} event(s)");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}
