//! The identity of this installation, kept in `local-chat.db`.
//!
//! It identifies the data directory, not the machine: a restored backup keeps
//! it, and an independent installation starts without any chat files.

use std::fs;
use std::io;
use std::path::Path;

use rusqlite::{
    params, types::Type, Connection, OpenFlags, OptionalExtension, TransactionBehavior,
};
use uuid::Uuid;

use super::schema::BUSY_TIMEOUT;
use super::{LocalChatStore, StoreError, LOCAL_CHAT_DB_FILENAME};

/// Where releases before schema 12 kept the installation ID.
pub const LEGACY_INSTALLATION_ID_FILENAME: &str = "chat-installation-id";

const MAX_LEGACY_BYTES: u64 = 64;

impl LocalChatStore {
    /// Open the store of the installation in `data_dir`, giving it an identity
    /// if it has none: the one an older release left behind, or a new one.
    ///
    /// The legacy file is never changed. It is read before the store migrates,
    /// so that an invalid one leaves a store that the older release can open.
    pub fn open_installation(data_dir: &Path) -> Result<Self, StoreError> {
        let legacy = read_legacy_id(data_dir)?;
        let store = Self::open(data_dir.join(LOCAL_CHAT_DB_FILENAME))?;

        let id = store.with_conn(|conn| initialize(conn, legacy))?;
        refuse_conflict(data_dir, id, legacy)?;
        Ok(store)
    }

    /// The identity of the installation in `data_dir`, or `None` before its
    /// first start.
    ///
    /// Safe beside a daemon of any release: it neither creates nor migrates the
    /// store.
    pub fn find_installation_id(data_dir: &Path) -> Result<Option<Uuid>, StoreError> {
        let legacy = read_legacy_id(data_dir)?;
        let Some(stored) = read_stored_id(&data_dir.join(LOCAL_CHAT_DB_FILENAME))? else {
            return Ok(legacy);
        };

        refuse_conflict(data_dir, stored, legacy)?;
        Ok(Some(stored))
    }

    /// The identity of the installation in `data_dir`, created if it has none.
    pub fn ensure_installation_id(data_dir: &Path) -> Result<Uuid, StoreError> {
        match Self::find_installation_id(data_dir)? {
            Some(id) => Ok(id),
            None => Self::open_installation(data_dir)?.installation_id(),
        }
    }

    /// The identity that [`Self::open_installation`] gave this installation.
    pub fn installation_id(&self) -> Result<Uuid, StoreError> {
        self.with_conn(|conn| stored_id(conn)?.ok_or(StoreError::MissingInstallationId))
    }
}

fn refuse_conflict(data_dir: &Path, stored: Uuid, legacy: Option<Uuid>) -> Result<(), StoreError> {
    match legacy {
        Some(legacy) if legacy != stored => Err(StoreError::ConflictingInstallationId {
            stored,
            legacy,
            path: data_dir.join(LEGACY_INSTALLATION_ID_FILENAME),
        }),
        _ => Ok(()),
    }
}

fn read_stored_id(database: &Path) -> Result<Option<Uuid>, StoreError> {
    if !database.try_exists()? {
        return Ok(None);
    }

    // Read-write without create: a read-only connection cannot recover a WAL
    // that a stopped daemon left behind.
    let conn = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;

    let has_identity_table = conn
        .prepare(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'installation_identity'",
        )?
        .exists([])?;
    if has_identity_table {
        stored_id(&conn)
    } else {
        Ok(None)
    }
}

/// Return the stored ID, first storing `legacy` or a new one if there is none.
fn initialize(conn: &mut Connection, legacy: Option<Uuid>) -> Result<Uuid, StoreError> {
    if let Some(id) = stored_id(conn)? {
        return Ok(id);
    }

    // Sacrum learns the ID, so a power loss must not take back its commit.
    conn.pragma_update(None, "synchronous", "FULL")?;
    let id = insert_if_absent(conn, legacy.unwrap_or_else(Uuid::new_v4));
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    id
}

fn insert_if_absent(conn: &mut Connection, candidate: Uuid) -> Result<Uuid, StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(id) = stored_id(&tx)? {
        return Ok(id);
    }

    tx.execute(
        "INSERT INTO installation_identity (singleton, installation_id) VALUES (1, ?1)",
        params![candidate.to_string()],
    )?;
    tx.commit()?;
    Ok(candidate)
}

fn stored_id(conn: &Connection) -> Result<Option<Uuid>, StoreError> {
    let id = conn
        .query_row(
            "SELECT installation_id FROM installation_identity",
            [],
            |row| {
                let text: String = row.get(0)?;
                Uuid::parse_str(&text).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error))
                })
            },
        )
        .optional()?;
    Ok(id)
}

fn read_legacy_id(data_dir: &Path) -> Result<Option<Uuid>, StoreError> {
    let path = data_dir.join(LEGACY_INSTALLATION_ID_FILENAME);
    let invalid = |reason: String| StoreError::InvalidLegacyInstallationId {
        path: path.clone(),
        reason,
    };

    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(invalid(error.to_string())),
    };
    if !metadata.is_file() || metadata.len() > MAX_LEGACY_BYTES {
        return Err(invalid("not a regular file holding one UUID".into()));
    }

    let text = fs::read_to_string(&path).map_err(|error| invalid(error.to_string()))?;
    let id = Uuid::parse_str(text.trim()).map_err(|error| invalid(error.to_string()))?;
    if id.is_nil() {
        return Err(invalid("the UUID is nil".into()));
    }
    Ok(Some(id))
}
