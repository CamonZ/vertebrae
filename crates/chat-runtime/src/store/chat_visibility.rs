//! Indexed view of each account document's chats, so that a history read
//! touches one project's rows and decodes only the chats it shows.
//!
//! The account document stays authoritative. Its rows are brought up to date in
//! the transaction that saves it, and database triggers mark the view stale
//! when anything else writes it; the next read then rebuilds the view. Only
//! `exclusion`, what the last active history read hid, is not in the document.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde_json::Value;

use super::{LocalChatStore, StoreError};
use crate::account_catalog::projection::{classify, ChatState};

/// Raise when [`classify`] gives another answer for the same record, so that
/// saved views are rebuilt.
const VIEW_VERSION: u32 = 1;

/// What decides whether a chat is shown, without its metadata.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChatVisibility {
    pub chat_id: String,
    pub state: ChatState,
    pub revision: u64,
    pub discussion_parent: Option<String>,
}

/// A chat's catalog record and sidecar as saved in the account document.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SavedChat {
    pub project_id: String,
    pub chat_id: String,
    pub record_json: String,
    pub sidecar_json: Option<String>,
}

/// Why the last active history read hid a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Exclusion {
    Deleted = 1,
    Hidden = 2,
}

impl LocalChatStore {
    pub(crate) fn chat_view_is_current(&self, scope: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT 1 FROM catalog_chat_views
                     WHERE scope=?1 AND view_version=?2 AND stale=0",
                )?
                .exists(params![scope, VIEW_VERSION])?)
        })
    }

    /// Rebuild the view from the saved document. Returns whether it is current,
    /// which it cannot be for a document in an older or damaged format.
    pub(crate) fn rebuild_chat_view(&self, scope: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let document: Option<String> = tx
                .query_row(
                    "SELECT value_json FROM catalog_sidecars
                     WHERE kind='catalog_document' AND sidecar_key=?1",
                    [scope],
                    |row| row.get(0),
                )
                .optional()?;
            #[cfg(test)]
            read_stats::document(document.as_ref());
            let document = document.map(|raw| serde_json::from_str(&raw)).transpose()?;
            let empty = serde_json::json!({"version": 3, "projects": {}});
            let current = update_view(&tx, scope, document.as_ref().unwrap_or(&empty))?;
            tx.commit()?;
            Ok(current)
        })
    }

    /// One project's chats in ID order.
    pub(crate) fn project_chat_visibility(
        &self,
        scope: &str,
        project: &str,
    ) -> Result<Vec<ChatVisibility>, StoreError> {
        self.with_conn(|conn| {
            let mut query = conn.prepare_cached(
                "SELECT chat_id, state, revision, discussion_parent FROM catalog_chats
                 WHERE scope=?1 AND project_id=?2 ORDER BY chat_id",
            )?;
            let rows = query.query_map([scope, project], |row| {
                Ok(ChatVisibility {
                    chat_id: row.get(0)?,
                    state: match row.get(1)? {
                        0 => ChatState::Listed,
                        1 => ChatState::Deleted,
                        _ => ChatState::Unreadable,
                    },
                    revision: row.get(2)?,
                    discussion_parent: row.get(3)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Every project's copy of the named chats.
    pub(crate) fn saved_chats<'a>(
        &self,
        scope: &str,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<Vec<SavedChat>, StoreError> {
        self.with_conn(|conn| {
            let mut query = conn.prepare_cached(
                "SELECT project_id, chat_id, record_json, sidecar_json FROM catalog_chats
                 WHERE scope=?1 AND chat_id=?2",
            )?;
            let mut chats = Vec::new();
            for id in ids {
                for chat in query.query_map([scope, id], saved_chat)? {
                    chats.push(chat?);
                }
            }
            Ok(chats)
        })
    }

    /// One project's chats in ID order, with their metadata.
    pub(crate) fn saved_project_chats(
        &self,
        scope: &str,
        project: &str,
    ) -> Result<Vec<SavedChat>, StoreError> {
        self.with_conn(|conn| {
            let mut query = conn.prepare_cached(
                "SELECT project_id, chat_id, record_json, sidecar_json FROM catalog_chats
                 WHERE scope=?1 AND project_id=?2 ORDER BY chat_id",
            )?;
            let rows = query.query_map([scope, project], saved_chat)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Whether the project has local changes that Sacrum has not refused.
    pub(crate) fn has_deliverable_changes(
        &self,
        scope: &str,
        project: &str,
    ) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT 1 FROM catalog_deliverable_projects WHERE scope=?1 AND project_id=?2",
                )?
                .exists([scope, project])?)
        })
    }

    /// Chats the project's last active history read hid, deleted ones first.
    pub(crate) fn chat_exclusions(
        &self,
        scope: &str,
        project: &str,
    ) -> Result<Vec<String>, StoreError> {
        self.with_conn(|conn| {
            let mut query = conn.prepare_cached(
                "SELECT chat_id FROM catalog_chats
                 WHERE scope=?1 AND project_id=?2 AND exclusion IS NOT NULL
                 ORDER BY exclusion, chat_id",
            )?;
            let ids = query.query_map([scope, project], |row| row.get(0))?;
            Ok(ids.collect::<Result<_, _>>()?)
        })
    }

    /// Replace the project's exclusions, writing only the chats that changed.
    pub(crate) fn set_chat_exclusions(
        &self,
        scope: &str,
        project: &str,
        exclusions: &BTreeMap<&str, Exclusion>,
    ) -> Result<usize, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let saved: BTreeMap<String, i64> = tx
                .prepare_cached(
                    "SELECT chat_id, exclusion FROM catalog_chats
                     WHERE scope=?1 AND project_id=?2 AND exclusion IS NOT NULL",
                )?
                .query_map([scope, project], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?;
            let shown = saved
                .keys()
                .filter(|id| !exclusions.contains_key(id.as_str()))
                .map(|id| (id.as_str(), None));
            let hidden = exclusions
                .iter()
                .map(|(id, reason)| (*id, *reason as i64))
                .filter(|(id, reason)| saved.get(*id) != Some(reason))
                .map(|(id, reason)| (id, Some(reason)));
            let mut changed = 0;
            {
                let mut update = tx.prepare_cached(
                    "UPDATE catalog_chats SET exclusion=?4
                     WHERE scope=?1 AND project_id=?2 AND chat_id=?3",
                )?;
                for (id, exclusion) in shown.chain(hidden) {
                    changed += update.execute(params![scope, project, id, exclusion])?;
                }
            }
            tx.commit()?;
            Ok(changed)
        })
    }
}

fn saved_chat(row: &Row<'_>) -> rusqlite::Result<SavedChat> {
    let chat = SavedChat {
        project_id: row.get(0)?,
        chat_id: row.get(1)?,
        record_json: row.get(2)?,
        sidecar_json: row.get(3)?,
    };
    #[cfg(test)]
    read_stats::chat(&chat);
    Ok(chat)
}

/// Bring the view up to date with `document` inside the transaction that saves
/// it. A document the view cannot represent leaves it stale: reads then load
/// the document itself, which upgrades it or reports the damage.
pub(super) fn update_view(
    tx: &Transaction<'_>,
    scope: &str,
    document: &Value,
) -> Result<bool, StoreError> {
    let Some(projects) = document["projects"].as_object() else {
        return Ok(false);
    };
    if document["version"] != 3 {
        return Ok(false);
    }

    let saved_version: Option<u32> = tx
        .prepare_cached("SELECT view_version FROM catalog_chat_views WHERE scope=?1")?
        .query_row([scope], |row| row.get(0))
        .optional()?;
    let same_version = saved_version == Some(VIEW_VERSION);
    let mut removed = saved_keys(tx, scope)?;
    tx.prepare_cached("DELETE FROM catalog_deliverable_projects WHERE scope=?1")?
        .execute([scope])?;

    for (project, entries) in projects {
        let Some(entries) = entries.as_object() else {
            return Ok(false);
        };
        if entries.values().any(is_deliverable) {
            tx.prepare_cached(
                "INSERT INTO catalog_deliverable_projects(scope,project_id) VALUES(?1,?2)",
            )?
            .execute([scope, project])?;
        }
        for (key, record) in entries {
            let Some(chat) = key.strip_prefix("chat:") else {
                continue;
            };
            if let Some(chats) = removed.get_mut(project) {
                chats.remove(chat);
            }
            let sidecar = document["sidecars"].get(format!("{project}/{chat}"));
            let id = [scope, project, chat];
            let is_current = same_version && is_saved(tx, id, record, sidecar)?;
            if !is_current && !save_chat(tx, id, record, sidecar)? {
                return Ok(false);
            }
        }
    }
    remove_chats(tx, scope, &removed)?;

    if saved_version.is_none() {
        adopt_document_exclusions(tx, scope, document)?;
    }
    tx.prepare_cached(
        "INSERT INTO catalog_chat_views(scope,view_version,stale) VALUES(?1,?2,0)
         ON CONFLICT(scope) DO UPDATE SET view_version=excluded.view_version, stale=0",
    )?
    .execute(params![scope, VIEW_VERSION])?;
    Ok(true)
}

fn is_deliverable(record: &Value) -> bool {
    !record["desired"].is_null() && record["rejection_code"].is_null()
}

fn saved_keys(
    tx: &Connection,
    scope: &str,
) -> Result<BTreeMap<String, BTreeSet<String>>, StoreError> {
    let mut query =
        tx.prepare_cached("SELECT project_id, chat_id FROM catalog_chats WHERE scope=?1")?;
    let mut keys: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut rows = query.query([scope])?;
    while let Some(row) = rows.next()? {
        keys.entry(row.get(0)?).or_default().insert(row.get(1)?);
    }
    Ok(keys)
}

fn remove_chats(
    tx: &Connection,
    scope: &str,
    removed: &BTreeMap<String, BTreeSet<String>>,
) -> Result<(), StoreError> {
    let mut delete = tx.prepare_cached(
        "DELETE FROM catalog_chats WHERE scope=?1 AND project_id=?2 AND chat_id=?3",
    )?;
    for (project, chats) in removed {
        for chat in chats {
            delete.execute([scope, project, chat])?;
        }
    }
    Ok(())
}

fn is_saved(
    tx: &Connection,
    [scope, project, chat]: [&str; 3],
    record: &Value,
    sidecar: Option<&Value>,
) -> Result<bool, StoreError> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM catalog_chats WHERE scope=?1 AND project_id=?2 AND chat_id=?3
             AND record_json=?4 AND sidecar_json IS ?5",
        )?
        .exists(params![
            scope,
            project,
            chat,
            record.to_string(),
            sidecar.map(Value::to_string)
        ])?)
}

/// Returns false, saving nothing, for a chat that is not in the current format.
/// A saved chat keeps its exclusion until the next active history read.
fn save_chat(
    tx: &Connection,
    [scope, project, chat]: [&str; 3],
    record: &Value,
    sidecar: Option<&Value>,
) -> Result<bool, StoreError> {
    let Some(class) = classify(chat, record, sidecar) else {
        return Ok(false);
    };
    tx.prepare_cached(
        "INSERT INTO catalog_chats(scope,project_id,chat_id,state,revision,discussion_parent,
                record_json,sidecar_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(scope,project_id,chat_id) DO UPDATE SET state=excluded.state,
            revision=excluded.revision, discussion_parent=excluded.discussion_parent,
            record_json=excluded.record_json, sidecar_json=excluded.sidecar_json",
    )?
    .execute(params![
        scope,
        project,
        chat,
        class.state as i64,
        class.revision,
        class.discussion_parent,
        record.to_string(),
        sidecar.map(Value::to_string)
    ])?;
    Ok(true)
}

/// Exclusions used to be saved in the account document.
fn adopt_document_exclusions(
    tx: &Connection,
    scope: &str,
    document: &Value,
) -> Result<(), StoreError> {
    let Some(projects) = document["history_exclusions"].as_object() else {
        return Ok(());
    };
    let mut update = tx.prepare_cached(
        "UPDATE catalog_chats SET exclusion=CASE WHEN state=?4 THEN ?5 ELSE ?6 END
         WHERE scope=?1 AND project_id=?2 AND chat_id=?3",
    )?;
    for (project, ids) in projects {
        for id in ids
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            update.execute(params![
                scope,
                project,
                id,
                ChatState::Deleted as i64,
                Exclusion::Deleted as i64,
                Exclusion::Hidden as i64
            ])?;
        }
    }
    Ok(())
}

/// What the current thread's catalog reads cost.
#[cfg(test)]
pub(crate) mod read_stats {
    use super::SavedChat;
    use std::cell::Cell;

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(crate) struct ReadStats {
        pub document_bytes: usize,
        pub chat_bytes: usize,
        pub rows_hydrated: usize,
    }

    thread_local! {
        static STATS: Cell<ReadStats> = const { Cell::new(ReadStats {
            document_bytes: 0,
            chat_bytes: 0,
            rows_hydrated: 0,
        }) };
    }

    fn add(change: impl FnOnce(&mut ReadStats)) {
        let mut stats = STATS.get();
        change(&mut stats);
        STATS.set(stats);
    }

    pub(crate) fn take() -> ReadStats {
        STATS.take()
    }

    pub(crate) fn document(raw: Option<&String>) {
        add(|stats| stats.document_bytes += raw.map_or(0, String::len));
    }

    pub(super) fn chat(chat: &SavedChat) {
        let sidecar = chat.sidecar_json.as_ref().map_or(0, String::len);
        add(|stats| stats.chat_bytes += chat.record_json.len() + sidecar);
    }

    pub(crate) fn hydrated() {
        add(|stats| stats.rows_hydrated += 1);
    }
}
