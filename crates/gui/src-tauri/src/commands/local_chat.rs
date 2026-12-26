mod queue;
pub use queue::*;

use super::*;
use crate::local_chat::{
    gate::validate_gate_binding, ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput,
    ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery, DaemonChatRuntimeClient, DaemonConnectionState,
    LocalChatAnnotation, LocalChatAnnotationStore, LocalChatGateBinding, LocalChatHarnessKind,
    LocalChatTurnSettings, StructuredRunRuntime,
};
use crate::local_chat::{replay, session_projection};
pub use replay::{
    LoadLocalChatSessionReplayInput, LoadLocalChatSessionReplayOutput, LocalChatChildSession,
};
use serde_json::Value;
pub use session_projection::{
    LocalChatActivityStatus, LocalChatDiscussionBinding, LocalChatSessionIndexEntry,
    SaveLocalChatSessionIndexInput,
};
use std::fs;
use std::path::{Path, PathBuf};
use vertebrae_harness::{HarnessFactoryConfig, HarnessRuntimeFactory};

pub(crate) fn command_error(error: impl std::fmt::Display) -> CommandError {
    CommandError {
        message: error.to_string(),
    }
}

/// Read a recorded turn's file without applying anything to the working directory.
#[tauri::command]
#[specta::specta]
pub async fn read_chat_history_file(
    annotation_store: State<'_, LocalChatAnnotationStore>,
    session_id: String,
    turn_id: String,
    path: String,
) -> Result<crate::local_chat::file_history::HistoryRead, CommandError> {
    let store = annotation_store.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::local_chat::file_history::read_for_view(&store, &session_id, &turn_id, &path)
    })
    .await
    .map_err(command_error)
}

/// Return the current daemon UDS connection state.
#[tauri::command]
#[specta::specta]
pub async fn get_daemon_connection_state(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
) -> Result<DaemonConnectionState, CommandError> {
    Ok(chat_runtime.connection_state().await)
}

/// Trigger an immediate daemon UDS reconnect attempt and return the resulting state.
#[tauri::command]
#[specta::specta]
pub async fn reconnect_daemon_chat_runtime(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
) -> Result<DaemonConnectionState, CommandError> {
    chat_runtime.trigger_reconnect();
    Ok(chat_runtime.connection_state().await)
}

/// List supported local chat harnesses for provider-neutral local sessions.
#[tauri::command]
#[specta::specta]
pub async fn get_supported_local_chat_harnesses(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
) -> Result<LocalChatHarnessCatalog, CommandError> {
    match chat_runtime
        .query_snapshot(ChatRuntimeSnapshotQuery::Catalog)
        .await
        .map_err(command_error)?
    {
        ChatRuntimeSnapshot::Catalog(catalog) => Ok(catalog),
        ChatRuntimeSnapshot::ActiveConversations(_)
        | ChatRuntimeSnapshot::Conversation(_)
        | ChatRuntimeSnapshot::PendingPermissions(_)
        | ChatRuntimeSnapshot::Replay { .. }
        | ChatRuntimeSnapshot::AcpTranscript(_) => Err(command_error(
            "unexpected snapshot response for catalog query",
        )),
    }
}

/// Start a local chat session ahead of its first turn. Returns whether one
/// now stands by for `create_local_chat_session` to adopt under the same
/// backend session id.
#[tauri::command]
#[specta::specta]
pub async fn prewarm_local_chat_session(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    input: CreateLocalChatSessionInput,
) -> Result<bool, LocalChatSessionError> {
    match chat_runtime
        .send_command(ChatRuntimeCommand::PrewarmSession(input))
        .await?
    {
        ChatRuntimeCommandOutput::Bool(prewarmed) => Ok(prewarmed),
        ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::String(_)
        | ChatRuntimeCommandOutput::Queue(_)
        | ChatRuntimeCommandOutput::Accepted(_) => Ok(false),
    }
}

/// Give up the session standing by for a chat whose draft went away.
#[tauri::command]
#[specta::specta]
pub async fn release_local_chat_standby(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    chat_session_id: String,
) -> Result<(), LocalChatSessionError> {
    chat_runtime
        .send_command(ChatRuntimeCommand::ReleaseStandby { chat_session_id })
        .await?;
    Ok(())
}

/// Create a provider-neutral local chat session.
#[tauri::command]
#[specta::specta]
pub async fn create_local_chat_session(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    mut input: CreateLocalChatSessionInput,
) -> Result<Option<vertebrae_chat_runtime::turn_delivery::QueueView>, LocalChatSessionError> {
    if let Some(gate) = input.gate {
        input.gate = Some(validate_gate_binding(gate, input.project_id.as_deref()).await?);
    }

    match chat_runtime
        .send_command(ChatRuntimeCommand::CreateSession(input))
        .await?
    {
        ChatRuntimeCommandOutput::Queue(view) => Ok(Some(view)),
        ChatRuntimeCommandOutput::Unit => Ok(None),
        ChatRuntimeCommandOutput::Bool(_)
        | ChatRuntimeCommandOutput::String(_)
        | ChatRuntimeCommandOutput::Accepted(_) => Err(LocalChatSessionError::StartFailed(
            "Unexpected launch response".into(),
        )),
    }
}

/// Rebind a live gate chat to the currently waiting execution and send the
/// updated hidden protocol as a turn. Returns whether a turn was sent; the
/// chat already bound to that execution receives nothing.
#[tauri::command]
#[specta::specta]
pub async fn refresh_local_chat_session_gate(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    backend_session_id: String,
    gate: LocalChatGateBinding,
) -> Result<bool, LocalChatSessionError> {
    let gate = validate_gate_binding(gate, None).await?;
    match chat_runtime
        .send_command(ChatRuntimeCommand::RefreshGate {
            backend_session_id,
            gate,
        })
        .await?
    {
        ChatRuntimeCommandOutput::Bool(refreshed) => Ok(refreshed),
        ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::String(_)
        | ChatRuntimeCommandOutput::Queue(_)
        | ChatRuntimeCommandOutput::Accepted(_) => Ok(false),
    }
}

/// Top-level `output_schema` properties of a human input gate, in schema
/// order, for the gate panel's field list and answer form. Rust owns this
/// derivation; gate chat bindings carry the same fields.
#[tauri::command]
#[specta::specta]
pub fn human_input_gate_fields(output_schema: Value) -> Vec<crate::local_chat::gate::GateField> {
    crate::local_chat::gate::gate_fields(&output_schema)
}

/// Send a message to a provider-neutral local chat session.
#[tauri::command]
#[specta::specta]
pub async fn send_local_chat_message(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    backend_session_id: String,
    content: String,
    settings: Option<LocalChatTurnSettings>,
) -> Result<bool, LocalChatSessionError> {
    match chat_runtime
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id,
            content,
            settings: settings.unwrap_or_default(),
        })
        .await?
    {
        ChatRuntimeCommandOutput::Bool(sent) => Ok(sent),
        ChatRuntimeCommandOutput::Queue(_)
        | ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::String(_)
        | ChatRuntimeCommandOutput::Accepted(_) => Err(LocalChatSessionError::SendFailed(
            "Unexpected send response".into(),
        )),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn local_chat_delivery_queue(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    backend_session_id: String,
    action: vertebrae_chat_runtime::turn_delivery::QueueAction,
) -> Result<vertebrae_chat_runtime::turn_delivery::QueueView, LocalChatSessionError> {
    match chat_runtime
        .send_command(ChatRuntimeCommand::Queue {
            backend_session_id,
            action,
        })
        .await?
    {
        ChatRuntimeCommandOutput::Queue(view) => Ok(view),
        ChatRuntimeCommandOutput::Bool(_)
        | ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::String(_)
        | ChatRuntimeCommandOutput::Accepted(_) => Err(LocalChatSessionError::SendFailed(
            "Unexpected queue response".into(),
        )),
    }
}

/// Compact an idle local conversation, waiting for provider completion.
#[tauri::command]
#[specta::specta]
pub async fn compact_local_chat_session(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    backend_session_id: String,
) -> Result<(), LocalChatSessionError> {
    chat_runtime
        .send_command(ChatRuntimeCommand::CompactSession { backend_session_id })
        .await?;
    Ok(())
}

/// Deliver a message to the expected active turn.
#[tauri::command]
#[specta::specta]
pub async fn steer_local_chat_turn(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    backend_session_id: String,
    expected_turn_id: String,
    content: String,
) -> Result<String, LocalChatSessionError> {
    match chat_runtime
        .send_command(ChatRuntimeCommand::SteerTurn {
            backend_session_id,
            expected_turn_id,
            content,
        })
        .await?
    {
        ChatRuntimeCommandOutput::String(turn_id) => Ok(turn_id),
        ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::Bool(_)
        | ChatRuntimeCommandOutput::Queue(_)
        | ChatRuntimeCommandOutput::Accepted(_) => Ok(String::new()),
    }
}

/// Interrupt a local chat session's in-flight turn; the session stays open.
#[tauri::command]
#[specta::specta]
pub async fn interrupt_local_chat_turn(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    backend_session_id: String,
    expected_turn_id: Option<String>,
) -> Result<(), LocalChatSessionError> {
    chat_runtime
        .send_command(ChatRuntimeCommand::InterruptTurn {
            backend_session_id,
            expected_turn_id,
        })
        .await?;
    Ok(())
}

/// Close a provider-neutral local chat session.
#[tauri::command]
#[specta::specta]
pub async fn close_local_chat_session(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    backend_session_id: String,
) -> Result<(), LocalChatSessionError> {
    chat_runtime
        .send_command(ChatRuntimeCommand::CloseSession { backend_session_id })
        .await?;
    Ok(())
}

/// Set, replace or clear the Git worktree whose per-tool-call changes a live
/// local chat runtime records. The path must be the session's project root or
/// one of its Git worktrees; otherwise recording stays off.
#[tauri::command]
#[specta::specta]
pub async fn set_local_chat_recording_worktree(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    backend_session_id: String,
    worktree_path: Option<String>,
    intended_branch: Option<String>,
) -> Result<(), LocalChatSessionError> {
    chat_runtime
        .send_command(ChatRuntimeCommand::SetRecordingWorktree {
            backend_session_id,
            worktree_path,
            intended_branch,
        })
        .await?;
    Ok(())
}

/// Infer a concise display title for a local chat from its initial prompt.
#[tauri::command]
#[specta::specta]
pub async fn infer_local_chat_session_title(
    chat_runtime: State<'_, StructuredRunRuntime>,
    input: InferLocalChatSessionTitleInput,
) -> Result<InferLocalChatSessionTitleOutput, CommandError> {
    let provider_id = input.provider_id.clone();
    let custom_provider = chat_runtime
        .manager()
        .with_provider_profiles(move |profiles| {
            custom_title_provider(profiles, provider_id.as_deref())
                .map_err(LocalChatSessionError::StartFailed)
        })
        .await
        .map_err(command_error)?;

    infer_session_title(input, custom_provider, &chat_runtime.manager().binaries())
        .await
        .map_err(|message| CommandError { message })
}

/// Load the app-managed local chat metadata index from local state only.
#[tauri::command]
#[specta::specta]
pub async fn load_local_chat_session_index(
    state: State<'_, AppState>,
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    annotation_store: State<'_, LocalChatAnnotationStore>,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    session_projection::load_sessions(&state, &chat_runtime, &annotation_store, None).await
}

/// Reload the index after a full catalog recovery. Reserved for migration and
/// repair; ordinary loads use [`load_local_chat_session_index`].
#[tauri::command]
#[specta::specta]
pub async fn recover_local_chat_session_index(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    annotation_store: State<'_, LocalChatAnnotationStore>,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    session_projection::load_sessions(&state, &chat_runtime, &annotation_store, Some(&app)).await
}

/// Save the app-managed local chat metadata index atomically.
#[tauri::command]
#[specta::specta]
pub async fn save_local_chat_session_index(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    annotation_store: State<'_, LocalChatAnnotationStore>,
    input: SaveLocalChatSessionIndexInput,
) -> Result<(), CommandError> {
    session_projection::save_sessions(&app, &state, &chat_runtime, &annotation_store, input).await
}

/// Load the Vertebrae-owned tool-call annotations of one chat session.
#[tauri::command]
#[specta::specta]
pub async fn load_local_chat_annotations(
    annotation_store: State<'_, LocalChatAnnotationStore>,
    session_id: String,
) -> Result<Vec<LocalChatAnnotation>, CommandError> {
    let store = annotation_store.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        store.load(&session_id).map(|entries| {
            entries
                .into_iter()
                .map(LocalChatAnnotation::frontend)
                .collect()
        })
    })
    .await
    .map_err(|error| command_error(format!("Failed to load local chat annotations: {error}")))?
    .map_err(|error| command_error(format!("Failed to load local chat annotations: {error}")))
}

/// Delete a chat session's annotations; deleting absent annotations succeeds.
#[tauri::command]
#[specta::specta]
pub async fn delete_local_chat_annotations(
    annotation_store: State<'_, LocalChatAnnotationStore>,
    session_id: String,
) -> Result<(), CommandError> {
    let store = annotation_store.inner().clone();
    tauri::async_runtime::spawn_blocking(move || store.delete(&session_id))
        .await
        .map_err(|error| {
            command_error(format!("Failed to delete local chat annotations: {error}"))
        })?
        .map_err(|error| command_error(format!("Failed to delete local chat annotations: {error}")))
}

/// Launch settings for title inference on a custom provider; `None` for
/// built-in providers.
fn custom_title_provider(
    profiles: &std::collections::BTreeMap<
        vertebrae_core::ProviderId,
        vertebrae_core::ProviderProfile,
    >,
    provider_id: Option<&str>,
) -> Result<Option<vertebrae_harness::CustomProviderProcessLaunch>, String> {
    let Some(provider_id) = provider_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    let id = vertebrae_core::ProviderId::new(provider_id)?;
    if id.is_builtin() {
        return Ok(None);
    }
    HarnessRuntimeFactory::new(HarnessFactoryConfig {
        environment: vertebrae_chat_runtime::shell_environment::user_shell_environment().variables,
        provider_profiles: profiles.clone(),
        ..HarnessFactoryConfig::default()
    })
    .custom_provider_process_launch(&id)
    .map(Some)
    .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn discover_local_chat_child_sessions(
    input: LoadLocalChatSessionReplayInput,
) -> Result<Vec<LocalChatChildSession>, CommandError> {
    replay::discover(input).await.map_err(command_error)
}

/// Discover and replay a persisted provider transcript through the
/// provider-owned harness adapter. The GUI receives only normalized V1 event
/// JSON and never needs to know the Claude or Codex file layout.
#[tauri::command]
#[specta::specta]
pub async fn load_local_chat_session_replay(
    annotation_store: State<'_, LocalChatAnnotationStore>,
    input: LoadLocalChatSessionReplayInput,
) -> Result<LoadLocalChatSessionReplayOutput, CommandError> {
    replay::load(&annotation_store, input)
        .await
        .map_err(command_error)
}

/// Resolve a local chat permission request shown in the GUI.
#[tauri::command]
#[specta::specta]
pub async fn resolve_permission_request(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    input: ResolvePermissionRequestInput,
) -> Result<Value, ResolvePermissionRequestError> {
    let decision = build_permission_decision(input.behavior, input.updated_input, input.message)?;
    let decision_json = serde_json::to_value(&decision).map_err(|error| {
        permission_resolution_error(PermissionBridgeError::Invalid(error.to_string()))
    })?;
    chat_runtime
        .send_command(ChatRuntimeCommand::ResolvePermission {
            request_id: input.request_id,
            decision,
        })
        .await
        .map_err(|error| {
            permission_resolution_error(PermissionBridgeError::Invalid(error.to_string()))
        })?;
    Ok(decision_json)
}

fn build_permission_decision(
    behavior: PermissionDecisionBehavior,
    updated_input: Option<Value>,
    message: Option<String>,
) -> Result<LocalPermissionDecision, ResolvePermissionRequestError> {
    match behavior {
        PermissionDecisionBehavior::Allow => {
            if let Some(ref value) = updated_input {
                if !value.is_object() {
                    return Err(permission_resolution_error(PermissionBridgeError::Invalid(
                        "Allowed permission requests require updated_input to be a JSON object."
                            .into(),
                    )));
                }
            }
            Ok(LocalPermissionDecision {
                behavior: "allow".into(),
                message: None,
                updated_input,
            })
        }
        PermissionDecisionBehavior::Deny => Ok(LocalPermissionDecision {
            behavior: "deny".into(),
            message: Some(message.unwrap_or_else(|| "Denied from Vertebrae GUI".into())),
            updated_input: None,
        }),
    }
}

/// Thin forwarding wrapper over `vertebrae_chat_runtime::acp_transcript::load_with_fallback`.
#[tauri::command]
#[specta::specta]
pub async fn load_acp_transcript(
    chat_runtime: State<'_, crate::local_chat::DaemonChatRuntimeClient>,
    session_id: String,
) -> Result<Vec<serde_json::Value>, CommandError> {
    vertebrae_chat_runtime::acp_transcript::load_with_fallback(&*chat_runtime, session_id)
        .await
        .map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "ACP transcript storage failed");
            CommandError {
                message: "Could not access the local ACP transcript.".into(),
            }
        })
}

/// Thin forwarding wrapper over `LocalChatSessionManager::recover_acp_history`.
#[tauri::command]
#[specta::specta]
pub async fn recover_acp_transcript(
    structured_run_runtime: State<'_, crate::local_chat::StructuredRunRuntime>,
    provider_id: String,
    provider_resume_id: String,
    working_dir: String,
) -> Result<Vec<crate::local_chat::harnesses::acp::RecoveredAcpMessage>, CommandError> {
    structured_run_runtime
        .manager()
        .recover_acp_history(provider_id, provider_resume_id, working_dir.into())
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })
}

#[cfg(test)]
pub(crate) fn resolve_permission_request_inner(
    local_chat_manager: &LocalChatSessionManager,
    input: ResolvePermissionRequestInput,
) -> Result<Value, ResolvePermissionRequestError> {
    let decision = match input.behavior {
        PermissionDecisionBehavior::Allow => {
            if let Some(ref value) = input.updated_input {
                if !value.is_object() {
                    return Err(permission_resolution_error(PermissionBridgeError::Invalid(
                        "Allowed permission requests require updated_input to be a JSON object."
                            .into(),
                    )));
                }
            }
            LocalPermissionDecision {
                behavior: "allow".into(),
                message: None,
                updated_input: input.updated_input,
            }
        }
        PermissionDecisionBehavior::Deny => LocalPermissionDecision {
            behavior: "deny".into(),
            message: Some(
                input
                    .message
                    .unwrap_or_else(|| "Denied from Vertebrae GUI".into()),
            ),
            updated_input: None,
        },
    };
    local_chat_manager
        .resolve_permission_request(&input.request_id, decision)
        .map_err(permission_resolution_error)
}

fn permission_resolution_error(error: PermissionBridgeError) -> ResolvePermissionRequestError {
    use ResolvePermissionRequestErrorKind as Kind;
    let (kind, message) = match error {
        PermissionBridgeError::NotFound(id) => (
            Kind::NotFound,
            format!("Permission request not found or already resolved: {id}"),
        ),
        PermissionBridgeError::Unavailable => (
            Kind::Unavailable,
            "Permission request connection is no longer available".into(),
        ),
        PermissionBridgeError::Invalid(message) => (Kind::Invalid, message),
        PermissionBridgeError::Internal(message) => (Kind::Internal, message),
    };
    ResolvePermissionRequestError { kind, message }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_resolution_errors_have_stable_kinds() {
        use PermissionBridgeError as Error;
        use ResolvePermissionRequestErrorKind as Kind;
        for (error, expected_kind) in [
            (Error::NotFound("request".into()), Kind::NotFound),
            (Error::Unavailable, Kind::Unavailable),
            (Error::Invalid("invalid".into()), Kind::Invalid),
            (Error::Internal("lock".into()), Kind::Internal),
        ] {
            assert_eq!(permission_resolution_error(error).kind, expected_kind);
        }
    }

    #[test]
    fn permission_command_rejects_non_object_updated_input_as_invalid() {
        let manager = LocalChatSessionManager::with_harnesses(Vec::new());
        let error = resolve_permission_request_inner(
            &manager,
            ResolvePermissionRequestInput {
                request_id: "request-1".to_string(),
                behavior: PermissionDecisionBehavior::Allow,
                message: None,
                updated_input: Some(json!([])),
            },
        )
        .unwrap_err();

        assert_eq!(error.kind, ResolvePermissionRequestErrorKind::Invalid);
    }

    #[tokio::test]
    async fn permission_command_allow_without_updated_input_sends_allow_once_for_claude_and_codex()
    {
        use vertebrae_core::session::{
            ApprovalCategory, ApprovalRequest, ControlDecision, ControlRequest,
            ControlRequestEnvelope, ControlRequestId, PermissionGrantRequest, SessionId, ThreadId,
            TurnId,
        };

        let manager = LocalChatSessionManager::with_harnesses(Vec::new());
        let bridge = manager.permission_bridge();

        let cases = [
            (
                "claude-req",
                ControlRequest::Approval(ApprovalRequest {
                    category: ApprovalCategory::CommandExecution,
                    title: "Run shell command".into(),
                    details: Some(json!({
                        "tool_name": "Bash",
                        "tool_use_id": "toolu_1",
                        "input": {"command": "ls"}
                    })),
                    modification_supported: true,
                }),
            ),
            (
                "codex-req",
                ControlRequest::PermissionGrant(PermissionGrantRequest {
                    permissions: vec!["fileSystem.write".into()],
                    scope_supported: Vec::new(),
                }),
            ),
        ];

        for (request_id, request) in cases {
            let envelope = ControlRequestEnvelope {
                request_id: ControlRequestId::new(request_id),
                session_id: Some(SessionId::new("provider-session")),
                turn_id: Some(TurnId::new("turn-1")),
                thread_id: Some(ThreadId::new("root-thread")),
                is_root: Some(true),
                request,
                presentation: None,
                timeout_ms: None,
                automatic_resolution: None,
            };
            let rx = bridge.queue_harness_control_for_tests("backend-1", envelope.clone());

            resolve_permission_request_inner(
                &manager,
                ResolvePermissionRequestInput {
                    request_id: request_id.to_string(),
                    behavior: PermissionDecisionBehavior::Allow,
                    message: None,
                    updated_input: None,
                },
            )
            .expect("resolve allow");

            let decision = rx.await.expect("decision delivered");
            assert_eq!(decision.updated_input, None);
            let resolution = crate::local_chat::permissions::local_decision_to_control_resolution(
                &envelope, decision,
            )
            .expect("control resolution");
            assert_eq!(
                resolution.decision,
                Some(ControlDecision::AllowOnce),
                "Allow with updated_input=None must map to ControlDecision::AllowOnce for {request_id}"
            );
        }
    }
}
