//! Durable machine-scoped catalog synchronization. Only an explicit projection
//! crosses the network; provider transcripts and association bookkeeping stay local.

use super::{
    local_chat::{LocalChatActivityStatus, LocalChatSessionIndexEntry},
    AppState, CommandError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use tokio::sync::Mutex;
use uuid::Uuid;
use vertebrae_sacrum_client::GraphqlClient;

mod classifications;
mod delivery;
mod entity;
mod history;
mod migration;
mod relocation;
pub use relocation::*;
mod projection;
mod reconciliation;
mod review_anchors;
mod review_threads;
mod storage;
#[cfg(test)]
mod write_properties;

pub(super) use classifications::load_classifications;
pub use history::*;
use projection::{hydrate_record, hydrate_snapshot, project_session, Hydrated};
pub(crate) use review_anchors::*;
pub(crate) use review_threads::*;

use delivery::deliver;
use entity::{
    enqueue, enqueue_entity, fetch_snapshot, merge, merge_entry, EntityKey, EntityKind, Entry,
    MergeSource, Mutation, PendingOrigin, Record, RejectionCode, ThreadId,
};
#[cfg(test)]
use reconciliation::expected_diagnostic;
use reconciliation::write_expected_diagnostic;

static SERIAL: Mutex<()> = Mutex::const_new(());

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    #[serde(default)]
    projects: BTreeMap<String, BTreeMap<EntityKey, Record>>,
    unmapped: Vec<String>,
    #[serde(default)]
    sidecars: BTreeMap<String, migration::Sidecar>,
    #[serde(default)]
    migration: migration::Migration,
    #[serde(default)]
    annotations: BTreeMap<String, migration::AnnotationInventory>,
    // Local-only Git common directories, keyed by project and thread.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    anchor_repositories: BTreeMap<String, BTreeMap<Uuid, std::path::PathBuf>>,
    // Checkout identity is local and distinct from the shared ref namespace.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    anchor_checkouts: BTreeMap<String, BTreeMap<Uuid, String>>,
    // Chats the last active-only history read hid, so a reopened sidebar
    // filters cached rows before its next read returns.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    history_exclusions: BTreeMap<String, Vec<String>>,
}

impl Catalog {
    fn records(&self, project: &str) -> impl Iterator<Item = (&EntityKey, &Record)> {
        self.projects
            .get(project)
            .into_iter()
            .flat_map(|records| records.iter())
    }

    fn record(&self, project: &str, id: &EntityKey) -> Option<&Record> {
        self.projects.get(project)?.get(id)
    }

    #[cfg(test)]
    fn record_mut(&mut self, project: &str, id: &EntityKey) -> Option<&mut Record> {
        self.projects.get_mut(project)?.get_mut(id)
    }

    fn upsert(&mut self, project: &str, id: &EntityKey) -> &mut Record {
        self.projects
            .entry(project.into())
            .or_default()
            .entry(id.clone())
            .or_default()
    }

    fn chat(&self, project: &str, id: &str) -> Option<&Record> {
        self.record(project, &EntityKey::chat(id))
    }

    fn set_unmapped(&mut self, unmapped: Vec<String>) -> Mutation {
        if self.unmapped == unmapped {
            return Mutation::Unchanged;
        }
        self.unmapped = unmapped;
        Mutation::Changed
    }

    fn set_history_exclusions(&mut self, project: &str, excluded_ids: Vec<String>) -> Mutation {
        if excluded_ids.is_empty() {
            return if self.history_exclusions.remove(project).is_some() {
                Mutation::Changed
            } else {
                Mutation::Unchanged
            };
        }
        update(
            &mut self.history_exclusions,
            project.to_owned(),
            excluded_ids,
        )
    }

    fn offline(&self, project: &str) {
        let pending = self
            .records(project)
            .filter(|(_, r)| r.is_pending())
            .count();
        tracing::info!(
            pending,
            unmapped = self.unmapped.len(),
            "chat_catalog_offline"
        );
    }
}

fn update<T: PartialEq>(map: &mut BTreeMap<String, T>, id: String, value: T) -> Mutation {
    if map.get(&id) == Some(&value) {
        return Mutation::Unchanged;
    }
    map.insert(id, value);
    Mutation::Changed
}

fn error() -> CommandError {
    CommandError {
        message: "Chat catalog synchronization unavailable; local changes are retained.".into(),
    }
}

fn key(project: &str, chat: &str) -> String {
    format!("{project}/{chat}")
}

/// The GUI serializes catalog writers with SERIAL and index writers with INDEX_SERIAL.
/// The application data directory is trusted and owned by this user.
pub(super) fn durable_write(path: &Path, bytes: &[u8]) -> Result<(), CommandError> {
    crate::private_file::replace(path, bytes).map_err(|_| error())
}

async fn lock_file(root: &Path, name: &str) -> Result<fs::File, CommandError> {
    use fs2::FileExt;

    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(root.join(name)).map_err(|err| CommandError {
        message: format!("Could not open chat catalog lock {name}: {err}"),
    })?;
    // A closing GUI or another window's process can still own the disk lock.
    // Give it time to finish without blocking the async runtime.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(file),
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            Err(err) => {
                tracing::warn!(lock = name, error = %err, "chat_catalog_lock_failed");
                return Err(CommandError {
                    message: format!("Could not acquire chat catalog lock {name}: {err}"),
                });
            }
        }
    }
}

pub(crate) async fn lock_index(path: &Path) -> Result<fs::File, CommandError> {
    lock_file(path.parent().ok_or_else(error)?, ".chat-index.lock").await
}

/// Cause of an on-disk replacement of the account-scoped catalog file.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum SaveTrigger {
    LocalEdit,
    HistoryMerge,
    DeliveryBatch,
    RecoveryExchange,
    RealtimeCdc,
    MigrationCheckpoint,
    Classifications,
    ReviewThreadEdit,
    ReviewAnchorCleanup,
    SchemaUpgrade,
}

impl SaveTrigger {
    fn as_str(self) -> &'static str {
        match self {
            Self::LocalEdit => "local_edit",
            Self::HistoryMerge => "history_merge",
            Self::DeliveryBatch => "delivery_batch",
            Self::RecoveryExchange => "recovery_exchange",
            Self::RealtimeCdc => "realtime_cdc",
            Self::MigrationCheckpoint => "migration_checkpoint",
            Self::Classifications => "classifications",
            Self::ReviewThreadEdit => "review_thread_edit",
            Self::ReviewAnchorCleanup => "review_anchor_cleanup",
            Self::SchemaUpgrade => "schema_upgrade",
        }
    }
}

/// Account-scoped catalog paired with its durable file path and dirty state.
/// Routine commits are no-ops while `Clean`, guaranteeing unchanged paths never
/// trigger disk replacements.
struct DurableCatalog {
    path: std::path::PathBuf,
    catalog: Catalog,
    pending: Mutation,
    #[cfg(test)]
    saves: Vec<(SaveTrigger, usize)>,
}

impl DurableCatalog {
    fn load(path: std::path::PathBuf) -> Result<Self, CommandError> {
        let (catalog, upgraded) = read_catalog_versioned(&path)?;
        let mut store = Self {
            path,
            catalog,
            pending: if upgraded {
                Mutation::Changed
            } else {
                Mutation::Unchanged
            },
            #[cfg(test)]
            saves: Vec::new(),
        };
        store.commit(SaveTrigger::SchemaUpgrade)?;
        Ok(store)
    }

    fn cleanup_index(&self) -> Result<(), CommandError> {
        migration::cleanup_index(self.path.parent().ok_or_else(error)?, &self.catalog)
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    fn apply(&mut self, f: impl FnOnce(&mut Catalog) -> Mutation) -> Mutation {
        let mutation = f(&mut self.catalog);
        self.pending = self.pending.or(mutation);
        mutation
    }

    fn commit(&mut self, trigger: SaveTrigger) -> Result<bool, CommandError> {
        if self.pending == Mutation::Unchanged {
            return Ok(false);
        }
        let bytes = storage::encode(&self.catalog)?;
        durable_write(&self.path, &bytes)?;
        tracing::info!(
            trigger = trigger.as_str(),
            bytes = bytes.len(),
            "chat_catalog_saved"
        );
        #[cfg(test)]
        self.saves.push((trigger, bytes.len()));
        self.pending = Mutation::Unchanged;
        Ok(true)
    }

    fn reload(&mut self) -> Result<(), CommandError> {
        let reloaded = Self::load(self.path.clone())?;
        self.catalog = reloaded.catalog;
        self.pending = Mutation::Unchanged;
        #[cfg(test)]
        self.saves.extend(reloaded.saves);
        Ok(())
    }

    #[cfg(test)]
    fn take_saves(&mut self) -> Vec<(SaveTrigger, usize)> {
        std::mem::take(&mut self.saves)
    }
}

#[cfg(test)]
fn save(path: &Path, state: &Catalog) -> Result<(), CommandError> {
    let bytes = storage::encode(state)?;
    durable_write(path, &bytes)
}

/// Write the reconciliation diagnostic `chat-catalog-<scope>.expected.json` on
/// demand for external verification (for example `scripts/verify_chat_catalog.py`).
#[tauri::command]
#[specta::specta]
pub async fn export_local_chat_catalog_diagnostic(
    state: tauri::State<'_, AppState>,
) -> Result<String, CommandError> {
    let access = CatalogAccess::open(&state).await?.ok_or_else(error)?;
    let path = access.path(false).await?;
    let store = DurableCatalog::load(path)?;
    let expected_path = write_expected_diagnostic(store.path(), store.catalog())?;
    Ok(expected_path.to_string_lossy().into_owned())
}

fn read_catalog_versioned(path: &Path) -> Result<(Catalog, bool), CommandError> {
    match fs::read(path) {
        Ok(bytes) => storage::decode_versioned(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Catalog::default(), false)),
        Err(_) => Err(error()),
    }
}

fn load(path: &Path) -> Result<Catalog, CommandError> {
    Ok(DurableCatalog::load(path.to_path_buf())?.catalog)
}

fn installation(root: &Path) -> Result<String, CommandError> {
    vertebrae_installer::installation_id_in(root).map_err(|_| error())
}

/// A persisted report cannot restore a process that no longer exists.
pub(crate) fn reset_inactive_activity(
    sessions: &mut [LocalChatSessionIndexEntry],
    live: &std::collections::HashSet<String>,
) -> Vec<String> {
    let mut changed = Vec::new();

    for session in sessions {
        if session.activity_status == LocalChatActivityStatus::Working
            && !live.contains(&session.id)
        {
            session.activity_status = LocalChatActivityStatus::Idle;
            changed.push(session.id.clone());
        }
    }

    changed
}

/// Full recovery: read every page, merge it, then deliver pending writes.
/// Reserved for migration and repair.
async fn exchange(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    store: &mut DurableCatalog,
) -> Result<Recovery, CommandError> {
    let (snapshot, threads) = tokio::try_join!(
        fetch_snapshot(client, project, machine, EntityKind::Chat),
        fetch_snapshot(client, project, machine, EntityKind::Thread),
    )?;
    let entries = threads.into_values().chain(snapshot.values().cloned());
    let _ = store.observe(project, entries);
    let _ = store.apply(|catalog| storage::retry_rejections(catalog, project));
    store.commit(SaveTrigger::RecoveryExchange)?;
    let delivered = deliver(client, project, machine, store).await?;
    Ok(Recovery {
        snapshot,
        delivered,
    })
}

struct Recovery {
    snapshot: BTreeMap<EntityKey, Entry>,
    delivered: usize,
}

fn root() -> Result<std::path::PathBuf, CommandError> {
    let root = vertebrae_installer::data_dir().map_err(|_| error())?;
    fs::create_dir_all(&root).map_err(|_| error())?;
    Ok(root)
}

fn state_path(root: &Path, scope: &str) -> std::path::PathBuf {
    root.join(format!("chat-catalog-{scope}.json"))
}

async fn scope_identity(
    root: &Path,
    client: &GraphqlClient,
    machine: &str,
    online: bool,
) -> Result<String, CommandError> {
    let path = root.join("chat-catalog-accounts.json");
    let mut aliases = read_mapping(&path)?;

    // Known authenticated credentials resolve offline without a network round
    // trip. This also lets pending edits reach disk before reconnect attempts.
    if let Some(scope) = aliases.get(client.connection_identity()) {
        return Ok(scope.clone());
    }

    if !online {
        return Err(error());
    }

    let response = client.execute::<Value>(
        "mutation RegisterChatInstallation($id:Uuid4!){registerChatInstallation(installationId:$id){id userId}}",
        json!({"id": machine}), "registerChatInstallation",
    ).await.map_err(|_| error())?;
    let user = response["userId"].as_str().ok_or_else(error)?;
    let owner = format!("{}/{user}", client.backend_identity());
    let scope = format!("{:x}", Sha256::digest(owner.as_bytes()));
    aliases.insert(client.connection_identity().into(), scope.clone());
    durable_write(&path, &serde_json::to_vec(&aliases).map_err(|_| error())?)?;
    Ok(scope)
}

/// One serialized read or write of the account-scoped catalog.
struct CatalogAccess {
    _serial: tokio::sync::MutexGuard<'static, ()>,
    _disk: fs::File,
    root: std::path::PathBuf,
    client: std::sync::Arc<GraphqlClient>,
    machine: String,
}

impl CatalogAccess {
    async fn open(state: &AppState) -> Result<Option<Self>, CommandError> {
        let _serial = SERIAL.lock().await;
        let Some(client) = state.sacrum_client.read().await.clone() else {
            return Ok(None);
        };
        let root = root()?;
        let _disk = lock_file(&root, ".chat-catalog.lock").await?;
        let machine = installation(&root)?;
        Ok(Some(Self {
            _serial,
            _disk,
            root,
            client,
            machine,
        }))
    }

    async fn path(&self, online: bool) -> Result<std::path::PathBuf, CommandError> {
        let scope = scope_identity(&self.root, &self.client, &self.machine, online).await?;
        Ok(state_path(&self.root, &scope))
    }
}

/// Hydrate the owner-scoped disk cache without contacting Sacrum.
pub(crate) async fn hydrate_cached(
    state: &AppState,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
) -> Result<(), CommandError> {
    let Some(access) = CatalogAccess::open(state).await? else {
        return Ok(());
    };
    let ownership = read_ownership(&access.root)?;
    let Ok(scope) = scope_identity(&access.root, &access.client, &access.machine, false).await
    else {
        sessions.retain(|session| !ownership.contains_key(&session.id));
        return Ok(());
    };
    sessions.retain(|session| {
        ownership
            .get(&session.id)
            .is_none_or(|owner| owner == &scope)
    });
    let catalog = load(&state_path(&access.root, &scope))?;
    for project in state.project_config.get_projects() {
        hydrate_snapshot(&catalog, &project.project_id, &project.path, sessions);
    }
    Ok(())
}

fn read_ownership(root: &Path) -> Result<BTreeMap<String, String>, CommandError> {
    read_mapping(&root.join("chat-catalog-ownership.json"))
}

fn read_mapping(path: &Path) -> Result<BTreeMap<String, String>, CommandError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| error()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(_) => Err(error()),
    }
}

/// Send every configured project's pending catalog writes after reconnect.
/// Mutation-only: never reads a catalog snapshot.
#[tauri::command]
#[specta::specta]
pub async fn deliver_local_chat_catalog_outbox(
    state: tauri::State<'_, AppState>,
) -> Result<(), CommandError> {
    let Some(access) = CatalogAccess::open(&state).await? else {
        return Ok(());
    };
    let path = access.path(true).await?;
    let mut store = DurableCatalog::load(path)?;
    for project in state.project_config.get_projects() {
        deliver_or_log(
            &access.client,
            &project.project_id,
            &access.machine,
            &mut store,
        )
        .await;
    }
    Ok(())
}

/// Delivery failures keep their intents on disk for the next attempt.
async fn deliver_or_log(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    store: &mut DurableCatalog,
) {
    if deliver(client, project, machine, store).await.is_err() {
        store.catalog().offline(project);
    }
}

impl DurableCatalog {
    fn observe(&mut self, project: &str, entries: impl IntoIterator<Item = Entry>) -> Mutation {
        self.apply(|catalog| {
            entries
                .into_iter()
                .fold(Mutation::Unchanged, |changed, entry| {
                    changed.or(merge(catalog, project, entry))
                })
        })
    }
}

pub(crate) enum SyncRequest<'a> {
    Recover,
    Edit {
        deleted_ids: &'a [String],
        changed_ids: Option<&'a [String]>,
    },
}

enum ProjectSync {
    Delivered,
    Recovered,
    Offline,
}

impl CatalogAccess {
    async fn claim_sessions(
        &self,
        sessions: &mut Vec<LocalChatSessionIndexEntry>,
    ) -> Result<DurableCatalog, CommandError> {
        let identity = scope_identity(&self.root, &self.client, &self.machine, true).await?;
        let store = DurableCatalog::load(state_path(&self.root, &identity))?;
        let mut ownership = read_ownership(&self.root)?;
        let before = ownership.len();
        sessions.retain(|session| {
            ownership
                .entry(session.id.clone())
                .or_insert_with(|| identity.clone())
                == &identity
        });

        if ownership.len() != before {
            let path = self.root.join("chat-catalog-ownership.json");
            durable_write(&path, &serde_json::to_vec(&ownership).map_err(|_| error())?)?;
        }
        Ok(store)
    }

    async fn check_connection(&self, state: &AppState) -> Result<(), CommandError> {
        let current = state.sacrum_client.read().await;
        current
            .as_ref()
            .filter(|client| client.connection_identity() == self.client.connection_identity())
            .map(|_| ())
            .ok_or_else(error)
    }
}

pub(crate) async fn synchronize(
    state: &AppState,
    app: &tauri::AppHandle,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
    request: SyncRequest<'_>,
) -> Result<(), CommandError> {
    if let Some(access) = CatalogAccess::open(state).await? {
        access.sync(state, app, sessions, request).await?;
    }
    Ok(())
}

impl CatalogAccess {
    async fn sync(
        &self,
        state: &AppState,
        app: &tauri::AppHandle,
        sessions: &mut Vec<LocalChatSessionIndexEntry>,
        request: SyncRequest<'_>,
    ) -> Result<DurableCatalog, CommandError> {
        let mut store = self.claim_sessions(sessions).await?;
        let projects = state.project_config.get_projects();
        let unmapped: Vec<_> = sessions
            .iter()
            .filter(|s| {
                !projects
                    .iter()
                    .any(|p| s.project_path.as_deref() == Some(p.path.as_str()))
            })
            .map(|s| s.id.clone())
            .collect();
        let _ = store.apply(|catalog| catalog.set_unmapped(unmapped));

        for project in &projects {
            let id = &project.project_id;
            let before = review_threads::thread_changes(store.catalog(), id);
            let local: Vec<_> = sessions
                .iter()
                .filter(|s| s.project_path.as_deref() == Some(project.path.as_str()))
                .collect();

            let _ = store
                .apply(|catalog| apply_local_projection(catalog, &self.root, id, &local, &request));
            store.commit(SaveTrigger::LocalEdit)?;

            let outcome =
                sync_project(&self.client, id, &self.machine, &mut store, &request).await?;
            self.check_connection(state).await?;
            review_threads::publish_thread_changes(app, id, before, &mut store).await;

            if matches!(outcome, ProjectSync::Recovered) {
                review_threads::recover_anchor_cleanup(&mut store, id).await;
                review_threads::publish_thread_recovered(app, id);
            }

            // Rebuild visible summaries while retaining local-only sidecars.
            if matches!(request, SyncRequest::Recover) {
                hydrate_snapshot(store.catalog(), id, &project.path, sessions);
            }
        }

        store.commit(SaveTrigger::LocalEdit)?;
        Ok(store)
    }
}

/// Apply one project's local session projections and explicit deletions to the
/// in-memory catalog, reporting whether the durable catalog changed.
fn apply_local_projection(
    catalog: &mut Catalog,
    root: &Path,
    project_id: &str,
    local: &[&LocalChatSessionIndexEntry],
    request: &SyncRequest<'_>,
) -> Mutation {
    let mut changed = Mutation::Unchanged;

    // Queue explicit edits and previously unseen legacy sessions.
    for session in local {
        let id = key(project_id, &session.id);
        let chat = EntityKey::chat(&session.id);
        if catalog.other_chat_owner(project_id, &chat).is_some() {
            continue;
        }

        let inventory = migration::inventory_annotations(root, &session.id)
            .unwrap_or_else(|_| migration::AnnotationInventory::unavailable());
        changed = changed.or(update(&mut catalog.annotations, id.clone(), inventory));
        let edited = match request {
            SyncRequest::Recover => false,
            SyncRequest::Edit { changed_ids, .. } => {
                changed_ids.is_none_or(|ids| ids.contains(&session.id))
            }
        };
        if edited || !catalog.sidecars.contains_key(&id) {
            changed = changed.or(update(
                &mut catalog.sidecars,
                id.clone(),
                migration::Sidecar::from_session(session),
            ));
        }

        let current = catalog.record(project_id, &chat);
        let absent = current.is_none();
        let import_payload = project_session(session, current);
        if delivery::parent_deleted(catalog, project_id, &chat, &import_payload) {
            if catalog.migration.pending.remove(&id).is_some() {
                changed = Mutation::Changed;
            }
            continue;
        }
        changed = changed.or(migration::queue(catalog, &id, import_payload.clone()));

        if edited || absent {
            changed = changed.or(enqueue(catalog, project_id, &session.id, import_payload));
            if absent && !edited {
                changed = changed.or(catalog
                    .upsert(project_id, &chat)
                    .set_origin(PendingOrigin::LegacyImport));
            }
        }
    }

    // Only explicit deletions create tombstones.
    if let SyncRequest::Edit { deleted_ids, .. } = request {
        for id in *deleted_ids {
            let Some(record) = catalog.chat(project_id, id) else {
                continue;
            };
            let mut payload = record.visible().clone();
            payload["deleted"] = json!(true);
            payload["status"] = json!("idle");
            changed = changed.or(enqueue(catalog, project_id, id, payload));
        }
    }

    changed
}

/// Network step of one project. Saves (`SyncRequest::Edit`) deliver only the
/// outbox, so write acknowledgements and unaffected projects never cause a
/// catalog scan. Full reads are reserved for recovery (`SyncRequest::Recover`)
/// and migration verification.
async fn sync_project(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    store: &mut DurableCatalog,
    request: &SyncRequest<'_>,
) -> Result<ProjectSync, CommandError> {
    let outcome = match request {
        SyncRequest::Edit { .. } => deliver(client, project, machine, store).await.map(|_| None),
        SyncRequest::Recover => exchange(client, project, machine, store).await.map(Some),
    };

    let Ok(recovery) = outcome else {
        store.catalog().offline(project);
        let _ = store.cleanup_index();
        store.reload()?;
        return Ok(ProjectSync::Offline);
    };

    let verified = match &recovery {
        None => store.cleanup_index(),
        Some(recovered) => {
            let snapshot = (recovered.delivered == 0).then_some(&recovered.snapshot);
            migration::finish(client, project, machine, store, snapshot).await
        }
    };
    if verified.is_err() {
        tracing::info!("chat_catalog_migration_pending");
        store.reload()?;
    }
    Ok(match recovery {
        Some(_) => ProjectSync::Recovered,
        None => ProjectSync::Delivered,
    })
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct CatalogChange {
    pub project_id: String,
    pub installation_id: String,
    pub chat_id: String,
    pub revision: u64,
    pub payload: Value,
}

/// Visible result of a merged CDC entry; `session` is `None` for a tombstone.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogEntryChanged {
    pub session_id: String,
    pub session: Option<LocalChatSessionIndexEntry>,
}

/// Durably merge a CDC entry into the account-scoped cache. Returns the
/// visible update to publish, or `None` when the entry is unrelated, already
/// applied (including own-write echoes) or leaves the visible projection
/// unchanged. Never reads the remote catalog.
pub(crate) async fn apply_change<R: tauri::Runtime>(
    state: &AppState,
    app: &tauri::AppHandle<R>,
    connection_id: &str,
    change: CatalogChange,
) -> Result<Option<CatalogEntryChanged>, CommandError> {
    let Some(access) = CatalogAccess::open(state).await? else {
        return Ok(None);
    };
    if access.client.connection_identity() != connection_id {
        return Ok(None);
    }
    let Some(project) = change_scope(
        &change,
        &access.machine,
        state.project_config.get_projects(),
    ) else {
        return Ok(None);
    };
    // Unknown credentials cannot resolve another account's catalog.
    let Ok(path) = access.path(false).await else {
        return Ok(None);
    };
    let mut store = DurableCatalog::load(path)?;
    let before = review_threads::thread_changes(store.catalog(), &project.project_id);
    let update = apply_chat_entry(&mut store, &project.project_id, &project.path, change)?;
    review_threads::publish_thread_changes(app, &project.project_id, before, &mut store).await;
    Ok(update)
}

/// The configured project an entry belongs to, if it targets this installation.
fn change_scope(
    change: &CatalogChange,
    machine: &str,
    projects: Vec<crate::project_config::SavedProject>,
) -> Option<crate::project_config::SavedProject> {
    if change.installation_id != machine {
        return None;
    }
    configured_project(projects, &change.project_id)
}

fn project_id_for_path(state: &AppState, project_path: &str) -> Result<String, CommandError> {
    state
        .project_config
        .get_projects()
        .into_iter()
        .find(|p| p.path == project_path)
        .map(|p| p.project_id)
        .ok_or_else(error)
}

fn configured_project(
    projects: Vec<crate::project_config::SavedProject>,
    project_id: &str,
) -> Option<crate::project_config::SavedProject> {
    projects.into_iter().find(|p| p.project_id == project_id)
}

fn apply_chat_entry(
    store: &mut DurableCatalog,
    project_id: &str,
    project_path: &str,
    change: CatalogChange,
) -> Result<Option<CatalogEntryChanged>, CommandError> {
    let id = key(project_id, &change.chat_id);
    let hidden = delivery::is_discussion(&change.payload)
        || store
            .catalog()
            .chat(project_id, &change.chat_id)
            .is_some_and(|record| delivery::is_discussion(record.visible()));
    if !apply_entry(
        store,
        project_id,
        Entry {
            id: EntityKey::chat(&change.chat_id),
            revision: change.revision,
            payload: change.payload,
        },
    )? || hidden
    {
        return Ok(None);
    }
    let record = store
        .catalog()
        .chat(project_id, &change.chat_id)
        .ok_or_else(error)?;
    let sidecar = store.catalog().sidecars.get(&id);
    let session = match hydrate_record(&change.chat_id, record, project_path, None, sidecar) {
        Hydrated::Deleted => None,
        Hydrated::Session(session) => Some(*session),
        Hydrated::Invalid => return Ok(None),
    };
    Ok(Some(CatalogEntryChanged {
        session_id: change.chat_id,
        session,
    }))
}

/// Merge a CDC row and report whether the visible payload changed.
fn apply_entry(
    store: &mut DurableCatalog,
    project: &str,
    entry: Entry,
) -> Result<bool, CommandError> {
    let id = entry.id.clone();
    let previous = store
        .catalog()
        .record(project, &id)
        .map(|record| record.visible().clone());
    if !store.observe(project, [entry]).is_changed() {
        return Ok(false);
    }
    store.commit(SaveTrigger::RealtimeCdc)?;

    let record = store.catalog().record(project, &id).ok_or_else(error)?;
    if previous.as_ref() == Some(record.visible()) {
        return Ok(false);
    }
    tracing::info!(
        entity_id = %id,
        kind = id.kind().field(),
        revision = record.remote.revision,
        "chat_catalog_cdc_applied"
    );
    Ok(true)
}

pub(crate) async fn save_pending(
    state: &AppState,
    app: &tauri::AppHandle,
    path: &Path,
    index: &mut crate::local_chat::session_index::LocalChatSessionIndex,
    input: crate::local_chat::session_index::SaveLocalChatSessionIndexInput,
) -> Result<bool, CommandError> {
    let previous = std::mem::replace(&mut index.sessions, input.sessions);
    let Some(access) = CatalogAccess::open(state).await? else {
        return Ok(false);
    };
    let edit = SyncRequest::Edit {
        deleted_ids: &input.deleted_ids,
        changed_ids: input.changed_ids.as_deref(),
    };
    let store = access.sync(state, app, &mut index.sessions, edit).await?;
    let scope = scope_identity(&access.root, &access.client, &access.machine, false).await?;
    let ownership = read_ownership(&access.root)?;
    let deleted = &input.deleted_ids;
    merge_sidecars(&mut index.sessions, previous, deleted, &ownership, &scope);
    index
        .sessions
        .retain(|session| !migration::can_retire(store.catalog(), session));
    index.write_pending(path)?;
    Ok(true)
}

fn merge_sidecars(
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
    previous: Vec<LocalChatSessionIndexEntry>,
    deleted: &[String],
    ownership: &BTreeMap<String, String>,
    scope: &str,
) {
    for old in previous {
        if sessions.iter().any(|s| s.id == old.id) {
            continue;
        }
        if ownership.get(&old.id).is_some_and(|owner| owner == scope) && deleted.contains(&old.id) {
            continue;
        }

        sessions.push(old);
    }
}

#[cfg(test)]
#[allow(unused_must_use)]
mod tests;
