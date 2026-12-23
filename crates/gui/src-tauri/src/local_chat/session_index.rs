#[cfg(test)]
use super::LocalChatSessionManager;
use super::{
    DaemonChatRuntimeClient, LocalChatAnnotationStore, LocalChatGateBinding, LocalChatHarnessKind,
};
use crate::commands::{chat_catalog, command_error, AppState, CommandError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
use vertebrae_core::{
    session::{ProviderResumeId, StreamId, TranscriptReplayRequest},
    PermissionMode, StepHarness,
};
use vertebrae_harness::{HarnessFactoryConfig, HarnessRuntimeFactory};

static INDEX_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
pub struct CatalogMetadata {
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
    pub provider_resume_id: Option<String>,
    /// Provider lineage used to group history without opening conversations.
    #[serde(default)]
    #[specta(optional)]
    pub provider_parent_resume_id: Option<String>,
    pub thread_total_tokens: Option<u32>,
    pub message_count: u32,
    #[serde(default)]
    #[specta(optional)]
    pub has_user_message: Option<bool>,
    pub lifecycle: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalChatSessionIndexEntry {
    #[serde(default)]
    #[specta(optional)]
    pub activity_status: LocalChatActivityStatus,
    /// Optional association metadata; no raw tool payloads.
    #[serde(default)]
    #[specta(optional)]
    pub association: Option<Value>,
    pub id: String,
    #[serde(default)]
    #[specta(optional)]
    pub discussion_binding: Option<LocalChatDiscussionBinding>,
    #[serde(flatten)]
    pub metadata: CatalogMetadata,
    pub project_path: Option<String>,
    /// Local steering attribution for provider transcripts without turn boundaries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub steering_turn_ids: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub queued_messages: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub parent_chat_id: Option<String>,
    /// Waiting `human_input` gate the chat resolves; Resolve reopens the chat
    /// bound to the same run and step.
    #[serde(default)]
    #[specta(optional)]
    pub gate: Option<LocalChatGateBinding>,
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

#[derive(Default)]
pub(crate) struct LocalChatSessionIndex {
    pub(crate) sessions: Vec<LocalChatSessionIndexEntry>,
    // Future or preview harness rows stay local and round-trip as opaque JSON.
    unsupported: Vec<Value>,
}

impl LocalChatSessionIndex {
    pub(crate) fn write_pending(&self, path: &Path) -> Result<(), CommandError> {
        if self.sessions.is_empty() && self.unsupported.is_empty() {
            return remove_index(path);
        }
        self.write(path)
    }

    fn write(&self, path: &Path) -> Result<(), CommandError> {
        let mut sessions = self
            .sessions
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(command_error)?;
        sessions.extend_from_slice(&self.unsupported);
        IndexFile::Versioned {
            version: 1,
            sessions,
        }
        .write(path)
    }

    fn session_ids(&self) -> std::collections::HashSet<String> {
        self.sessions
            .iter()
            .map(|session| session.id.as_str())
            .chain(self.unsupported.iter().filter_map(|row| row["id"].as_str()))
            .map(str::to_owned)
            .collect()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum IndexFile {
    Legacy(Vec<Value>),
    Versioned { version: u64, sessions: Vec<Value> },
}

impl IndexFile {
    pub(crate) fn read(path: &Path) -> Result<Self, CommandError> {
        match fs::read_to_string(path) {
            Ok(raw) if raw.trim().is_empty() => Ok(Self::Legacy(Vec::new())),
            Ok(raw) => serde_json::from_str(&raw).map_err(|_| invalid_session_index()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::Legacy(Vec::new())),
            Err(e) => Err(command_error(e)),
        }
    }

    pub(crate) fn rows(&mut self) -> Result<&mut Vec<Value>, CommandError> {
        match self {
            Self::Legacy(rows)
            | Self::Versioned {
                version: 1,
                sessions: rows,
            } => Ok(rows),
            Self::Versioned { .. } => Err(invalid_session_index()),
        }
    }

    pub(crate) fn write(&self, path: &Path) -> Result<(), CommandError> {
        let bytes = serde_json::to_vec(self).map_err(command_error)?;
        crate::private_file::replace(path, &bytes).map_err(command_error)
    }
}

fn read_session_index(path: &Path) -> Result<LocalChatSessionIndex, CommandError> {
    decode_sessions(std::mem::take(IndexFile::read(path)?.rows()?))
}

async fn open_index() -> Result<(PathBuf, fs::File, LocalChatSessionIndex), CommandError> {
    let dir = vertebrae_installer::data_dir().map_err(command_error)?;
    fs::create_dir_all(&dir).map_err(command_error)?;
    let path = dir.join("local-chat-session-index.json");
    let lock = chat_catalog::lock_index(&path).await?;
    let index = read_session_index(&path)?;
    Ok((path, lock, index))
}

fn decode_sessions(rows: Vec<Value>) -> Result<LocalChatSessionIndex, CommandError> {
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
        let session = serde_json::from_value(row).map_err(|_| invalid_session_metadata())?;
        index.sessions.push(session);
    }

    Ok(index)
}

pub(crate) fn remove_index(path: &Path) -> Result<(), CommandError> {
    match fs::remove_file(path) {
        Ok(()) => fs::File::open(path.parent().ok_or_else(invalid_session_index)?)
            .and_then(|dir| dir.sync_all())
            .map_err(command_error),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(command_error(e)),
    }
}

fn invalid_session_index() -> CommandError {
    command_error("Invalid local chat session index; source retained")
}

fn invalid_session_metadata() -> CommandError {
    command_error("Invalid local chat session metadata; source retained")
}

#[cfg(test)]
async fn read_session_index_and_sweep(
    path: &Path,
    annotation_store: &LocalChatAnnotationStore,
    local_chat_manager: &LocalChatSessionManager,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    let index = read_session_index(path)?;
    let live = local_chat_manager.live_chat_session_ids().await;
    sweep_orphaned_annotations(path, annotation_store, &live, &index).await;
    Ok(index.sessions)
}

pub(crate) async fn load_sessions(
    state: &AppState,
    chat_runtime: &DaemonChatRuntimeClient,
    annotations: &LocalChatAnnotationStore,
    recovery: Option<&tauri::AppHandle>,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    use chat_catalog::SyncRequest;

    let _index_guard = INDEX_SERIAL.lock().await;
    let (path, _index_file, index) = open_index().await?;
    let live = chat_runtime.live_chat_session_ids().await;
    if state.sacrum_client.read().await.is_none() {
        sweep_orphaned_annotations(&path, annotations, &live, &index).await;
    }

    let mut sessions = index.sessions;
    match recovery {
        Some(app) => {
            chat_catalog::synchronize(state, app, &mut sessions, SyncRequest::Recover).await?
        }
        None => chat_catalog::hydrate_cached(state, &mut sessions).await?,
    }

    let changed = chat_catalog::reset_inactive_activity(&mut sessions, &live);
    if let Some(app) = recovery.filter(|_| !changed.is_empty()) {
        let edit = SyncRequest::Edit {
            deleted_ids: &[],
            changed_ids: Some(&changed),
        };
        chat_catalog::synchronize(state, app, &mut sessions, edit).await?;
    }

    with_codex_lineage(sessions).await
}

/// Attach Codex transcript lineage so history can group without opening chats.
async fn with_codex_lineage(
    mut sessions: Vec<LocalChatSessionIndexEntry>,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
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
                    session.metadata.provider_parent_resume_id = Some(parent.to_string())
                }
                Ok(None) => {}
                Err(error) => {
                    log::warn!("Could not read lineage for session {}: {error}", session.id)
                }
            }
        }

        sessions
    })
    .await
    .map_err(|error| command_error(format!("Failed to load session lineage: {error}")))
}

pub(crate) async fn save_sessions(
    app: &tauri::AppHandle,
    state: &AppState,
    chat_runtime: &DaemonChatRuntimeClient,
    annotation_store: &LocalChatAnnotationStore,
    input: SaveLocalChatSessionIndexInput,
) -> Result<(), CommandError> {
    let _index_guard = INDEX_SERIAL.lock().await;
    let (path, _index_file, mut index) = open_index().await?;
    if chat_catalog::save_pending(state, app, &path, &mut index, input).await? {
        return Ok(());
    }

    let live = chat_runtime.live_chat_session_ids().await;
    write_session_index_and_sweep(&path, index, annotation_store, &live).await
}

/// Atomically replace the session index at `path`, then sweep annotation
/// files of sessions it no longer lists.
async fn write_session_index_and_sweep(
    path: &Path,
    index: LocalChatSessionIndex,
    annotation_store: &LocalChatAnnotationStore,
    live_session_ids: &HashSet<String>,
) -> Result<(), CommandError> {
    index.write(path)?;
    sweep_orphaned_annotations(path, annotation_store, live_session_ids, &index).await;
    Ok(())
}

/// Remove annotation files of sessions absent from a session index that was
/// just read or written successfully. The index lists every project's
/// sessions, and chats with a live runtime are always kept.
async fn sweep_orphaned_annotations(
    index_path: &Path,
    annotation_store: &LocalChatAnnotationStore,
    live_session_ids: &HashSet<String>,
    index: &LocalChatSessionIndex,
) {
    // Once any account has catalog state, the legacy index no longer lists
    // every session. This also applies when the backend is temporarily unconfigured.
    let ownership = index_path.with_file_name("chat-catalog-ownership.json");
    if ownership.try_exists().unwrap_or(true) {
        return;
    }

    let known_session_ids = index.session_ids();
    let live_session_ids = live_session_ids.clone();
    let store = annotation_store.clone();
    let swept = tauri::async_runtime::spawn_blocking(move || {
        store.sweep_orphans(&known_session_ids, &live_session_ids)
    })
    .await;
    if let Err(error) = swept
        .map_err(command_error)
        .and_then(|result| result.map_err(command_error))
    {
        log::warn!("[LOCAL_CHAT] annotation sweep failed: {}", error.message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;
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
    fn nullable_fields_and_omissions_decode_identically() {
        let source = serde_json::to_value(index_entry("chat")).unwrap();
        for mask in 0..8 {
            let mut row = source.clone();
            for (i, key) in ["steeringTurnIds", "queuedMessages", "parentChatId"]
                .iter()
                .enumerate()
            {
                if mask & (1 << i) != 0 {
                    row[*key] = Value::Null;
                }
            }
            let decoded = decode_sessions(vec![row]).unwrap();
            assert_eq!(serde_json::to_value(&decoded.sessions[0]).unwrap(), source);
        }
    }

    #[test]
    fn session_index_speed_tier_preserves_choices_and_normalizes_absence_to_null() {
        let legacy = serde_json::to_value(index_entry("tier")).unwrap();
        assert!(legacy["selectedSpeedTier"].is_null());
        for tier in ["fast", "default"] {
            let mut wire = legacy.clone();
            wire["selectedSpeedTier"] = serde_json::json!(tier);
            let entry: LocalChatSessionIndexEntry = serde_json::from_value(wire).unwrap();
            assert_eq!(entry.metadata.selected_speed_tier.as_deref(), Some(tier));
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
            crate::local_chat::LocalChatEventSink::inert(),
        );
        fs::create_dir_all(&annotations).unwrap();
        for session_id in session_ids {
            fs::write(annotations.join(format!("{session_id}.jsonl")), "").unwrap();
        }
        (store, annotations)
    }

    #[tokio::test]
    async fn invalid_indexes_preserve_the_source_and_annotations() {
        let dir = tempdir().unwrap();
        let (store, annotations) = annotation_fixture(dir.path(), &["chat"]);
        let manager = LocalChatSessionManager::with_harnesses(vec![]);
        let path = dir.path().join("local-chat-session-index.json");
        let mut future = serde_json::to_value(index_entry("chat")).unwrap();
        future["futureField"] = json!(true);
        let mut cases = vec![
            "{".to_owned(),
            json!({"version":2,"sessions":[]}).to_string(),
        ];
        for row in [
            future,
            json!({"id":"chat"}),
            json!({"harness":"future"}),
            json!({"id":7,"harness":"future"}),
            json!({"id":"chat","harness":null}),
            json!({"id":"chat","harness":7}),
            json!({"id":"chat","harness":""}),
        ] {
            cases.push(json!({"version":1,"sessions":[row]}).to_string());
        }
        for source in cases {
            fs::write(&path, &source).unwrap();
            assert!(read_session_index_and_sweep(&path, &store, &manager)
                .await
                .is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
            assert!(annotations.join("chat.jsonl").exists());
        }
    }

    #[tokio::test]
    async fn edits_and_sweeps_respect_unknown_harnesses_and_catalog_ownership() {
        for migrated in [false, true] {
            let future = json!({"id":"future","harness":"next","opaque":[null,7]});
            let mut codex = index_entry("codex");
            codex.metadata.harness = LocalChatHarnessKind::Codex;
            let rows = json!([index_entry("chat"), future, codex]);
            for source in [rows.clone(), json!({"version":1,"sessions":rows})] {
                let dir = tempdir().unwrap();
                let (store, annotations) =
                    annotation_fixture(dir.path(), &["chat", "future", "orphan", "codex"]);
                let manager = LocalChatSessionManager::with_harnesses(vec![]);
                let path = dir.path().join("local-chat-session-index.json");
                if migrated {
                    fs::write(dir.path().join("chat-catalog-ownership.json"), "{}").unwrap();
                }
                fs::write(&path, source.to_string()).unwrap();
                let visible = read_session_index_and_sweep(&path, &store, &manager)
                    .await
                    .unwrap();
                assert_eq!(
                    visible.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
                    ["chat", "codex"]
                );
                assert_eq!(annotations.join("orphan.jsonl").exists(), migrated);

                let mut index = read_session_index(&path).unwrap();
                index.sessions.truncate(1);
                index.sessions[0].metadata.label = "Edited".into();
                let live = manager.live_chat_session_ids().await;
                write_session_index_and_sweep(&path, index, &store, &live)
                    .await
                    .unwrap();
                let saved = read_session_index(&path).unwrap();
                assert_eq!(saved.sessions[0].metadata.label, "Edited");
                assert_eq!(saved.unsupported, [future.clone()]);
                assert_eq!(annotations.join("codex.jsonl").exists(), migrated);
                assert!(
                    annotations.join("chat.jsonl").exists()
                        && annotations.join("future.jsonl").exists()
                );
            }
        }
    }
}
