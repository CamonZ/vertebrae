//! Chat-runtime bridge handlers forwarding typed commands and snapshot queries
//! to `LocalHost::client()`.

use vertebrae_chat_runtime::{ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeSnapshotQuery};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{ApiError, LocalServerResult};

pub(super) async fn handle_command(
    state: &LocalServerState,
    payload: serde_json::Value,
) -> Result<LocalServerResult, ApiError> {
    let command: ChatRuntimeCommand = serde_json::from_value(payload)
        .map_err(|e| ApiError::bad_request(format!("Invalid ChatRuntimeCommand: {e}")))?;
    let output = state
        .local_host
        .client()
        .send_command(command)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let value = serde_json::to_value(output).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::ChatOutput(value))
}

pub(super) async fn handle_query_snapshot(
    state: &LocalServerState,
    payload: serde_json::Value,
) -> Result<LocalServerResult, ApiError> {
    let query: ChatRuntimeSnapshotQuery = serde_json::from_value(payload)
        .map_err(|e| ApiError::bad_request(format!("Invalid ChatRuntimeSnapshotQuery: {e}")))?;
    let snapshot = state
        .local_host
        .client()
        .query_snapshot(query)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let value = serde_json::to_value(snapshot).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::ChatSnapshot(value))
}
