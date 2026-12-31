//! Chat-runtime and typed `local_chat` RPC handlers forwarding to
//! `LocalHost::client()`, `LocalHost::manager()`, annotation store, and
//! local index/queue storage.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use vertebrae_chat_runtime::account_catalog::{
    self as ac, IndexFile, LocalChatSessionIndexEntry, SaveLocalChatSessionIndexInput, SyncRequest,
    lock_index,
};
use vertebrae_chat_runtime::acp_transcript;
use vertebrae_chat_runtime::annotations::{LocalChatAnnotation, validate_session_id};
use vertebrae_chat_runtime::file_history;
use vertebrae_chat_runtime::gate::LocalChatGateBinding;
use vertebrae_chat_runtime::permissions::LocalPermissionDecision;
use vertebrae_chat_runtime::replay::{self, LoadLocalChatSessionReplayInput};
use vertebrae_chat_runtime::store::{
    ChatWorkspaceScope, ClearChatDraftInput, LocalChatStore, SaveChatDraftInput,
    SaveChatWorkspaceInput, is_review_discussion,
};
use vertebrae_chat_runtime::title_inference::{
    InferLocalChatSessionTitleInput, infer_session_title,
};
use vertebrae_chat_runtime::turn_delivery::QueueAction;
use vertebrae_chat_runtime::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput, ChatRuntimeSnapshot,
    ChatRuntimeSnapshotQuery, CreateLocalChatSessionInput, LocalChatAnnotationStore,
    LocalChatHarnessKind, LocalChatTurnSettings,
};
use vertebrae_core::{
    StepHarness,
    session::{ProviderResumeId, StreamId, TranscriptReplayRequest},
};
use vertebrae_harness::{HarnessFactoryConfig, HarnessRuntimeFactory};

use crate::local_server::handlers::{LocalServerState, chat_catalog};
use crate::local_server::protocol::{ApiError, LocalServerResult};

const SESSION_INDEX_FILENAME: &str = "local-chat-session-index.json";
const QUEUE_DIRNAME: &str = "local-chat-queues";
static INDEX_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) fn data_root(state: &LocalServerState) -> Result<PathBuf, ApiError> {
    if let Some(dir) = state.config.data_dir() {
        return Ok(dir.to_path_buf());
    }
    vertebrae_installer::data_dir().map_err(|e| ApiError::internal(e.to_string()))
}

fn require_annotation_store(
    state: &LocalServerState,
) -> Result<LocalChatAnnotationStore, ApiError> {
    state
        .local_host
        .manager()
        .annotation_store()
        .cloned()
        .ok_or_else(|| ApiError::internal("Local chat annotation store is unavailable"))
}

fn require_local_store(state: &LocalServerState) -> Result<LocalChatStore, ApiError> {
    state
        .local_host
        .manager()
        .local_store()
        .ok_or_else(|| ApiError::internal("Local chat SQLite store is unavailable"))
}

pub(super) async fn handle_command(
    state: &LocalServerState,
    command: ChatRuntimeCommand,
) -> Result<LocalServerResult, ApiError> {
    let output = state
        .local_host
        .client()
        .send_command(command)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::ChatOutput(output))
}

pub(super) async fn handle_query_snapshot(
    state: &LocalServerState,
    query: ChatRuntimeSnapshotQuery,
) -> Result<LocalServerResult, ApiError> {
    let snapshot = state
        .local_host
        .client()
        .query_snapshot(query)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::ChatSnapshot(snapshot))
}

pub(super) async fn get_supported_harnesses(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    match state
        .local_host
        .client()
        .query_snapshot(ChatRuntimeSnapshotQuery::Catalog)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        ChatRuntimeSnapshot::Catalog(catalog) => {
            Ok(LocalServerResult::LocalChatHarnessCatalog(catalog))
        }
        ChatRuntimeSnapshot::ActiveConversations(_)
        | ChatRuntimeSnapshot::Conversation(_)
        | ChatRuntimeSnapshot::PendingPermissions(_)
        | ChatRuntimeSnapshot::Replay { .. }
        | ChatRuntimeSnapshot::AcpTranscript(_) => Err(ApiError::internal(
            "unexpected snapshot response for catalog query",
        )),
    }
}

pub(super) async fn prewarm_session(
    state: &LocalServerState,
    input: CreateLocalChatSessionInput,
) -> Result<LocalServerResult, ApiError> {
    let out = state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::PrewarmSession(input))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let prewarmed = matches!(out, ChatRuntimeCommandOutput::Bool(true));
    Ok(LocalServerResult::Bool(prewarmed))
}

pub(super) async fn release_standby(
    state: &LocalServerState,
    chat_session_id: String,
) -> Result<LocalServerResult, ApiError> {
    state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::ReleaseStandby { chat_session_id })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn create_session(
    state: &LocalServerState,
    mut input: CreateLocalChatSessionInput,
) -> Result<LocalServerResult, ApiError> {
    if let Some(gate) = input.gate.take() {
        input.gate = Some(
            vertebrae_chat_runtime::gate::validate_gate_binding(
                &state.project_registry()?,
                gate,
                input.project_id.as_deref(),
            )
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?,
        );
    }
    match state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::CreateSession(input))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        ChatRuntimeCommandOutput::Queue(view) => {
            Ok(LocalServerResult::OptionalQueueView(Some(view)))
        }
        ChatRuntimeCommandOutput::Unit => Ok(LocalServerResult::OptionalQueueView(None)),
        ChatRuntimeCommandOutput::Bool(_)
        | ChatRuntimeCommandOutput::String(_)
        | ChatRuntimeCommandOutput::Accepted(_) => {
            Err(ApiError::internal("Unexpected launch response"))
        }
    }
}

pub(super) async fn refresh_gate(
    state: &LocalServerState,
    backend_session_id: String,
    gate: LocalChatGateBinding,
) -> Result<LocalServerResult, ApiError> {
    let gate =
        vertebrae_chat_runtime::gate::validate_gate_binding(&state.project_registry()?, gate, None)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
    let out = state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::RefreshGate {
            backend_session_id,
            gate,
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let refreshed = matches!(out, ChatRuntimeCommandOutput::Bool(true));
    Ok(LocalServerResult::Bool(refreshed))
}

pub(super) async fn send_message(
    state: &LocalServerState,
    backend_session_id: String,
    content: String,
    settings: Option<LocalChatTurnSettings>,
) -> Result<LocalServerResult, ApiError> {
    match state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id,
            content,
            settings: settings.unwrap_or_default(),
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        ChatRuntimeCommandOutput::Bool(sent) => Ok(LocalServerResult::Bool(sent)),
        ChatRuntimeCommandOutput::Queue(_)
        | ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::String(_)
        | ChatRuntimeCommandOutput::Accepted(_) => {
            Err(ApiError::internal("Unexpected send response"))
        }
    }
}

pub(super) async fn submit_message(
    state: &LocalServerState,
    backend_session_id: String,
    request_id: String,
    content: String,
    settings: LocalChatTurnSettings,
) -> Result<LocalServerResult, ApiError> {
    match state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::SubmitTurn {
            backend_session_id,
            request_id,
            content,
            settings,
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        ChatRuntimeCommandOutput::Accepted(accepted) => {
            Ok(LocalServerResult::TurnAccepted(accepted))
        }
        ChatRuntimeCommandOutput::Queue(_)
        | ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::Bool(_)
        | ChatRuntimeCommandOutput::String(_) => {
            Err(ApiError::internal("Unexpected submit response"))
        }
    }
}

pub(super) async fn delivery_queue(
    state: &LocalServerState,
    backend_session_id: String,
    action: QueueAction,
) -> Result<LocalServerResult, ApiError> {
    match state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::Queue {
            backend_session_id,
            action,
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        ChatRuntimeCommandOutput::Queue(view) => Ok(LocalServerResult::QueueView(view)),
        ChatRuntimeCommandOutput::Bool(_)
        | ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::String(_)
        | ChatRuntimeCommandOutput::Accepted(_) => {
            Err(ApiError::internal("Unexpected queue response"))
        }
    }
}

pub(super) async fn compact_session(
    state: &LocalServerState,
    backend_session_id: String,
) -> Result<LocalServerResult, ApiError> {
    state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::CompactSession { backend_session_id })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn steer_turn(
    state: &LocalServerState,
    backend_session_id: String,
    expected_turn_id: String,
    content: String,
) -> Result<LocalServerResult, ApiError> {
    match state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::SteerTurn {
            backend_session_id,
            expected_turn_id,
            content,
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        ChatRuntimeCommandOutput::String(turn_id) => Ok(LocalServerResult::String(turn_id)),
        ChatRuntimeCommandOutput::Unit
        | ChatRuntimeCommandOutput::Bool(_)
        | ChatRuntimeCommandOutput::Queue(_)
        | ChatRuntimeCommandOutput::Accepted(_) => Ok(LocalServerResult::String(String::new())),
    }
}

pub(super) async fn interrupt_turn(
    state: &LocalServerState,
    backend_session_id: String,
    expected_turn_id: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::InterruptTurn {
            backend_session_id,
            expected_turn_id,
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn close_session(
    state: &LocalServerState,
    backend_session_id: String,
) -> Result<LocalServerResult, ApiError> {
    state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::CloseSession { backend_session_id })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn set_recording_worktree(
    state: &LocalServerState,
    backend_session_id: String,
    worktree_path: Option<String>,
    intended_branch: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::SetRecordingWorktree {
            backend_session_id,
            worktree_path,
            intended_branch,
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn infer_title(
    state: &LocalServerState,
    input: InferLocalChatSessionTitleInput,
) -> Result<LocalServerResult, ApiError> {
    let provider_id = input.provider_id.clone();
    let custom_provider = state
        .local_host
        .manager()
        .with_provider_profiles(move |profiles| {
            let Some(provider_id) = provider_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                return Ok(None);
            };
            let id = vertebrae_core::ProviderId::new(provider_id)
                .map_err(vertebrae_chat_runtime::LocalChatSessionError::StartFailed)?;
            if id.is_builtin() {
                return Ok(None);
            }
            HarnessRuntimeFactory::new(HarnessFactoryConfig {
                environment: vertebrae_chat_runtime::shell_environment::user_shell_environment()
                    .variables,
                provider_profiles: profiles.clone(),
                ..HarnessFactoryConfig::default()
            })
            .custom_provider_process_launch(&id)
            .map(Some)
            .map_err(|e| vertebrae_chat_runtime::LocalChatSessionError::StartFailed(e.to_string()))
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;

    let output = infer_session_title(
        input,
        custom_provider,
        &state.local_host.manager().binaries(),
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(LocalServerResult::InferredSessionTitle(output))
}

pub(super) async fn read_history_file(
    state: &LocalServerState,
    session_id: String,
    turn_id: String,
    path: String,
) -> Result<LocalServerResult, ApiError> {
    let store = require_annotation_store(state)?;
    let result = tokio::task::spawn_blocking(move || {
        file_history::read_for_view(&store, &session_id, &turn_id, &path)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::HistoryRead(result))
}

#[derive(Default)]
struct LocalChatSessionIndex {
    sessions: Vec<LocalChatSessionIndexEntry>,
    // Future or preview harness rows stay local and round-trip as opaque JSON.
    unsupported: Vec<Value>,
}

impl LocalChatSessionIndex {
    fn write(&self, path: &Path) -> Result<(), ApiError> {
        let mut sessions = self
            .sessions
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        sessions.extend_from_slice(&self.unsupported);
        IndexFile::Versioned {
            version: 1,
            sessions,
        }
        .write(path)
        .map_err(|e| ApiError::internal(e.message))
    }

    fn session_ids(&self) -> HashSet<String> {
        self.sessions
            .iter()
            .map(|session| session.id.as_str())
            .chain(self.unsupported.iter().filter_map(|row| row["id"].as_str()))
            .map(str::to_owned)
            .collect()
    }
}

fn invalid_session_metadata() -> ApiError {
    ApiError::bad_request("Invalid local chat session metadata; source retained")
}

fn decode_sessions(rows: Vec<Value>) -> Result<LocalChatSessionIndex, ApiError> {
    let mut index = LocalChatSessionIndex::default();
    for row in rows {
        // Only a string discriminant unknown to this build is forward-compatible.
        // A missing, null, or malformed harness still fails typed decoding below.
        let harness = &row["harness"];
        if harness.as_str().is_some_and(|name| !name.trim().is_empty())
            && LocalChatHarnessKind::deserialize(harness).is_err()
        {
            let id = row["id"].as_str().ok_or_else(invalid_session_metadata)?;
            validate_session_id(id).map_err(|_| invalid_session_metadata())?;
            index.unsupported.push(row);
            continue;
        }
        let session = serde_json::from_value(row).map_err(|_| invalid_session_metadata())?;
        index.sessions.push(session);
    }
    Ok(index)
}

async fn open_session_index(
    state: &LocalServerState,
) -> Result<(PathBuf, fs::File, LocalChatSessionIndex), ApiError> {
    let dir = data_root(state)?;
    fs::create_dir_all(&dir).map_err(|e| ApiError::internal(e.to_string()))?;
    let path = dir.join(SESSION_INDEX_FILENAME);
    let lock = lock_index(&path)
        .await
        .map_err(|e| ApiError::internal(e.message))?;
    let mut file = IndexFile::read(&path).map_err(|e| ApiError::internal(e.message))?;
    let rows = std::mem::take(file.rows().map_err(|e| ApiError::internal(e.message))?);
    let index = decode_sessions(rows)?;
    Ok((path, lock, index))
}

pub(super) async fn load_session_index(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    load_sessions_inner(state, false).await
}

pub(super) async fn recover_session_index(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    load_sessions_inner(state, true).await
}

async fn load_sessions_inner(
    state: &LocalServerState,
    recover: bool,
) -> Result<LocalServerResult, ApiError> {
    let _index_guard = INDEX_SERIAL.lock().await;
    let (path, _index_file, index) = open_session_index(state).await?;
    let live = state.local_host.manager().live_chat_session_ids().await;
    if state.sacrum_client.read().await.is_none() {
        sweep_orphaned_annotations(&path, state, &live, &index).await;
    }

    let mut sessions = index.sessions;
    let ctx = chat_catalog::catalog_ctx(state);
    if recover {
        let fx = ac::synchronize(&ctx, &mut sessions, SyncRequest::Recover)
            .await
            .map_err(|e| ApiError::internal(e.message))?;
        chat_catalog::emit_side_effects(state, fx);
    } else {
        ac::hydrate_cached(&ctx, &mut sessions)
            .await
            .map_err(|e| ApiError::internal(e.message))?;
    }

    let changed = ac::reset_inactive_activity(&mut sessions, &live);
    if recover && !changed.is_empty() {
        let edit = SyncRequest::Edit {
            deleted_ids: &[],
            changed_ids: Some(&changed),
        };
        let fx = ac::synchronize(&ctx, &mut sessions, edit)
            .await
            .map_err(|e| ApiError::internal(e.message))?;
        chat_catalog::emit_side_effects(state, fx);
    }

    let sessions = with_codex_lineage(sessions).await?;
    Ok(LocalServerResult::LocalChatSessionIndex(sessions))
}

/// Attach Codex transcript lineage so history can group without opening chats.
async fn with_codex_lineage(
    mut sessions: Vec<LocalChatSessionIndexEntry>,
) -> Result<Vec<LocalChatSessionIndexEntry>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig::default());

        for session in &mut sessions {
            if session.metadata.harness != LocalChatHarnessKind::Codex {
                continue;
            }
            let Some(id) = session.metadata.provider_resume_id.as_ref() else {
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
                created_at: Some(session.metadata.created_at.clone()),
            };
            match factory.transcript_parent_session(StepHarness::Codex, &request) {
                Ok(Some(parent)) => {
                    session.metadata.provider_parent_resume_id = Some(parent.to_string());
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!("Could not read lineage for session {}: {error}", session.id);
                }
            }
        }
        sessions
    })
    .await
    .map_err(|error| ApiError::internal(format!("Failed to load session lineage: {error}")))
}

pub(super) async fn save_session_index(
    state: &LocalServerState,
    input: SaveLocalChatSessionIndexInput,
) -> Result<LocalServerResult, ApiError> {
    // The index is what syncs, and lists what no review owns.
    if input
        .sessions
        .iter()
        .any(|row| is_review_discussion(&row.id))
    {
        return Err(ApiError::new(
            "invalid",
            "A review's discussion is not kept with the chats",
        ));
    }
    let _index_guard = INDEX_SERIAL.lock().await;
    let (path, _index_file, mut index) = open_session_index(state).await?;
    let ctx = chat_catalog::catalog_ctx(state);
    if let Some(fx) = ac::save_pending(&ctx, &path, &mut index.sessions, &index.unsupported, input)
        .await
        .map_err(|e| ApiError::internal(e.message))?
    {
        chat_catalog::emit_side_effects(state, fx);
        return Ok(LocalServerResult::Unit);
    }

    let live = state.local_host.manager().live_chat_session_ids().await;
    index.write(&path)?;
    sweep_orphaned_annotations(&path, state, &live, &index).await;
    Ok(LocalServerResult::Unit)
}

/// Remove annotation files of sessions absent from a session index that was
/// just read or written successfully. Once any account has catalog state, the
/// legacy index no longer lists every session so sweeping is skipped.
async fn sweep_orphaned_annotations(
    index_path: &Path,
    state: &LocalServerState,
    live_session_ids: &HashSet<String>,
    index: &LocalChatSessionIndex,
) {
    let Some(store) = state.local_host.manager().annotation_store().cloned() else {
        return;
    };
    let ownership = index_path.with_file_name("chat-catalog-ownership.json");
    if !matches!(ac::transport_read(&ownership), Ok(None)) {
        return;
    }

    let known_session_ids = index.session_ids();
    let live_session_ids = live_session_ids.clone();
    let swept = tokio::task::spawn_blocking(move || {
        store.sweep_orphans(&known_session_ids, &live_session_ids)
    })
    .await;
    match swept {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => {
            tracing::warn!("[LOCAL_CHAT] annotation sweep failed: {error}");
        }
        Err(error) => {
            tracing::warn!("[LOCAL_CHAT] annotation sweep failed: {error}");
        }
    }
}

pub(super) async fn load_queues(state: &LocalServerState) -> Result<LocalServerResult, ApiError> {
    let dir = data_root(state)?.join(QUEUE_DIRNAME);
    let entries = tokio::task::spawn_blocking(move || read_queues_dir(&dir))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(LocalServerResult::LocalChatSessionIndex(entries))
}

pub(super) async fn save_queue(
    state: &LocalServerState,
    session_id: String,
    session: Option<LocalChatSessionIndexEntry>,
) -> Result<LocalServerResult, ApiError> {
    let dir = data_root(state)?.join(QUEUE_DIRNAME);
    tokio::task::spawn_blocking(move || write_queue_file(&dir, &session_id, session))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(LocalServerResult::Unit)
}

fn write_queue_file(
    directory: &Path,
    id: &str,
    session: Option<LocalChatSessionIndexEntry>,
) -> Result<(), ApiError> {
    validate_session_id(id).map_err(|_| ApiError::bad_request("Invalid chat session id"))?;
    let file = directory.join(format!("{id}.json"));
    let Some(session) = session else {
        return match fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(ApiError::internal(format!(
                "Could not remove local chat queue: {e}"
            ))),
        };
    };
    if session.id != id
        || session.metadata.harness != LocalChatHarnessKind::Acp
        || session.queued_messages.as_ref().is_none_or(Vec::is_empty)
    {
        return Err(ApiError::bad_request(
            "Queue snapshot requires matching ACP session id and non-empty queued messages",
        ));
    }
    fs::create_dir_all(directory)
        .map_err(|e| ApiError::internal(format!("Could not create queue directory: {e}")))?;
    let bytes = serde_json::to_vec(&session)
        .map_err(|e| ApiError::internal(format!("Could not serialize queue snapshot: {e}")))?;
    fs::write(&file, &bytes)
        .map_err(|e| ApiError::internal(format!("Could not persist local chat queue: {e}")))?;
    Ok(())
}

fn read_queues_dir(directory: &Path) -> Result<Vec<LocalChatSessionIndexEntry>, ApiError> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(ApiError::internal(format!(
                "Could not read local chat queues: {e}"
            )));
        }
    };
    Ok(entries
        .flatten()
        .filter_map(|entry| {
            if entry.path().extension().and_then(|ext| ext.to_str()) != Some("json") {
                return None;
            }
            let bytes = fs::read(entry.path()).ok()?;
            let session: LocalChatSessionIndexEntry = serde_json::from_slice(&bytes).ok()?;
            (session.metadata.harness == LocalChatHarnessKind::Acp
                && session
                    .queued_messages
                    .as_ref()
                    .is_some_and(|queue| !queue.is_empty())
                && entry.file_name().to_str() == Some(&format!("{}.json", session.id)))
            .then_some(session)
        })
        .collect())
}

pub(super) async fn load_annotations(
    state: &LocalServerState,
    session_id: String,
) -> Result<LocalServerResult, ApiError> {
    let store = require_annotation_store(state)?;
    let annotations = tokio::task::spawn_blocking(move || {
        store.load(&session_id).map(|entries| {
            entries
                .into_iter()
                .map(LocalChatAnnotation::frontend)
                .collect::<Vec<_>>()
        })
    })
    .await
    .map_err(|e| ApiError::internal(format!("Failed to load local chat annotations: {e}")))?
    .map_err(|e| ApiError::internal(format!("Failed to load local chat annotations: {e}")))?;
    Ok(LocalServerResult::LocalChatAnnotations(annotations))
}

pub(super) async fn delete_annotations(
    state: &LocalServerState,
    session_id: String,
) -> Result<LocalServerResult, ApiError> {
    let store = require_annotation_store(state)?;
    tokio::task::spawn_blocking(move || store.delete(&session_id))
        .await
        .map_err(|e| ApiError::internal(format!("Failed to delete local chat annotations: {e}")))?
        .map_err(|e| ApiError::internal(format!("Failed to delete local chat annotations: {e}")))?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn discover_child_sessions(
    input: LoadLocalChatSessionReplayInput,
) -> Result<LocalServerResult, ApiError> {
    let children = replay::discover(input).await.map_err(ApiError::internal)?;
    Ok(LocalServerResult::LocalChatChildSessions(children))
}

pub(super) async fn load_session_replay(
    state: &LocalServerState,
    input: LoadLocalChatSessionReplayInput,
) -> Result<LocalServerResult, ApiError> {
    let store = require_annotation_store(state)?;
    let output = replay::load(&store, input)
        .await
        .map_err(ApiError::internal)?;
    Ok(LocalServerResult::LocalChatSessionReplay(output))
}

pub(super) async fn resolve_permission(
    state: &LocalServerState,
    request_id: String,
    decision: LocalPermissionDecision,
) -> Result<LocalServerResult, ApiError> {
    if decision.behavior == "allow"
        && let Some(ref updated) = decision.updated_input
        && !updated.is_object()
    {
        return Err(ApiError::bad_request(
            "Allowed permission requests require updated_input to be a JSON object.",
        ));
    }
    state
        .local_host
        .client()
        .send_command(ChatRuntimeCommand::ResolvePermission {
            request_id,
            decision: decision.clone(),
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::LocalPermissionDecision(decision))
}

pub(super) async fn load_acp_transcript(
    state: &LocalServerState,
    session_id: String,
) -> Result<LocalServerResult, ApiError> {
    let entries = acp_transcript::load_with_fallback(state.local_host.client(), session_id)
        .await
        .map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "ACP transcript storage failed");
            ApiError::internal("Could not access the local ACP transcript.")
        })?;
    Ok(LocalServerResult::ChatSnapshot(
        ChatRuntimeSnapshot::AcpTranscript(entries),
    ))
}

pub(super) async fn recover_acp_transcript(
    state: &LocalServerState,
    provider_id: String,
    provider_resume_id: String,
    working_dir: String,
) -> Result<LocalServerResult, ApiError> {
    let messages = state
        .local_host
        .manager()
        .recover_acp_history(provider_id, provider_resume_id, working_dir.into())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::RecoveredAcpMessages(messages))
}

pub(super) async fn load_chat_workspace(
    state: &LocalServerState,
    scope: ChatWorkspaceScope,
) -> Result<LocalServerResult, ApiError> {
    let store = require_local_store(state)?;
    let snapshot = store
        .load_chat_workspace(&scope)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::ChatWorkspaceSnapshot(snapshot))
}

pub(super) async fn save_chat_workspace(
    state: &LocalServerState,
    input: SaveChatWorkspaceInput,
) -> Result<LocalServerResult, ApiError> {
    let store = require_local_store(state)?;
    let outcome = store
        .save_chat_workspace(&input)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(LocalServerResult::ChatWorkspaceSaveOutcome(outcome))
}

pub(super) async fn load_chat_drafts(
    state: &LocalServerState,
    scope: ChatWorkspaceScope,
) -> Result<LocalServerResult, ApiError> {
    let store = require_local_store(state)?;
    let drafts = store
        .load_chat_drafts(&scope)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::ChatDrafts(drafts))
}

pub(super) async fn load_chat_draft_revisions(
    state: &LocalServerState,
    scope: ChatWorkspaceScope,
) -> Result<LocalServerResult, ApiError> {
    let store = require_local_store(state)?;
    let revisions = store
        .load_chat_draft_revisions(&scope)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::ChatDraftRevisions(revisions))
}

pub(super) async fn save_chat_draft(
    state: &LocalServerState,
    input: SaveChatDraftInput,
) -> Result<LocalServerResult, ApiError> {
    let store = require_local_store(state)?;
    let outcome = store
        .save_chat_draft(&input)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(LocalServerResult::ChatDraftSaveOutcome(outcome))
}

pub(super) async fn clear_chat_draft(
    state: &LocalServerState,
    input: ClearChatDraftInput,
) -> Result<LocalServerResult, ApiError> {
    let store = require_local_store(state)?;
    let outcome = store
        .clear_chat_draft(&input)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(LocalServerResult::ChatDraftSaveOutcome(outcome))
}

pub(super) async fn flush_chat_persistence(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let store = require_local_store(state)?;
    store
        .flush_chat_persistence()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::Unit)
}
