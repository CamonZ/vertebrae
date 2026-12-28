//! Daemon-owned recovery and delivery of authenticated account projections.
use super::{delivery, entity, error, Catalog, CommandError};
use crate::CatalogSyncEngine;
use serde_json::Value;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

fn decode(document: &Value) -> Result<Catalog, CommandError> {
    let mut document = document.clone();
    if document["version"] != 3 {
        return Err(error());
    }
    document
        .as_object_mut()
        .ok_or_else(error)?
        .remove("version");
    serde_json::from_value(document).map_err(|_| error())
}

/// Merge what Sacrum holds for one project, as far as it can be read.
async fn observe_snapshots(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    catalog: &mut Catalog,
) {
    for kind in [entity::EntityKind::Chat, entity::EntityKind::Thread] {
        if let Ok(rows) = entity::fetch_snapshot(client, project, machine, kind).await {
            for row in rows.into_values() {
                let _ = entity::merge(catalog, project, row);
            }
        }
    }
}

impl CatalogSyncEngine {
    fn account(&self) -> Result<(GraphqlClient, String, String), CommandError> {
        let client = GraphqlClient::new(SacrumConfig::load_account().map_err(|_| error())?);
        let aliases = self
            .store
            .catalog_document("accounts")
            .map_err(|_| error())?
            .ok_or_else(error)?;
        let scope = aliases[client.connection_identity()]
            .as_str()
            .ok_or_else(error)?
            .to_owned();
        let root = self.store.path().parent().ok_or_else(error)?;
        let machine = vertebrae_installer::installation_id_in(root).map_err(|_| error())?;
        Ok((client, scope, machine))
    }

    pub fn merge_account_entry(
        &self,
        key: &str,
        project: &str,
        entry: entity::Entry,
    ) -> Result<bool, CommandError> {
        for _ in 0..4 {
            let before = self.store.catalog_document(key).map_err(|_| error())?;
            let mut catalog = match &before {
                Some(document) => decode(document)?,
                None => Catalog::default(),
            };
            if !entity::merge(&mut catalog, project, entry.clone()).is_changed() {
                return Ok(false);
            }
            let mut next = serde_json::to_value(catalog).map_err(|_| error())?;
            next["version"] = Value::from(3);
            if self
                .store
                .write_document(key, &next, Some(&before))
                .map_err(|_| error())?
            {
                return Ok(true);
            }
        }
        Err(error())
    }

    /// Discard stale responses and retain pending mutation IDs for the next pass.
    pub async fn sync_account(
        &self,
        requested: Option<(&str, &str)>,
    ) -> Result<usize, CommandError> {
        let (client, scope, machine) = self.account()?;
        self.sync_scope(&client, &scope, &machine, requested).await
    }

    pub(super) async fn sync_scope(
        &self,
        client: &GraphqlClient,
        scope: &str,
        machine: &str,
        requested: Option<(&str, &str)>,
    ) -> Result<usize, CommandError> {
        if requested.is_some_and(|(key, _)| key != scope) {
            return Err(error());
        }
        let before = self.store.catalog_document(scope).map_err(|_| error())?;
        let is_current = || {
            self.store
                .catalog_document(scope)
                .is_ok_and(|saved| saved == before)
        };
        let mut catalog = decode(before.as_ref().ok_or_else(error)?)?;
        let projects = requested.map_or_else(
            || catalog.projects.keys().cloned().collect::<Vec<_>>(),
            |(_, project)| vec![project.to_owned()],
        );
        let mut patches = Vec::new();
        let mut delivered = 0;
        let mut offline = false;
        for project in projects {
            if requested.is_none() {
                observe_snapshots(client, &project, machine, &mut catalog).await;
            }
            patches.extend(self.project_subscriber_changes(&mut catalog, &project)?);
            match delivery::deliver_entries(client, &project, machine, &mut catalog, is_current)
                .await
            {
                Ok(count) => delivered += count,
                Err(_) => offline = true,
            }
        }
        let mut next = serde_json::to_value(catalog).map_err(|_| error())?;
        // A GUI projection can hold the advisory lock across several requests.
        // Never hold it during network I/O. SQLite CAS also protects direct UDS edits.
        let _guard = if requested.is_none() {
            Some(self.checkpoint_lock()?)
        } else {
            None
        };
        next["version"] = Value::from(3);
        if (Some(&next) != before.as_ref() || !patches.is_empty())
            && !self
                .store
                .write_document(scope, &next, Some(&before))
                .map_err(|_| error())?
        {
            return Err(error());
        }
        for patch in patches {
            self.store.acknowledge_patch(&patch).map_err(|_| error())?;
        }
        if offline {
            Err(error())
        } else {
            Ok(delivered)
        }
    }

    pub async fn background_pass(&self) {
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(8), self.sync_account(None)).await;
    }

    fn checkpoint_lock(&self) -> Result<std::fs::File, CommandError> {
        use fs2::FileExt;
        use std::os::unix::fs::OpenOptionsExt;
        let root = self.store.path().parent().ok_or_else(error)?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(root.join(".chat-catalog.lock"))
            .map_err(|_| error())?;
        lock.try_lock_exclusive().map_err(|_| error())?;
        Ok(lock)
    }
}

impl CatalogSyncEngine {
    // Only shared metadata enters Sacrum. Worktree paths, branch names and
    // gate drafts remain local to the account.
    fn project_subscriber_changes(
        &self,
        catalog: &mut Catalog,
        project: &str,
    ) -> Result<Vec<crate::store::CatalogEntryRecord>, CommandError> {
        let mut applied = Vec::new();
        for patch in self
            .store
            .list_catalog_entries(project)
            .map_err(|_| error())?
        {
            let id = &patch.entity_key;
            let Some(record) = catalog.chat(project, id) else {
                continue;
            };
            if record.tombstoned() {
                applied.push(patch);
                continue;
            }
            let mut payload = record.visible().clone();
            let local = &patch.payload_json;
            if let Some(metadata) = payload["metadata"].as_object_mut() {
                if local["title"].is_string()
                    && !metadata.get("titleStatus").is_some_and(|s| s == "manual")
                {
                    metadata.insert("title".into(), local["title"].clone());
                    metadata.insert("titleStatus".into(), Value::from("generated"));
                    metadata.insert("titleConfidence".into(), local["confidence"].clone());
                }
            }
            if let Some(sidecar) = catalog.sidecars.get_mut(&super::key(project, id)) {
                if let Ok(gate) =
                    serde_json::from_value::<crate::LocalChatGateBinding>(local["gate"].clone())
                {
                    if sidecar.gate.as_ref().is_some_and(|old| {
                        old.task_run_id == gate.task_run_id && old.step_id == gate.step_id
                    }) {
                        payload["gate_execution_id"] = Value::from(gate.execution_id.clone());
                        sidecar.gate = Some(gate);
                    }
                }
            }
            let _ = entity::enqueue(catalog, project, id, payload);
            applied.push(patch);
        }
        Ok(applied)
    }
}
