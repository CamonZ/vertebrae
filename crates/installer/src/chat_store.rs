//! Reads the storage schema of `local-chat.db` without migrating it.

use std::path::Path;

use crate::error::InstallerError;

/// Filename of the chat store in the daemon data directory (must match
/// `vertebrae_chat_runtime::store::LOCAL_CHAT_DB_FILENAME`).
pub const CHAT_STORE_FILENAME: &str = "local-chat.db";

/// The committed schema of the chat store in `data_dir`, or `None` when there
/// is no store yet.
///
/// Fails when the schema cannot be read, which callers must treat as
/// incompatible.
#[cfg(feature = "chat-store")]
pub fn stored_schema(data_dir: &Path) -> Result<Option<u32>, InstallerError> {
    use rusqlite::{Connection, OpenFlags};

    let path = data_dir.join(CHAT_STORE_FILENAME);
    let failure = |reason: String| InstallerError::Update {
        reason: format!(
            "Could not read the storage schema of {}: {reason}",
            path.display()
        ),
    };
    match path.try_exists() {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(error) => return Err(failure(error.to_string())),
    }
    // Read-write without create: a read-only connection cannot recover a WAL
    // that a stopped daemon left behind.
    let connection = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| failure(error.to_string()))?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| failure(error.to_string()))?;
    connection
        .query_row("PRAGMA user_version;", [], |row| row.get(0))
        .map(Some)
        .map_err(|error| failure(error.to_string()))
}

/// Built without the `chat-store` feature the schema is never known.
#[cfg(not(feature = "chat-store"))]
pub fn stored_schema(data_dir: &Path) -> Result<Option<u32>, InstallerError> {
    Err(InstallerError::Update {
        reason: format!(
            "This build cannot read the storage schema of {}",
            data_dir.join(CHAT_STORE_FILENAME).display()
        ),
    })
}

#[cfg(all(test, feature = "chat-store"))]
mod tests {
    use super::*;

    #[test]
    fn the_committed_schema_is_read_through_an_unfinished_migration() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(stored_schema(dir.path()).unwrap(), None);

        let path = dir.path().join(CHAT_STORE_FILENAME);
        let mut daemon = rusqlite::Connection::open(&path).unwrap();
        daemon
            .execute_batch("PRAGMA journal_mode = WAL; PRAGMA user_version = 10;")
            .unwrap();
        assert_eq!(stored_schema(dir.path()).unwrap(), Some(10));

        let migration = daemon.transaction().unwrap();
        migration.pragma_update(None, "user_version", 11).unwrap();
        assert_eq!(stored_schema(dir.path()).unwrap(), Some(10));
        migration.commit().unwrap();
        assert_eq!(stored_schema(dir.path()).unwrap(), Some(11));
    }

    #[test]
    fn an_unreadable_store_has_no_known_schema() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CHAT_STORE_FILENAME), [7; 4096]).unwrap();
        assert!(stored_schema(dir.path()).is_err());
    }
}
