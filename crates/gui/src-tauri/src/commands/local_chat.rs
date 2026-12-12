mod queue;
pub use queue::*;

use super::*;
use crate::local_chat::{
    LocalChatAnnotation, LocalChatAnnotationStore, LocalChatHarnessKind, LocalChatTurnSettings,
};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use vertebrae_core::PermissionMode;
use vertebrae_sacrum_client::GraphqlClient;

use vertebrae_core::session::{
    HarnessEventPayloadV1, ProviderResumeId, StreamId, TranscriptReplayPageRequest,
    TranscriptReplayRequest, TurnInputProvenance,
};
use vertebrae_core::StepHarness;
use vertebrae_harness::{HarnessFactoryConfig, HarnessRuntimeFactory};

static INDEX_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Open a validated local-chat file reference with the operating system's
/// external file handler. The frontend supplies the captured project root and
/// the raw reference path; canonicalization here closes symlink and traversal
/// gaps before invoking the opener plugin.
#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub fn open_local_file(
    app_handle: tauri::AppHandle,
    project_root: String,
    path: String,
    line: Option<u32>,
    column: Option<u32>,
    editor: Option<String>,
) -> Result<(), CommandError> {
    let file = match resolve_local_file(&project_root, &path) {
        Ok(file) => file,
        Err(error) => {
            log::error!("[LOCAL_FILE] file resolution failed: {}", error.message);
            return Err(error);
        }
    };
    let editor = editor.and_then(|editor| {
        let editor = editor.trim();
        (!editor.is_empty()).then(|| editor.to_string())
    });

    let result =
        super::open_local_file_with_editor(&app_handle, &file, line, column, editor.as_deref());
    if let Err(error) = &result {
        log::error!("[LOCAL_FILE] launch failed: {}", error.message);
    }
    result
}

/// Return the canonical project and Git worktree roots that local-chat file
/// references may target.
#[tauri::command]
#[specta::specta]
pub fn get_local_file_roots(project_root: String) -> Result<Vec<String>, CommandError> {
    let root = fs::canonicalize(project_root).map_err(|error| CommandError {
        message: format!("Could not resolve project root: {error}"),
    })?;
    if !root.is_dir() {
        return Err(CommandError {
            message: "The captured project root is not a directory".to_string(),
        });
    }

    Ok(local_file_roots(&root)
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect())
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
    .map_err(|error| CommandError {
        message: error.to_string(),
    })
}

/// A metadata-only availability check for editor actions.
#[tauri::command]
#[specta::specta]
pub async fn worktree_file_exists(
    worktree_path: String,
    path: String,
) -> Result<bool, CommandError> {
    worktree_files_task(move || {
        let root = vertebrae_worktree_changes::files::worktree_root(Path::new(&worktree_path))?;
        vertebrae_worktree_changes::files::existing_file(&root, &path).map(|file| file.is_some())
    })
    .await
}

fn resolve_local_file(project_root: &str, path: &str) -> Result<PathBuf, CommandError> {
    let root = fs::canonicalize(project_root).map_err(|error| CommandError {
        message: format!("Could not resolve project root: {error}"),
    })?;
    if !root.is_dir() {
        return Err(CommandError {
            message: "The captured project root is not a directory".to_string(),
        });
    }

    let requested = PathBuf::from(path);
    let candidate = if requested.is_absolute() {
        requested
    } else {
        root.join(requested)
    };
    let file = fs::canonicalize(&candidate).map_err(|error| CommandError {
        message: format!("Could not resolve local file reference: {error}"),
    })?;
    let allowed_roots = local_file_roots(&root);
    if !allowed_roots
        .iter()
        .any(|allowed_root| file.starts_with(allowed_root))
        || !file.is_file()
    {
        return Err(CommandError {
            message: "Local file reference is outside the captured project or its Git worktrees"
                .to_string(),
        });
    }
    Ok(file)
}

fn local_file_roots(project_root: &Path) -> Vec<PathBuf> {
    crate::local_chat::worktree_delta::project_worktree_roots(project_root)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalChatActivityStatus {
    #[default]
    Idle,
    Working,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalChatDiscussionBinding {
    pub worktree_path: Option<String>,
    pub review_thread_id: uuid::Uuid,
    pub parent_chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalChatSessionIndexEntry {
    #[serde(default)]
    #[specta(optional)]
    pub activity_status: LocalChatActivityStatus,
    /// Optional association metadata; no raw tool payloads.
    #[serde(default)]
    #[specta(optional)]
    pub association: Option<serde_json::Value>,
    pub id: String,
    #[serde(default)]
    #[specta(optional)]
    pub discussion_binding: Option<LocalChatDiscussionBinding>,
    pub label: String,
    pub title: Option<String>,
    pub title_status: Option<String>,
    pub title_confidence: Option<f64>,
    pub title_user_message_count: u32,
    pub harness: LocalChatHarnessKind,
    /// Provider the session was started with; absent means the harness's
    /// built-in provider.
    #[serde(default)]
    #[specta(optional)]
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub selected_model_id: Option<String>,
    pub selected_reasoning_effort: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub selected_speed_tier: Option<String>,
    pub selected_personality: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub created_at: String,
    pub updated_at: String,
    pub project_path: Option<String>,
    pub provider_resume_id: Option<String>,
    /// Local steering attribution for provider transcripts without turn boundaries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub steering_turn_ids: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub queued_messages: Option<Vec<String>>,
    /// Provider lineage used to group history without opening conversations.
    #[serde(default)]
    #[specta(optional)]
    pub provider_parent_resume_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub parent_chat_id: Option<String>,
    pub thread_total_tokens: Option<u32>,
    pub message_count: u32,
    #[serde(default)]
    #[specta(optional)]
    pub has_user_message: Option<bool>,
    pub lifecycle: String,
    pub status: String,
    /// Waiting `human_input` gate the chat resolves; Resolve reopens the chat
    /// bound to the same run and step.
    #[serde(default)]
    #[specta(optional)]
    pub gate: Option<crate::local_chat::LocalChatGateBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SaveLocalChatSessionIndexInput {
    pub sessions: Vec<LocalChatSessionIndexEntry>,
    #[serde(default)]
    #[specta(optional)]
    pub deleted_ids: Vec<String>,
    #[serde(default)]
    #[specta(optional)]
    pub changed_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LoadLocalChatSessionReplayInput {
    pub session_id: String,
    pub harness: LocalChatHarnessKind,
    pub provider_resume_id: Option<String>,
    pub project_path: Option<String>,
    pub created_at: Option<String>,
    /// Opaque cursor returned by the previous (newer) replay page.
    pub cursor: Option<String>,
    /// Requested normalized event count; the harness applies a safe maximum.
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LoadLocalChatSessionReplayOutput {
    /// Each entry is one serialized, normalized HarnessEventV1 JSON object.
    pub events: Vec<String>,
    pub cache_key: Option<String>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Default)]
struct LocalChatSessionIndex {
    sessions: Vec<LocalChatSessionIndexEntry>,
    // Future or preview harness rows stay local and round-trip as opaque JSON.
    unsupported: Vec<Value>,
}

impl LocalChatSessionIndex {
    fn session_ids(&self) -> std::collections::HashSet<String> {
        self.sessions
            .iter()
            .map(|session| session.id.as_str())
            .chain(self.unsupported.iter().filter_map(|row| row["id"].as_str()))
            .map(str::to_owned)
            .collect()
    }
}

fn local_chat_session_index_path() -> Result<PathBuf, CommandError> {
    let data_dir = vertebrae_installer::data_dir().map_err(|error| CommandError {
        message: format!("Could not determine app data directory: {}", error),
    })?;
    fs::create_dir_all(&data_dir).map_err(|error| CommandError {
        message: format!("Failed to create app data directory: {}", error),
    })?;
    Ok(data_dir.join("local-chat-session-index.json"))
}

// ============================================================================
// Local Chat Commands
// ============================================================================

/// List supported local chat harnesses for provider-neutral local sessions.
#[tauri::command]
#[specta::specta]
pub async fn get_supported_local_chat_harnesses(
    local_chat_manager: State<'_, LocalChatSessionManager>,
) -> Result<LocalChatHarnessCatalog, CommandError> {
    local_chat_manager
        .catalog()
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })
}

/// Start a local chat session ahead of its first turn. Returns whether one
/// now stands by for `create_local_chat_session` to adopt under the same
/// backend session id.
#[tauri::command]
#[specta::specta]
pub async fn prewarm_local_chat_session(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    app_handle: tauri::AppHandle,
    input: CreateLocalChatSessionInput,
) -> Result<bool, LocalChatSessionError> {
    local_chat_manager.prewarm_session(input, app_handle).await
}

/// Give up the session standing by for a chat whose draft went away.
#[tauri::command]
#[specta::specta]
pub async fn release_local_chat_standby(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    chat_session_id: String,
) -> Result<(), LocalChatSessionError> {
    local_chat_manager.release_standby(&chat_session_id).await;
    Ok(())
}

/// Create a provider-neutral local chat session.
#[tauri::command]
#[specta::specta]
pub async fn create_local_chat_session(
    state: State<'_, AppState>,
    local_chat_manager: State<'_, LocalChatSessionManager>,
    app_handle: tauri::AppHandle,
    mut input: CreateLocalChatSessionInput,
) -> Result<(), LocalChatSessionError> {
    log::info!(
        "create_local_chat_session called: harness={:?}, backend_session_id={}, chat_session_id={}, working_dir={:?}, recording_worktree={:?}, resume={:?}, model={:?}, permission_mode={:?}",
        input.harness,
        input.backend_session_id,
        input.chat_session_id,
        input.working_dir,
        input.recording_worktree,
        input.provider_resume_id,
        input.model_id,
        input.permission_mode
    );

    let input = match input.gate {
        Some(gate) => {
            let service_guard = state.services.read().await;
            let service = service_guard
                .as_ref()
                .ok_or(LocalChatSessionError::StartFailed(
                    "No project selected. Please select a project first.".into(),
                ))?;
            let gate = validate_gate_binding(service, gate).await?;
            drop(service_guard);
            input.gate = Some(gate);
            input
        }
        None => input,
    };

    local_chat_manager.create_session(input, app_handle).await
}

/// Rebind a live gate chat to the currently waiting execution and send the
/// updated hidden protocol as a turn. Returns whether a turn was sent; the
/// chat already bound to that execution receives nothing.
#[tauri::command]
#[specta::specta]
pub async fn refresh_local_chat_session_gate(
    state: State<'_, AppState>,
    local_chat_manager: State<'_, LocalChatSessionManager>,
    backend_session_id: String,
    gate: crate::local_chat::LocalChatGateBinding,
) -> Result<bool, LocalChatSessionError> {
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or(LocalChatSessionError::StartFailed(
            "No project selected. Please select a project first.".into(),
        ))?;
    let gate = validate_gate_binding(service, gate).await?;
    drop(service_guard);

    local_chat_manager
        .refresh_gate(&backend_session_id, gate)
        .await
}

/// Top-level `output_schema` properties of a human input gate, in schema
/// order, for the gate panel's field list and answer form. Rust owns this
/// derivation; gate chat bindings carry the same fields.
#[tauri::command]
#[specta::specta]
pub fn human_input_gate_fields(
    output_schema: serde_json::Value,
) -> Vec<crate::local_chat::gate::GateField> {
    crate::local_chat::gate::gate_fields(&output_schema)
}

async fn validate_gate_binding(
    service: &GraphqlClient,
    supplied: crate::local_chat::LocalChatGateBinding,
) -> Result<crate::local_chat::LocalChatGateBinding, LocalChatSessionError> {
    let trace = service
        .task_run_trace(supplied.task_run_id.parse().map_err(|error| {
            LocalChatSessionError::StartFailed(format!("Failed to validate gate chat: {error}"))
        })?)
        .await
        .map_err(|error| {
            LocalChatSessionError::StartFailed(format!("Failed to validate gate chat: {error}"))
        })?;
    canonical_gate_binding(trace, supplied)
}

#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn canonical_gate_binding(
    trace: vertebrae_core::TaskRunTrace,
    supplied: crate::local_chat::LocalChatGateBinding,
) -> Result<crate::local_chat::LocalChatGateBinding, LocalChatSessionError> {
    let mismatch = || {
        LocalChatSessionError::StartFailed(
            "The gate chat does not match a human input execution".into(),
        )
    };
    let task_run_id: vertebrae_core::TaskRunId =
        supplied.task_run_id.parse().map_err(|_| mismatch())?;
    let execution_id: vertebrae_core::StepExecutionId =
        supplied.execution_id.parse().map_err(|_| mismatch())?;
    let run_is_waiting = trace
        .task_runs
        .iter()
        .any(|run| run.id == task_run_id && run.status == vertebrae_core::TaskRunStatus::Waiting);
    if !run_is_waiting {
        return Err(LocalChatSessionError::StartFailed(
            "The human input gate is no longer waiting".into(),
        ));
    }

    let mut attempts = trace
        .step_executions
        .iter()
        .filter(|execution| {
            execution.id == Some(execution_id)
                && execution.task_run_id == Some(task_run_id)
                && execution.step_name == supplied.step_name
                && execution.step_type.as_deref() == Some("human_input")
        })
        .collect::<Vec<_>>();
    if attempts.len() != 1 {
        return Err(LocalChatSessionError::StartFailed(
            "The gate chat does not match a human input execution".into(),
        ));
    }

    let gate_attempts = trace
        .step_executions
        .iter()
        .filter(|execution| {
            execution.task_run_id == Some(task_run_id)
                && execution.step_name == supplied.step_name
                && execution.step_type.as_deref() == Some("human_input")
        })
        .collect::<Vec<_>>();
    let latest_attempt = gate_attempts
        .iter()
        .max_by_key(|execution| execution.started_at);
    if latest_attempt.and_then(|execution| execution.id) != Some(execution_id) {
        return Err(LocalChatSessionError::StartFailed(
            "The gate chat refers to an earlier execution of this step".into(),
        ));
    }

    let execution = attempts.remove(0);
    let config = execution.config.as_ref().ok_or_else(|| {
        LocalChatSessionError::StartFailed("The human input execution has no config".into())
    })?;
    let vertebrae_core::StepConfig::HumanInput(config) = config else {
        return Err(LocalChatSessionError::StartFailed(
            "The human input execution has a non-human-input config".into(),
        ));
    };
    let artifact = config
        .artifact
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            LocalChatSessionError::StartFailed("The human input step has no artifact".into())
        })?;

    Ok(crate::local_chat::LocalChatGateBinding {
        task_run_id: supplied.task_run_id,
        step_name: supplied.step_name,
        execution_id: supplied.execution_id,
        artifact: artifact.to_string(),
        role: config.role.clone(),
        question: config.question.clone(),
        output_schema: config.output_schema.clone(),
        revision: gate_revision(gate_attempts.len(), execution.handoff.as_deref()),
        draftable: Some(config.draftable),
        // The trace read carries the draft, so a (re)started chat picks up
        // from the persisted answers instead of re-asking them.
        draft: config
            .draftable
            .then(|| execution.draft.clone().map(Into::into))
            .flatten(),
    })
}

/// A gate visited more than once in its run is a revision; the waiting
/// execution's handoff carries the review's verdict.
fn gate_revision(
    attempts: usize,
    handoff: Option<&str>,
) -> Option<crate::local_chat::LocalChatGateRevision> {
    if attempts < 2 {
        return None;
    }
    let verdict = handoff
        .map(str::trim)
        .filter(|handoff| !handoff.is_empty())
        .map(|handoff| {
            serde_json::from_str(handoff)
                .unwrap_or_else(|_| serde_json::Value::String(handoff.to_string()))
        });
    Some(crate::local_chat::LocalChatGateRevision {
        attempt: u32::try_from(attempts).unwrap_or(u32::MAX),
        verdict,
    })
}

/// Send a message to a provider-neutral local chat session.
#[tauri::command]
#[specta::specta]
pub async fn send_local_chat_message(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    backend_session_id: String,
    content: String,
    settings: Option<LocalChatTurnSettings>,
) -> Result<(), LocalChatSessionError> {
    log::info!(
        "send_local_chat_message called: backend_session_id={}, content_len={}",
        backend_session_id,
        content.len()
    );

    local_chat_manager
        .send_message(&backend_session_id, &content, settings.unwrap_or_default())
        .await
}

/// Compact an idle local conversation, waiting for provider completion.
#[tauri::command]
#[specta::specta]
pub async fn compact_local_chat_session(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    backend_session_id: String,
) -> Result<(), LocalChatSessionError> {
    local_chat_manager
        .compact_session(&backend_session_id)
        .await
}

/// Deliver a message to the expected active turn.
#[tauri::command]
#[specta::specta]
pub async fn steer_local_chat_turn(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    backend_session_id: String,
    expected_turn_id: String,
    content: String,
) -> Result<String, LocalChatSessionError> {
    local_chat_manager
        .steer_turn(&backend_session_id, &expected_turn_id, content)
        .await
}

/// Interrupt a local chat session's in-flight turn; the session stays open.
#[tauri::command]
#[specta::specta]
pub async fn interrupt_local_chat_turn(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    backend_session_id: String,
    expected_turn_id: Option<String>,
) -> Result<(), LocalChatSessionError> {
    log::info!(
        "interrupt_local_chat_turn called: backend_session_id={}",
        backend_session_id
    );
    local_chat_manager
        .interrupt_turn(&backend_session_id, expected_turn_id.as_deref())
        .await
}

/// Close a provider-neutral local chat session.
#[tauri::command]
#[specta::specta]
pub async fn close_local_chat_session(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    backend_session_id: String,
) -> Result<(), LocalChatSessionError> {
    log::info!(
        "close_local_chat_session called: backend_session_id={}",
        backend_session_id
    );
    local_chat_manager.close_session(&backend_session_id).await
}

/// Set, replace or clear the Git worktree whose per-tool-call changes a live
/// local chat runtime records. The path must be the session's project root or
/// one of its Git worktrees; otherwise recording stays off.
#[tauri::command]
#[specta::specta]
pub async fn set_local_chat_recording_worktree(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    backend_session_id: String,
    worktree_path: Option<String>,
    intended_branch: Option<String>,
) -> Result<(), LocalChatSessionError> {
    log::info!(
        "set_local_chat_recording_worktree called: backend_session_id={backend_session_id}, worktree_path={worktree_path:?}"
    );
    local_chat_manager
        .set_recording_worktree(&backend_session_id, worktree_path, intended_branch)
        .await
}

/// Infer a concise display title for a local chat from its initial prompt.
#[tauri::command]
#[specta::specta]
pub async fn infer_local_chat_session_title(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    input: InferLocalChatSessionTitleInput,
) -> Result<InferLocalChatSessionTitleOutput, CommandError> {
    let harness = input.harness;
    let prompt_count = input.initial_prompts.len();
    let working_dir = input.working_dir.clone();
    log::info!(
        "infer_local_chat_session_title called: harness={:?}, prompt_count={}, working_dir={:?}",
        harness,
        prompt_count,
        working_dir
    );

    let provider_id = input.provider_id.clone();
    let custom_provider = local_chat_manager
        .with_provider_profiles(move |profiles| {
            custom_title_provider(profiles, provider_id.as_deref())
                .map_err(LocalChatSessionError::StartFailed)
        })
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })?;

    match infer_session_title(input, custom_provider, &local_chat_manager.binaries()).await {
        Ok(output) => {
            log::info!(
                "infer_local_chat_session_title succeeded: harness={:?}, title_present={}, confidence={:.2}, sufficient_signal={}",
                harness,
                output
                    .title
                    .as_ref()
                    .is_some_and(|title| !title.trim().is_empty()),
                output.confidence,
                output.sufficient_signal
            );
            Ok(output)
        }
        Err(message) => {
            log::warn!(
                "infer_local_chat_session_title failed: harness={:?}, error={}",
                harness,
                message
            );
            Err(CommandError { message })
        }
    }
}

/// Read the session index at `path`. Annotation files are swept only after
/// the index was read and decoded successfully.
#[expect(
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn read_session_index(path: &Path) -> Result<LocalChatSessionIndex, CommandError> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LocalChatSessionIndex::default());
        }
        Err(error) => {
            return Err(CommandError {
                message: format!("Failed to read local chat session index: {error}"),
            });
        }
    };
    if raw.trim().is_empty() {
        return Ok(LocalChatSessionIndex::default());
    }

    let value = serde_json::from_str::<Value>(&raw).map_err(|error| CommandError {
        message: format!("Failed to parse local chat session index: {error}"),
    })?;
    let rows = match value {
        Value::Array(rows) => rows,
        Value::Object(mut fields) => {
            if fields
                .keys()
                .any(|key| key != "version" && key != "sessions")
            {
                return Err(CommandError {
                    message: "Unsupported local chat session index fields; source retained".into(),
                });
            }
            if fields.remove("version").and_then(|v| v.as_u64()) != Some(1) {
                return Err(CommandError {
                    message: "Unsupported local chat session index version; source retained".into(),
                });
            }
            match fields.remove("sessions") {
                Some(Value::Array(rows)) => rows,
                _ => return Err(invalid_session_index()),
            }
        }
        _ => return Err(invalid_session_index()),
    };

    let mut index = LocalChatSessionIndex::default();
    for row in rows {
        // Only a string discriminant unknown to this build is forward-compatible.
        // A missing, null, or malformed harness still fails typed decoding below.
        let harness = &row["harness"];
        if harness.as_str().is_some_and(|name| !name.trim().is_empty())
            && LocalChatHarnessKind::deserialize(harness).is_err()
        {
            let id = row["id"].as_str().ok_or_else(invalid_session_metadata)?;
            crate::local_chat::annotations::validate_session_id(id)
                .map_err(|_| invalid_session_metadata())?;
            index.unsupported.push(row);
            continue;
        }
        let session = LocalChatSessionIndexEntry::deserialize(&row)
            .map_err(|_| invalid_session_metadata())?;
        let known = serde_json::to_value(&session).expect("session serialization");
        if row
            .as_object()
            .is_none_or(|fields| fields.keys().any(|key| known.get(key).is_none()))
        {
            return Err(CommandError {
                message: "Unsupported local chat session fields; source retained".into(),
            });
        }
        index.sessions.push(session);
    }

    if !index.unsupported.is_empty() {
        log::warn!(
            "[ChatCatalogSync] retained {} local index entries with unsupported harnesses",
            index.unsupported.len()
        );
    }
    Ok(index)
}

fn invalid_session_index() -> CommandError {
    CommandError {
        message: "Invalid local chat session index; source retained".into(),
    }
}

fn invalid_session_metadata() -> CommandError {
    CommandError {
        message: "Invalid local chat session metadata; source retained".into(),
    }
}

#[cfg(test)]
async fn read_session_index_and_sweep(
    path: &Path,
    annotation_store: &LocalChatAnnotationStore,
    local_chat_manager: &LocalChatSessionManager,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    let index = read_session_index(path)?;
    sweep_orphaned_annotations(path, annotation_store, local_chat_manager, &index).await;
    Ok(index.sessions)
}

/// Load the app-managed local chat metadata index from local state only.
#[tauri::command]
#[specta::specta]
pub async fn load_local_chat_session_index(
    state: State<'_, AppState>,
    local_chat_manager: State<'_, LocalChatSessionManager>,
    annotation_store: State<'_, LocalChatAnnotationStore>,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    let _index_guard = INDEX_SERIAL.lock().await;
    let (_index_file, mut sessions) =
        read_index_for_load(&state, &local_chat_manager, &annotation_store).await?;
    super::chat_catalog::hydrate_cached(&state, &mut sessions).await?;
    super::chat_catalog::reset_inactive_activity(
        &mut sessions,
        &local_chat_manager.live_chat_session_ids().await,
    );
    with_codex_lineage(sessions).await
}

/// Reload the index after a full catalog recovery. Reserved for migration and
/// repair; ordinary loads use [`load_local_chat_session_index`].
#[tauri::command]
#[specta::specta]
pub async fn recover_local_chat_session_index(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    local_chat_manager: State<'_, LocalChatSessionManager>,
    annotation_store: State<'_, LocalChatAnnotationStore>,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    let _index_guard = INDEX_SERIAL.lock().await;
    let (_index_file, mut sessions) =
        read_index_for_load(&state, &local_chat_manager, &annotation_store).await?;
    super::chat_catalog::synchronize(
        &state,
        &app,
        &mut sessions,
        super::chat_catalog::SyncRequest::Recover,
    )
    .await?;

    let live = local_chat_manager.live_chat_session_ids().await;
    let changed = super::chat_catalog::reset_inactive_activity(&mut sessions, &live);
    if !changed.is_empty() {
        super::chat_catalog::synchronize(
            &state,
            &app,
            &mut sessions,
            super::chat_catalog::SyncRequest::Edit {
                deleted_ids: &[],
                changed_ids: Some(&changed),
            },
        )
        .await?;
    }
    with_codex_lineage(sessions).await
}

/// Lock and read the index; the returned file lock must outlive the catalog
/// work that follows. Callers hold `INDEX_SERIAL`.
async fn read_index_for_load(
    state: &AppState,
    local_chat_manager: &LocalChatSessionManager,
    annotation_store: &LocalChatAnnotationStore,
) -> Result<(std::fs::File, Vec<LocalChatSessionIndexEntry>), CommandError> {
    let path = local_chat_session_index_path()?;
    let index_file = super::chat_catalog::lock_index(&path).await?;
    let index = read_session_index(&path)?;
    // The legacy index is not the complete session set after migration. In
    // backend mode annotation deletion is explicit, never inferred from it.
    if state.sacrum_client.read().await.is_none() {
        sweep_orphaned_annotations(&path, annotation_store, local_chat_manager, &index).await;
    }
    Ok((index_file, index.sessions))
}

/// Attach Codex transcript lineage so history can group without opening chats.
async fn with_codex_lineage(
    mut sessions: Vec<LocalChatSessionIndexEntry>,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig::default());

        for session in &mut sessions {
            if session.harness != LocalChatHarnessKind::Codex {
                continue;
            }

            let Some(id) = session.provider_resume_id.as_ref() else {
                continue;
            };

            let request = TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new(id.clone()),
                stream_id: StreamId::new(format!("local-history/{}", session.id)),
                project_path: session
                    .discussion_binding
                    .as_ref()
                    .and_then(|binding| binding.worktree_path.as_ref())
                    .or(session.project_path.as_ref())
                    .map(PathBuf::from),
                created_at: Some(session.created_at.clone()),
            };

            match factory.transcript_parent_session(StepHarness::Codex, &request) {
                Ok(Some(parent)) => session.provider_parent_resume_id = Some(parent.to_string()),
                Ok(None) => {}
                Err(error) => {
                    log::warn!("Could not read lineage for session {}: {error}", session.id)
                }
            }
        }

        sessions
    })
    .await
    .map_err(|error| CommandError {
        message: format!("Failed to load session lineage: {error}"),
    })
}

/// Save the app-managed local chat metadata index atomically.
#[tauri::command]
#[specta::specta]
pub async fn save_local_chat_session_index(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    local_chat_manager: State<'_, LocalChatSessionManager>,
    annotation_store: State<'_, LocalChatAnnotationStore>,
    mut input: SaveLocalChatSessionIndexInput,
) -> Result<(), CommandError> {
    let _index_guard = INDEX_SERIAL.lock().await;
    let path = local_chat_session_index_path()?;
    let _index_file = super::chat_catalog::lock_index(&path).await?;
    let previous = read_session_index(&path)?;
    super::chat_catalog::synchronize(
        &state,
        &app,
        &mut input.sessions,
        super::chat_catalog::SyncRequest::Edit {
            deleted_ids: &input.deleted_ids,
            changed_ids: input.changed_ids.as_deref(),
        },
    )
    .await?;

    super::chat_catalog::preserve_sidecars(
        &state,
        &mut input.sessions,
        previous.sessions,
        &input.deleted_ids,
    )
    .await?;

    let index = LocalChatSessionIndex {
        sessions: input.sessions,
        unsupported: previous.unsupported,
    };
    if super::chat_catalog::save_pending_legacy(&state, &path, &index.sessions, &index.unsupported)
        .await?
    {
        return Ok(());
    }

    write_session_index_and_sweep(&path, index, &annotation_store, &local_chat_manager).await
}

/// Atomically replace the session index at `path`, then sweep annotation
/// files of sessions it no longer lists.
async fn write_session_index_and_sweep(
    path: &Path,
    index: LocalChatSessionIndex,
    annotation_store: &LocalChatAnnotationStore,
    local_chat_manager: &LocalChatSessionManager,
) -> Result<(), CommandError> {
    super::chat_catalog::write_legacy_index(path, index.sessions.iter(), &index.unsupported)?;
    sweep_orphaned_annotations(path, annotation_store, local_chat_manager, &index).await;
    Ok(())
}

/// Remove annotation files of sessions absent from a session index that was
/// just read or written successfully. The index lists every project's
/// sessions, and chats with a live runtime are always kept.
async fn sweep_orphaned_annotations(
    index_path: &Path,
    annotation_store: &LocalChatAnnotationStore,
    local_chat_manager: &LocalChatSessionManager,
    index: &LocalChatSessionIndex,
) {
    // Once any account has catalog state, the legacy index no longer lists
    // every session. This also applies when the backend is temporarily unconfigured.
    let Some(root) = index_path.parent() else {
        return;
    };
    match root.join("chat-catalog-ownership.json").try_exists() {
        Ok(false) => {}
        _ => return,
    }

    let known_session_ids = index.session_ids();
    let live_session_ids = local_chat_manager.live_chat_session_ids().await;
    let store = annotation_store.clone();
    let swept = tauri::async_runtime::spawn_blocking(move || {
        store.sweep_orphans(&known_session_ids, &live_session_ids)
    })
    .await;
    match swept {
        Ok(Ok(removed)) if !removed.is_empty() => {
            log::info!(
                "[LOCAL_CHAT] removed annotations of {} unknown sessions",
                removed.len()
            )
        }
        Ok(Ok(_)) => {}
        Ok(Err(error)) => log::warn!("[LOCAL_CHAT] annotation sweep failed: {error}"),
        Err(error) => log::warn!("[LOCAL_CHAT] annotation sweep task failed: {error}"),
    }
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
    .map_err(|error| CommandError {
        message: format!("Failed to load local chat annotations: {error}"),
    })?
    .map_err(|error| CommandError {
        message: format!("Failed to load local chat annotations: {error}"),
    })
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
        .map_err(|error| CommandError {
            message: format!("Failed to delete local chat annotations: {error}"),
        })?
        .map_err(|error| CommandError {
            message: format!("Failed to delete local chat annotations: {error}"),
        })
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
        environment: crate::shell_environment::user_shell_environment().variables,
        provider_profiles: profiles.clone(),
        ..HarnessFactoryConfig::default()
    })
    .custom_provider_process_launch(&id)
    .map(Some)
    .map_err(|error| error.to_string())
}

/// A provider-owned child conversation available in the Chat Sessions panel.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LocalChatChildSession {
    pub provider_resume_id: String,
    pub spawn_tool_call_id: Option<String>,
    pub label: String,
    pub is_active: Option<bool>,
}

#[tauri::command]
#[specta::specta]
pub async fn discover_local_chat_child_sessions(
    input: LoadLocalChatSessionReplayInput,
) -> Result<Vec<LocalChatChildSession>, CommandError> {
    let Some(resume_id) = input.provider_resume_id.filter(|id| !id.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let harness = match input.harness {
        LocalChatHarnessKind::Claude => StepHarness::Claude,
        LocalChatHarnessKind::Codex => StepHarness::Codex,
        LocalChatHarnessKind::Acp => return Ok(Vec::new()),
    };
    let request = TranscriptReplayRequest {
        provider_resume_id: ProviderResumeId::new(resume_id),
        stream_id: StreamId::new(format!("local-replay/{}", input.session_id)),
        project_path: input.project_path.map(PathBuf::from),
        created_at: input.created_at,
    };
    tauri::async_runtime::spawn_blocking(move || {
        HarnessRuntimeFactory::new(HarnessFactoryConfig::default())
            .discover_child_sessions(harness, &request)
            .map(|children| {
                children
                    .into_iter()
                    .map(|child| LocalChatChildSession {
                        provider_resume_id: child.provider_resume_id.to_string(),
                        spawn_tool_call_id: child.spawn_tool_call_id.map(|id| id.to_string()),
                        label: child.label,
                        is_active: child.is_active,
                    })
                    .collect()
            })
    })
    .await
    .map_err(|error| CommandError {
        message: format!("Failed to join child-session discovery: {error}"),
    })?
    .map_err(|error| CommandError {
        message: format!("Failed to discover child sessions: {error}"),
    })
}

/// Discover and replay a persisted provider transcript through the
/// provider-owned harness adapter. The GUI receives only normalized V1 event
/// JSON and never needs to know the Claude or Codex file layout.
#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn load_local_chat_session_replay(
    annotation_store: State<'_, LocalChatAnnotationStore>,
    input: LoadLocalChatSessionReplayInput,
) -> Result<LoadLocalChatSessionReplayOutput, CommandError> {
    let Some(provider_resume_id) = input
        .provider_resume_id
        .filter(|value| !value.trim().is_empty())
    else {
        return Ok(LoadLocalChatSessionReplayOutput {
            events: Vec::new(),
            cache_key: None,
            next_cursor: None,
            has_more: false,
        });
    };
    let harness = match input.harness {
        LocalChatHarnessKind::Claude => StepHarness::Claude,
        LocalChatHarnessKind::Codex => StepHarness::Codex,
        LocalChatHarnessKind::Acp => {
            return Ok(LoadLocalChatSessionReplayOutput {
                events: Vec::new(),
                cache_key: None,
                next_cursor: None,
                has_more: false,
            })
        }
    };
    let claude_local_chat = input.harness == LocalChatHarnessKind::Claude;
    let session_id = input.session_id.clone();
    let request = TranscriptReplayRequest {
        provider_resume_id: ProviderResumeId::new(provider_resume_id.clone()),
        stream_id: StreamId::new(format!("local-replay/{}", input.session_id)),
        project_path: input.project_path.map(PathBuf::from),
        created_at: input.created_at,
    };
    let page_request = TranscriptReplayPageRequest {
        cursor: input.cursor,
        limit: input.limit.map(|limit| limit as usize),
    };
    let store = annotation_store.inner().clone();
    let capture_session = session_id.clone();
    let replay = tauri::async_runtime::spawn_blocking(move || {
        let phase = if page_request.cursor.is_some() { "older" } else { "newest" };
        let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig::default());
        let captures = match store.load(&capture_session) {
            Ok(entries) => entries,
            Err(error) => {
                log::warn!("[CHAT_HISTORY] could not load replay captures: {error}");
                Vec::new()
            }
        };
        let captures = crate::local_chat::file_history::ReplayCaptureIndex::new(&captures);
        let result = (|| {
            use crate::local_chat::file_history::LegacyReplayCache;
            static LEGACY_REPLAY: std::sync::LazyLock<LegacyReplayCache> =
                std::sync::LazyLock::new(LegacyReplayCache::default);
            let mut page = factory.replay_transcript_page(harness, &request, &page_request)?;
            if let Some(page) = page.as_mut().filter(|page| !page.events.is_empty()) {
                let legacy = LEGACY_REPLAY.get_or_build(&page.cache_key, &captures, || {
                    match factory.replay_transcript(harness, &request) {
                        Ok(Some(transcript)) if transcript.cache_key() == page.cache_key => {
                            Some(captures.legacy_replies(&request, &transcript.events))
                        }
                        Ok(_) => None,
                        Err(error) => {
                            log::warn!("[CHAT_HISTORY] legacy replay context unavailable: {error}");
                            None
                        }
                    }
                });
                captures.attach(&request, &mut page.events, legacy.as_deref());
            }
            Ok::<_, vertebrae_core::session::HarnessError>(page)
        })();
        match &result {
            Ok(page) => log::debug!(
                "[LOCAL_CHAT_REPLAY] provider={harness:?} session={} phase={phase} cursor={:?} cache_key={:?} next_cursor={:?} events={}",
                request.provider_resume_id, page_request.cursor,
                page.as_ref().map(|page| &page.cache_key),
                page.as_ref().and_then(|page| page.next_cursor.as_ref()),
                page.as_ref().map_or(0, |page| page.events.len()),
            ),
            Err(error) => log::warn!(
                "[LOCAL_CHAT_REPLAY] provider={harness:?} session={} phase={phase} cursor={:?} error={error}",
                request.provider_resume_id, page_request.cursor,
            ),
        }
        result
    })
    .await
    .map_err(|error| CommandError {
        message: format!("Failed to join local chat replay loader: {error}"),
    })?
    .map_err(|error| CommandError {
        message: format!("Failed to replay local chat transcript: {error}"),
    })?;
    let events = replay
        .as_ref()
        .map(|page| {
            if claude_local_chat {
                for event in &page.events {
                    if let HarnessEventPayloadV1::TurnInput(turn_input) = &event.payload {
                        if turn_input.provenance == TurnInputProvenance::Human {
                            let timestamp = event.timestamp.to_rfc3339();
                            crate::telemetry::record_message_received(
                                "persisted_jsonl",
                                event
                                    .correlation
                                    .session_id
                                    .as_ref()
                                    .map(|id| id.as_str())
                                    .unwrap_or(&session_id),
                                turn_input.thread_id.as_str(),
                                event.correlation.turn_id.as_ref().map(|id| id.as_str()),
                                event.provider_sequence.or(Some(event.sequence)),
                                Some(&timestamp),
                                &turn_input.content,
                            );
                        }
                    }
                }
            }
            page.events
                .iter()
                .map(serde_json::to_string)
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()
        .map_err(|error| CommandError {
            message: format!("Failed to serialize local chat replay: {error}"),
        })?
        .unwrap_or_default();
    Ok(LoadLocalChatSessionReplayOutput {
        events,
        cache_key: replay.as_ref().map(|page| page.cache_key.clone()),
        next_cursor: replay.as_ref().and_then(|page| page.next_cursor.clone()),
        has_more: replay.as_ref().is_some_and(|page| page.has_more),
    })
}

/// Resolve a local chat permission request shown in the GUI.
#[tauri::command]
#[specta::specta]
pub async fn resolve_permission_request(
    local_chat_manager: State<'_, LocalChatSessionManager>,
    input: ResolvePermissionRequestInput,
) -> Result<serde_json::Value, ResolvePermissionRequestError> {
    resolve_permission_request_inner(&local_chat_manager, input)
}

pub(crate) fn resolve_permission_request_inner(
    local_chat_manager: &LocalChatSessionManager,
    input: ResolvePermissionRequestInput,
) -> Result<serde_json::Value, ResolvePermissionRequestError> {
    let (behavior, message, updated_input) = match input.behavior {
        PermissionDecisionBehavior::Allow => {
            let updated_input = match input.updated_input {
                Some(value @ serde_json::Value::Object(_)) => Some(value),
                Some(_) => {
                    return Err(ResolvePermissionRequestError {
                        kind: ResolvePermissionRequestErrorKind::Invalid,
                        message:
                            "Allowed permission requests require updated_input to be a JSON object."
                                .to_string(),
                    });
                }
                None => Some(json!({})),
            };
            ("allow", None, updated_input)
        }
        PermissionDecisionBehavior::Deny => (
            "deny",
            Some(
                input
                    .message
                    .unwrap_or_else(|| "Denied from Vertebrae GUI".to_string()),
            ),
            None,
        ),
    };

    local_chat_manager
        .resolve_permission_request(
            &input.request_id,
            LocalPermissionDecision {
                behavior: behavior.to_string(),
                message,
                updated_input,
            },
        )
        .map_err(permission_resolution_error)
}

fn permission_resolution_error(error: PermissionBridgeError) -> ResolvePermissionRequestError {
    match error {
        PermissionBridgeError::NotFound(request_id) => ResolvePermissionRequestError {
            kind: ResolvePermissionRequestErrorKind::NotFound,
            message: format!("Permission request not found or already resolved: {request_id}"),
        },
        PermissionBridgeError::Unavailable => ResolvePermissionRequestError {
            kind: ResolvePermissionRequestErrorKind::Unavailable,
            message: "Permission request connection is no longer available".to_string(),
        },
        PermissionBridgeError::Invalid(message) => ResolvePermissionRequestError {
            kind: ResolvePermissionRequestErrorKind::Invalid,
            message,
        },
        PermissionBridgeError::Internal(message) => ResolvePermissionRequestError {
            kind: ResolvePermissionRequestErrorKind::Internal,
            message,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn gate_trace(
        status: vertebrae_core::TaskRunStatus,
        second_execution: bool,
    ) -> vertebrae_core::TaskRunTrace {
        let started_at = chrono::Utc::now();
        let mut executions = vec![vertebrae_core::StepExecution {
            id: Some(vertebrae_core::Id::fixture("exec-1")),
            task_id: vertebrae_core::Id::fixture("task-1"),
            task_run_id: Some(vertebrae_core::Id::fixture("run-1")),
            workflow_id: vertebrae_core::Id::fixture("workflow-1"),
            step_name: "approve".into(),
            step_type: Some("human_input".into()),
            started_at,
            completed_at: None,
            status: vertebrae_core::ExecutionStatus::InProgress,
            context: None,
            config: Some(vertebrae_core::StepConfig::HumanInput(
                vertebrae_core::HumanInputConfig {
                    role: Some("Authoritative role.".into()),
                    question: Some("Authoritative question?".into()),
                    artifact: Some("approval".into()),
                    output_schema: Some(serde_json::json!({ "type": "object" })),
                    ..Default::default()
                },
            )),
            output: None,
            transition_result: None,
            model_used: None,
            session_id: None,
            token_usage: None,
            cost_usd: None,
            duration_ms: None,
            model_provider: None,
            handoff: None,
            draft: None,
        }];
        if second_execution {
            executions.push(vertebrae_core::StepExecution {
                id: Some(vertebrae_core::Id::fixture("exec-2")),
                started_at: started_at + chrono::Duration::seconds(1),
                ..executions[0].clone()
            });
        }
        vertebrae_core::TaskRunTrace {
            root_task_run_id: vertebrae_core::Id::fixture("run-1"),
            task_runs: vec![vertebrae_core::TaskRun {
                id: vertebrae_core::Id::fixture("run-1"),
                task_id: vertebrae_core::Id::fixture("task-1"),
                project_id: vertebrae_core::Id::fixture("project-1"),
                user_id: None,
                status,
                max_concurrency: None,
                started_at: None,
                ended_at: None,
                stop_requested_at: None,
                latest_step_execution_id: Some(vertebrae_core::Id::fixture("exec-1")),
                outcome_kind: None,
                outcome_context: None,
                parent_task_run_id: None,
                root_task_run_id: Some(vertebrae_core::Id::fixture("run-1")),
                triggered_by_step_execution_id: None,
                inserted_at: None,
                updated_at: None,
            }],
            step_executions: executions,
            session_logs: Vec::new(),
        }
    }

    fn supplied_gate() -> crate::local_chat::LocalChatGateBinding {
        crate::local_chat::LocalChatGateBinding {
            task_run_id: vertebrae_core::fixture_id("run-1"),
            step_name: "approve".into(),
            execution_id: vertebrae_core::fixture_id("exec-1"),
            artifact: "forged".into(),
            role: Some("Forged role.".into()),
            question: Some("Forged question?".into()),
            output_schema: Some(serde_json::json!("forged")),
            revision: None,
            draftable: None,
            draft: None,
        }
    }

    #[test]
    fn gate_bindings_are_rebuilt_from_the_waiting_execution_config() {
        let gate = canonical_gate_binding(
            gate_trace(vertebrae_core::TaskRunStatus::Waiting, false),
            supplied_gate(),
        )
        .expect("valid gate");

        assert_eq!(gate.artifact, "approval");
        assert_eq!(gate.role.as_deref(), Some("Authoritative role."));
        assert_eq!(gate.question.as_deref(), Some("Authoritative question?"));
        assert_eq!(
            gate.output_schema,
            Some(serde_json::json!({ "type": "object" }))
        );
    }

    #[test]
    fn draftable_gate_bindings_carry_sacrums_flag_draft_and_fields() {
        let mut trace = gate_trace(vertebrae_core::TaskRunStatus::Waiting, false);
        let execution = &mut trace.step_executions[0];
        let Some(vertebrae_core::StepConfig::HumanInput(config)) = execution.config.as_mut() else {
            panic!("human_input config");
        };
        config.output_schema = Some(serde_json::json!({
            "type": "object",
            "required": ["approved"],
            "properties": { "approved": { "type": "boolean", "description": "Ship?" } }
        }));
        config.draftable = true;
        let mut values = serde_json::Map::new();
        values.insert("approved".into(), serde_json::json!(true));
        execution.draft = Some(vertebrae_core::HumanInputDraft {
            execution_id: vertebrae_core::Id::fixture("exec-1"),
            values,
            missing: Vec::new(),
            invalid: Vec::new(),
            complete: true,
            updated_at: None,
        });

        let gate = canonical_gate_binding(
            trace,
            crate::local_chat::LocalChatGateBinding {
                draftable: Some(false),
                ..supplied_gate()
            },
        )
        .expect("valid gate");

        assert_eq!(gate.draftable, Some(true));
        let draft = gate.draft.expect("the draft seeds the protocol");
        assert_eq!(draft.values, serde_json::json!({ "approved": true }));
        assert!(draft.complete);
    }

    #[test]
    fn non_draftable_gate_bindings_carry_no_draft() {
        let gate = canonical_gate_binding(
            gate_trace(vertebrae_core::TaskRunStatus::Waiting, false),
            crate::local_chat::LocalChatGateBinding {
                draftable: Some(true),
                ..supplied_gate()
            },
        )
        .expect("valid gate");

        assert_eq!(gate.draftable, Some(false));
        assert_eq!(gate.draft, None);
    }

    #[test]
    fn rebinding_a_revisited_gate_carries_the_attempt_and_verdict() {
        let mut trace = gate_trace(vertebrae_core::TaskRunStatus::Waiting, true);
        trace.step_executions[1].handoff = Some(r#"{"reasons":"Missing rollback plan"}"#.into());
        let supplied = crate::local_chat::LocalChatGateBinding {
            execution_id: vertebrae_core::fixture_id("exec-2"),
            revision: Some(crate::local_chat::LocalChatGateRevision {
                attempt: 9,
                verdict: Some(serde_json::json!("forged")),
            }),
            ..supplied_gate()
        };

        let gate = canonical_gate_binding(trace, supplied).expect("valid revision");

        assert_eq!(
            gate.revision,
            Some(crate::local_chat::LocalChatGateRevision {
                attempt: 2,
                verdict: Some(serde_json::json!({ "reasons": "Missing rollback plan" })),
            })
        );
    }

    #[test]
    fn first_gate_visits_are_not_revisions() {
        let gate = canonical_gate_binding(
            gate_trace(vertebrae_core::TaskRunStatus::Waiting, false),
            supplied_gate(),
        )
        .expect("valid gate");

        assert_eq!(gate.revision, None);
        assert_eq!(
            gate_revision(2, Some("not json")).and_then(|revision| revision.verdict),
            Some(serde_json::json!("not json"))
        );
    }

    #[test]
    fn gate_bindings_reject_stale_executions_and_closed_runs() {
        let stale = canonical_gate_binding(
            gate_trace(vertebrae_core::TaskRunStatus::Waiting, true),
            supplied_gate(),
        )
        .expect_err("earlier attempt must be rejected");
        assert!(stale.to_string().contains("earlier execution"));

        let closed = canonical_gate_binding(
            gate_trace(vertebrae_core::TaskRunStatus::Completed, false),
            supplied_gate(),
        )
        .expect_err("closed run must be rejected");
        assert!(closed.to_string().contains("no longer waiting"));
    }

    #[test]
    fn permission_resolution_errors_have_stable_kinds() {
        for (error, expected_kind) in [
            (
                PermissionBridgeError::NotFound("request-1".to_string()),
                ResolvePermissionRequestErrorKind::NotFound,
            ),
            (
                PermissionBridgeError::Unavailable,
                ResolvePermissionRequestErrorKind::Unavailable,
            ),
            (
                PermissionBridgeError::Invalid("bad input".to_string()),
                ResolvePermissionRequestErrorKind::Invalid,
            ),
            (
                PermissionBridgeError::Internal("lock failed".to_string()),
                ResolvePermissionRequestErrorKind::Internal,
            ),
        ] {
            assert_eq!(permission_resolution_error(error).kind, expected_kind);
        }
    }

    #[test]
    fn permission_command_rejects_non_object_updated_input_as_invalid() {
        let manager = LocalChatSessionManager::with_harnesses_for_tests(Vec::new());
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

    #[test]
    fn local_file_resolution_requires_a_canonical_file_under_the_project_root() {
        let root = tempdir().expect("temporary root");
        let inside = root.path().join("src").join("main.rs");
        fs::create_dir_all(inside.parent().expect("parent")).expect("source directory");
        fs::write(&inside, "fn main() {}\n").expect("source file");

        let resolved = resolve_local_file(root.path().to_str().unwrap(), "src/main.rs")
            .expect("contained source file");
        assert_eq!(resolved, fs::canonicalize(inside).unwrap());

        let outside = root.path().parent().unwrap().join("outside.rs");
        fs::write(&outside, "fn outside() {}\n").expect("outside file");
        let error = resolve_local_file(root.path().to_str().unwrap(), outside.to_str().unwrap())
            .expect_err("outside file must be rejected");
        assert!(error.message.contains("outside the captured project"));
        let _ = fs::remove_file(outside);
    }

    fn index_entry(id: &str) -> LocalChatSessionIndexEntry {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "label": id,
            "titleUserMessageCount": 0,
            "harness": "claude",
            "createdAt": "2026-10-28T00:00:00Z",
            "updatedAt": "2026-10-28T00:00:00Z",
            "messageCount": 1,
            "lifecycle": "idle",
            "status": "open",
        }))
        .expect("valid index entry")
    }

    #[test]
    fn session_index_speed_tier_preserves_choices_and_normalizes_absence_to_null() {
        let legacy = serde_json::to_value(index_entry("tier")).unwrap();
        assert!(legacy["selectedSpeedTier"].is_null());
        for tier in ["fast", "default"] {
            let mut wire = legacy.clone();
            wire["selectedSpeedTier"] = serde_json::json!(tier);
            let entry: LocalChatSessionIndexEntry = serde_json::from_value(wire).unwrap();
            assert_eq!(entry.selected_speed_tier.as_deref(), Some(tier));
            assert_eq!(
                serde_json::to_value(entry).unwrap()["selectedSpeedTier"],
                tier
            );
        }
        let mut missing = legacy.clone();
        missing.as_object_mut().unwrap().remove("selectedSpeedTier");
        let entry: LocalChatSessionIndexEntry = serde_json::from_value(missing).unwrap();
        assert!(serde_json::to_value(entry).unwrap()["selectedSpeedTier"].is_null());
        let mut malformed = legacy;
        malformed["selectedSpeedTier"] = serde_json::json!(42);
        assert!(serde_json::from_value::<LocalChatSessionIndexEntry>(malformed).is_err());
    }

    fn annotation_fixture(
        dir: &std::path::Path,
        session_ids: &[&str],
    ) -> (LocalChatAnnotationStore, PathBuf) {
        let annotations = dir.join("local-chat-annotations");
        let store = LocalChatAnnotationStore::new(
            Ok(annotations.clone()),
            crate::local_chat::LocalChatEventSink::inert_for_tests(),
        );
        fs::create_dir_all(&annotations).unwrap();
        for session_id in session_ids {
            fs::write(annotations.join(format!("{session_id}.jsonl")), "").unwrap();
        }
        (store, annotations)
    }

    #[tokio::test]
    async fn a_failed_index_read_sweeps_no_annotations() {
        let dir = tempdir().unwrap();
        let (store, annotations) = annotation_fixture(dir.path(), &["chat-1"]);
        let manager = LocalChatSessionManager::with_harnesses_for_tests(Vec::new());
        let index = dir.path().join("local-chat-session-index.json");
        fs::write(&index, "{ not json").unwrap();

        read_session_index_and_sweep(&index, &store, &manager)
            .await
            .expect_err("corrupt index must fail");
        fs::write(&index, r#"{"version":1,"sessions":[{"id":7}]}"#).unwrap();
        read_session_index_and_sweep(&index, &store, &manager)
            .await
            .expect_err("undecodable index must fail");

        assert!(annotations.join("chat-1.jsonl").exists());
    }

    #[tokio::test]
    async fn migrated_catalog_prevents_legacy_index_sweeps_even_without_a_backend_connection() {
        let dir = tempdir().unwrap();
        let (store, annotations) = annotation_fixture(dir.path(), &["backend-only", "legacy"]);
        let manager = LocalChatSessionManager::with_harnesses_for_tests(Vec::new());
        let index = dir.path().join("local-chat-session-index.json");
        fs::write(dir.path().join("chat-catalog-ownership.json"), "{}").unwrap();

        write_session_index_and_sweep(
            &index,
            LocalChatSessionIndex {
                sessions: vec![index_entry("legacy")],
                ..Default::default()
            },
            &store,
            &manager,
        )
        .await
        .unwrap();
        read_session_index_and_sweep(&index, &store, &manager)
            .await
            .unwrap();

        assert!(annotations.join("backend-only.jsonl").exists());
        assert!(annotations.join("legacy.jsonl").exists());
    }

    #[test]
    fn future_legacy_versions_and_fields_are_not_silently_rewritten() {
        let dir = tempdir().unwrap();
        let index = dir.path().join("local-chat-session-index.json");
        let mut row = serde_json::to_value(index_entry("chat")).unwrap();
        row["futureField"] = serde_json::json!(true);
        let source = serde_json::json!({"version": 1, "sessions": [row]}).to_string();
        fs::write(&index, &source).unwrap();
        assert!(read_session_index(&index).is_err());
        assert_eq!(fs::read_to_string(&index).unwrap(), source);

        let source =
            serde_json::json!({"version": 2, "sessions": [index_entry("chat")]}).to_string();
        fs::write(&index, &source).unwrap();
        assert!(read_session_index(&index).is_err());
        assert_eq!(fs::read_to_string(&index).unwrap(), source);
    }

    #[tokio::test]
    async fn unsupported_harness_rows_survive_supported_edits_and_annotation_sweeps() {
        let dir = tempdir().unwrap();
        let (store, annotations) =
            annotation_fixture(dir.path(), &["claude", "future-chat", "orphan"]);
        let manager = LocalChatSessionManager::with_harnesses_for_tests(Vec::new());
        let path = dir.path().join("local-chat-session-index.json");
        let claude = index_entry("claude");
        let mut codex = index_entry("codex");
        codex.harness = LocalChatHarnessKind::Codex;
        let unsupported = serde_json::json!({
            "id": "future-chat",
            "harness": "future_test_harness",
            "futureField": {"provider": ["opaque", null]}
        });
        let rows = serde_json::json!([claude, unsupported, codex]);
        for document in [
            rows.clone(),
            serde_json::json!({"version": 1, "sessions": rows}),
        ] {
            fs::write(&path, document.to_string()).unwrap();
            let visible = read_session_index_and_sweep(&path, &store, &manager)
                .await
                .unwrap();
            assert_eq!(
                visible.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
                ["claude", "codex"]
            );
            assert!(annotations.join("future-chat.jsonl").exists());
            assert!(!annotations.join("orphan.jsonl").exists());

            let mut index = read_session_index(&path).unwrap();
            index.sessions[0].label = "Edited".into();
            write_session_index_and_sweep(&path, index, &store, &manager)
                .await
                .unwrap();

            let reloaded = read_session_index(&path).unwrap();
            assert_eq!(reloaded.sessions[0].label, "Edited");
            assert_eq!(reloaded.unsupported, [unsupported.clone()]);
            assert!(annotations.join("future-chat.jsonl").exists());
        }
    }

    #[test]
    fn malformed_harness_or_unsupported_identity_retains_the_source() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("local-chat-session-index.json");
        let mut missing_harness = serde_json::to_value(index_entry("chat")).unwrap();
        missing_harness.as_object_mut().unwrap().remove("harness");
        for row in [
            missing_harness,
            serde_json::json!({"id": "chat", "harness": null}),
            serde_json::json!({"id": "chat", "harness": 7}),
            serde_json::json!({"id": "chat", "harness": ""}),
            serde_json::json!({"harness": "future_test_harness"}),
            serde_json::json!({"id": 7, "harness": "future_test_harness"}),
        ] {
            let source = serde_json::json!({"version": 1, "sessions": [row]}).to_string();
            fs::write(&path, &source).unwrap();
            assert_eq!(
                read_session_index(&path).err().unwrap().message,
                "Invalid local chat session metadata; source retained"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
        }
    }

    #[tokio::test]
    async fn reading_and_saving_the_index_sweep_annotations_of_unknown_sessions() {
        let dir = tempdir().unwrap();
        let (store, annotations) = annotation_fixture(dir.path(), &["kept", "dropped", "later"]);
        let manager = LocalChatSessionManager::with_harnesses_for_tests(Vec::new());
        let index = dir.path().join("local-chat-session-index.json");

        write_session_index_and_sweep(
            &index,
            LocalChatSessionIndex {
                sessions: vec![index_entry("kept"), index_entry("later")],
                ..Default::default()
            },
            &store,
            &manager,
        )
        .await
        .unwrap();
        assert!(!annotations.join("dropped.jsonl").exists());

        fs::write(
            &index,
            serde_json::json!({
                "version": 1,
                "sessions": [serde_json::to_value(index_entry("kept")).unwrap()],
            })
            .to_string(),
        )
        .unwrap();
        let sessions = read_session_index_and_sweep(&index, &store, &manager)
            .await
            .unwrap();

        assert_eq!(sessions.len(), 1);
        assert!(annotations.join("kept.jsonl").exists());
        assert!(!annotations.join("later.jsonl").exists());
    }
}

/// Read a worktree only when the chat changes view is opened or refreshed.
#[tauri::command]
#[specta::specta]
pub async fn load_worktree_changes(
    worktree_path: String,
    request: vertebrae_worktree_changes::comparison::ComparisonRequest,
) -> Result<vertebrae_worktree_changes::comparison::WorktreeChanges, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        vertebrae_worktree_changes::comparison::load_comparison(Path::new(&worktree_path), request)
    })
    .await
    .map_err(|error| CommandError {
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        message: error.to_string(),
    })
}

/// Change sides (and their semantic diffs) load on blocking workers; a
/// scroll through many files must not occupy them all.
static SEMANTIC_IN_FLIGHT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// Both sides of one changed file, and in semantic mode its semantic diff
/// (computed off the UI thread from those same texts, and cached in Rust).
#[tauri::command]
#[specta::specta]
pub async fn load_change_sides(
    worktree_path: String,
    comparison: vertebrae_worktree_changes::comparison::ComparisonSnapshot,
    path: String,
    old_path: Option<String>,
    semantic: bool,
) -> Result<vertebrae_worktree_changes::sides::ChangeSides, CommandError> {
    let _permit = SEMANTIC_IN_FLIGHT
        .acquire()
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })?;
    worktree_files_task(move || {
        vertebrae_worktree_changes::sides::load(
            Path::new(&worktree_path),
            &comparison,
            &path,
            old_path.as_deref(),
            semantic,
        )
    })
    .await
}

/// A changed file's patch, to cut into walk pieces when it is new.
#[derive(serde::Deserialize, specta::Type)]
pub struct NewFilePatch {
    pub path: String,
    pub patch: String,
}

/// The pieces a hunk walk reads each new file in: line spans covering it
/// from its first line to its last, one per code block. `None` for a file
/// that is not new or not cut (another language, or too slow to parse).
#[tauri::command]
#[specta::specta]
pub async fn walk_pieces(
    files: Vec<NewFilePatch>,
) -> Result<Vec<Option<Vec<vertebrae_syntax::semantic::LineSpan>>>, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        files
            .iter()
            .map(|file| vertebrae_worktree_changes::walk::pieces(&file.path, &file.patch))
            .collect()
    })
    .await
    .map_err(|error| CommandError {
        message: error.to_string(),
    })
}

/// Code-intelligence requests run on blocking workers; a burst of
/// expansions in a call tree must not occupy them all.
static INTELLIGENCE_IN_FLIGHT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// Semantic edits and their one-hop call relations for a comparison.
#[tauri::command]
#[specta::specta]
pub async fn compare_changed_symbols(
    worktree_path: String,
    comparison: vertebrae_worktree_changes::comparison::ComparisonSnapshot,
    paths: Vec<vertebrae_worktree_changes::sides::ChangedPath>,
) -> Result<
    vertebrae_syntax::changed_symbols::ChangedSymbols,
    vertebrae_worktree_changes::intelligence::CodeIntelligenceError,
> {
    use vertebrae_worktree_changes::{intelligence, sides as change_sides};
    let limit = change_sides::GRAPH_TIME + std::time::Duration::from_secs(1);
    intelligence::bounded(&INTELLIGENCE_IN_FLIGHT, limit, move || {
        change_sides::changed_symbols(Path::new(&worktree_path), &comparison, paths)
    })
    .await
}

/// Definitions, references, or incoming/outgoing calls in a worktree's
/// working copy or one of its commits. Each answer names its provider and
/// says when it was cut short by the request budget; a request never
/// blocks past the budget plus a margin.
#[tauri::command]
#[specta::specta]
pub async fn code_intelligence(
    worktree_path: String,
    snapshot: vertebrae_worktree_changes::intelligence::IntelligenceSnapshot,
    request: vertebrae_worktree_changes::intelligence::IntelligenceRequest,
) -> Result<
    vertebrae_worktree_changes::intelligence::IntelligenceAnswer,
    vertebrae_worktree_changes::intelligence::CodeIntelligenceError,
> {
    use vertebrae_worktree_changes::intelligence;
    let limit = intelligence::budget().time + std::time::Duration::from_secs(1);
    intelligence::bounded(&INTELLIGENCE_IN_FLIGHT, limit, move || {
        intelligence::answer(Path::new(&worktree_path), &snapshot, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_comparison_choices(
    worktree_path: String,
) -> Result<Vec<vertebrae_worktree_changes::comparison::ComparisonChoice>, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        vertebrae_worktree_changes::comparison::choices(Path::new(&worktree_path))
    })
    .await
    .map_err(|error| CommandError {
        message: error.to_string(),
    })?
    .map_err(|error| CommandError {
        message: error.to_string(),
    })
}

async fn worktree_files_task<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, vertebrae_worktree_changes::files::FilesError> + Send + 'static,
) -> Result<T, CommandError> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })?
        .map_err(|error| CommandError {
            message: error.to_string(),
        })
}

/// List one worktree directory for the Files sidebar; `""` is the root.
#[tauri::command]
#[specta::specta]
pub async fn list_worktree_directory(
    worktree_path: String,
    path: String,
) -> Result<vertebrae_worktree_changes::files::DirectoryListing, CommandError> {
    worktree_files_task(move || {
        vertebrae_worktree_changes::files::list_directory(Path::new(&worktree_path), &path)
    })
    .await
}

/// Read the working copy of a worktree file for editing.
#[tauri::command]
#[specta::specta]
pub async fn read_worktree_file(
    worktree_path: String,
    path: String,
) -> Result<vertebrae_worktree_changes::files::FileBody, CommandError> {
    worktree_files_task(move || {
        vertebrae_worktree_changes::files::read_file(Path::new(&worktree_path), &path)
    })
    .await
}

/// Read a worktree file at the selected changes baseline.
#[tauri::command]
#[specta::specta]
pub async fn read_worktree_baseline_file(
    worktree_path: String,
    path: String,
    commit: String,
) -> Result<vertebrae_worktree_changes::files::FileBody, CommandError> {
    worktree_files_task(move || {
        vertebrae_worktree_changes::files::read_commit(Path::new(&worktree_path), &path, &commit)
    })
    .await
}

/// Save a worktree file only if it still holds the revision that was read.
#[tauri::command]
#[specta::specta]
pub async fn save_worktree_file(
    worktree_path: String,
    path: String,
    contents: String,
    expected_revision: String,
) -> Result<vertebrae_worktree_changes::files::SaveOutcome, CommandError> {
    worktree_files_task(move || {
        vertebrae_worktree_changes::files::save_file(
            Path::new(&worktree_path),
            &path,
            &contents,
            &expected_revision,
        )
    })
    .await
}
