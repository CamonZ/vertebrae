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

mod delivery;
mod entity;
mod migration;
mod reconciliation;
mod review_anchors;
mod review_threads;
mod storage;
#[cfg(test)]
mod write_properties;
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

    fn set_annotation(
        &mut self,
        id: String,
        inventory: migration::AnnotationInventory,
    ) -> Mutation {
        if self.annotations.get(&id) == Some(&inventory) {
            return Mutation::Unchanged;
        }
        self.annotations.insert(id, inventory);
        Mutation::Changed
    }

    fn set_sidecar(&mut self, id: String, sidecar: migration::Sidecar) -> Mutation {
        if self.sidecars.get(&id) == Some(&sidecar) {
            return Mutation::Unchanged;
        }
        self.sidecars.insert(id, sidecar);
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
        if self.history_exclusions.get(project) == Some(&excluded_ids) {
            return Mutation::Unchanged;
        }
        self.history_exclusions
            .insert(project.to_owned(), excluded_ids);
        Mutation::Changed
    }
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

pub(super) async fn lock_index(path: &Path) -> Result<fs::File, CommandError> {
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PersistState {
    Clean,
    Dirty,
}

/// Account-scoped catalog paired with its durable file path and dirty state.
/// Routine commits are no-ops while `Clean`, guaranteeing unchanged paths never
/// trigger disk replacements.
struct DurableCatalog {
    path: std::path::PathBuf,
    catalog: Catalog,
    state: PersistState,
    #[cfg(test)]
    saves: Vec<(SaveTrigger, usize)>,
}

impl DurableCatalog {
    fn load(path: std::path::PathBuf) -> Result<Self, CommandError> {
        let (catalog, upgraded) = read_catalog_versioned(&path)?;
        let mut store = Self {
            path,
            catalog,
            state: if upgraded {
                PersistState::Dirty
            } else {
                PersistState::Clean
            },
            #[cfg(test)]
            saves: Vec::new(),
        };
        if upgraded {
            // Checkpoint the migration before a caller can attempt network delivery.
            store.commit(SaveTrigger::SchemaUpgrade)?;
        }
        Ok(store)
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    fn apply(&mut self, f: impl FnOnce(&mut Catalog) -> Mutation) -> Mutation {
        let mutation = f(&mut self.catalog);
        if mutation.is_changed() {
            self.state = PersistState::Dirty;
        }
        mutation
    }

    fn commit(&mut self, trigger: SaveTrigger) -> Result<bool, CommandError> {
        if self.state == PersistState::Clean {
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
        self.state = PersistState::Clean;
        Ok(true)
    }

    fn reload(&mut self) -> Result<(), CommandError> {
        let reloaded = Self::load(self.path.clone())?;
        self.catalog = reloaded.catalog;
        self.state = PersistState::Clean;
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

/// A chat's linked PR as the GUI saves it on the association
/// (`stores/prLinks.ts`). Sacrum keeps its `host`, `owner`, `repo` and
/// `number` as `pr_<field>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkedPrRecord {
    host: String,
    owner: String,
    repo: String,
    number: u64,
    title: String,
    state: Option<String>,
    url: String,
}

/// The association's `pullRequest`: pinned to a worktree branch, or to none
/// for a chat synced from another machine. `pr: None` is an unlink.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrLinkRecord {
    worktree_path: Option<String>,
    branch: Option<String>,
    pr: Option<LinkedPrRecord>,
    changed_at: Option<String>,
}

fn text_field<'a>(association: &'a Value, field: &str) -> Option<&'a str> {
    association.get(field).and_then(Value::as_str)
}

fn pr_branch(association: &Value) -> Option<&str> {
    text_field(association, "prBranch").or_else(|| text_field(association, "branch"))
}

/// The PR linked where the association is now: the same worktree and
/// branch, or no worktree for both. A link saved for elsewhere, an unlink or
/// a malformed record links nothing.
fn linked_pr(association: &Value) -> Option<LinkedPrRecord> {
    let link: PrLinkRecord =
        serde_json::from_value(association.get("pullRequest")?.clone()).ok()?;
    let here = link.worktree_path.as_deref() == text_field(association, "worktreePath")
        && link.branch.as_deref() == pr_branch(association);
    link.pr.filter(|pr| here && pr.number > 0)
}

/// The PR Sacrum holds for a chat, if every field is well-formed.
fn remote_pr(metadata: &Value) -> Option<(String, String, String, u64)> {
    let text = |key: &str| {
        metadata
            .get(format!("pr_{key}"))?
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let number = metadata.get("pr_number")?.as_u64().filter(|n| *n > 0)?;
    Some((text("host")?, text("owner")?, text("repo")?, number))
}

/// Sacrum's PR for the chat, pinned to where the association is (no
/// worktree for a chat from another machine). The local link stands while
/// it names the same PR (it carries what was last read from GitHub);
/// otherwise Sacrum's replaces it. Without one, a local link is dropped but a
/// local unlink stays, since Sacrum does not keep unlinks.
#[expect(
    clippy::expect_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn hydrate_pr_link(association: &mut Value, metadata: &Value) {
    let local = linked_pr(association);
    match remote_pr(metadata) {
        Some((host, owner, repo, number)) => {
            let same = local.as_ref().is_some_and(|pr| {
                pr.host == host
                    && pr.owner.eq_ignore_ascii_case(&owner)
                    && pr.repo.eq_ignore_ascii_case(&repo)
                    && pr.number == number
            });
            if same {
                return;
            }
            let link = PrLinkRecord {
                worktree_path: text_field(association, "worktreePath").map(str::to_owned),
                branch: pr_branch(association).map(str::to_owned),
                pr: Some(LinkedPrRecord {
                    url: format!("https://{host}/{owner}/{repo}/pull/{number}"),
                    host,
                    owner,
                    repo,
                    number,
                    title: String::new(),
                    state: None,
                }),
                changed_at: None,
            };
            association["pullRequest"] = serde_json::to_value(link).expect("PR link serialization");
        }
        None if local.is_some() => {
            if let Some(fields) = association.as_object_mut() {
                fields.remove("pullRequest");
            }
        }
        None => {}
    }
}

/// Keep this allowlist independent of the session struct's future fields.
#[expect(
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn projection(session: &LocalChatSessionIndexEntry) -> Value {
    let value = serde_json::to_value(session).expect("session serialization");
    let mut metadata = serde_json::Map::new();

    for field in [
        "label",
        "title",
        "titleStatus",
        "titleConfidence",
        "titleUserMessageCount",
        "harness",
        "providerId",
        "model",
        "selectedModelId",
        "selectedReasoningEffort",
        "selectedSpeedTier",
        "selectedPersonality",
        "createdAt",
        "updatedAt",
        "providerResumeId",
        "providerParentResumeId",
        "threadTotalTokens",
        "messageCount",
        "hasUserMessage",
        "lifecycle",
        "status",
        "permissionMode",
    ] {
        if let Some(v) = value.get(field) {
            metadata.insert(field.into(), v.clone());
        }
    }

    let discussion = session.discussion_binding.as_ref();
    let association = session
        .association
        .as_ref()
        .filter(|_| discussion.is_none())
        .unwrap_or(&Value::Null);
    if let Some(level) = association.get("entityLevel") {
        metadata.insert("entityLevel".into(), level.clone());
    }
    if let Some(pr) = linked_pr(association) {
        metadata.insert("pr_host".into(), json!(pr.host));
        metadata.insert("pr_owner".into(), json!(pr.owner));
        metadata.insert("pr_repo".into(), json!(pr.repo));
        metadata.insert("pr_number".into(), json!(pr.number));
    }

    if discussion.is_some() {
        metadata.insert("kind".into(), json!("discussion"));
    }
    json!({
        "status": session.activity_status,
        "metadata": metadata,
        "task_id": association.get("ticketId"),
        "parent_chat_id": discussion
            .map(|binding| &binding.parent_chat_id)
            .or(session.parent_chat_id.as_ref()),
        "review_thread_id": discussion.map(|binding| binding.review_thread_id),
        "gate_execution_id": session.gate.as_ref().map(|g| &g.execution_id),
        "gate_task_run_id": session.gate.as_ref().map(|g| &g.task_run_id),
        "classifications": [],
        "deleted": false
    })
}

/// A persisted report cannot restore a process that no longer exists.
pub(super) fn reset_inactive_activity(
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
    let _ = store.apply(|catalog| {
        let mut changed = Mutation::Unchanged;
        for entry in threads.into_values() {
            changed = changed.or(merge(catalog, project, entry));
        }
        for entry in snapshot.values() {
            changed = changed.or(merge(catalog, project, entry.clone()));
        }
        changed.or(storage::retry_rejections(catalog, project))
    });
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
    let mut aliases: BTreeMap<String, String> = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| error())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(_) => return Err(error()),
    };

    // Known authenticated credentials resolve offline without a network round
    // trip. This also lets pending edits reach disk before reconnect attempts.
    if let Some(scope) = aliases.get(client.connection_identity()) {
        return Ok(scope.clone());
    }

    if online {
        let response = client
            .execute::<Value>(
                "mutation RegisterChatInstallation($id:Uuid4!){registerChatInstallation(installationId:$id){id userId}}",
                json!({"id": machine}),
                "registerChatInstallation",
            )
            .await;
        if let Ok(response) = response {
            let user = response["userId"].as_str().ok_or_else(error)?;
            let scope = format!(
                "{:x}",
                Sha256::digest(format!("{}/{user}", client.backend_identity()).as_bytes())
            );
            aliases.insert(client.connection_identity().into(), scope.clone());
            durable_write(&path, &serde_json::to_vec(&aliases).map_err(|_| error())?)?;
            return Ok(scope);
        }
    }

    // Unknown credentials never inherit another account's local catalog.
    aliases
        .get(client.connection_identity())
        .cloned()
        .ok_or_else(error)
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
pub(super) async fn hydrate_cached(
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
    match fs::read(root.join("chat-catalog-ownership.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| error()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(_) => Err(error()),
    }
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalChatProjectHistory {
    sessions: Vec<LocalChatSessionIndexEntry>,
    excluded_ids: Vec<String>,
}

/// Read one project's history without reconciling missing rows as deletions.
/// `include_completed: false` hides chats linked to completed tasks.
#[tauri::command]
#[specta::specta]
pub async fn load_local_chat_project_history(
    state: tauri::State<'_, AppState>,
    project_id: String,
    include_completed: bool,
) -> Result<LocalChatProjectHistory, CommandError> {
    let project =
        configured_project(state.project_config.get_projects(), &project_id).ok_or_else(error)?;
    let Some(access) = CatalogAccess::open(&state).await? else {
        return Ok(LocalChatProjectHistory {
            sessions: vec![],
            excluded_ids: vec![],
        });
    };
    let path = access.path(true).await?;
    let client = access.client.clone();
    let machine = access.machine.clone();
    let mut store = DurableCatalog::load(path.clone())?;
    // A project revisited after an offline write should retry its outbox.
    // Delivery is mutation-only and its failures leave the intents on disk.
    deliver_or_log(&client, &project_id, &machine, &mut store).await;
    let known = store
        .catalog()
        .records(&project_id)
        .map(|(id, _)| id.clone())
        .collect();
    drop(access);

    let snapshot = entity::fetch_pages(
        &client,
        &project_id,
        &machine,
        EntityKind::Chat,
        include_completed,
    )
    .await?;

    // Let writes and CDC proceed during pagination, then merge against the
    // latest durable revision. An omission says nothing about a new local row.
    let access = CatalogAccess::open(&state).await?.ok_or_else(error)?;
    if access.client.connection_identity() != client.connection_identity() {
        return Err(error());
    }
    let mut store = DurableCatalog::load(path)?;
    let result = apply_history_merge(
        &mut store,
        &project_id,
        &project.path,
        include_completed,
        snapshot,
        &known,
    )?;
    Ok(result)
}

/// Chats the last active-only history read hid, read from disk without
/// contacting Sacrum. Empty until the project's first history read.
#[tauri::command]
#[specta::specta]
pub async fn load_cached_local_chat_project_exclusions(
    state: tauri::State<'_, AppState>,
    project_id: String,
) -> Result<Vec<String>, CommandError> {
    let Some(access) = CatalogAccess::open(&state).await? else {
        return Ok(vec![]);
    };
    let Ok(path) = access.path(false).await else {
        return Ok(vec![]);
    };
    Ok(load(&path)?
        .history_exclusions
        .remove(&project_id)
        .unwrap_or_default())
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
        tracing::info!(
            pending = store
                .catalog()
                .records(project)
                .filter(|(_, record)| record.is_pending())
                .count(),
            "chat_catalog_offline"
        );
    }
}

#[expect(
    clippy::expect_used,
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn apply_history_merge(
    store: &mut DurableCatalog,
    project_id: &str,
    project_path: &str,
    include_completed: bool,
    snapshot: BTreeMap<EntityKey, Entry>,
    known: &BTreeSet<EntityKey>,
) -> Result<LocalChatProjectHistory, CommandError> {
    let mut result = None;
    let _ = store.apply(|catalog| {
        let (history, mut changed) =
            merge_history_entries(catalog, project_id, project_path, snapshot, known);
        if !include_completed {
            changed = changed
                .or(catalog.set_history_exclusions(project_id, history.excluded_ids.clone()));
        }
        result = Some(history);
        changed
    });
    store.commit(SaveTrigger::HistoryMerge)?;
    Ok(result.expect("history merged"))
}

#[cfg(test)]
fn merge_history(
    catalog: &mut Catalog,
    project: &str,
    project_path: &str,
    snapshot: BTreeMap<EntityKey, Entry>,
    known: &BTreeSet<EntityKey>,
) -> LocalChatProjectHistory {
    merge_history_entries(catalog, project, project_path, snapshot, known).0
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn merge_history_entries(
    catalog: &mut Catalog,
    project: &str,
    project_path: &str,
    snapshot: BTreeMap<EntityKey, Entry>,
    known: &BTreeSet<EntityKey>,
) -> (LocalChatProjectHistory, Mutation) {
    let present: BTreeSet<_> = snapshot.keys().cloned().collect();
    let mut changed = Mutation::Unchanged;
    for entry in snapshot.into_values() {
        changed = changed.or(merge(catalog, project, entry));
    }
    let mut sessions = Vec::new();
    hydrate_snapshot(catalog, project, project_path, &mut sessions);
    let eligible: BTreeSet<_> = sessions
        .iter()
        .filter(|session| {
            let id = EntityKey::chat(&session.id);
            present.contains(&id)
                || !known.contains(&id)
                || catalog
                    .record(project, &id)
                    .is_some_and(|record| record.remote.revision == 0)
        })
        .map(|session| session.id.clone())
        .collect();

    let mut excluded_ids: Vec<_> = catalog
        .records(project)
        .filter_map(|(id, record)| match id {
            EntityKey::Chat(chat) if record.tombstoned() => Some(chat.0.clone()),
            _ => None,
        })
        .collect();
    sessions.retain(|session| {
        let visible = eligible.contains(&session.id)
            && session
                .discussion_binding
                .as_ref()
                .is_none_or(|discussion| eligible.contains(&discussion.parent_chat_id));
        if !visible {
            excluded_ids.push(session.id.clone());
        }
        visible
    });
    (
        LocalChatProjectHistory {
            sessions,
            excluded_ids,
        },
        changed,
    )
}

pub(super) enum SyncRequest<'a> {
    Recover,
    Edit {
        deleted_ids: &'a [String],
        changed_ids: Option<&'a [String]>,
    },
}

enum ProjectSync {
    Delivered { migration_pending: bool },
    Recovered { migration_pending: bool },
    Offline,
}

impl ProjectSync {
    fn recovered(&self) -> bool {
        matches!(self, Self::Recovered { .. })
    }

    fn needs_reload(&self) -> bool {
        matches!(
            self,
            Self::Offline
                | Self::Delivered {
                    migration_pending: true
                }
                | Self::Recovered {
                    migration_pending: true
                }
        )
    }
}

/// Persist pending changes before attempting network IO. A failed exchange is
/// recoverable on the next save/load and never discards the local snapshot.
#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) async fn synchronize(
    state: &AppState,
    app: &tauri::AppHandle,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
    request: SyncRequest<'_>,
) -> Result<(), CommandError> {
    let Some(access) = CatalogAccess::open(state).await? else {
        return Ok(());
    };
    let CatalogAccess {
        client,
        machine,
        root,
        ..
    } = &access;
    let identity = scope_identity(root, client, machine, true).await?;
    let mut store = DurableCatalog::load(state_path(root, &identity))?;

    // Claim legacy sessions only within the authenticated owner scope.
    let ownership_path = root.join("chat-catalog-ownership.json");
    let mut ownership = read_ownership(root)?;

    sessions.retain(|s| ownership.get(&s.id).is_none_or(|owner| owner == &identity));
    let mut ownership_changed = false;
    for session in sessions.iter() {
        ownership.entry(session.id.clone()).or_insert_with(|| {
            ownership_changed = true;
            identity.clone()
        });
    }

    if ownership_changed {
        durable_write(
            &ownership_path,
            &serde_json::to_vec(&ownership).map_err(|_| error())?,
        )?;
    }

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
        let before = review_threads::thread_changes(store.catalog(), &project.project_id);
        let local: Vec<_> = sessions
            .iter()
            .filter(|s| s.project_path.as_deref() == Some(project.path.as_str()))
            .collect();

        let _ = store.apply(|catalog| {
            apply_local_projection(catalog, root, &project.project_id, &local, &request)
        });
        store.commit(SaveTrigger::LocalEdit)?;

        let outcome = sync_project(
            client,
            &project.project_id,
            machine,
            &mut store,
            root,
            &request,
        )
        .await;

        if state
            .sacrum_client
            .read()
            .await
            .as_ref()
            .map(|current| current.connection_identity())
            != Some(client.connection_identity())
        {
            return Err(error());
        }

        if outcome.needs_reload() {
            store.reload()?;
        }
        review_threads::publish_thread_changes(app, &project.project_id, before, &mut store).await;

        if outcome.recovered() {
            review_threads::recover_anchor_cleanup(&mut store, &project.project_id).await;
            review_threads::publish_thread_recovered(app, &project.project_id);
        }

        // Rebuild visible summaries while retaining local-only sidecars.
        if matches!(request, SyncRequest::Recover) {
            hydrate_snapshot(
                store.catalog(),
                &project.project_id,
                &project.path,
                sessions,
            );
        }
    }

    store.commit(SaveTrigger::LocalEdit)?;
    Ok(())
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
        let inventory = migration::inventory_annotations(root, &session.id)
            .unwrap_or_else(|_| migration::AnnotationInventory::unavailable());
        changed = changed.or(catalog.set_annotation(id.clone(), inventory));
        let edited = match request {
            SyncRequest::Recover => false,
            SyncRequest::Edit { changed_ids, .. } => {
                changed_ids.is_none_or(|ids| ids.contains(&session.id))
            }
        };
        if edited || !catalog.sidecars.contains_key(&id) {
            changed = changed
                .or(catalog.set_sidecar(id.clone(), migration::Sidecar::from_session(session)));
        }

        let mut import_payload = projection(session);
        if let Some(record) = catalog.record(project_id, &chat) {
            import_payload["classifications"] = record.visible()["classifications"].clone();
        }

        if delivery::parent_deleted(catalog, project_id, &chat, &import_payload) {
            if catalog.migration.pending.remove(&id).is_some() {
                changed = Mutation::Changed;
            }
            continue;
        }
        changed = changed.or(migration::queue(catalog, &id, import_payload.clone()));

        let absent = catalog.record(project_id, &chat).is_none();
        if edited || absent {
            changed = changed.or(enqueue(catalog, project_id, &session.id, import_payload));
            if absent {
                if let Some(record) = catalog.record_mut(project_id, &chat) {
                    let origin = if edited {
                        PendingOrigin::LocalEdit
                    } else {
                        PendingOrigin::LegacyImport
                    };
                    changed = changed.or(record.set_origin(origin));
                }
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
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
async fn sync_project(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    store: &mut DurableCatalog,
    root: &Path,
    request: &SyncRequest<'_>,
) -> ProjectSync {
    let outcome = match request {
        SyncRequest::Edit { .. } => deliver(client, project, machine, store).await.map(|_| None),
        SyncRequest::Recover => exchange(client, project, machine, store).await.map(Some),
    };

    let recovery = match outcome {
        Ok(recovery) => recovery,
        Err(_) => {
            tracing::info!(
                pending = store
                    .catalog()
                    .records(project)
                    .filter(|(_, record)| record.is_pending())
                    .count(),
                unmapped = store.catalog().unmapped.len(),
                "chat_catalog_offline"
            );
            let _ = migration::cleanup_index(root, store.catalog());
            return ProjectSync::Offline;
        }
    };

    let verified = match request {
        SyncRequest::Edit { .. } => migration::cleanup_index(root, store.catalog()),
        SyncRequest::Recover => {
            // A recovery snapshot taken before any write of this project is
            // already an independent, complete read and can verify imports.
            let snapshot = recovery
                .as_ref()
                .filter(|r| r.delivered == 0)
                .map(|r| &r.snapshot);
            migration::finish(client, project, machine, store, root, snapshot).await
        }
    };
    let migration_pending = verified.is_err();
    if migration_pending {
        tracing::info!("chat_catalog_migration_pending");
    }
    match recovery {
        Some(_) => ProjectSync::Recovered { migration_pending },
        None => ProjectSync::Delivered { migration_pending },
    }
}

fn hydrate_snapshot(
    catalog: &Catalog,
    project_id: &str,
    project_path: &str,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
) {
    for (id, record) in catalog.records(project_id) {
        let EntityKey::Chat(chat) = id else {
            continue;
        };
        let previous = sessions.iter().find(|s| s.id == chat.0).cloned();
        let scoped_id = key(project_id, &chat.0);
        match hydrate_record(
            catalog,
            &scoped_id,
            &chat.0,
            record,
            project_path,
            previous.as_ref(),
        ) {
            Hydrated::Deleted => sessions.retain(|s| s.id != chat.0),
            Hydrated::Session(session) => {
                sessions.retain(|s| s.id != chat.0);
                sessions.push(*session);
            }
            Hydrated::Invalid => {}
        }
    }
}

enum Hydrated {
    Deleted,
    Session(Box<LocalChatSessionIndexEntry>),
    Invalid,
}

/// Visible summary of one catalog record. Local-only association and gate
/// details come from the previous visible session or the durable sidecar.
#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::unwrap_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn hydrate_record(
    catalog: &Catalog,
    id: &str,
    chat_id: &str,
    record: &Record,
    project_path: &str,
    previous: Option<&LocalChatSessionIndexEntry>,
) -> Hydrated {
    let payload = record.visible();
    if payload["deleted"] == true {
        return Hydrated::Deleted;
    }

    let mut value = payload["metadata"].clone();
    value["activityStatus"] = payload
        .get("status")
        .cloned()
        .unwrap_or_else(|| json!("idle"));
    value["id"] = json!(chat_id);
    value["projectPath"] = json!(project_path);
    value["parentChatId"] = payload["parent_chat_id"].clone();
    let sidecar = catalog.sidecars.get(id);
    value["steeringTurnIds"] = json!(previous
        .and_then(|session| session.steering_turn_ids.as_ref())
        .or_else(|| sidecar.and_then(|sidecar| sidecar.steering_turn_ids.as_ref())));
    let discussion = delivery::is_discussion(payload);
    value["discussionBinding"] = if discussion {
        let worktree_path = previous
            .and_then(|session| session.discussion_binding.as_ref())
            .or_else(|| sidecar.and_then(|sidecar| sidecar.discussion.as_ref()))
            .and_then(|binding| binding.worktree_path.as_deref());
        json!({
            "worktreePath": worktree_path,
            "parentChatId": payload["parent_chat_id"],
            "reviewThreadId": payload["review_thread_id"],
        })
    } else {
        Value::Null
    };
    if discussion {
        value["association"] = Value::Null;
        value["gate"] = Value::Null;
    } else {
        value["gate"] = previous
            .and_then(|s| s.gate.as_ref())
            .or_else(|| sidecar.and_then(|s| s.gate.as_ref()))
            .map(|g| serde_json::to_value(g).unwrap())
            .unwrap_or(Value::Null);

        let mut association = previous
            .and_then(|s| s.association.clone())
            .or_else(|| sidecar.and_then(|s| s.association.clone()))
            .unwrap_or_else(|| {
                json!({
                    "ticketId": null,
                    "ticketTitle": null,
                    "worktreePath": null,
                    "branch": null,
                    "lastProcessedAt": null,
                    "processedAtCount": 0,
                    "awaitingWorktree": null,
                    "recentWorktrees": []
                })
            });
        association["ticketId"] = payload["task_id"].clone();
        // The association reader requires an explicit nullable title. Titles are
        // not stored in local sidecars and must not survive an entity rebind.
        association["ticketTitle"] = Value::Null;
        association["entityLevel"] = payload["metadata"]
            .get("entityLevel")
            .cloned()
            .filter(|v| v.is_string())
            .unwrap_or_else(|| json!("ticket"));
        hydrate_pr_link(&mut association, &payload["metadata"]);
        value["association"] = association;
    }

    match serde_json::from_value(value) {
        Ok(session) => Hydrated::Session(Box::new(session)),
        Err(_) => Hydrated::Invalid,
    }
}

/// Typed `chat_catalog_*` CDC entry broadcast on a project channel.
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

fn configured_project(
    projects: Vec<crate::project_config::SavedProject>,
    project_id: &str,
) -> Option<crate::project_config::SavedProject> {
    projects.into_iter().find(|p| p.project_id == project_id)
}

#[expect(
    clippy::expect_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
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
        .expect("merged chat");
    let session = match hydrate_record(
        store.catalog(),
        &id,
        &change.chat_id,
        record,
        project_path,
        None,
    ) {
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
#[expect(
    clippy::expect_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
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
    if !store
        .apply(|catalog| merge_entry(catalog, project, entry, MergeSource::Observed))
        .is_changed()
    {
        return Ok(false);
    }
    store.commit(SaveTrigger::RealtimeCdc)?;

    let record = store.catalog().record(project, &id).expect("merged record");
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

/// Return true when backend persistence handled the write. Do not recreate
/// already retired legacy rows on subsequent saves, including offline edits.
pub(super) async fn save_pending_legacy(
    state: &AppState,
    path: &Path,
    sessions: &[LocalChatSessionIndexEntry],
    unsupported: &[Value],
) -> Result<bool, CommandError> {
    let Some(access) = CatalogAccess::open(state).await? else {
        return Ok(false);
    };
    let catalog = load(&access.path(false).await?)?;
    let mut pending = sessions
        .iter()
        .filter(|session| !migration::can_retire(&catalog, session))
        .peekable();

    if pending.peek().is_none() && unsupported.is_empty() {
        match fs::remove_file(path) {
            Ok(()) => fs::File::open(&access.root)
                .and_then(|directory| directory.sync_all())
                .map_err(|_| error())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(error()),
        }
    } else {
        write_legacy_index(path, pending, unsupported)?;
    }
    Ok(true)
}

pub(super) fn write_legacy_index<'a>(
    path: &Path,
    sessions: impl IntoIterator<Item = &'a LocalChatSessionIndexEntry>,
    unsupported: &[Value],
) -> Result<(), CommandError> {
    let mut rows = sessions
        .into_iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| error())?;
    rows.extend_from_slice(unsupported);
    durable_write(
        path,
        &serde_json::to_vec(&json!({"version": 1, "sessions": rows})).map_err(|_| error())?,
    )
}

/// Preserve other-account local-only sidecars when replacing the selected
/// account's visible snapshot. Annotation sweeping must see the global union.
pub(super) async fn preserve_sidecars(
    state: &AppState,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
    previous: Vec<LocalChatSessionIndexEntry>,
    deleted: &[String],
) -> Result<(), CommandError> {
    let Some(access) = CatalogAccess::open(state).await? else {
        return Ok(());
    };
    let scope = scope_identity(&access.root, &access.client, &access.machine, false).await?;
    let ownership: BTreeMap<String, String> = serde_json::from_slice(
        &fs::read(access.root.join("chat-catalog-ownership.json")).map_err(|_| error())?,
    )
    .map_err(|_| error())?;
    merge_sidecars(sessions, previous, deleted, &ownership, &scope);
    Ok(())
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

fn project_id_for_path(state: &AppState, project_path: &str) -> Result<String, CommandError> {
    state
        .project_config
        .get_projects()
        .into_iter()
        .find(|p| p.path == project_path)
        .map(|p| p.project_id)
        .ok_or_else(error)
}

pub(super) async fn load_classifications(
    state: &AppState,
    project_path: &str,
    chat_id: &str,
) -> Result<Vec<super::tool_activity::Classification>, CommandError> {
    let project = project_id_for_path(state, project_path)?;
    let access = CatalogAccess::open(state).await?.ok_or_else(error)?;
    let catalog = load(&access.path(false).await?)?;
    let record = catalog.chat(&project, chat_id).ok_or_else(error)?;
    let payload = record.visible();
    if payload["deleted"] == true {
        return Err(error());
    }

    serde_json::from_value(payload["classifications"].clone()).map_err(|_| error())
}

#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) async fn store_classifications(
    state: &AppState,
    app: &tauri::AppHandle,
    project_path: &str,
    chat_id: &str,
    classifications: Vec<super::tool_activity::Classification>,
    expected_connection: &str,
) -> Result<(), CommandError> {
    let project = project_id_for_path(state, project_path)?;
    let access = CatalogAccess::open(state).await?.ok_or_else(error)?;
    if access.client.connection_identity() != expected_connection {
        return Err(error());
    }

    let mut store = DurableCatalog::load(access.path(false).await?)?;
    let record = store.catalog().chat(&project, chat_id).ok_or_else(error)?;
    let mut payload = record.visible().clone();
    if payload["deleted"] == true {
        return Err(error());
    }

    let mut all: Vec<super::tool_activity::Classification> =
        serde_json::from_value(payload["classifications"].clone()).map_err(|_| error())?;
    for entry in classifications {
        all.retain(|old| old.tool_id != entry.tool_id);
        all.push(entry);
    }
    if all.len() > 1024 {
        tracing::warn!(
            chat_id = chat_id,
            limit = 1024,
            "chat_classification_capacity"
        );
        return Err(error());
    }

    let before = review_threads::thread_changes(store.catalog(), &project);
    payload["classifications"] = serde_json::to_value(all).map_err(|_| error())?;
    if !store
        .apply(|catalog| enqueue(catalog, &project, chat_id, payload))
        .is_changed()
    {
        return Ok(());
    }
    store.commit(SaveTrigger::Classifications)?;
    let _ = deliver(&access.client, &project, &access.machine, &mut store).await;
    store.reload()?;
    review_threads::publish_thread_changes(app, &project, before, &mut store).await;
    Ok(())
}

#[cfg(test)]
#[allow(unused_must_use)]
mod tests {
    use super::entity::Remote;
    use super::*;
    use delivery::DELIVERY_ATTEMPTS;
    use hegel::{generators as gs, TestCase};
    use vertebrae_sacrum_client::SacrumConfig;
    use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

    pub(super) fn empty_thread_snapshot() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "data": {"reviewThreads": {"entries": [], "nextCursor": null}}
        }))
    }

    pub(super) fn payload(n: u8) -> Value {
        json!({
            "status": "idle",
            "metadata": {
                "label": format!("chat-{n}"),
                "harness": "claude",
                "titleUserMessageCount": 0,
                "createdAt": "2026-01-01T00:00:00Z",
                "updatedAt": "2026-01-01T00:00:00Z",
                "messageCount": 1,
                "lifecycle": "idle",
                "status": "open"
            },
            "task_id": null,
            "parent_chat_id": null,
            "gate_execution_id": null,
            "gate_task_run_id": null,
            "classifications": [],
            "deleted": false
        })
    }

    #[tokio::test]
    async fn token_rotation_preserves_owner_scope_but_another_account_never_inherits_it() {
        let server = MockServer::start().await;

        Mock::given(matchers::method("POST"))
            .respond_with(|request: &wiremock::Request| {
                let token = request
                    .headers
                    .get("authorization")
                    .unwrap()
                    .to_str()
                    .unwrap();
                let user = if token == "Bearer account-b" {
                    "owner-b"
                } else {
                    "owner-a"
                };
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "registerChatInstallation": {"id": "machine", "userId": user}
                    }
                }))
            })
            .mount(&server)
            .await;

        let client = |token: &str| {
            GraphqlClient::new(SacrumConfig {
                base_url: server.uri(),
                api_token: token.into(),
                project_id: "p".into(),
            })
        };
        let dir = tempfile::tempdir().unwrap();

        let original = scope_identity(dir.path(), &client("account-a-old"), "machine", true)
            .await
            .unwrap();

        assert_eq!(
            scope_identity(dir.path(), &client("account-a-new"), "machine", true)
                .await
                .unwrap(),
            original
        );

        assert_eq!(
            scope_identity(dir.path(), &client("account-a-new"), "machine", false)
                .await
                .unwrap(),
            original
        );

        let other = scope_identity(dir.path(), &client("account-b"), "machine", true)
            .await
            .unwrap();
        assert_ne!(other, original);
        let thread = Uuid::new_v4();
        let mut catalog = Catalog::default();
        let thread = EntityKey::Thread(ThreadId(thread));
        enqueue_entity(&mut catalog, "project", &thread, json!({"deleted": false}));
        save(&state_path(dir.path(), &original), &catalog).unwrap();
        assert!(load(&state_path(dir.path(), &other))
            .unwrap()
            .records("project")
            .next()
            .is_none());
        let rotated = scope_identity(dir.path(), &client("account-a-new"), "machine", false)
            .await
            .unwrap();
        assert!(load(&state_path(dir.path(), &rotated))
            .unwrap()
            .record("project", &thread)
            .is_some());

        assert!(
            scope_identity(dir.path(), &client("unknown-offline"), "machine", false)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    #[ignore = "requires an explicitly provisioned disposable Sacrum fixture"]
    async fn real_backend_catalog_roundtrip_restart_and_tombstone() {
        let env =
            |key: &str| std::env::var(key).expect("disposable chat test environment required");
        let project = env("VTB_CHAT_TEST_PROJECT_ID");

        let client = GraphqlClient::new(SacrumConfig {
            base_url: env("VTB_CHAT_TEST_URL"),
            api_token: env("VTB_CHAT_TEST_TOKEN"),
            project_id: project.clone(),
        });
        let dir = tempfile::tempdir().unwrap();
        let machine = installation(dir.path()).unwrap();
        scope_identity(dir.path(), &client, &machine, true)
            .await
            .unwrap();
        let chat = uuid::Uuid::new_v4().to_string();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        let mut data = payload(17);
        data["review_thread_id"] = Value::Null;
        data["classifications"] = json!([
            {
                "tool_id": "c".repeat(64),
                "input_hash": "a".repeat(64),
                "classifier_fingerprint": "b".repeat(64),
                "labels": []
            }
        ]);
        let rejected_chat = format!("0-{chat}");

        let mut invalid = data.clone();
        invalid["status"] = json!("unsupported");
        let _ = enqueue(&mut catalog, &project, &rejected_chat, invalid.clone());
        let _ = enqueue(&mut catalog, &project, &chat, data.clone());
        save(&path, &catalog).unwrap();
        let mut store = DurableCatalog::load(path.clone()).unwrap();

        exchange(&client, &project, &machine, &mut store)
            .await
            .unwrap();

        assert!(store
            .catalog()
            .chat(&project, &chat)
            .unwrap()
            .desired()
            .is_none());
        assert_eq!(
            store
                .catalog()
                .chat(&project, &chat)
                .unwrap()
                .remote
                .payload,
            data
        );

        let mut restarted = DurableCatalog::load(path.clone()).unwrap();
        assert_eq!(
            restarted
                .catalog()
                .chat(&project, &rejected_chat)
                .unwrap()
                .desired(),
            Some(&invalid)
        );
        assert_eq!(
            restarted
                .catalog()
                .chat(&project, &rejected_chat)
                .unwrap()
                .rejection_code(),
            Some(RejectionCode::InvalidPayload)
        );

        exchange(&client, &project, &machine, &mut restarted)
            .await
            .unwrap();
        assert_eq!(
            restarted
                .catalog()
                .chat(&project, &chat)
                .unwrap()
                .remote
                .payload,
            data
        );
        assert_eq!(
            restarted
                .catalog()
                .chat(&project, &chat)
                .unwrap()
                .remote
                .revision,
            1
        );

        data["deleted"] = json!(true);
        let _ = restarted.apply(|catalog| enqueue(catalog, &project, &chat, data));
        restarted.commit(SaveTrigger::LocalEdit).unwrap();

        exchange(&client, &project, &machine, &mut restarted)
            .await
            .unwrap();
        let _ = restarted.apply(|catalog| enqueue(catalog, &project, &chat, payload(22)));
        assert!(restarted
            .catalog()
            .chat(&project, &chat)
            .unwrap()
            .desired()
            .is_none());
        assert_eq!(
            restarted
                .catalog()
                .chat(&project, &chat)
                .unwrap()
                .remote
                .payload["deleted"],
            true
        );
        println!(
            "real_backend_catalog_roundtrip_restart_and_tombstone: accepted/reloaded/empty-labels/terminal-delete passed"
        );
    }

    #[test]
    fn replacing_visible_owner_snapshot_preserves_foreign_git_sidecars() {
        let entry = |id: &str| {
            let mut value = payload(1)["metadata"].clone();
            value["id"] = json!(id);
            value["association"] = json!({"worktreePath": "local-only"});
            serde_json::from_value::<LocalChatSessionIndexEntry>(value).unwrap()
        };
        let foreign = entry("foreign");
        let own = entry("own");
        let mut visible = vec![];
        let ownership = BTreeMap::from([
            ("foreign".into(), "other".into()),
            ("own".into(), "current".into()),
        ]);

        merge_sidecars(
            &mut visible,
            vec![foreign, own],
            &["foreign".into(), "own".into()],
            &ownership,
            "current",
        );

        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, "foreign");
        assert_eq!(
            visible[0].association.as_ref().unwrap()["worktreePath"],
            "local-only"
        );
    }

    #[test]
    fn repeated_legacy_import_prefers_already_acknowledged_server_record() {
        let mut catalog = Catalog::default();
        let _ = enqueue(&mut catalog, "project", "chat", payload(1));
        let _ = catalog
            .record_mut("project", &EntityKey::chat("chat"))
            .unwrap()
            .set_origin(PendingOrigin::LegacyImport);

        let mut canonical = payload(9);
        canonical["classifications"] = json!([{"labels": []}]);
        let _ = merge(
            &mut catalog,
            "project",
            Entry {
                id: EntityKey::chat("chat"),
                revision: 7,
                payload: canonical.clone(),
            },
        );

        assert!(catalog.chat("project", "chat").unwrap().desired().is_none());
        assert_eq!(
            catalog.chat("project", "chat").unwrap().remote.payload,
            canonical
        );
    }

    #[tokio::test]
    async fn first_chat_write_uses_the_new_client_installation_id_without_a_managed_backend() {
        let root = tempfile::tempdir().unwrap();
        assert!(!root.path().join("chat-installation-id").exists());
        let installation_id = installation(root.path()).unwrap();
        assert!(!uuid::Uuid::parse_str(&installation_id).unwrap().is_nil());

        let server = MockServer::start().await;
        let expected_id = installation_id.clone();
        Mock::given(matchers::method("POST"))
            .respond_with(move |request: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                let query = body["query"].as_str().unwrap();
                if query.contains("reviewThreads(") {
                    return empty_thread_snapshot();
                }

                let variables = &body["variables"];

                if query.contains("registerChatInstallation") {
                    assert_eq!(variables["id"], expected_id);
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "data": {"registerChatInstallation": {
                            "id": expected_id, "userId": "owner"
                        }}
                    }));
                }

                // Both the catalog read and chat write use the same generated
                // client identity, without provisioning any local backend stack.
                assert_eq!(variables["m"], expected_id);
                if query.contains("putChatCatalog") {
                    let payload: Value =
                        serde_json::from_str(variables["v"].as_str().unwrap()).unwrap();
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "data": {"putChatCatalog": {
                            "status": "accepted",
                            "entry": {"chatId": "chat", "revision": 1, "payload": payload}
                        }}
                    }));
                }
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": {"chatCatalog": {"entries": [], "nextCursor": null}}
                }))
            })
            .expect(4)
            .mount(&server)
            .await;
        let client = GraphqlClient::new(SacrumConfig {
            base_url: server.uri(),
            api_token: "fixture".into(),
            project_id: "project".into(),
        });
        scope_identity(root.path(), &client, &installation_id, true)
            .await
            .unwrap();
        let path = root.path().join("catalog.json");
        let mut store = DurableCatalog::load(path).unwrap();
        let _ = store.apply(|catalog| enqueue(catalog, "project", "chat", payload(1)));

        exchange(&client, "project", &installation_id, &mut store)
            .await
            .unwrap();

        assert!(store
            .catalog()
            .chat("project", "chat")
            .unwrap()
            .desired()
            .is_none());
        assert_eq!(installation(root.path()).unwrap(), installation_id);
        server.verify().await;
    }

    #[test]
    fn installation_is_stable_and_corrupt_identity_never_silently_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let id = installation(dir.path()).unwrap();
        assert_eq!(installation(dir.path()).unwrap(), id);

        fs::write(dir.path().join("chat-installation-id"), "broken").unwrap();
        assert!(installation(dir.path()).is_err());
    }

    #[test]
    fn activity_roundtrips_and_restart_clears_only_reports_without_live_runtimes() {
        let entry = |id: &str| {
            let mut value = payload(1)["metadata"].clone();
            value["id"] = json!(id);
            value["activityStatus"] = json!("working");
            serde_json::from_value::<LocalChatSessionIndexEntry>(value).unwrap()
        };
        let mut sessions = vec![entry("live"), entry("stale")];
        assert_eq!(projection(&sessions[0])["status"], "working");
        let live = std::collections::HashSet::from(["live".to_string()]);
        assert_eq!(reset_inactive_activity(&mut sessions, &live), vec!["stale"]);
        assert_eq!(projection(&sessions[0])["status"], "working");
        assert_eq!(projection(&sessions[1])["status"], "idle");
        assert!(reset_inactive_activity(&mut sessions, &live).is_empty());

        let reloaded: Vec<LocalChatSessionIndexEntry> =
            serde_json::from_slice(&serde_json::to_vec(&sessions).unwrap()).unwrap();
        assert_eq!(
            reloaded[0].activity_status,
            LocalChatActivityStatus::Working
        );
        assert_eq!(reloaded[1].activity_status, LocalChatActivityStatus::Idle);
    }

    fn pr(owner: &str, number: u64) -> Value {
        json!({
            "host": "github.com",
            "owner": owner,
            "repo": "demo-repo",
            "number": number,
            "title": "Fix retry budget",
            "state": "open",
            "url": format!("https://github.com/{owner}/demo-repo/pull/{number}"),
        })
    }

    /// Where a chat is: a worktree branch here, or (synced from another
    /// machine) no worktree.
    fn chat_at(tc: &TestCase) -> (Value, Value) {
        if tc.draw(gs::booleans()) {
            (json!("/work/demo"), json!("feature/retry"))
        } else {
            (Value::Null, Value::Null)
        }
    }

    /// No link, an unlink, a link where the chat is, one saved for another
    /// branch of the worktree, or one saved for no worktree.
    fn pr_association(kind: u8, (worktree, branch): &(Value, Value), local: &Value) -> Value {
        let mut association = json!({
            "ticketId": null,
            "worktreePath": worktree,
            "branch": branch,
        });
        let on = |worktree: &Value, branch: &Value, pr: Value| json!({"worktreePath": worktree, "branch": branch, "pr": pr, "changedAt": null});
        match kind {
            1 => association["pullRequest"] = on(worktree, branch, Value::Null),
            2 => association["pullRequest"] = on(worktree, branch, local.clone()),
            3 => {
                association["pullRequest"] =
                    on(&json!("/work/demo"), &json!("feature/old"), local.clone())
            }
            4 => association["pullRequest"] = on(&Value::Null, &Value::Null, local.clone()),
            _ => {}
        }
        association
    }

    /// Sacrum keeps exactly the PR linked where the chat is (a worktree
    /// branch, or no worktree for a chat from another machine), and hydrating
    /// its keys back keeps a local link naming the same PR (with what was
    /// last read from GitHub), takes Sacrum's otherwise, pinned to where the
    /// chat is, and keeps an unlink, which Sacrum does not hold.
    #[hegel::test]
    fn the_linked_pr_round_trips_through_sacrum_metadata(tc: TestCase) {
        let at = chat_at(&tc);
        let kind = tc.draw(gs::integers::<u8>().max_value(4));
        let local = pr(tc.draw(gs::sampled_from(&["example", "Example"][..])), 7);
        let mut association = pr_association(kind, &at, &local);
        if !at.0.is_null() && tc.draw(gs::booleans()) {
            association["prBranch"] = at.1.clone();
            association["branch"] = json!("pinned/recording-branch");
            association["prLinkHistory"] = json!([pr("example", 11)]);
        }
        let linked_here = kind == 2 || (kind == 4 && at.0.is_null());
        let mut session = payload(1)["metadata"].clone();
        session["id"] = json!("chat");
        session["association"] = association.clone();
        let session: LocalChatSessionIndexEntry = serde_json::from_value(session).unwrap();
        let projected = projection(&session)["metadata"].clone();
        let metadata: serde_json::Map<String, Value> = projected
            .as_object()
            .unwrap()
            .iter()
            .filter(|(key, _)| key.starts_with("pr_"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        assert_eq!(metadata.is_empty(), !linked_here, "{association}");
        if linked_here {
            assert_eq!(metadata["pr_owner"], local["owner"]);
            assert_eq!(metadata["pr_number"], 7);
        }

        // Sacrum: nothing, what was projected, or another PR.
        let remote = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => json!({}),
            1 => Value::Object(metadata),
            _ => {
                json!({"pr_host": "github.com", "pr_owner": "EXAMPLE", "pr_repo": "demo-repo", "pr_number": 9})
            }
        };
        tc.note(&format!("local {association}, remote {remote}"));
        let mut hydrated = association.clone();
        hydrate_pr_link(&mut hydrated, &remote);

        let expected = match remote_pr(&remote) {
            Some(_) if linked_here && remote["pr_number"] == 7 => {
                association["pullRequest"].clone()
            }
            Some((host, owner, repo, number)) => json!({
                "worktreePath": at.0,
                "branch": at.1,
                "pr": {
                    "host": host, "owner": owner, "repo": repo, "number": number,
                    "title": "", "state": null,
                    "url": format!("https://{host}/{owner}/{repo}/pull/{number}"),
                },
                "changedAt": null,
            }),
            None if linked_here => Value::Null,
            None => association["pullRequest"].clone(),
        };
        assert_eq!(hydrated["pullRequest"], expected);
        assert_eq!(hydrated["prLinkHistory"], association["prLinkHistory"]);
    }

    #[hegel::test]
    fn projection_drops_arbitrary_git_fields_and_bookkeeping(tc: TestCase) {
        let marker = format!("private-{}", tc.draw(gs::integers::<u64>()));
        let task_id = "00000000-0000-4000-8000-000000000001";
        let mut raw = payload(1)["metadata"].clone();
        raw["id"] = json!("identity");
        raw["projectPath"] = json!(marker);
        raw["messages"] = json!([marker]);
        raw["association"] = json!({
            "ticketId": task_id,
            "entityLevel": "task",
            "worktreePath": marker,
            "worktreeBranch": marker,
            "lastEventId": marker,
            "recentWorktrees": [
                marker
            ],
            "pendingCreation": marker
        });
        for field in ["patch", "files", "worktree", "input", "result"] {
            raw[field] = json!(marker);
        }

        let session: LocalChatSessionIndexEntry = serde_json::from_value(raw).unwrap();
        let wire = projection(&session);

        assert!(!wire.to_string().contains(&marker));
        assert_eq!(wire["task_id"], task_id);
        assert_eq!(wire["metadata"]["entityLevel"], "task");
        assert!(wire["metadata"].get("kind").is_none());
        assert!(wire["parent_chat_id"].is_null());
        assert!(wire["review_thread_id"].is_null());
        assert!(wire.get("entity_id").is_none());
        assert_eq!(wire["metadata"]["label"], "chat-1");
        assert_eq!(wire["classifications"], json!([]));
        assert!(wire.get("projectPath").is_none());
    }

    // The oracle stores only final user intent and a monotonic terminal-delete
    // bit. It has no revision/outbox implementation in common with the SUT.
    #[hegel::test]
    fn model_interleavings_preserve_latest_intent_and_terminal_deletion(tc: TestCase) {
        let mut state = Catalog::default();
        let mut expected: BTreeMap<(u8, u8), Option<u8>> = BTreeMap::new();
        let mut revision = 0;
        let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(80));

        for _ in 0..count {
            let project = tc.draw(gs::integers::<u8>().max_value(2));
            let chat = tc.draw(gs::integers::<u8>().max_value(3));
            let operation = tc.draw(gs::integers::<u8>().max_value(6));
            let value = tc.draw(gs::integers::<u8>());
            let p = project.to_string();
            let c = chat.to_string();
            let id = EntityKey::chat(&c);

            match operation {
                0..=2 => {
                    if expected.get(&(project, chat)) != Some(&None) {
                        expected.insert((project, chat), Some(value));
                    }
                    enqueue(&mut state, &p, &c, payload(value));
                }
                3 => {
                    // deletion, including offline/imported records
                    if let Some(expected) = expected.get_mut(&(project, chat)) {
                        *expected = None;
                        let record = state.record(&p, &id).unwrap();
                        let mut deleted = record.visible().clone();
                        deleted["deleted"] = json!(true);
                        let _ = enqueue(&mut state, &p, &c, deleted);
                    }
                }
                4 => {
                    // serialize/restart at any boundary
                    state = storage::decode(&storage::encode(&state).unwrap()).unwrap();
                }
                5 => {
                    // delivery and ack, then duplicated/reordered older event
                    if let Some(record) = state.record_mut(&p, &id) {
                        if let Some(desired) = record.desired().cloned() {
                            revision += 1;
                            record.clear_intent();
                            record.remote = Remote {
                                revision,
                                payload: desired,
                            };
                        }
                        let current = Entry {
                            id: id.clone(),
                            revision: record.remote.revision,
                            payload: record.remote.payload.clone(),
                        };
                        let _ = merge(&mut state, &p, current);
                        if revision > 0 {
                            let _ = merge(
                                &mut state,
                                &p,
                                Entry {
                                    id: EntityKey::chat(c),
                                    revision: 0,
                                    payload: payload(0),
                                },
                            );
                        }
                    }
                }
                _ => {
                    // remote delete racing a pending inference or manual correction
                    if state.record(&p, &id).is_some() {
                        revision += 1;
                        expected.insert((project, chat), None);
                        let mut deleted = payload(0);
                        deleted["deleted"] = json!(true);
                        let _ = merge(
                            &mut state,
                            &p,
                            Entry {
                                id: EntityKey::chat(c),
                                revision,
                                payload: deleted,
                            },
                        );
                    }
                }
            }

            for ((project, chat), intent) in &expected {
                let record = &state.chat(&project.to_string(), &chat.to_string()).unwrap();
                let actual = record.visible();
                match intent {
                    None => assert_eq!(actual["deleted"], true),
                    Some(n) => {
                        assert_eq!(actual["deleted"], false);
                        assert_eq!(actual["metadata"]["label"], format!("chat-{n}"));
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn catalog_snapshot_follows_every_cursor_without_user_pagination() {
        let server = MockServer::start().await;
        let cursors = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let observed = cursors.clone();

        Mock::given(matchers::method("POST"))
            .respond_with(move |request: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                if body["query"].as_str().unwrap().contains("reviewThreads(") {
                    return empty_thread_snapshot();
                }
                assert!(body["query"]
                    .as_str()
                    .unwrap()
                    .contains("includeCompleted:true"));
                assert_eq!(body["variables"]["p"], "project");
                assert_eq!(body["variables"]["m"], "machine");
                let cursor = body["variables"]["after"].clone();
                observed.lock().unwrap().push(cursor.clone());
                let (id, next) = match cursor.as_str() {
                    None => ("a", Some("a")),
                    Some("a") => ("b", Some("b")),
                    Some("b") => ("c", None),
                    _ => panic!("unexpected cursor"),
                };
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "chatCatalog": {
                            "entries": [{"chatId": id, "revision": 1, "payload": payload(1)}],
                            "nextCursor": next
                        }
                    }
                }))
            })
            .expect(4)
            .mount(&server)
            .await;

        let client = GraphqlClient::new(SacrumConfig {
            base_url: server.uri(),
            api_token: "fixture".into(),
            project_id: "project".into(),
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut store = DurableCatalog::load(path.clone()).unwrap();

        exchange(&client, "project", "machine", &mut store)
            .await
            .unwrap();

        assert_eq!(
            *cursors.lock().unwrap(),
            vec![Value::Null, json!("a"), json!("b")]
        );
        assert_eq!(
            store
                .catalog()
                .records("project")
                .map(|(id, _)| id.to_string())
                .collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(load(&path).unwrap().records("project").count(), 3);
        server.verify().await;
    }

    #[tokio::test]
    async fn project_history_filters_only_its_projection_and_follows_chat_cursors() {
        let server = MockServer::start().await;
        Mock::given(matchers::method("POST"))
            .respond_with(|request: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                assert!(body["query"]
                    .as_str()
                    .unwrap()
                    .contains("includeCompleted:false"));
                assert_eq!(body["variables"]["p"], "selected-project");
                let (id, payload, cursor) = match body["variables"]["after"].as_str() {
                    None => ("general", payload(1), Some("general")),
                    Some("general") => {
                        let mut discussion = payload(2);
                        discussion["metadata"]["kind"] = json!("discussion");
                        discussion["parent_chat_id"] = json!("completed");
                        discussion["review_thread_id"] = json!(Uuid::new_v4());
                        ("discussion", discussion, None)
                    }
                    _ => panic!("unexpected cursor"),
                };
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": {"chatCatalog": {
                        "entries": [{"chatId": id, "revision": 1, "payload": payload}],
                        "nextCursor": cursor
                    }}
                }))
            })
            .expect(2)
            .mount(&server)
            .await;

        let client = GraphqlClient::new(SacrumConfig {
            base_url: server.uri(),
            api_token: "fixture".into(),
            project_id: "different-project".into(),
        });
        let project = "selected-project";
        let mut catalog = Catalog::default();
        let mut completed = payload(3);
        completed["task_id"] = json!(Uuid::new_v4());
        merge(
            &mut catalog,
            project,
            Entry {
                id: EntityKey::chat("completed"),
                revision: 1,
                payload: completed.clone(),
            },
        );
        enqueue(&mut catalog, project, "pending", payload(4));

        let snapshot = entity::fetch_pages(&client, project, "machine", EntityKind::Chat, false)
            .await
            .unwrap();
        let known = catalog.records(project).map(|(id, _)| id.clone()).collect();
        merge(
            &mut catalog,
            project,
            Entry {
                id: EntityKey::chat("incremental"),
                revision: 2,
                payload: payload(5),
            },
        );
        let history = merge_history(&mut catalog, project, "/repo", snapshot, &known);
        assert_eq!(
            history
                .sessions
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["general", "incremental", "pending"]
        );
        assert_eq!(history.excluded_ids, ["completed", "discussion"]);
        assert_eq!(
            catalog.chat(project, "completed").unwrap().visible(),
            &completed
        );
        assert!(catalog
            .chat(project, "pending")
            .unwrap()
            .desired()
            .is_some());
        assert!(catalog.chat(project, "discussion").is_some());
        server.verify().await;
    }

    #[test]
    fn history_exclusions_persist_and_older_catalogs_decode_without_them() {
        let mut catalog = Catalog::default();
        let older = storage::encode(&catalog).unwrap();
        assert!(!String::from_utf8_lossy(&older).contains("history_exclusions"));
        assert!(storage::decode(&older)
            .unwrap()
            .history_exclusions
            .is_empty());

        catalog
            .history_exclusions
            .insert("project".into(), vec!["completed".into()]);
        let decoded = storage::decode(&storage::encode(&catalog).unwrap()).unwrap();
        assert_eq!(
            decoded.history_exclusions.get("project").unwrap(),
            &["completed"]
        );
    }

    #[tokio::test]
    async fn wire_protocol_retries_lost_ack_idempotently_and_excludes_local_data() {
        let server = MockServer::start().await;

        #[derive(Default)]
        struct RemoteState {
            entry: Option<Entry>,
            last_mutation_id: Option<String>,
            acknowledgement_lost: bool,
        }

        let remote = std::sync::Arc::new(std::sync::Mutex::new(RemoteState::default()));
        let model = remote.clone();

        Mock::given(matchers::method("POST"))
            .respond_with(move |request: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                let query = body["query"].as_str().unwrap();
                if query.contains("reviewThreads(") {
                    return empty_thread_snapshot();
                }

                let vars = &body["variables"];

                if query.contains("registerChatInstallation") {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "data": {
                            "registerChatInstallation": {"id": vars["id"]}
                        }
                    }));
                }

                let mut model = model.lock().unwrap();

                if query.contains("chatCatalog(") {
                    let entries: Vec<_> = model
                        .entry
                        .iter()
                        .map(|entry| {
                            json!({
                                "chatId": entry.id.to_string(),
                                "revision": entry.revision,
                                "payload": entry.payload
                            })
                        })
                        .collect();

                    return ResponseTemplate::new(200).set_body_json(json!({
                        "data": {
                            "chatCatalog": {
                                "entries": entries,
                                "nextCursor": null
                            }
                        }
                    }));
                }

                let payload: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
                assert!(!payload.to_string().contains("private"));

                let mutation = vars["n"].as_str().unwrap().to_string();
                if model.last_mutation_id.as_ref() != Some(&mutation) {
                    let revision = model.entry.as_ref().map_or(1, |e| e.revision + 1);
                    assert_eq!(vars["r"].as_u64().unwrap(), revision - 1);
                    model.entry = Some(Entry {
                        id: EntityKey::chat(vars["c"].as_str().unwrap()),
                        revision,
                        payload,
                    });
                    model.last_mutation_id = Some(mutation);
                }

                // Simulate a committed write whose first acknowledgement is lost.
                if !model.acknowledgement_lost {
                    model.acknowledgement_lost = true;
                    return ResponseTemplate::new(503);
                }

                let row = model.entry.as_ref().unwrap();
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "putChatCatalog": {
                            "status": "accepted",
                            "entry": {
                                "chatId": row.id.to_string(),
                                "revision": row.revision,
                                "payload": row.payload
                            }
                        }
                    }
                }))
            })
            .mount(&server)
            .await;

        let client = GraphqlClient::new(SacrumConfig {
            base_url: server.uri(),
            api_token: "fixture".into(),
            project_id: "project".into(),
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        let _ = enqueue(&mut catalog, "project", "chat", payload(7));
        save(&path, &catalog).unwrap();
        let mutation = catalog
            .chat("project", "chat")
            .unwrap()
            .mutation_id()
            .to_owned();
        let mut store = DurableCatalog::load(path.clone()).unwrap();
        assert!(exchange(&client, "project", "machine", &mut store)
            .await
            .is_err());

        let mut restarted = DurableCatalog::load(path.clone()).unwrap();
        assert_eq!(
            restarted
                .catalog()
                .chat("project", "chat")
                .unwrap()
                .mutation_id(),
            mutation
        );

        exchange(&client, "project", "machine", &mut restarted)
            .await
            .unwrap();
        assert!(restarted
            .catalog()
            .chat("project", "chat")
            .unwrap()
            .desired()
            .is_none());
        assert_eq!(
            restarted
                .catalog()
                .chat("project", "chat")
                .unwrap()
                .remote
                .revision,
            1
        );

        assert!(!path.with_extension("expected.json").exists());
        let expected_path = write_expected_diagnostic(&path, restarted.catalog()).unwrap();
        let expected: Value = serde_json::from_slice(&fs::read(expected_path).unwrap()).unwrap();
        assert_eq!(expected["pending"], json!([]));
        assert_eq!(expected["projects"][0]["entries"][0]["payload"], payload(7));
    }

    /// Records the kind of each GraphQL request ("scan" or "put").
    type Requests = std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>;

    async fn counting_server(
        respond: impl Fn(&Value) -> Value + Send + Sync + 'static,
    ) -> (MockServer, GraphqlClient, Requests) {
        let server = MockServer::start().await;
        let requests = Requests::default();
        let observed = requests.clone();
        Mock::given(matchers::method("POST"))
            .respond_with(move |request: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                let query = body["query"].as_str().unwrap();
                if query.contains("reviewThreads(") {
                    return empty_thread_snapshot();
                }

                observed
                    .lock()
                    .unwrap()
                    .push(if query.contains("putChatCatalog") {
                        "put"
                    } else {
                        assert!(query.contains("chatCatalog("));
                        "scan"
                    });
                ResponseTemplate::new(200).set_body_json(json!({"data": respond(&body)}))
            })
            .mount(&server)
            .await;
        let client = GraphqlClient::new(SacrumConfig {
            base_url: server.uri(),
            api_token: "fixture".into(),
            project_id: "project".into(),
        });
        (server, client, requests)
    }

    pub(super) fn accept(body: &Value, revision: u64) -> Value {
        let vars = &body["variables"];
        let payload: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
        json!({"putChatCatalog": {
            "status": "accepted",
            "entry": {"chatId": vars["c"], "revision": revision, "payload": payload}
        }})
    }

    fn acknowledged(catalog: &mut Catalog, project: &str, chat: &str, revision: u64, n: u8) {
        merge(
            catalog,
            project,
            Entry {
                id: EntityKey::chat(chat),
                revision,
                payload: payload(n),
            },
        );
    }

    #[tokio::test]
    async fn saves_deliver_only_changed_entries_without_scanning_any_project() {
        let (_server, client, requests) = counting_server(|body| {
            assert_eq!(
                body["variables"]["r"], 3,
                "expected revision comes from cache"
            );
            assert_eq!(body["variables"]["p"], "edited");
            accept(body, 4)
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        acknowledged(&mut catalog, "edited", "chat", 3, 1);
        acknowledged(&mut catalog, "edited", "other", 9, 1);
        acknowledged(&mut catalog, "untouched", "chat", 5, 1);
        // Unverified imports must not turn a save into a verification scan.
        let _ = migration::queue(&mut catalog, "edited/chat", payload(1));
        let _ = migration::queue(&mut catalog, "untouched/chat", payload(1));

        // An identical projection (usage-only, lifecycle-only) queues nothing.
        let _ = enqueue(&mut catalog, "edited", "other", payload(1));
        let _ = enqueue(&mut catalog, "untouched", "chat", payload(1));
        let _ = enqueue(&mut catalog, "edited", "chat", payload(2));
        save(&path, &catalog).unwrap();
        let mut store = DurableCatalog::load(path.clone()).unwrap();
        let edit_request = SyncRequest::Edit {
            deleted_ids: &[],
            changed_ids: None,
        };
        for project in ["edited", "untouched"] {
            sync_project(
                &client,
                project,
                "machine",
                &mut store,
                dir.path(),
                &edit_request,
            )
            .await;
        }

        assert_eq!(*requests.lock().unwrap(), ["put"]);
        assert!(store
            .catalog()
            .chat("edited", "chat")
            .unwrap()
            .desired()
            .is_none());
        assert_eq!(
            store
                .catalog()
                .chat("edited", "chat")
                .unwrap()
                .remote
                .revision,
            4
        );

        // Repeating the save with nothing pending issues zero requests.
        sync_project(
            &client,
            "edited",
            "machine",
            &mut store,
            dir.path(),
            &edit_request,
        )
        .await;
        assert_eq!(requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn new_classification_is_a_single_mutation_without_a_scan() {
        let (_server, client, requests) = counting_server(|body| {
            let sent: Value =
                serde_json::from_str(body["variables"]["v"].as_str().unwrap()).unwrap();
            assert_eq!(sent["classifications"][0]["tool_id"], "t");
            accept(body, 2)
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        acknowledged(&mut catalog, "project", "chat", 1, 1);

        let mut classified = payload(1);
        classified["classifications"] = json!([{"tool_id": "t"}]);
        let _ = enqueue(&mut catalog, "project", "chat", classified);
        save(&path, &catalog).unwrap();
        let mut store = DurableCatalog::load(path).unwrap();
        deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap();

        assert_eq!(*requests.lock().unwrap(), ["put"]);
    }

    #[tokio::test]
    async fn conflicts_converge_on_authoritative_revisions_with_bounded_retries() {
        // Remote moved to revision 4; the retry carries the authoritative revision.
        let (_server, client, requests) =
            counting_server(|body| match body["variables"]["r"].as_u64().unwrap() {
                1 => json!({"putChatCatalog": {
                    "status": "conflict",
                    "entry": {"chatId": "chat", "revision": 4, "payload": payload(9)}
                }}),
                4 => accept(body, 5),
                other => panic!("unexpected expected revision {other}"),
            })
            .await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        acknowledged(&mut catalog, "project", "chat", 1, 1);
        let _ = enqueue(&mut catalog, "project", "chat", payload(2));
        save(&path, &catalog).unwrap();
        let mut store = DurableCatalog::load(path.clone()).unwrap();
        deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap();
        assert_eq!(*requests.lock().unwrap(), ["put", "put"]);
        let record = store.catalog().chat("project", "chat").unwrap();
        assert!(record.desired().is_none() && !record.is_conflicted());
        assert_eq!(record.remote.revision, 5);
        assert_eq!(record.remote.payload, payload(2));

        // A permanently conflicting backend stops after the bounded attempts and
        // retains the intent durably for a later retry.
        let (_server, client, requests) = counting_server(|body| {
            let revision = body["variables"]["r"].as_u64().unwrap() + 1;
            json!({"putChatCatalog": {
                "status": "conflict",
                "entry": {"chatId": "chat", "revision": revision, "payload": payload(9)}
            }})
        })
        .await;
        let _ = store.apply(|catalog| enqueue(catalog, "project", "chat", payload(3)));
        deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap();
        assert_eq!(requests.lock().unwrap().len(), DELIVERY_ATTEMPTS);
        let restarted = load(&path).unwrap();
        assert!(restarted.chat("project", "chat").unwrap().is_conflicted());
        assert_eq!(
            restarted.chat("project", "chat").unwrap().desired(),
            Some(&payload(3))
        );

        // A remote tombstone wins and can never be resurrected.
        let (_server, client, requests) = counting_server(|_| {
            let mut deleted = payload(0);
            deleted["deleted"] = json!(true);
            json!({"putChatCatalog": {
                "status": "conflict",
                "entry": {"chatId": "chat", "revision": 20, "payload": deleted}
            }})
        })
        .await;
        deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap();
        assert_eq!(requests.lock().unwrap().len(), 1);
        let _ = store.apply(|catalog| enqueue(catalog, "project", "chat", payload(4)));
        assert!(store
            .catalog()
            .chat("project", "chat")
            .unwrap()
            .desired()
            .is_none());
        assert_eq!(
            store
                .catalog()
                .chat("project", "chat")
                .unwrap()
                .remote
                .payload["deleted"],
            true
        );
    }

    #[tokio::test]
    async fn recovery_scans_once_and_verifies_pending_imports_from_that_snapshot() {
        let (_server, client, requests) = counting_server(|body| {
            if body["query"].as_str().unwrap().contains("putChatCatalog") {
                return accept(body, 2);
            }
            json!({"chatCatalog": {
                "entries": [{"chatId": "chat", "revision": 1, "payload": payload(1)}],
                "nextCursor": null
            }})
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        let _ = migration::queue(&mut catalog, "project/chat", payload(1));
        save(&path, &catalog).unwrap();
        let mut store = DurableCatalog::load(path).unwrap();

        sync_project(
            &client,
            "project",
            "machine",
            &mut store,
            dir.path(),
            &SyncRequest::Recover,
        )
        .await;
        assert_eq!(*requests.lock().unwrap(), ["scan"]);
        assert!(store.catalog().migration.verified.contains("project/chat"));

        // After delivering a write, verification needs an independent read-back.
        let _ = store.apply(|catalog| {
            migration::queue(catalog, "project/next", payload(5)).or(enqueue(
                catalog,
                "project",
                "next",
                payload(5),
            ))
        });
        requests.lock().unwrap().clear();
        sync_project(
            &client,
            "project",
            "machine",
            &mut store,
            dir.path(),
            &SyncRequest::Recover,
        )
        .await;
        assert_eq!(*requests.lock().unwrap(), ["scan", "put", "scan"]);
    }

    fn change(chat: &str, revision: u64, payload: Value) -> CatalogChange {
        CatalogChange {
            project_id: "project".into(),
            installation_id: "machine".into(),
            chat_id: chat.to_owned(),
            revision,
            payload,
        }
    }

    #[test]
    fn cdc_echoes_duplicates_and_reordered_entries_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        acknowledged(&mut catalog, "project", "chat", 4, 1);
        save(&path, &catalog).unwrap();
        let before = fs::read(&path).unwrap();
        let mut store = DurableCatalog::load(path.clone()).unwrap();

        for revision in [4, 3, 0] {
            let update = apply_chat_entry(
                &mut store,
                "project",
                "/repo",
                change("chat", revision, payload(8)),
            );
            assert!(update.unwrap().is_none());
        }
        assert_eq!(
            fs::read(&path).unwrap(),
            before,
            "no durable write for echoes"
        );
        assert_eq!(
            store
                .catalog()
                .chat("project", "chat")
                .unwrap()
                .remote
                .payload,
            payload(1)
        );
    }

    #[test]
    fn newer_cdc_entry_updates_cache_and_visible_summary_with_local_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        acknowledged(&mut catalog, "project", "chat", 1, 1);
        catalog.sidecars.insert(
            "project/chat".into(),
            migration::Sidecar {
                project_path: Some("/repo".into()),
                discussion: None,
                association: Some(json!({"worktreePath": "local-only"})),
                gate: None,
                steering_turn_ids: Some(BTreeMap::from([("steer:1".into(), "turn-1".into())])),
            },
        );
        save(&path, &catalog).unwrap();
        let mut store = DurableCatalog::load(path.clone()).unwrap();

        let update = apply_chat_entry(
            &mut store,
            "project",
            "/repo",
            change("chat", 2, payload(5)),
        )
        .unwrap()
        .unwrap();
        let session = update.session.unwrap();
        assert_eq!(update.session_id, "chat");
        assert_eq!(session.label, "chat-5");
        assert_eq!(session.project_path.as_deref(), Some("/repo"));
        assert_eq!(session.steering_turn_ids.unwrap()["steer:1"], "turn-1");
        assert_eq!(session.association.unwrap()["worktreePath"], "local-only");
        assert_eq!(
            load(&path)
                .unwrap()
                .chat("project", "chat")
                .unwrap()
                .remote
                .revision,
            2
        );

        // A remote creation is also merged incrementally.
        let created =
            apply_chat_entry(&mut store, "project", "/repo", change("new", 1, payload(6)))
                .unwrap()
                .unwrap();
        assert_eq!(created.session.unwrap().label, "chat-6");

        // A tombstone publishes a deletion and cannot be resurrected locally.
        let mut deleted = payload(5);
        deleted["deleted"] = json!(true);
        let update = apply_chat_entry(&mut store, "project", "/repo", change("chat", 3, deleted))
            .unwrap()
            .unwrap();
        assert!(update.session.is_none());
        let _ = store.apply(|catalog| enqueue(catalog, "project", "chat", payload(7)));
        assert!(store
            .catalog()
            .chat("project", "chat")
            .unwrap()
            .desired()
            .is_none());
    }

    #[test]
    fn discussion_cdc_persists_transport_state_without_hydrating_regular_chat() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        acknowledged(&mut catalog, "project", "main", 1, 1);

        let thread_id = Uuid::new_v4();
        let mut index_entry = payload(2)["metadata"].clone();
        index_entry["id"] = json!("discussion");
        index_entry["discussionBinding"] = json!({
            "parentChatId": "main", "reviewThreadId": thread_id, "worktreePath": "/checkout",
        });
        let original: LocalChatSessionIndexEntry = serde_json::from_value(index_entry).unwrap();
        let discussion = projection(&original);
        assert!(!discussion.to_string().contains("/checkout"));
        catalog.sidecars.insert(
            key("project", "discussion"),
            migration::Sidecar::from_session(&original),
        );
        save(&path, &catalog).unwrap();
        let mut store = DurableCatalog::load(path.clone()).unwrap();

        let update = apply_chat_entry(
            &mut store,
            "project",
            "/repo",
            change("discussion", 1, discussion.clone()),
        )
        .unwrap();

        assert!(update.is_none());
        let disk = load(&path).unwrap();
        assert_eq!(
            disk.chat("project", "discussion").unwrap().remote.payload,
            discussion
        );

        let mut sessions = Vec::new();
        hydrate_snapshot(&disk, "project", "/repo", &mut sessions);
        assert_eq!(sessions.len(), 2);
        let session = sessions.iter_mut().find(|s| s.id == "discussion").unwrap();
        assert_eq!(session.discussion_binding, original.discussion_binding);
        assert!(session.association.is_none());
        assert!(session.gate.is_none());
        session.title = Some("Updated discussion".into());
        session.thread_total_tokens = Some(12);
        session.association = Some(json!({"ticketId": "should-not-project"}));
        let update = projection(session);
        assert_eq!(update["metadata"]["kind"], "discussion");
        assert_eq!(update["metadata"]["title"], "Updated discussion");
        assert_eq!(update["metadata"]["threadTotalTokens"], 12);
        assert_eq!(update["review_thread_id"], discussion["review_thread_id"]);
        assert_eq!(update["parent_chat_id"], "main");
        assert!(update["task_id"].is_null());
    }

    #[test]
    fn cdc_preserves_pending_local_edits_and_settles_lost_acknowledgements() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut catalog = Catalog::default();
        acknowledged(&mut catalog, "project", "edited", 1, 1);
        let _ = enqueue(&mut catalog, "project", "edited", payload(2));
        acknowledged(&mut catalog, "project", "lost", 1, 1);
        let _ = enqueue(&mut catalog, "project", "lost", payload(3));
        let mutation = catalog
            .chat("project", "edited")
            .unwrap()
            .mutation_id()
            .to_owned();
        save(&path, &catalog).unwrap();
        let mut store = DurableCatalog::load(path.clone()).unwrap();

        // A concurrent remote change advances the expected revision but the
        // local intent stays visible and pending with its stable mutation id.
        let update = apply_chat_entry(
            &mut store,
            "project",
            "/repo",
            change("edited", 2, payload(9)),
        );
        assert!(update.unwrap().is_none());
        let record = store.catalog().chat("project", "edited").unwrap();
        assert_eq!(record.desired(), Some(&payload(2)));
        assert_eq!(record.remote.revision, 2);
        assert_eq!(record.mutation_id(), mutation);

        // The echo of a write whose acknowledgement was lost settles the outbox.
        let update = apply_chat_entry(
            &mut store,
            "project",
            "/repo",
            change("lost", 2, payload(3)),
        );
        assert!(update.unwrap().is_none());
        assert!(store
            .catalog()
            .chat("project", "lost")
            .unwrap()
            .desired()
            .is_none());
        assert!(load(&path)
            .unwrap()
            .chat("project", "lost")
            .unwrap()
            .desired()
            .is_none());
    }

    #[test]
    fn cdc_for_other_installations_or_unconfigured_projects_is_out_of_scope() {
        let projects = || {
            vec![crate::project_config::SavedProject {
                slug: "slug".into(),
                project_id: "project".into(),
                path: "/repo".into(),
            }]
        };
        assert!(change_scope(&change("chat", 1, payload(1)), "machine", projects()).is_some());
        assert!(
            change_scope(&change("chat", 1, payload(1)), "other-machine", projects()).is_none()
        );
        let mut foreign = change("chat", 1, payload(1));
        foreign.project_id = "elsewhere".into();
        assert!(change_scope(&foreign, "machine", projects()).is_none());
    }
}
