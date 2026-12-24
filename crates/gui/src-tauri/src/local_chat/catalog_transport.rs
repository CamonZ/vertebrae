//! Translate local projection identities to daemon catalog requests. No paths
//! cross the socket. Only the explicit reconciliation diagnostic is a file.
use crate::commands::CommandError;
use std::path::Path;

fn unavailable() -> CommandError {
    CommandError {
        message: "Local daemon catalog unavailable".into(),
    }
}

#[cfg(not(test))]
fn request(
    path: &Path,
    value: Option<serde_json::Value>,
    change: Option<(&str, vertebrae_chat_runtime::account_catalog::entity::Entry)>,
) -> Result<Option<Vec<u8>>, CommandError> {
    use vertebrae_chat_runtime::{ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput};
    let key = document_key(path)?;
    let change = change.map(|(project, entry)| (project.to_owned(), entry));
    let socket = super::uds_bridge::resolve_daemon_socket_path().map_err(|_| unavailable())?;
    // The existing projection codec is synchronous and can be called within
    // Tokio. Keep its blocking wait independent of the Tauri executor.
    std::thread::Builder::new()
        .name("catalog-request".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| unavailable())?;
            runtime.block_on(async move {
                tokio::time::timeout(std::time::Duration::from_secs(10), async move {
                    let client = connect(&socket).await?;
                    let command = if let Some((project, entry)) = change {
                        ChatRuntimeCommand::MergeCatalog {
                            key,
                            project,
                            entry,
                        }
                    } else {
                        match value {
                            Some(value) => ChatRuntimeCommand::SaveCatalog { key, value },
                            None => ChatRuntimeCommand::ReadCatalog { key },
                        }
                    };
                    match client
                        .send_command(command)
                        .await
                        .map_err(|_| unavailable())?
                    {
                        ChatRuntimeCommandOutput::Unit => Ok(None),
                        ChatRuntimeCommandOutput::Bool(changed) => Ok(changed.then(Vec::new)),
                        ChatRuntimeCommandOutput::String(raw) => {
                            Ok((!raw.is_empty()).then(|| raw.into_bytes()))
                        }
                        ChatRuntimeCommandOutput::Queue(_)
                        | ChatRuntimeCommandOutput::Accepted(_) => Err(unavailable()),
                    }
                })
                .await
                .map_err(|_| unavailable())?
            })
        })
        .map_err(|_| unavailable())?
        .join()
        .map_err(|_| unavailable())?
}

pub(crate) fn read(path: &Path) -> Result<Option<Vec<u8>>, CommandError> {
    #[cfg(not(test))]
    {
        request(path, None, None)
    }
    #[cfg(test)]
    {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(unavailable()),
        }
    }
}

pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<(), CommandError> {
    #[cfg(not(test))]
    {
        request(
            path,
            Some(serde_json::from_slice(bytes).map_err(|_| unavailable())?),
            None,
        )
        .map(|_| ())
    }
    #[cfg(test)]
    {
        crate::private_file::replace(path, bytes).map_err(|_| unavailable())
    }
}

#[cfg(not(test))]
pub(crate) fn merge(
    path: &Path,
    project: &str,
    entry: vertebrae_chat_runtime::account_catalog::entity::Entry,
) -> Result<bool, CommandError> {
    request(path, None, Some((project, entry))).map(|value| value.is_some())
}

#[cfg(not(test))]
fn document_key(path: &Path) -> Result<String, CommandError> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(unavailable)?;
    Ok(if name == "local-chat-session-index.json" {
        "sessions"
    } else {
        name.strip_prefix("chat-catalog-")
            .and_then(|s| s.strip_suffix(".json"))
            .ok_or_else(unavailable)?
    }
    .to_owned())
}

/// The supervisor starts the daemon asynchronously. Only retry connection
/// establishment, never a mutation whose acknowledgement might have been lost.
#[cfg(not(test))]
async fn connect(
    socket: &Path,
) -> Result<vertebrae_chat_runtime::UdsChatRuntimeClient, CommandError> {
    use std::io::ErrorKind;
    use vertebrae_chat_runtime::uds::{UdsChatRuntimeClient, UdsClientError};
    loop {
        match UdsChatRuntimeClient::connect(socket).await {
            Ok(client) => return Ok(client),
            Err(UdsClientError::Io(error))
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused
                ) =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(_) => return Err(unavailable()),
        }
    }
}
