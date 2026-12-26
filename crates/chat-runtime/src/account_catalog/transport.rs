//! Pluggable catalog document persistence transport.
//!
//! Desktop clients register the local daemon socket resolver so catalog reads,
//! writes, and CDC merges route through the daemon's `ChatRuntimeCommand` UDS RPC.
//! Unit tests and direct in-process callers fall back to atomic private files.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::{entity, error, CommandError};

type SocketResolver = fn() -> Option<PathBuf>;

static SOCKET_RESOLVER: OnceLock<SocketResolver> = OnceLock::new();

/// Register how this process locates the local `vtb-daemon` UDS socket.
pub fn register_socket_resolver(resolver: SocketResolver) {
    let _ = SOCKET_RESOLVER.set(resolver);
}

pub fn resolved_daemon_socket() -> Option<PathBuf> {
    #[cfg(not(test))]
    {
        SOCKET_RESOLVER.get().and_then(|resolver| resolver())
    }
    #[cfg(test)]
    {
        None
    }
}

pub fn has_daemon_socket() -> bool {
    resolved_daemon_socket().is_some()
}

pub fn unavailable() -> CommandError {
    CommandError {
        message: "Local daemon catalog unavailable".into(),
    }
}

#[cfg(unix)]
fn uds_request(
    socket: PathBuf,
    path: &Path,
    value: Option<serde_json::Value>,
    change: Option<(&str, entity::Entry)>,
) -> Result<Option<Vec<u8>>, CommandError> {
    use crate::{ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput};
    let key = document_key(path)?;
    let change = change.map(|(project, entry)| (project.to_owned(), entry));
    std::thread::Builder::new()
        .name("catalog-request".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| unavailable())?;
            runtime.block_on(async move {
                tokio::time::timeout(std::time::Duration::from_secs(10), async move {
                    let client = connect_uds(&socket).await?;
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

#[cfg(unix)]
pub async fn connect_uds(socket: &Path) -> Result<crate::uds::UdsChatRuntimeClient, CommandError> {
    use crate::uds::{UdsChatRuntimeClient, UdsClientError};
    use std::io::ErrorKind;
    loop {
        match UdsChatRuntimeClient::connect(socket).await {
            Ok(client) => return Ok(client),
            Err(UdsClientError::Io(err))
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused
                ) =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(_) => return Err(unavailable()),
        }
    }
}

pub fn document_key(path: &Path) -> Result<String, CommandError> {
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

pub fn transport_read(path: &Path) -> Result<Option<Vec<u8>>, CommandError> {
    #[cfg(unix)]
    if let Some(socket) = resolved_daemon_socket() {
        return uds_request(socket, path, None, None);
    }
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(unavailable()),
    }
}

pub fn transport_write(path: &Path, bytes: &[u8]) -> Result<(), CommandError> {
    #[cfg(unix)]
    if let Some(socket) = resolved_daemon_socket() {
        let value = serde_json::from_slice(bytes).map_err(|_| unavailable())?;
        return uds_request(socket, path, Some(value), None).map(|_| ());
    }
    crate::private_file::replace(path, bytes).map_err(|_| error())
}

pub fn transport_merge(
    path: &Path,
    project: &str,
    entry: entity::Entry,
) -> Result<bool, CommandError> {
    #[cfg(unix)]
    if let Some(socket) = resolved_daemon_socket() {
        return uds_request(socket, path, None, Some((project, entry))).map(|v| v.is_some());
    }
    let _ = (path, project, entry);
    Err(unavailable())
}
