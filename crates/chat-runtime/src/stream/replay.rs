//! Ephemeral replay for one daemon epoch. SQLite's empty filename gives us
//! a private, automatically deleted temporary database with a bounded page
//! cache. This is independent of the durable local-chat schema.

use rusqlite::{params, Connection};

use super::StreamCursor;

#[derive(Default)]
pub(super) struct ReplayLog(Option<Connection>);

impl ReplayLog {
    fn connection(&mut self) -> rusqlite::Result<&Connection> {
        if self.0.is_none() {
            let db = Connection::open("")?;
            db.execute_batch(
                "CREATE TABLE replay (
                    backend TEXT NOT NULL, seq INTEGER NOT NULL, event BLOB NOT NULL,
                    PRIMARY KEY (backend, seq)
                ) WITHOUT ROWID",
            )?;
            self.0 = Some(db);
        }
        self.0.as_ref().ok_or(rusqlite::Error::InvalidQuery)
    }

    pub(super) fn append(&mut self, id: &str, seq: u64, event: &[u8]) -> rusqlite::Result<()> {
        self.connection()?
            .prepare_cached("INSERT INTO replay VALUES (?, ?, ?)")?
            .execute(params![id, seq, event])?;
        Ok(())
    }

    pub(super) fn forget(&self, id: &str) {
        if let Some(db) = &self.0 {
            if let Err(error) = db.execute("DELETE FROM replay WHERE backend = ?", [id]) {
                log::warn!("Failed to release session replay: {error}");
            }
        }
    }

    pub(super) fn page(
        &self,
        id: &str,
        mut cursor: StreamCursor,
    ) -> rusqlite::Result<(StreamCursor, Vec<Vec<u8>>)> {
        let mut events = Vec::new();
        if let Some(db) = &self.0 {
            let mut query = db.prepare_cached(
                "SELECT seq,event FROM replay WHERE backend = ? AND seq > ? ORDER BY seq LIMIT 64",
            )?;
            let mut rows = query.query(params![id, cursor.seq])?;
            let mut bytes = 0;
            while let Some(row) = rows.next()? {
                let seq: u64 = row.get(0)?;
                if seq != cursor.seq + 1 {
                    return Err(rusqlite::Error::QueryReturnedNoRows);
                }
                let data = row
                    .get_ref(1)?
                    .as_blob()
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                bytes += data.len();
                if bytes > 1024 * 1024 && !events.is_empty() {
                    break;
                }
                events.push(data.to_vec());
                cursor.seq = seq;
            }
        }
        Ok((cursor, events))
    }
}
