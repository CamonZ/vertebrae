//! Catalog paths identify documents in the daemon's SQLite database. Only the
//! legacy importer reads JSON files; a missing row is an empty document.
use super::{error, CommandError};
use crate::store::{LocalChatStore, LOCAL_CHAT_DB_FILENAME};
use std::path::Path;

pub fn document_key(path: &Path) -> Result<String, CommandError> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(error)?;
    Ok(if name == "local-chat-session-index.json" {
        "sessions"
    } else {
        name.strip_prefix("chat-catalog-")
            .and_then(|s| s.strip_suffix(".json"))
            .ok_or_else(error)?
    }
    .to_owned())
}

tokio::task_local! {
    static CATALOG_STORE: LocalChatStore;
}

/// Share the host's WAL connection for the entire RPC or realtime merge.
pub async fn with_catalog_store<F: std::future::Future>(
    store: Option<LocalChatStore>,
    work: F,
) -> F::Output {
    match store {
        Some(store) => CATALOG_STORE.scope(store, work).await,
        None => work.await,
    }
}

pub(super) fn store(path: &Path) -> Result<LocalChatStore, CommandError> {
    let root = path.parent().ok_or_else(error)?;
    let db = root.join(LOCAL_CHAT_DB_FILENAME);
    if let Ok(store) = CATALOG_STORE.try_with(Clone::clone) {
        if store.path() != db {
            return Err(error());
        }
        return Ok(store);
    }
    LocalChatStore::open(db).map_err(|_| error())
}

pub fn transport_read(path: &Path) -> Result<Option<Vec<u8>>, CommandError> {
    let key = document_key(path)?;
    store(path)?
        .catalog_document(&key)
        .map_err(|_| error())?
        .map(|value| serde_json::to_vec(&value).map_err(|_| error()))
        .transpose()
}

pub fn transport_write(path: &Path, bytes: &[u8]) -> Result<(), CommandError> {
    let key = document_key(path)?;
    let value = serde_json::from_slice(bytes).map_err(|_| error())?;
    store(path)?
        .save_catalog_document(&key, &value)
        .map_err(|_| error())
}
