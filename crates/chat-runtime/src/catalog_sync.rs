//! Single-writer Rust chat catalog sync engine backed by SQLite WAL.
//!
//! Owns:
//! - Chat catalog outbox persistence and offline retry (`catalog_outbox` in `LocalChatStore`).
//! - Sacrum CDC reconciliation using `catalog_sync_core::merge_entry`.
//! - Cross-project chat relocation.
//! - Cascading review-thread tombstones when a parent chat is deleted.
//!
//! Sacrum remains authoritative for remote catalog projection; sidecars, queues,
//! and transcripts remain machine-local.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::catalog_sync_core::{merge_entry, CatalogEntryCore};
use crate::store::{CatalogEntryRecord, LocalChatStore, StoreError};

/// Kind of catalog entity synchronized with Sacrum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogEntityKind {
    Chat,
    ReviewThread,
}

/// In-memory and persisted catalog projection entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogRecord {
    pub entity_key: String,
    pub kind: CatalogEntityKind,
    pub project_id: String,
    pub parent_chat_id: Option<String>,
    pub revision: u64,
    pub deleted: bool,
    pub payload_json: String,
    pub updated_at: String,
}

impl CatalogRecord {
    fn to_core(&self, project_slot: u64) -> CatalogEntryCore {
        CatalogEntryCore {
            revision: self.revision,
            deleted: self.deleted,
            project_slot,
        }
    }
}

/// Outcome of delivering one outbox entry to Sacrum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxDeliveryOutcome {
    /// Sacrum accepted the mutation at the given authoritative revision.
    Accepted { revision: u64 },
    /// Sacrum rejected due to conflict and returned the authoritative remote record.
    Conflict { remote: CatalogRecord },
    /// Transient offline / network failure; keep in outbox for retry.
    RetryLater,
}

/// Summary of a single outbox delivery pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeliveryPassReport {
    pub delivered: usize,
    pub conflicts_reconciled: usize,
    pub deferred_offline: usize,
}

const CATALOG_PROJECTION_KIND: &str = "catalog_projection";

/// Single-writer catalog sync engine backed by SQLite WAL (`LocalChatStore`).
pub struct CatalogSyncEngine {
    pub(crate) store: Arc<LocalChatStore>,
    records: Mutex<BTreeMap<String, CatalogRecord>>,
    pub(crate) subscriber_edits: Mutex<()>,
}

impl CatalogSyncEngine {
    /// Create a new catalog sync engine backed by the unified SQLite WAL store,
    /// hydrating the authoritative local catalog projection (including tombstones).
    pub fn new(store: Arc<LocalChatStore>) -> Self {
        let mut records = BTreeMap::new();
        if let Ok(rows) = store.list_catalog_sidecars(CATALOG_PROJECTION_KIND) {
            for (_key, value) in rows {
                if let Ok(record) = serde_json::from_value::<CatalogRecord>(value) {
                    records.insert(record.entity_key.clone(), record);
                }
            }
        }
        Self {
            store,
            records: Mutex::new(records),
            subscriber_edits: Mutex::new(()),
        }
    }

    /// Snapshot of a single catalog record by `entity_key`.
    pub fn get_record(&self, entity_key: &str) -> Option<CatalogRecord> {
        self.records
            .lock()
            .ok()
            .and_then(|map| map.get(entity_key).cloned())
    }

    /// All non-deleted records for a project.
    pub fn list_project_records(&self, project_id: &str) -> Vec<CatalogRecord> {
        self.records
            .lock()
            .ok()
            .map(|map| {
                map.values()
                    .filter(|r| !r.deleted && r.project_id == project_id)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Upsert a local catalog entry and enqueue it in the SQLite WAL outbox.
    pub fn upsert_local(
        &self,
        scope: &str,
        record: CatalogRecord,
    ) -> Result<CatalogRecord, StoreError> {
        let merged = self.merge_into_memory(record);
        self.persist_record(&merged)?;
        self.enqueue_outbox(scope, &merged)?;
        Ok(merged)
    }

    /// Reconcile an incoming remote CDC record from Sacrum.
    ///
    /// Uses `catalog_sync_core::merge_entry` for tombstone monotonicity and
    /// idempotency. If a parent chat is tombstoned, cascades tombstones to all
    /// child review threads.
    pub fn apply_remote_cdc(
        &self,
        scope: &str,
        remote: CatalogRecord,
    ) -> Result<Vec<CatalogRecord>, StoreError> {
        let merged = self.merge_into_memory(remote);
        self.persist_record(&merged)?;
        let mut changed = vec![merged.clone()];

        if merged.kind == CatalogEntityKind::Chat && merged.deleted {
            let cascaded = self.cascade_review_thread_tombstones(
                scope,
                &merged.entity_key,
                &merged.updated_at,
                false,
            )?;
            changed.extend(cascaded);
        }

        Ok(changed)
    }

    /// Delete a chat locally and cascade tombstones to all its review threads,
    /// persisting all tombstones to the SQLite WAL outbox.
    pub fn delete_chat_with_threads(
        &self,
        scope: &str,
        chat_id: &str,
        updated_at: &str,
    ) -> Result<Vec<CatalogRecord>, StoreError> {
        let mut changed = Vec::new();
        let existing = self.get_record(chat_id);
        let project_id = existing
            .as_ref()
            .map(|r| r.project_id.clone())
            .unwrap_or_default();
        let next_rev = existing
            .as_ref()
            .map_or(1, |r| r.revision.saturating_add(1));

        let tombstone = CatalogRecord {
            entity_key: chat_id.to_owned(),
            kind: CatalogEntityKind::Chat,
            project_id,
            parent_chat_id: None,
            revision: next_rev,
            deleted: true,
            payload_json: "{}".to_owned(),
            updated_at: updated_at.to_owned(),
        };
        let merged = self.upsert_local(scope, tombstone)?;
        changed.push(merged);

        let cascaded = self.cascade_review_thread_tombstones(scope, chat_id, updated_at, true)?;
        changed.extend(cascaded);
        Ok(changed)
    }

    /// Relocate a chat from `from_project` to `to_project`, moving its child
    /// review threads to `to_project` and enqueueing outbox mutations in SQLite WAL.
    #[allow(clippy::too_many_arguments)]
    pub fn relocate_chat(
        &self,
        scope: &str,
        chat_id: &str,
        from_project: &str,
        to_project: &str,
        updated_at: &str,
    ) -> Result<Option<CatalogRecord>, StoreError> {
        let Some(existing) = self.get_record(chat_id) else {
            return Ok(None);
        };
        if existing.deleted || existing.project_id != from_project {
            return Ok(Some(existing));
        }

        let moved = CatalogRecord {
            entity_key: existing.entity_key.clone(),
            kind: CatalogEntityKind::Chat,
            project_id: to_project.to_owned(),
            parent_chat_id: None,
            revision: existing.revision.saturating_add(1),
            deleted: false,
            payload_json: existing.payload_json,
            updated_at: updated_at.to_owned(),
        };
        let merged = self.upsert_local(scope, moved)?;

        // Also relocate non-deleted child review threads to the new project.
        let child_threads: Vec<CatalogRecord> = self
            .records
            .lock()
            .ok()
            .map(|map| {
                map.values()
                    .filter(|r| {
                        r.kind == CatalogEntityKind::ReviewThread
                            && !r.deleted
                            && r.parent_chat_id.as_deref() == Some(chat_id)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        for mut thread in child_threads {
            thread.project_id = to_project.to_owned();
            thread.revision = thread.revision.saturating_add(1);
            thread.updated_at = updated_at.to_owned();
            let _ = self.upsert_local(scope, thread)?;
        }

        Ok(Some(merged))
    }

    /// Deliver all pending outbox entries for `scope` using the supplied
    /// transport closure. Failed entries remain in SQLite WAL for offline retry.
    pub fn deliver_outbox<F>(
        &self,
        scope: &str,
        mut deliver: F,
    ) -> Result<DeliveryPassReport, StoreError>
    where
        F: FnMut(&CatalogEntryRecord) -> OutboxDeliveryOutcome,
    {
        let pending = self.store.list_catalog_entries(scope)?;
        let mut report = DeliveryPassReport::default();

        for entry in pending {
            match deliver(&entry) {
                OutboxDeliveryOutcome::Accepted { revision } => {
                    let updated = if let Ok(mut map) = self.records.lock() {
                        if let Some(record) = map.get_mut(&entry.entity_key) {
                            record.revision = record.revision.max(revision);
                            Some(record.clone())
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(record) = updated {
                        self.persist_record(&record)?;
                    }
                    self.store.delete_catalog_entry(scope, &entry.entity_key)?;
                    report.delivered += 1;
                }
                OutboxDeliveryOutcome::Conflict { remote } => {
                    let remote_snapshot = remote.clone();
                    let changed = self.apply_remote_cdc(scope, remote)?;
                    if let Some(merged) = changed.first() {
                        if merged.deleted != remote_snapshot.deleted
                            || merged.project_id != remote_snapshot.project_id
                            || merged.revision != remote_snapshot.revision
                        {
                            self.enqueue_outbox(scope, merged)?;
                        } else {
                            self.store.delete_catalog_entry(scope, &entry.entity_key)?;
                        }
                    } else {
                        self.store.delete_catalog_entry(scope, &entry.entity_key)?;
                    }
                    report.conflicts_reconciled += 1;
                }
                OutboxDeliveryOutcome::RetryLater => {
                    report.deferred_offline += 1;
                }
            }
        }

        Ok(report)
    }

    fn merge_into_memory(&self, incoming: CatalogRecord) -> CatalogRecord {
        let mut map = match self.records.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };

        let merged = match map.get(&incoming.entity_key) {
            Some(local) => {
                // Deterministic lexicographical tie-breaking for equal revisions.
                let (local_slot, incoming_slot) = match local.project_id.cmp(&incoming.project_id) {
                    std::cmp::Ordering::Less => (1_u64, 2_u64),
                    std::cmp::Ordering::Equal => (1_u64, 1_u64),
                    std::cmp::Ordering::Greater => (2_u64, 1_u64),
                };
                let core = merge_entry(local.to_core(local_slot), incoming.to_core(incoming_slot));
                let winning_project = if core.project_slot == local_slot {
                    local.project_id.clone()
                } else {
                    incoming.project_id.clone()
                };
                let payload_json = if incoming.revision > local.revision {
                    incoming.payload_json
                } else {
                    local.payload_json.clone()
                };
                let updated_at = if incoming.revision >= local.revision {
                    incoming.updated_at
                } else {
                    local.updated_at.clone()
                };
                CatalogRecord {
                    entity_key: local.entity_key.clone(),
                    kind: local.kind,
                    project_id: winning_project,
                    parent_chat_id: incoming
                        .parent_chat_id
                        .or_else(|| local.parent_chat_id.clone()),
                    revision: core.revision,
                    deleted: core.deleted,
                    payload_json,
                    updated_at,
                }
            }
            None => incoming,
        };

        map.insert(merged.entity_key.clone(), merged.clone());
        merged
    }

    fn persist_record(&self, record: &CatalogRecord) -> Result<(), StoreError> {
        let value = serde_json::to_value(record)?;
        self.store.set_catalog_sidecar(
            CATALOG_PROJECTION_KIND,
            &record.entity_key,
            &value,
            &record.updated_at,
        )
    }

    fn cascade_review_thread_tombstones(
        &self,
        scope: &str,
        parent_chat_id: &str,
        updated_at: &str,
        enqueue_outbox: bool,
    ) -> Result<Vec<CatalogRecord>, StoreError> {
        let children: Vec<CatalogRecord> = self
            .records
            .lock()
            .ok()
            .map(|map| {
                map.values()
                    .filter(|r| {
                        r.kind == CatalogEntityKind::ReviewThread
                            && !r.deleted
                            && r.parent_chat_id.as_deref() == Some(parent_chat_id)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let mut tombstoned = Vec::new();
        for mut child in children {
            child.deleted = true;
            child.revision = child.revision.saturating_add(1);
            child.updated_at = updated_at.to_owned();
            let merged = self.merge_into_memory(child);
            self.persist_record(&merged)?;
            if enqueue_outbox {
                self.enqueue_outbox(scope, &merged)?;
            }
            tombstoned.push(merged);
        }
        Ok(tombstoned)
    }

    fn enqueue_outbox(&self, scope: &str, record: &CatalogRecord) -> Result<(), StoreError> {
        let payload_json =
            serde_json::from_str(&record.payload_json).unwrap_or(serde_json::Value::Null);
        self.store.upsert_catalog_entry(&CatalogEntryRecord {
            scope: scope.to_owned(),
            entity_key: record.entity_key.clone(),
            project_id: record.project_id.clone(),
            payload_json,
            tombstone: record.deleted,
            updated_at: record.updated_at.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_engine() -> (CatalogSyncEngine, Arc<LocalChatStore>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store =
            Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).expect("sqlite"));
        let engine = CatalogSyncEngine::new(Arc::clone(&store));
        (engine, store, dir)
    }

    #[test]
    fn tombstone_monotonicity_and_idempotency() {
        let (engine, _store, _dir) = test_engine();
        let chat = CatalogRecord {
            entity_key: "chat-1".into(),
            kind: CatalogEntityKind::Chat,
            project_id: "proj-a".into(),
            parent_chat_id: None,
            revision: 1,
            deleted: false,
            payload_json: r#"{"title":"hi"}"#.into(),
            updated_at: "2026-12-23T00:00:00Z".into(),
        };
        engine.upsert_local("acct-1", chat.clone()).unwrap();

        // Tombstone at revision 2.
        engine
            .delete_chat_with_threads("acct-1", "chat-1", "2026-12-23T00:01:00Z")
            .unwrap();

        // Stale or newer non-deleted remote CDC must NEVER resurrect a tombstoned chat.
        let resurrection_attempt = CatalogRecord {
            revision: 10,
            deleted: false,
            ..chat
        };
        engine
            .apply_remote_cdc("acct-1", resurrection_attempt.clone())
            .unwrap();
        let after_first = engine.get_record("chat-1").unwrap();
        assert!(after_first.deleted, "tombstone must be monotonic");

        // Applying the same CDC again is idempotent.
        engine
            .apply_remote_cdc("acct-1", resurrection_attempt)
            .unwrap();
        let after_second = engine.get_record("chat-1").unwrap();
        assert_eq!(after_first, after_second);
    }

    #[test]
    fn cross_project_relocation_and_cascading_review_thread_tombstones() {
        let (engine, store, _dir) = test_engine();
        engine
            .upsert_local(
                "acct-1",
                CatalogRecord {
                    entity_key: "chat-1".into(),
                    kind: CatalogEntityKind::Chat,
                    project_id: "proj-a".into(),
                    parent_chat_id: None,
                    revision: 1,
                    deleted: false,
                    payload_json: r#"{"title":"review"}"#.into(),
                    updated_at: "2026-12-23T00:00:00Z".into(),
                },
            )
            .unwrap();
        engine
            .upsert_local(
                "acct-1",
                CatalogRecord {
                    entity_key: "thread-1".into(),
                    kind: CatalogEntityKind::ReviewThread,
                    project_id: "proj-a".into(),
                    parent_chat_id: Some("chat-1".into()),
                    revision: 1,
                    deleted: false,
                    payload_json: r#"{"anchor":"L10"}"#.into(),
                    updated_at: "2026-12-23T00:00:00Z".into(),
                },
            )
            .unwrap();

        // Cross-project move from proj-a -> proj-b moves both chat and child review thread.
        engine
            .relocate_chat(
                "acct-1",
                "chat-1",
                "proj-a",
                "proj-b",
                "2026-12-23T00:02:00Z",
            )
            .unwrap();
        assert_eq!(engine.get_record("chat-1").unwrap().project_id, "proj-b");
        assert_eq!(engine.get_record("thread-1").unwrap().project_id, "proj-b");
        assert!(engine.list_project_records("proj-a").is_empty());
        assert_eq!(engine.list_project_records("proj-b").len(), 2);

        // Offline retry: first delivery attempt defers, outbox stays in SQLite WAL.
        let offline_report = engine
            .deliver_outbox("acct-1", |_| OutboxDeliveryOutcome::RetryLater)
            .unwrap();
        assert_eq!(offline_report.deferred_offline, 2);
        assert_eq!(store.list_catalog_entries("acct-1").unwrap().len(), 2);

        // Second delivery succeeds and drains outbox.
        let online_report = engine
            .deliver_outbox("acct-1", |_| OutboxDeliveryOutcome::Accepted {
                revision: 3,
            })
            .unwrap();
        assert_eq!(online_report.delivered, 2);
        assert!(store.list_catalog_entries("acct-1").unwrap().is_empty());

        // Deleting parent chat cascades tombstone to review thread.
        let tombstoned = engine
            .delete_chat_with_threads("acct-1", "chat-1", "2026-12-23T00:05:00Z")
            .unwrap();
        assert_eq!(tombstoned.len(), 2);
        assert!(engine.get_record("chat-1").unwrap().deleted);
        assert!(engine.get_record("thread-1").unwrap().deleted);
    }

    #[test]
    fn restart_durability_preserves_tombstone_monotonicity() {
        let (engine, store, _dir) = test_engine();
        let chat = CatalogRecord {
            entity_key: "chat-1".into(),
            kind: CatalogEntityKind::Chat,
            project_id: "proj-a".into(),
            parent_chat_id: None,
            revision: 1,
            deleted: false,
            payload_json: r#"{"title":"hi"}"#.into(),
            updated_at: "2026-12-23T00:00:00Z".into(),
        };
        engine.upsert_local("acct-1", chat.clone()).unwrap();
        engine
            .delete_chat_with_threads("acct-1", "chat-1", "2026-12-23T00:01:00Z")
            .unwrap();
        engine
            .deliver_outbox("acct-1", |_| OutboxDeliveryOutcome::Accepted {
                revision: 2,
            })
            .unwrap();
        assert!(store.list_catalog_entries("acct-1").unwrap().is_empty());

        // Simulate daemon restart by constructing a new CatalogSyncEngine from the same SQLite store.
        let restarted = CatalogSyncEngine::new(Arc::clone(&store));
        assert!(restarted.get_record("chat-1").unwrap().deleted);

        // Remote CDC with deleted=false must NOT resurrect chat-1 after restart.
        restarted
            .apply_remote_cdc(
                "acct-1",
                CatalogRecord {
                    revision: 5,
                    deleted: false,
                    ..chat
                },
            )
            .unwrap();
        assert!(
            restarted.get_record("chat-1").unwrap().deleted,
            "tombstone must survive restart and reject resurrection"
        );
    }

    #[test]
    fn conflict_with_local_tombstone_reenqueues_tombstone() {
        let (engine, store, _dir) = test_engine();
        let chat = CatalogRecord {
            entity_key: "chat-1".into(),
            kind: CatalogEntityKind::Chat,
            project_id: "proj-a".into(),
            parent_chat_id: None,
            revision: 1,
            deleted: false,
            payload_json: r#"{"title":"hi"}"#.into(),
            updated_at: "2026-12-23T00:00:00Z".into(),
        };
        engine.upsert_local("acct-1", chat.clone()).unwrap();
        engine
            .delete_chat_with_threads("acct-1", "chat-1", "2026-12-23T00:01:00Z")
            .unwrap();

        // Sacrum returns Conflict with non-deleted remote record.
        let report = engine
            .deliver_outbox("acct-1", |_| OutboxDeliveryOutcome::Conflict {
                remote: CatalogRecord {
                    revision: 3,
                    deleted: false,
                    ..chat.clone()
                },
            })
            .unwrap();
        assert_eq!(report.conflicts_reconciled, 1);
        assert!(engine.get_record("chat-1").unwrap().deleted);

        // Outbox must still contain the winning local tombstone for redelivery.
        let pending = store.list_catalog_entries("acct-1").unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].entity_key, "chat-1");
        assert!(pending[0].tombstone);
    }
}
