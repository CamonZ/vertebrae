use serde_json::Value;
use tauri::State;

use super::CommandError;
use crate::local_chat::{
    acp_transcript, harnesses::acp::RecoveredAcpMessage, ChatRuntimeClient, ChatRuntimeSnapshot,
    ChatRuntimeSnapshotQuery, DaemonChatRuntimeClient, StructuredRunRuntime,
};

/// ACP transcript bodies are machine-local and stay outside the shared catalog.
/// Reads from the daemon's SQLite WAL `acp_transcript_entries` store first,
/// falling back to the legacy JSON file only when SQLite has no entries.
#[tauri::command]
#[specta::specta]
pub async fn load_acp_transcript(
    chat_runtime: State<'_, DaemonChatRuntimeClient>,
    session_id: String,
) -> Result<Vec<Value>, CommandError> {
    if let Ok(ChatRuntimeSnapshot::AcpTranscript(entries)) = chat_runtime
        .query_snapshot(ChatRuntimeSnapshotQuery::AcpTranscript {
            conversation_id: session_id.clone(),
        })
        .await
    {
        if !entries.is_empty() {
            return Ok(entries);
        }
    }
    acp_transcript::load(session_id)
        .await
        .map_err(storage_error)
}

/// Recover text for catalog entries created before local ACP transcripts existed.
#[tauri::command]
#[specta::specta]
pub async fn recover_acp_transcript(
    structured_run_runtime: State<'_, StructuredRunRuntime>,
    provider_id: String,
    provider_resume_id: String,
    working_dir: String,
) -> Result<Vec<RecoveredAcpMessage>, CommandError> {
    recover_acp_transcript_with_runtime(
        &structured_run_runtime,
        provider_id,
        provider_resume_id,
        working_dir,
    )
    .await
}

pub(crate) async fn recover_acp_transcript_with_runtime(
    structured_run_runtime: &StructuredRunRuntime,
    provider_id: String,
    provider_resume_id: String,
    working_dir: String,
) -> Result<Vec<RecoveredAcpMessage>, CommandError> {
    structured_run_runtime
        .manager()
        .recover_acp_history(provider_id, provider_resume_id, working_dir.into())
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })
}

fn storage_error(error: std::io::Error) -> CommandError {
    tracing::warn!(kind = ?error.kind(), "ACP transcript storage failed");
    CommandError {
        message: "Could not access the local ACP transcript.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_chat::{
        CreateLocalChatSessionInput, DaemonChatRuntimeClient, InProcessChatRuntimeClient,
        LocalChatEvent, LocalChatHarnessInfo, LocalChatHarnessKind, LocalChatSessionError,
        LocalChatSessionManager, LocalChatTurnSettings,
    };
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};
    use tauri::Manager;
    use vertebrae_chat_runtime::store::LocalChatStore;
    use vertebrae_chat_runtime::uds::{PathAuthorizer, UdsChatRuntimeServer, UdsServerConfig};
    use vertebrae_chat_runtime::{
        ChatRuntimeCommand, HarnessCreateSessionInput, LocalChatHarness, LocalChatRuntime,
        LocalChatTextEvent,
    };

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

    #[tokio::test]
    async fn load_acp_transcript_reads_sqlite_wal_entries_without_legacy_json() {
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
                    discussion: false,
                },
            ))
            .await
            .expect("create ACP session");

        harness.emit_text(&backend_session_id, "persisted-in-sqlite-wal");

        let daemon_client = DaemonChatRuntimeClient::for_socket(socket_path);
        daemon_client.connect_once().await.expect("connect daemon");

        let app = tauri::test::mock_app();
        app.manage(daemon_client);
        let state = app.state::<DaemonChatRuntimeClient>();

        let entries = load_acp_transcript(state, chat_session_id)
            .await
            .expect("load_acp_transcript should succeed from SQLite WAL");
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
    async fn recover_acp_transcript_uses_managed_structured_run_runtime() {
        let app = tauri::test::mock_app();
        app.manage(DaemonChatRuntimeClient::new_default());
        app.manage(StructuredRunRuntime::new(Arc::new(
            LocalChatSessionManager::with_harnesses(Vec::new()),
        )));

        let state = app.state::<StructuredRunRuntime>();
        let result = recover_acp_transcript(
            state,
            "unknown-provider".into(),
            "resume-1".into(),
            "/tmp".into(),
        )
        .await;
        let err = match result {
            Ok(_) => panic!("unknown provider should return CommandError rather than Ok"),
            Err(err) => err,
        };
        assert!(
            !err.message.is_empty(),
            "expected non-empty error message from recover_acp_history"
        );
    }
}
