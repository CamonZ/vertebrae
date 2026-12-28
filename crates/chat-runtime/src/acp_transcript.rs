use serde_json::Value;
use std::{
    fs,
    io::{self, ErrorKind, Read},
    path::PathBuf,
};

use crate::private_file;
use crate::store::{AcpTranscriptEntry, LocalChatStore, StoreError};

const MAX_TRANSCRIPT_BYTES: u64 = 16 * 1024 * 1024;

/// Build a `ChatMessage`-compatible JSON payload for an ACP user prompt.
pub fn user_message_payload(text: &str, timestamp: &str) -> Value {
    serde_json::json!({
        "kind": "user",
        "text": text,
        "timestamp": timestamp,
    })
}

/// Persist an ACP user prompt in SQLite WAL using the `ChatMessage` schema.
pub fn append_user_message(
    store: &LocalChatStore,
    conversation_id: &str,
    text: &str,
    now: &str,
) -> Result<AcpTranscriptEntry, StoreError> {
    let payload = user_message_payload(text, now);
    append_entry(store, conversation_id, &payload, now)
}

/// Persist a single streaming ACP transcript entry incrementally in SQLite WAL.
/// Unsent or discarded queued prompts are never written here.
pub fn append_entry(
    store: &LocalChatStore,
    conversation_id: &str,
    payload: &Value,
    now: &str,
) -> Result<AcpTranscriptEntry, StoreError> {
    store.append_acp_transcript_entry(conversation_id, payload, now)
}

/// Load all incremental ACP transcript entries for `conversation_id` in `seq` order.
pub fn load_entries(
    store: &LocalChatStore,
    conversation_id: &str,
) -> Result<Vec<Value>, StoreError> {
    let entries = store.list_acp_transcript(conversation_id)?;
    Ok(entries
        .into_iter()
        .map(|entry| entry.payload_json)
        .collect())
}

pub async fn load(session_id: String) -> io::Result<Vec<Value>> {
    tokio::task::spawn_blocking(move || {
        let file = match fs::File::open(path(&session_id)?) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_TRANSCRIPT_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_TRANSCRIPT_BYTES {
            return Err(too_large());
        }
        Ok(serde_json::from_slice(&bytes)?)
    })
    .await?
}

fn too_large() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        "ACP transcript exceeds the storage limit",
    )
}

pub async fn save(session_id: String, messages: Vec<Value>) -> io::Result<()> {
    tokio::task::spawn_blocking(move || {
        let path = path(&session_id)?;
        let directory = path
            .parent()
            .ok_or_else(|| io::Error::other("transcript path has no parent"))?;
        if !messages.is_empty() {
            fs::create_dir_all(directory)?;
        } else if !directory.try_exists()? {
            return Ok(());
        }
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(".transcripts.lock"))?;
        fs2::FileExt::lock_exclusive(&lock)?;
        if messages.is_empty() {
            return private_file::remove(&path);
        }
        let bytes = serde_json::to_vec(&messages)?;
        if bytes.len() as u64 > MAX_TRANSCRIPT_BYTES {
            return Err(too_large());
        }
        private_file::replace(&path, &bytes)
    })
    .await?
}

fn path(id: &str) -> io::Result<PathBuf> {
    super::annotations::validate_session_id(id)
        .map_err(|error| io::Error::new(ErrorKind::InvalidInput, error))?;
    let root = vertebrae_installer::data_dir().map_err(io::Error::other)?;
    Ok(root.join("acp-transcripts").join(format!("{id}.json")))
}

/// Read an ACP transcript from the runtime's SQLite WAL store first, falling
/// back to the legacy JSON file only when the store has no entries.
pub async fn load_with_fallback(
    client: &(impl crate::ChatRuntimeClient + ?Sized),
    session_id: String,
) -> io::Result<Vec<Value>> {
    if let Ok(crate::ChatRuntimeSnapshot::AcpTranscript(entries)) = client
        .query_snapshot(crate::ChatRuntimeSnapshotQuery::AcpTranscript {
            conversation_id: session_id.clone(),
        })
        .await
    {
        if !entries.is_empty() {
            return Ok(entries);
        }
    }
    load(session_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::LocalChatStore;
    #[cfg(unix)]
    use crate::uds::{PathAuthorizer, UdsChatRuntimeClient, UdsChatRuntimeServer, UdsServerConfig};
    use crate::{
        ChatRuntimeClient, ChatRuntimeCommand, CreateLocalChatSessionInput,
        HarnessCreateSessionInput, InProcessChatRuntimeClient, LocalChatEvent, LocalChatHarness,
        LocalChatHarnessInfo, LocalChatHarnessKind, LocalChatRuntime, LocalChatSessionError,
        LocalChatSessionManager, LocalChatTextEvent, LocalChatTurnSettings,
    };
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    struct TestAcpHarness {
        runtime: Mutex<Option<LocalChatRuntime>>,
    }

    impl TestAcpHarness {
        fn new() -> Self {
            Self {
                runtime: Mutex::new(None),
            }
        }

        fn emit_text(&self, backend_session_id: &str, text: &str) {
            if let Some(rt) = self.runtime.lock().unwrap().as_ref() {
                rt.event_sink()
                    .emit(LocalChatEvent::Text(LocalChatTextEvent {
                        backend_session_id: backend_session_id.to_owned(),
                        harness: LocalChatHarnessKind::Acp,
                        turn_id: Some("turn-1".to_owned()),
                        thread_id: None,
                        is_root: true,
                        text: text.to_owned(),
                        is_partial: false,
                        completion_status: Some("completed".to_owned()),
                        parent_tool_use_id: None,
                        item_id: None,
                    }));
            }
        }
    }

    #[async_trait]
    impl LocalChatHarness for TestAcpHarness {
        fn kind(&self) -> LocalChatHarnessKind {
            LocalChatHarnessKind::Acp
        }

        async fn info(&self) -> LocalChatHarnessInfo {
            LocalChatHarnessInfo {
                harness: LocalChatHarnessKind::Acp,
                label: "Test ACP".into(),
                available: true,
                unavailable_reason: None,
                default_model_id: None,
                models: Vec::new(),
                default_reasoning_effort: None,
                reasoning_efforts: Vec::new(),
                speed_tiers: Vec::new(),
                permission_modes: None,
                personality_options: None,
                supports_resume: true,
            }
        }

        async fn create_session(
            &self,
            _input: HarnessCreateSessionInput,
            runtime: LocalChatRuntime,
        ) -> Result<(), LocalChatSessionError> {
            *self.runtime.lock().unwrap() = Some(runtime);
            Ok(())
        }

        async fn send_message(
            &self,
            _backend_session_id: &str,
            _content: &str,
            _settings: LocalChatTurnSettings,
        ) -> Result<(), LocalChatSessionError> {
            Ok(())
        }

        async fn interrupt_turn(
            &self,
            _backend_session_id: &str,
            _expected_turn_id: Option<&str>,
        ) -> Result<(), LocalChatSessionError> {
            Ok(())
        }

        async fn close_session(
            &self,
            _backend_session_id: &str,
        ) -> Result<(), LocalChatSessionError> {
            Ok(())
        }

        async fn has_session(&self, _backend_session_id: &str) -> bool {
            self.runtime.lock().unwrap().is_some()
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn load_with_fallback_reads_sqlite_wal_entries_without_legacy_json() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let store = LocalChatStore::open(dir.path().join("local-chat.db")).expect("open store");
        let harness = Arc::new(TestAcpHarness::new());
        let manager = Arc::new(
            LocalChatSessionManager::with_harnesses(vec![
                harness.clone() as Arc<dyn LocalChatHarness>
            ])
            .with_store(store),
        );
        let in_process = InProcessChatRuntimeClient::new(Arc::clone(&manager));
        let socket_path = dir.path().join("acp-transcript.sock");
        let mut config = UdsServerConfig::new(socket_path.clone());
        config.path_authorizer = PathAuthorizer::allow_all();
        let server = UdsChatRuntimeServer::bind(in_process.clone(), config)
            .expect("bind UdsChatRuntimeServer");

        let chat_session_id = format!("acp-wal-only-{}", uuid::Uuid::new_v4());
        let backend_session_id = format!("backend-{chat_session_id}");
        in_process
            .send_command(ChatRuntimeCommand::CreateSession(
                CreateLocalChatSessionInput {
                    backend_session_id: backend_session_id.clone(),
                    chat_session_id: chat_session_id.clone(),
                    harness: LocalChatHarnessKind::Acp,
                    provider_id: Some("acp-provider".into()),
                    project_id: None,
                    working_dir: Some(dir.path().to_string_lossy().into_owned()),
                    recording_worktree: None,
                    recording_branch: None,
                    provider_resume_id: None,
                    model_id: None,
                    reasoning_effort: None,
                    speed_tier: None,
                    permission_mode: None,
                    personality: None,
                    initial_prompt: None,
                    gate: None,
                    review: None,
                    edit: false,
                    discussion: false,
                },
            ))
            .await
            .expect("create ACP session");

        harness.emit_text(&backend_session_id, "persisted-in-sqlite-wal");

        let client = UdsChatRuntimeClient::connect(&socket_path)
            .await
            .expect("connect uds client");

        let entries = load_with_fallback(&client, chat_session_id)
            .await
            .expect("load_with_fallback should succeed from SQLite WAL");
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].get("kind").and_then(Value::as_str),
            Some("assistant")
        );
        assert_eq!(
            entries[0].get("text").and_then(Value::as_str),
            Some("persisted-in-sqlite-wal")
        );
        assert!(
            entries[0]
                .get("timestamp")
                .and_then(Value::as_str)
                .is_some_and(|ts| !ts.is_empty()),
            "ACP transcript entry must include a non-empty timestamp"
        );

        server.shutdown().await;
    }

    #[tokio::test]
    async fn recover_acp_history_rejects_unknown_provider() {
        let manager = LocalChatSessionManager::with_harnesses(Vec::new());
        let err = match manager
            .recover_acp_history("unknown-provider".into(), "resume-1".into(), "/tmp".into())
            .await
        {
            Ok(_) => panic!("unknown provider should fail"),
            Err(err) => err,
        };
        assert!(
            !err.to_string().is_empty(),
            "expected non-empty error message from recover_acp_history"
        );
    }
}
