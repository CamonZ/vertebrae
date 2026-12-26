//! Account-scoped catalog projection, review threads/anchors, and Sacrum revision reconciliation.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;
use uuid::Uuid;
use vertebrae_sacrum_client::GraphqlClient;

pub mod classifications;
pub mod delivery;
pub mod entity;
pub mod history;
pub mod migration;
pub mod projection;
pub mod reconciliation;
pub mod relocation;
pub mod review_anchors;
pub mod review_threads;
pub mod storage;
mod sync;
pub mod transport;
pub mod types;
#[cfg(test)]
mod write_properties;

pub use classifications::{load_classifications, ClassificationTarget};
pub use entity::*;
pub use history::{load_cached_local_chat_project_exclusions, load_local_chat_project_history};
pub use relocation::move_local_chat;
pub use review_anchors::{
    capture_review_anchor, check_review_anchor_worktree, follow_discussion_edit,
    map_review_selection, map_review_threads, read_review_anchor, ReviewLineRange,
};
pub use review_threads::{
    apply_review_thread_change, list_review_threads, put_review_thread, tombstone_review_thread,
    ReviewThread, ReviewThreadChange, ReviewThreadInput, ReviewThreadObservations,
    ReviewThreadOrigin, ReviewThreadPosition, ReviewThreadSide, ReviewThreadStatus,
    ReviewThreadUpdate,
};
pub use transport::{
    document_key, has_daemon_socket, register_socket_resolver, resolved_daemon_socket,
    transport_merge, transport_read, transport_write,
};
pub use types::*;

/// Host-supplied context bundling a live connection lock, projects, and optional data root.
pub struct CatalogContext<'a> {
    pub client: &'a tokio::sync::RwLock<Option<Arc<GraphqlClient>>>,
    pub projects: Vec<CatalogProject>,
    pub root: Option<PathBuf>,
}

impl<'a> CatalogContext<'a> {
    pub async fn load_classifications(
        &self,
        path: &str,
        id: &str,
    ) -> Result<(ClassificationTarget, Vec<Classification>), CommandError> {
        load_classifications(self, path, id).await
    }
    pub async fn export_diagnostic(&self) -> Result<String, CommandError> {
        export_local_chat_catalog_diagnostic(self).await
    }
    pub async fn load_history(
        &self,
        project_id: String,
        include_completed: bool,
    ) -> Result<LocalChatProjectHistory, CommandError> {
        load_local_chat_project_history(self, project_id, include_completed).await
    }
    pub async fn load_exclusions(&self, project_id: String) -> Result<Vec<String>, CommandError> {
        load_cached_local_chat_project_exclusions(self, project_id).await
    }
    pub async fn move_chat(
        &self,
        chat_id: String,
        source: String,
        dest: String,
        mutation: String,
    ) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
        move_local_chat(self, chat_id, source, dest, mutation).await
    }
    pub async fn list_threads(
        &self,
        project_id: String,
    ) -> Result<Vec<ReviewThread>, CommandError> {
        list_review_threads(self, project_id).await
    }
    pub async fn put_thread(
        &self,
        project_id: String,
        thread_id: Uuid,
        payload: ReviewThreadUpdate,
    ) -> Result<CatalogSideEffects, CommandError> {
        put_review_thread(self, project_id, thread_id, payload).await
    }
    pub async fn tombstone_thread(
        &self,
        project_id: String,
        thread_id: Uuid,
    ) -> Result<CatalogSideEffects, CommandError> {
        tombstone_review_thread(self, project_id, thread_id).await
    }
    pub async fn capture_anchor(
        &self,
        annotations: crate::annotations::LocalChatAnnotationStore,
        request: vertebrae_review_engine::review_threads::ReviewAnchorRequest,
    ) -> Result<
        (
            vertebrae_review_engine::review_threads::CapturedReviewAnchor,
            CatalogSideEffects,
        ),
        vertebrae_review_engine::review_threads::ReviewAnchorError,
    > {
        capture_review_anchor(self, annotations, request).await
    }
    pub async fn follow_edit(
        &self,
        annotations: crate::annotations::LocalChatAnnotationStore,
        request: vertebrae_review_engine::review_threads::DiscussionEditRequest,
    ) -> Result<
        (bool, CatalogSideEffects),
        vertebrae_review_engine::review_threads::ReviewAnchorError,
    > {
        follow_discussion_edit(self, annotations, request).await
    }
}

#[cfg(test)]
use history::HistoryQuery;
use projection::{hydrate_record, hydrate_snapshot, project_session, Hydrated};
#[cfg(test)]
use reconciliation::expected_diagnostic;
use reconciliation::write_expected_diagnostic;

static SERIAL: Mutex<()> = Mutex::const_new(());

#[derive(Debug, Clone)]
pub struct CommandError {
    pub message: String,
}

impl CommandError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CommandError {}

pub(crate) fn error() -> CommandError {
    CommandError {
        message: "Chat catalog synchronization unavailable; local changes are retained.".into(),
    }
}

pub(crate) fn key(project: &str, chat: &str) -> String {
    format!("{project}/{chat}")
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migration {
    #[serde(default)]
    pub pending: BTreeMap<String, Value>,
    #[serde(default)]
    pub verified: BTreeSet<String>,
    #[serde(default)]
    pub version: u32,
}

#[derive(Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct AnnotationInventory {
    pub local_only: usize,
    pub unsupported: usize,
    pub malformed: usize,
    #[serde(default)]
    pub unavailable: bool,
}

impl AnnotationInventory {
    pub fn unavailable() -> Self {
        Self {
            unavailable: true,
            ..Self::default()
        }
    }
}

/// Only the local portion of a session. Backend hydration supplies its summary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    pub project_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discussion: Option<LocalChatDiscussionBinding>,
    pub association: Option<Value>,
    pub gate: Option<crate::LocalChatGateBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steering_turn_ids: Option<BTreeMap<String, String>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    #[serde(default)]
    pub projects: BTreeMap<String, BTreeMap<EntityKey, Record>>,
    pub unmapped: Vec<String>,
    #[serde(default)]
    pub sidecars: BTreeMap<String, Sidecar>,
    #[serde(default)]
    pub migration: Migration,
    #[serde(default)]
    pub annotations: BTreeMap<String, AnnotationInventory>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchor_repositories: BTreeMap<String, BTreeMap<Uuid, PathBuf>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchor_checkouts: BTreeMap<String, BTreeMap<Uuid, String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub history_exclusions: BTreeMap<String, Vec<String>>,
}

impl Catalog {
    pub fn records(&self, project: &str) -> impl Iterator<Item = (&EntityKey, &Record)> {
        self.projects
            .get(project)
            .into_iter()
            .flat_map(|records| records.iter())
    }

    pub fn record(&self, project: &str, id: &EntityKey) -> Option<&Record> {
        self.projects.get(project)?.get(id)
    }

    pub fn record_mut(&mut self, project: &str, id: &EntityKey) -> Option<&mut Record> {
        self.projects.get_mut(project)?.get_mut(id)
    }

    pub fn upsert(&mut self, project: &str, id: &EntityKey) -> &mut Record {
        self.projects
            .entry(project.into())
            .or_default()
            .entry(id.clone())
            .or_default()
    }

    pub fn chat(&self, project: &str, id: &str) -> Option<&Record> {
        self.record(project, &EntityKey::chat(id))
    }

    pub fn set_unmapped(&mut self, unmapped: Vec<String>) -> Mutation {
        if self.unmapped == unmapped {
            return Mutation::Unchanged;
        }
        self.unmapped = unmapped;
        Mutation::Changed
    }

    pub fn set_history_exclusions(&mut self, project: &str, excluded_ids: Vec<String>) -> Mutation {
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

    pub fn offline(&self, project: &str) {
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

pub fn update<T: PartialEq>(map: &mut BTreeMap<String, T>, id: String, value: T) -> Mutation {
    if map.get(&id) == Some(&value) {
        return Mutation::Unchanged;
    }
    map.insert(id, value);
    Mutation::Changed
}

pub(crate) fn durable_write(path: &Path, bytes: &[u8]) -> Result<(), CommandError> {
    transport_write(path, bytes)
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

pub async fn lock_index(path: &Path) -> Result<fs::File, CommandError> {
    lock_file(path.parent().ok_or_else(error)?, ".chat-index.lock").await
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum SaveTrigger {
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

pub(crate) struct DurableCatalog {
    path: PathBuf,
    catalog: Catalog,
    pending: Mutation,
    #[cfg(test)]
    saves: Vec<(SaveTrigger, usize)>,
}

impl DurableCatalog {
    pub(crate) fn load(path: PathBuf) -> Result<Self, CommandError> {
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

    pub(crate) fn cleanup_index(&self) -> Result<(), CommandError> {
        migration::cleanup_index(self.path.parent().ok_or_else(error)?, &self.catalog)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub(crate) fn apply(&mut self, f: impl FnOnce(&mut Catalog) -> Mutation) -> Mutation {
        let mutation = f(&mut self.catalog);
        self.pending = self.pending.or(mutation);
        mutation
    }

    pub(crate) fn commit(&mut self, trigger: SaveTrigger) -> Result<bool, CommandError> {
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

    pub(crate) fn reload(&mut self) -> Result<(), CommandError> {
        let reloaded = Self::load(self.path.clone())?;
        self.catalog = reloaded.catalog;
        self.pending = Mutation::Unchanged;
        #[cfg(test)]
        self.saves.extend(reloaded.saves);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn take_saves(&mut self) -> Vec<(SaveTrigger, usize)> {
        std::mem::take(&mut self.saves)
    }

    pub(crate) fn observe(
        &mut self,
        project: &str,
        entries: impl IntoIterator<Item = Entry>,
    ) -> Mutation {
        self.apply(|catalog| {
            entries
                .into_iter()
                .fold(Mutation::Unchanged, |changed, entry| {
                    changed.or(merge(catalog, project, entry))
                })
        })
    }
}

#[cfg(test)]
use deliver_catalog as deliver;
#[cfg(test)]
fn save(path: &Path, state: &Catalog) -> Result<(), CommandError> {
    let bytes = storage::encode(state)?;
    durable_write(path, &bytes)
}

pub async fn export_local_chat_catalog_diagnostic(
    ctx: &CatalogContext<'_>,
) -> Result<String, CommandError> {
    let access = CatalogAccess::open(ctx).await?.ok_or_else(error)?;
    let path = access.path(false).await?;
    let store = DurableCatalog::load(path)?;
    let expected_path = write_expected_diagnostic(store.path(), store.catalog())?;
    Ok(expected_path.to_string_lossy().into_owned())
}

fn read_catalog_versioned(path: &Path) -> Result<(Catalog, bool), CommandError> {
    match transport_read(path)? {
        Some(bytes) => storage::decode_versioned(&bytes),
        None => Ok((Catalog::default(), false)),
    }
}

pub(crate) fn load(path: &Path) -> Result<Catalog, CommandError> {
    Ok(DurableCatalog::load(path.to_path_buf())?.catalog)
}

pub(crate) fn installation(root: &Path) -> Result<String, CommandError> {
    vertebrae_installer::installation_id_in(root).map_err(|_| error())
}

pub fn reset_inactive_activity(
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

#[cfg(unix)]
pub(crate) async fn deliver_over_uds(
    socket: &Path,
    project: &str,
    store: &mut DurableCatalog,
) -> Result<usize, CommandError> {
    use crate::{ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput};
    if !store
        .catalog
        .records(project)
        .any(|(_, record)| record.is_pending())
    {
        return Ok(0);
    }
    store.commit(SaveTrigger::DeliveryBatch)?;
    let key = store
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("chat-catalog-"))
        .ok_or_else(error)?
        .to_owned();
    let uds = crate::uds::UdsChatRuntimeClient::connect(socket)
        .await
        .map_err(|_| error())?;
    let result = uds
        .send_command(ChatRuntimeCommand::DeliverCatalog {
            key,
            project: project.into(),
        })
        .await;
    store.reload()?;
    match result {
        Ok(ChatRuntimeCommandOutput::String(count)) => count.parse().map_err(|_| error()),
        _ => Err(error()),
    }
}

pub(crate) async fn deliver_catalog(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    store: &mut DurableCatalog,
) -> Result<usize, CommandError> {
    #[cfg(unix)]
    if let Some(socket) = resolved_daemon_socket() {
        return deliver_over_uds(&socket, project, store).await;
    }

    let before = storage::encode(&store.catalog)?;
    let result = delivery::deliver_entries(client, project, machine, &mut store.catalog)
        .await
        .map_err(|_| error());
    if before != storage::encode(&store.catalog)? {
        store.pending = Mutation::Changed;
    }
    store.commit(SaveTrigger::DeliveryBatch)?;
    result
}

pub(crate) async fn exchange(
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
    let delivered = deliver_catalog(client, project, machine, store).await?;
    Ok(Recovery {
        snapshot,
        delivered,
    })
}

pub(crate) struct Recovery {
    snapshot: BTreeMap<EntityKey, Entry>,
    delivered: usize,
}

fn default_root(root_override: Option<PathBuf>) -> Result<PathBuf, CommandError> {
    let root = match root_override {
        Some(dir) => dir,
        None => vertebrae_installer::data_dir().map_err(|_| error())?,
    };
    fs::create_dir_all(&root).map_err(|_| error())?;
    Ok(root)
}

fn state_path(root: &Path, scope: &str) -> PathBuf {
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

pub(crate) struct CatalogAccess {
    _serial: tokio::sync::MutexGuard<'static, ()>,
    _disk: fs::File,
    root: PathBuf,
    client: Arc<GraphqlClient>,
    machine: String,
}

impl CatalogAccess {
    pub(crate) async fn open(ctx: &CatalogContext<'_>) -> Result<Option<Self>, CommandError> {
        let _serial = SERIAL.lock().await;
        let Some(client) = ctx.client.read().await.clone() else {
            return Ok(None);
        };
        let root = default_root(ctx.root.clone())?;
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

    pub(crate) async fn check_connection(
        &self,
        live: &tokio::sync::RwLock<Option<Arc<GraphqlClient>>>,
    ) -> Result<(), CommandError> {
        let current = live.read().await;
        current
            .as_ref()
            .filter(|client| client.connection_identity() == self.client.connection_identity())
            .map(|_| ())
            .ok_or_else(error)
    }

    pub(crate) async fn path(&self, online: bool) -> Result<PathBuf, CommandError> {
        let scope = scope_identity(&self.root, &self.client, &self.machine, online).await?;
        Ok(state_path(&self.root, &scope))
    }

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

    async fn sync(
        &self,
        ctx: &CatalogContext<'_>,
        sessions: &mut Vec<LocalChatSessionIndexEntry>,
        request: SyncRequest<'_>,
    ) -> Result<(DurableCatalog, CatalogSideEffects), CommandError> {
        let projects = &ctx.projects;
        let mut store = self.claim_sessions(sessions).await?;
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
        let mut effects = CatalogSideEffects::default();

        for project in projects {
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
            self.check_connection(ctx.client).await?;
            review_threads::collect_thread_changes(id, before, &mut store, &mut effects).await;

            if matches!(outcome, ProjectSync::Recovered) {
                review_threads::recover_anchor_cleanup(&mut store, id).await;
                effects.recovered_projects.push(id.clone());
            }

            if matches!(request, SyncRequest::Recover) {
                hydrate_snapshot(store.catalog(), id, &project.path, sessions);
            }
        }

        store.commit(SaveTrigger::LocalEdit)?;
        Ok((store, effects))
    }
}

pub async fn hydrate_cached(
    ctx: &CatalogContext<'_>,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
) -> Result<(), CommandError> {
    let Some(access) = CatalogAccess::open(ctx).await? else {
        return Ok(());
    };
    let ownership = read_ownership(&access.root)?;
    let Ok(scope) = scope_identity(&access.root, &access.client, &access.machine, true).await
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
    for project in &ctx.projects {
        hydrate_snapshot(&catalog, &project.project_id, &project.path, sessions);
    }
    Ok(())
}

fn read_ownership(root: &Path) -> Result<BTreeMap<String, String>, CommandError> {
    read_mapping(&root.join("chat-catalog-ownership.json"))
}

fn read_mapping(path: &Path) -> Result<BTreeMap<String, String>, CommandError> {
    match transport_read(path)? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| error()),
        None => Ok(BTreeMap::new()),
    }
}

async fn deliver_or_log(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    store: &mut DurableCatalog,
) {
    if deliver_catalog(client, project, machine, store)
        .await
        .is_err()
    {
        store.catalog().offline(project);
    }
}

enum ProjectSync {
    Delivered,
    Recovered,
    Offline,
}

pub async fn synchronize(
    ctx: &CatalogContext<'_>,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
    request: SyncRequest<'_>,
) -> Result<CatalogSideEffects, CommandError> {
    let Some(access) = CatalogAccess::open(ctx).await? else {
        return Ok(CatalogSideEffects::default());
    };
    let (_, effects) = access.sync(ctx, sessions, request).await?;
    Ok(effects)
}

fn apply_local_projection(
    catalog: &mut Catalog,
    root: &Path,
    project_id: &str,
    local: &[&LocalChatSessionIndexEntry],
    request: &SyncRequest<'_>,
) -> Mutation {
    let mut changed = Mutation::Unchanged;

    for session in local {
        let id = key(project_id, &session.id);
        let chat = EntityKey::chat(&session.id);
        if catalog.other_chat_owner(project_id, &chat).is_some() {
            continue;
        }

        let inventory = migration::inventory_annotations(root, &session.id)
            .unwrap_or_else(|_| AnnotationInventory::unavailable());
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
                migration::from_session(session),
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

async fn sync_project(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    store: &mut DurableCatalog,
    request: &SyncRequest<'_>,
) -> Result<ProjectSync, CommandError> {
    let outcome = match request {
        SyncRequest::Edit { .. } => deliver_catalog(client, project, machine, store)
            .await
            .map(|_| None),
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

pub async fn apply_change(
    ctx: &CatalogContext<'_>,
    connection_id: &str,
    change: CatalogChange,
) -> Result<(Option<CatalogEntryChanged>, CatalogSideEffects), CommandError> {
    let Some(access) = CatalogAccess::open(ctx).await? else {
        return Ok((None, CatalogSideEffects::default()));
    };
    if access.client.connection_identity() != connection_id {
        return Ok((None, CatalogSideEffects::default()));
    }
    let Some(project) = change_scope(&change, &access.machine, ctx.projects.clone()) else {
        return Ok((None, CatalogSideEffects::default()));
    };
    let Ok(path) = access.path(false).await else {
        return Ok((None, CatalogSideEffects::default()));
    };
    let mut store = DurableCatalog::load(path)?;
    let before = review_threads::thread_changes(store.catalog(), &project.project_id);
    let update = apply_chat_entry(&mut store, &project.project_id, &project.path, change)?;
    let mut effects = CatalogSideEffects::default();
    review_threads::collect_thread_changes(&project.project_id, before, &mut store, &mut effects)
        .await;
    Ok((update, effects))
}

fn change_scope(
    change: &CatalogChange,
    machine: &str,
    projects: Vec<CatalogProject>,
) -> Option<CatalogProject> {
    if change.installation_id != machine {
        return None;
    }
    configured_project(projects, &change.project_id)
}

pub(crate) fn project_id_for_path(
    projects: &[CatalogProject],
    project_path: &str,
) -> Result<String, CommandError> {
    projects
        .iter()
        .find(|p| p.path == project_path)
        .map(|p| p.project_id.clone())
        .ok_or_else(error)
}

pub(crate) fn configured_project(
    projects: Vec<CatalogProject>,
    project_id: &str,
) -> Option<CatalogProject> {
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

pub(crate) fn apply_entry(
    store: &mut DurableCatalog,
    project: &str,
    entry: Entry,
) -> Result<bool, CommandError> {
    let id = entry.id.clone();
    let previous = store
        .catalog()
        .record(project, &id)
        .map(|record| record.visible().clone());
    if has_daemon_socket() {
        store.commit(SaveTrigger::RealtimeCdc)?;
        if !transport_merge(store.path(), project, entry)? {
            return Ok(false);
        }
        store.reload()?;
    } else {
        if !store.observe(project, [entry]).is_changed() {
            return Ok(false);
        }
        store.commit(SaveTrigger::RealtimeCdc)?;
    }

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

pub async fn save_pending(
    ctx: &CatalogContext<'_>,
    path: &Path,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
    unsupported: &[Value],
    input: SaveLocalChatSessionIndexInput,
) -> Result<Option<CatalogSideEffects>, CommandError> {
    let previous = std::mem::take(sessions);
    *sessions = input.sessions;
    if input.changed_ids.is_some() {
        let supplied: BTreeSet<_> = sessions.iter().map(|row| row.id.clone()).collect();
        sessions.extend(
            previous
                .iter()
                .filter(|row| !supplied.contains(&row.id) && !input.deleted_ids.contains(&row.id))
                .cloned(),
        );
    }
    let Some(access) = CatalogAccess::open(ctx).await? else {
        return Ok(None);
    };
    let edit = SyncRequest::Edit {
        deleted_ids: &input.deleted_ids,
        changed_ids: input.changed_ids.as_deref(),
    };
    let (store, effects) = access.sync(ctx, sessions, edit).await?;
    let scope = scope_identity(&access.root, &access.client, &access.machine, false).await?;
    let ownership = read_ownership(&access.root)?;
    let deleted = &input.deleted_ids;
    merge_sidecars(sessions, previous, deleted, &ownership, &scope);
    sessions.retain(|session| !migration::can_retire(store.catalog(), session));
    if sessions.is_empty() && unsupported.is_empty() {
        remove_index(path)?;
    } else {
        let mut rows = sessions
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| error())?;
        rows.extend_from_slice(unsupported);
        IndexFile::Versioned {
            version: 1,
            sessions: rows,
        }
        .write(path)?;
    }
    Ok(Some(effects))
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
