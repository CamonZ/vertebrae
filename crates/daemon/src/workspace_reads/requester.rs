//! The asking side: one read over its own account socket. Dropping the future
//! closes the socket, which cancels the read in Sacrum and at the owner.

use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_sacrum_client::GraphqlClient;
use vertebrae_sacrum_realtime::phoenix::{PhoenixError, PhoenixSocket, WsReader, read_message};

use super::{
    AbortOnDrop, WORKSPACE_READ_VERSION, WorkspaceReadAnswer, WorkspaceReadOperation,
    WorkspaceReadOutcome, WorkspaceReadTarget,
};

/// Longer than the 10 seconds Sacrum gives the owner.
const READ_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub(crate) enum WorkspaceReadError {
    #[error("Sacrum could not be reached: {0}")]
    Transport(#[from] PhoenixError),
    #[error("the location is offline, or this task cannot be read there")]
    Unavailable,
    #[error("the location did not answer in time")]
    TimedOut,
    #[error("the location sent an answer that does not belong to this read")]
    Malformed,
}

pub(crate) async fn read_from_owner(
    sacrum: &GraphqlClient,
    target: WorkspaceReadTarget,
    operation: WorkspaceReadOperation,
) -> Result<WorkspaceReadAnswer, WorkspaceReadError> {
    let (base_url, token) = sacrum
        .account_credential()
        .ok_or(WorkspaceReadError::Unavailable)?;
    // A task of its own: dropping a socket that is still connecting from inside
    // the request's nested futures can overflow the stack of a debug build.
    let reading = exchange(base_url.to_owned(), token.to_owned(), target, operation);
    let mut reading = AbortOnDrop(tokio::spawn(reading));
    let data = tokio::time::timeout(READ_TIMEOUT, &mut reading.0)
        .await
        .map_err(|_| WorkspaceReadError::TimedOut)?
        .map_err(|_| PhoenixError::ConnectionClosed)??;

    let answer: WorkspaceReadAnswer = serde_json::from_value(data).map_err(|error| {
        tracing::warn!(%error, "Workspace answer not understood");
        WorkspaceReadError::Malformed
    })?;
    let answers_operation = matches!(
        (&answer.outcome, operation),
        (WorkspaceReadOutcome::Refused(_), _)
            | (
                WorkspaceReadOutcome::Changes(_),
                WorkspaceReadOperation::Changes
            )
            | (
                WorkspaceReadOutcome::Conversations(_),
                WorkspaceReadOperation::Conversation
            )
    );
    if answer.target != target || !answers_operation {
        return Err(WorkspaceReadError::Malformed);
    }
    Ok(answer)
}

async fn exchange(
    base_url: String,
    token: String,
    target: WorkspaceReadTarget,
    operation: WorkspaceReadOperation,
) -> Result<Value, WorkspaceReadError> {
    let socket = PhoenixSocket::connect_account(&base_url, &token).await?;
    let mut reader = socket
        .take_reader()
        .await
        .ok_or(PhoenixError::ConnectionClosed)?;

    let topic = format!("workspace_read:{}", Uuid::new_v4());
    let (_, joined) = socket.join_topic(&topic, json!({})).await?;
    reply_to(&joined, &mut reader).await?;

    let read = json!({
        "version": WORKSPACE_READ_VERSION,
        "project_id": target.project_id,
        "task_id": target.task_id,
        "location_id": target.location_id,
        "operation": operation,
    });
    let asked = socket.push(&topic, "read", read).await?;
    let mut response = reply_to(&asked, &mut reader).await?;
    Ok(response["data"].take())
}

/// The response to `msg_ref`. The connection serves only this read, so the
/// channel closing or failing first means that there is none.
async fn reply_to(msg_ref: &str, reader: &mut WsReader) -> Result<Value, WorkspaceReadError> {
    loop {
        let mut message = read_message(reader).await?;
        match message.event.as_str() {
            "phx_reply" if message.msg_ref.as_deref() == Some(msg_ref) => {
                let mut response = message.payload["response"].take();
                return match (message.payload["status"].as_str(), &mut response) {
                    (Some("ok"), response) => Ok(response.take()),
                    (_, response) if response["reason"] == "timeout" => {
                        Err(WorkspaceReadError::TimedOut)
                    }
                    _ => Err(WorkspaceReadError::Unavailable),
                };
            }
            "phx_error" | "phx_close" => return Err(WorkspaceReadError::Unavailable),
            _ => {}
        }
    }
}
