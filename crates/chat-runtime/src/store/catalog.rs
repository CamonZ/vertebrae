//! Account-scoped catalog snapshots. Keys are logical identities, never paths.
use super::{LocalChatStore, StoreError};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

impl LocalChatStore {
    pub fn catalog_document(&self, key: &str) -> Result<Option<Value>, StoreError> {
        self.with_conn(|conn| {
            let raw: Option<String> = conn
                .query_row(
                    "SELECT value_json FROM catalog_sidecars
                 WHERE kind='catalog_document' AND sidecar_key=?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()?;
            #[cfg(test)]
            if key.len() == 64 {
                super::chat_visibility::read_stats::document(raw.as_ref());
            }
            Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
        })
    }

    pub fn save_catalog_document(&self, key: &str, value: &Value) -> Result<(), StoreError> {
        self.write_document(key, value, None).map(|_| ())
    }

    /// Check the snapshot inside the write transaction, including an absent row.
    pub(crate) fn write_document(
        &self,
        key: &str,
        value: &Value,
        expected: Option<&Option<Value>>,
    ) -> Result<bool, StoreError> {
        if !matches!(key, "accounts" | "ownership" | "sessions")
            && !(key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(StoreError::InvalidInput("invalid catalog scope".into()));
        }
        let now = chrono::Utc::now().to_rfc3339();
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if let Some(expected) = expected {
                let current: Option<String> = tx.query_row(
                    "SELECT value_json FROM catalog_sidecars WHERE kind='catalog_document' AND sidecar_key=?1",
                    [key], |row| row.get(0)
                ).optional()?;
                if current.as_deref().map(serde_json::from_str::<Value>).transpose()?.as_ref() != expected.as_ref() {
                    return Ok(false);
                }
            }
            tx.execute("INSERT INTO catalog_sidecars(kind,sidecar_key,value_json,updated_at)
                VALUES('catalog_document',?1,?2,?3)
                ON CONFLICT(kind,sidecar_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at",
                params![key,serde_json::to_string(value)?,now])?;
            if key.len() == 64 {
                index_metadata(&tx, value, &now)?;
                super::chat_visibility::update_view(&tx, key, value)?;
            }
            tx.commit()?;
            Ok(true)
        })
    }

    /// Retire only the exact subscriber patch included in a committed account snapshot.
    pub(crate) fn acknowledge_patch(
        &self,
        patch: &super::CatalogEntryRecord,
    ) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM catalog_outbox WHERE scope=?1 AND entity_key=?2 AND updated_at=?3",
                params![patch.scope, patch.entity_key, patch.updated_at],
            )?;
            Ok(())
        })
    }
}

// Catalog saves must not reset attempt state, replay queued messages or
// overwrite a newer runtime resume token with an absent projection field.
fn index_metadata(
    tx: &rusqlite::Transaction<'_>,
    document: &Value,
    now: &str,
) -> Result<(), StoreError> {
    let Some(projects) = document["projects"].as_object() else {
        return Ok(());
    };
    for (project, entries) in projects {
        let Some(rows) = entries.as_object() else {
            continue;
        };
        for (key, row) in rows {
            let Some(id) = key.strip_prefix("chat:") else {
                continue;
            };
            let payload = if row["desired"].is_object() {
                &row["desired"]
            } else {
                &row["remote"]["payload"]
            };
            let meta = &payload["metadata"];
            let Some(harness) = meta["harness"].as_str() else {
                continue;
            };
            let metadata = super::importer::catalog_metadata(meta).map(|v| v.to_string());
            let sidecar = &document["sidecars"][format!("{project}/{id}")];
            let association = sidecar.get("association").filter(|value| value.is_object());
            let clear_resume = association.is_some_and(|a| a["freshProvider"] == true)
                && meta["providerResumeId"].is_null();
            tx.execute(
                "INSERT INTO conversations(id,harness,title,catalog_metadata_json,
                        created_at,updated_at,provider_resume_id,association_json)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(id) DO UPDATE SET title=COALESCE(excluded.title,conversations.title),
                    catalog_metadata_json=CASE WHEN excluded.catalog_metadata_json IS NULL
                        THEN conversations.catalog_metadata_json
                        ELSE json_patch(COALESCE(conversations.catalog_metadata_json,'{}'),excluded.catalog_metadata_json) END,
                    association_json=CASE WHEN ?10 THEN excluded.association_json
                        ELSE conversations.association_json END,
                    provider_resume_id=CASE WHEN ?9 THEN NULL ELSE
                        COALESCE(conversations.provider_resume_id,excluded.provider_resume_id) END",
                params![
                    id, harness, meta["title"].as_str(), metadata,
                    meta["createdAt"].as_str().unwrap_or(now),
                    meta["updatedAt"].as_str().unwrap_or(now),
                    meta["providerResumeId"].as_str(),association.map(Value::to_string),clear_resume,sidecar.is_object()
                ],
            )?;
        }
    }
    Ok(())
}
