use serde_json::Value;
use tauri::State;

use super::CommandError;
use crate::local_chat::{
    acp_transcript, harnesses::acp::RecoveredAcpMessage, StructuredRunRuntime,
};

/// ACP transcript bodies are machine-local and stay outside the shared catalog.
#[tauri::command]
#[specta::specta]
pub async fn load_acp_transcript(session_id: String) -> Result<Vec<Value>, CommandError> {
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

#[tauri::command]
#[specta::specta]
pub async fn save_acp_transcript(
    session_id: String,
    messages: Vec<Value>,
) -> Result<(), CommandError> {
    acp_transcript::save(session_id, messages)
        .await
        .map_err(storage_error)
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
    use crate::local_chat::{DaemonChatRuntimeClient, LocalChatSessionManager};
    use std::sync::Arc;
    use tauri::Manager;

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
