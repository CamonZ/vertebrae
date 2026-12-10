use super::*;
use crate::review_anchors::ReviewLineRange;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

mod links;
pub use links::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "UPPERCASE")]
pub enum ReviewThreadSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReviewThreadHome {
    Worktree,
    ToolCall,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReviewThreadStatus {
    Open,
    Outdated,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReviewThreadOrigin {
    Local,
}

/// Complete anchor and current position. Snake-case aliases decode Sacrum rows;
/// the desktop IPC contract uses camelCase.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadInput {
    #[serde(alias = "parent_chat_id")]
    pub parent_chat_id: String,
    pub path: String,
    pub side: ReviewThreadSide,
    #[serde(alias = "home_kind")]
    pub home_kind: ReviewThreadHome,
    #[serde(alias = "tool_use_id")]
    pub tool_use_id: Option<String>,
    #[serde(alias = "original_commit_id")]
    pub original_commit_id: String,
    #[serde(alias = "original_blob_id")]
    pub original_blob_id: String,
    #[serde(alias = "original_start_line")]
    pub original_start_line: u32,
    #[serde(alias = "original_line")]
    pub original_line: u32,
    #[serde(alias = "start_line")]
    pub start_line: Option<u32>,
    pub line: Option<u32>,
    pub status: ReviewThreadStatus,
    #[serde(alias = "outdated_noted")]
    pub outdated_noted: bool,
    #[serde(alias = "origin_kind")]
    pub origin_kind: ReviewThreadOrigin,
    /// A local origin identity (a full-file discussion's `full-file:` key);
    /// never a GitHub thread, which is a link.
    #[serde(alias = "origin_ref")]
    pub origin_ref: Option<String>,
    #[serde(default)]
    pub links: Vec<ReviewThreadLink>,
}

impl ReviewThreadInput {
    pub(super) fn into_wire(self) -> Value {
        json!({
            "parent_chat_id": self.parent_chat_id,
            "path": self.path,
            "side": self.side,
            "home_kind": self.home_kind,
            "tool_use_id": self.tool_use_id,
            "original_commit_id": self.original_commit_id,
            "original_blob_id": self.original_blob_id,
            "original_start_line": self.original_start_line,
            "original_line": self.original_line,
            "start_line": self.start_line,
            "line": self.line,
            "status": self.status,
            "outdated_noted": self.outdated_noted,
            "origin_kind": self.origin_kind,
            "origin_ref": self.origin_ref,
            "links": self.links.into_iter().map(ReviewThreadLink::into_wire).collect::<Vec<_>>(),
            "deleted": false,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThread {
    pub thread_id: Uuid,
    pub revision: u32,
    pub checkout_path: Option<String>,
    pub payload: ReviewThreadInput,
}

#[derive(Clone, Debug, Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadChanged {
    pub project_id: String,
    pub thread_id: Uuid,
    pub thread: Option<ReviewThread>,
}

#[derive(Clone, Debug, Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadCatalogRecovered {
    pub project_id: String,
}

#[derive(Clone, Debug, Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadCatalogRecoveryNeeded {
    pub project_id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ReviewThreadChange {
    pub project_id: String,
    pub installation_id: String,
    pub thread_id: Uuid,
    pub revision: u64,
    pub payload: Value,
}

fn visible_thread(
    catalog: &Catalog,
    project: &str,
    id: Uuid,
    record: &Record,
) -> Option<ReviewThread> {
    if record.tombstoned() {
        return None;
    }

    let revision = u32::try_from(record.remote.revision).ok()?;
    let payload = serde_json::from_value(record.visible().clone()).ok()?;
    Some(ReviewThread {
        thread_id: id,
        revision,
        checkout_path: catalog
            .anchor_checkouts
            .get(project)
            .and_then(|paths| paths.get(&id))
            .cloned(),
        payload,
    })
}

pub(super) fn thread_views(catalog: &Catalog, project: &str) -> BTreeMap<Uuid, ReviewThread> {
    catalog
        .records(project)
        .filter_map(|(id, record)| match id {
            EntityKey::Chat(_) => None,
            EntityKey::Thread(ThreadId(id)) => {
                visible_thread(catalog, project, *id, record).map(|view| (*id, view))
            }
        })
        .collect()
}

pub(super) struct ThreadChanges {
    visible: BTreeMap<Uuid, ReviewThread>,
    // Acknowledged tombstones and unsent local children discarded when
    // their parent deletion was acknowledged.
    acknowledged: std::collections::BTreeSet<Uuid>,
}

pub(super) fn thread_changes(catalog: &Catalog, project: &str) -> ThreadChanges {
    ThreadChanges {
        visible: thread_views(catalog, project),
        acknowledged: catalog
            .anchor_repositories
            .get(project)
            .into_iter()
            .flat_map(|paths| paths.keys().copied())
            .filter(|id| {
                catalog
                    .record(project, &EntityKey::Thread(ThreadId(*id)))
                    .is_none_or(|record| record.remote.payload["deleted"] == true)
            })
            .collect(),
    }
}

pub(super) async fn publish_thread_changes<R: Runtime>(
    app: &AppHandle<R>,
    project: &str,
    before: ThreadChanges,
    store: &mut DurableCatalog,
) {
    let after = thread_changes(store.catalog(), project);
    let released: Vec<_> = after
        .acknowledged
        .difference(&before.acknowledged)
        .copied()
        .collect();
    release_anchors(store, project, released).await;

    publish_thread_delta(app, project, before.visible, after.visible);
}

fn publish_thread<R: Runtime>(
    app: &AppHandle<R>,
    project: &str,
    thread_id: Uuid,
    thread: Option<ReviewThread>,
) {
    let _ = app.emit(
        "review-thread-changed",
        ReviewThreadChanged {
            project_id: project.into(),
            thread_id,
            thread,
        },
    );
}

fn publish_thread_delta<R: Runtime>(
    app: &AppHandle<R>,
    project: &str,
    mut visible: BTreeMap<Uuid, ReviewThread>,
    after: BTreeMap<Uuid, ReviewThread>,
) {
    for (id, thread) in after {
        if visible.remove(&id).as_ref() != Some(&thread) {
            publish_thread(app, project, id, Some(thread));
        }
    }
    for id in visible.into_keys() {
        publish_thread(app, project, id, None);
    }
}

async fn release_anchors(store: &mut DurableCatalog, project: &str, threads: Vec<Uuid>) {
    let Some(repositories) = store.catalog().anchor_repositories.get(project) else {
        return;
    };
    let mut by_repository = BTreeMap::<_, Vec<_>>::new();
    for id in threads {
        if let Some(directory) = repositories.get(&id) {
            by_repository.entry(directory.clone()).or_default().push(id);
        }
    }
    if by_repository.is_empty() {
        return;
    }
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut released = Vec::new();
        for (directory, ids) in by_repository {
            let repo = match git2::Repository::open(directory) {
                Ok(repo) => repo,
                Err(error) => {
                    tracing::warn!(code = ?error.code(), "review_anchor_repository_unavailable");
                    continue;
                }
            };
            for id in ids {
                match super::review_anchors::release(&repo, id) {
                    Ok(()) => released.push(id),
                    Err(error) => tracing::warn!(thread_id = %id, code = ?error.code(), "review_anchor_release_failed"),
                }
            }
        }
        released
    }).await;
    match result {
        Ok(released) if !released.is_empty() => {
            let _ = store.apply(|catalog| {
                let Some(repositories) = catalog.anchor_repositories.get_mut(project) else {
                    return Mutation::Unchanged;
                };
                for id in released {
                    repositories.remove(&id);
                }
                if let Some(checkouts) = catalog.anchor_checkouts.get_mut(project) {
                    checkouts.retain(|id, _| repositories.contains_key(id));
                    if checkouts.is_empty() {
                        catalog.anchor_checkouts.remove(project);
                    }
                }
                if repositories.is_empty() {
                    catalog.anchor_repositories.remove(project);
                }
                Mutation::Changed
            });
            if store.commit(SaveTrigger::ReviewAnchorCleanup).is_err() {
                tracing::warn!(project_id = project, "review_anchor_cleanup_save_failed");
            }
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "review_anchor_cleanup_failed"),
    }
}

/// A crash after deleting a ref can leave its index entry; release is
/// idempotent and the next recovery prunes it.
pub(super) async fn recover_anchor_cleanup(store: &mut DurableCatalog, project: &str) {
    let threads = thread_changes(store.catalog(), project)
        .acknowledged
        .into_iter()
        .collect();
    release_anchors(store, project, threads).await;
}

pub(super) fn publish_thread_recovered<R: Runtime>(app: &AppHandle<R>, project: &str) {
    let _ = app.emit(
        "review-thread-catalog-recovered",
        ReviewThreadCatalogRecovered {
            project_id: project.into(),
        },
    );
}

type ObservedThread = (std::path::PathBuf, String, Uuid);
const RECENT_THREAD_REVISIONS: usize = 1024;

#[derive(Default)]
pub(crate) struct ReviewThreadObservations(std::sync::Mutex<RecentThreadRevisions>);

#[derive(Default)]
struct RecentThreadRevisions(std::collections::VecDeque<(ObservedThread, u64)>);

impl RecentThreadRevisions {
    fn apply(
        &mut self,
        key: ObservedThread,
        revision: u64,
        cached_revision: Option<u64>,
        merge: impl FnOnce() -> Result<(), CommandError>,
    ) -> Result<bool, CommandError> {
        let previous = self.0.iter().position(|(seen, _)| *seen == key);
        if previous.is_some_and(|index| self.0[index].1 >= revision)
            && cached_revision.is_some_and(|cached| cached >= revision)
        {
            return Ok(false);
        }
        merge()?;
        if let Some(index) = previous {
            self.0.remove(index);
        }
        if self.0.len() == RECENT_THREAD_REVISIONS {
            self.0.pop_front();
        }
        self.0.push_back((key, revision));
        Ok(true)
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(crate) async fn apply_review_thread_change<R: Runtime>(
    state: &AppState,
    app: &AppHandle<R>,
    connection_id: &str,
    change: ReviewThreadChange,
    deleted: bool,
) -> Result<(), CommandError> {
    let Some(access) = CatalogAccess::open(state).await? else {
        return Ok(());
    };
    if access.client.connection_identity() != connection_id {
        return Ok(());
    }
    if change.installation_id != access.machine {
        return Ok(());
    }
    if configured_project(state.project_config.get_projects(), &change.project_id).is_none() {
        return Ok(());
    }
    let Ok(path) = access.path(false).await else {
        return Ok(());
    };
    let mut store = DurableCatalog::load(path.clone())?;

    let mut payload = change.payload;
    let fields = payload.as_object_mut().ok_or_else(error)?;
    if deleted {
        fields.insert("deleted".into(), json!(true));
    } else {
        serde_json::from_value::<ReviewThreadInput>(payload.clone()).map_err(|_| error())?;
    }
    u32::try_from(change.revision).map_err(|_| error())?;

    let id = EntityKey::Thread(ThreadId(change.thread_id));
    let cached_revision = store
        .catalog()
        .record(&change.project_id, &id)
        .map(|record| record.remote.revision);
    let before = thread_changes(store.catalog(), &change.project_id);
    let observations = app.state::<ReviewThreadObservations>();
    let applied = observations
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .apply(
            (path, change.project_id.clone(), change.thread_id),
            change.revision,
            cached_revision,
            || {
                apply_entry(
                    &mut store,
                    &change.project_id,
                    Entry {
                        id,
                        revision: change.revision,
                        payload,
                    },
                )?;
                Ok(())
            },
        )?;
    if !applied {
        return Ok(());
    }

    // Another GUI process can have already written the same CDC row into
    // our shared catalog. Its write doesn't notify this process's webview.
    if let Some(thread) = shared_thread_notification(
        &before,
        store.catalog(),
        &change.project_id,
        change.thread_id,
    ) {
        publish_thread(app, &change.project_id, change.thread_id, thread);
    }
    publish_thread_changes(app, &change.project_id, before, &mut store).await;
    Ok(())
}

fn shared_thread_notification(
    before: &ThreadChanges,
    catalog: &Catalog,
    project: &str,
    id: Uuid,
) -> Option<Option<ReviewThread>> {
    let visible = catalog
        .record(project, &EntityKey::Thread(ThreadId(id)))
        .and_then(|record| visible_thread(catalog, project, id, record));
    (before.visible.get(&id) == visible.as_ref()).then_some(visible)
}

#[tauri::command]
#[specta::specta]
pub async fn list_review_threads(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ReviewThread>, CommandError> {
    let Some(access) = CatalogAccess::open(&state).await? else {
        return Ok(Vec::new());
    };
    if configured_project(state.project_config.get_projects(), &project_id).is_none() {
        return Ok(Vec::new());
    }
    let Ok(path) = access.path(false).await else {
        return Ok(Vec::new());
    };
    Ok(thread_views(&load(&path)?, &project_id)
        .into_values()
        .collect())
}

#[derive(Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewThreadUpdate {
    Position {
        position: ReviewThreadPosition,
    },
    OutdatedNote,
    Anchor {
        anchor: ReviewThreadInput,
    },
    /// Adds links (a thread read as context, or a thread or reply the
    /// discussion posted); one already there is kept once.
    AddLinks {
        links: Vec<ReviewThreadLink>,
    },
    /// Removes one link; an absent link is no change.
    RemoveLink {
        link: ReviewThreadLink,
    },
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewThreadPosition {
    status: ReviewThreadStatus,
    start_line: Option<u32>,
    line: Option<u32>,
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn edit_review_thread(
    current: Option<&Record>,
    update: ReviewThreadUpdate,
) -> Result<Option<Value>, CommandError> {
    let Some(record) = current else {
        return match update {
            ReviewThreadUpdate::Anchor { mut anchor } => {
                anchor.links = merged_links(&[], anchor.links).map_err(link_error)?;
                Ok(Some(anchor.into_wire()))
            }
            _ => Err(thread_error("Review thread was not found.")),
        };
    };
    if record.tombstoned() {
        return Err(thread_error("Review thread has been deleted."));
    }
    let mut stored: ReviewThreadInput = serde_json::from_value(record.visible().clone())
        .map_err(|_| thread_error("The saved review thread is corrupt."))?;
    let previous = stored.clone();
    match update {
        ReviewThreadUpdate::OutdatedNote => stored.outdated_noted = true,
        ReviewThreadUpdate::Position { position } => {
            stored.status = position.status;
            stored.start_line = position.start_line;
            stored.line = position.line;
        }
        ReviewThreadUpdate::Anchor { .. } => {
            return Err(thread_error("The captured review anchor is immutable."));
        }
        ReviewThreadUpdate::AddLinks { links } => {
            stored.links = merged_links(&stored.links, links).map_err(link_error)?;
        }
        ReviewThreadUpdate::RemoveLink { link } => stored.links.retain(|kept| *kept != link),
    }
    Ok((stored != previous).then(|| stored.into_wire()))
}

/// A discussion's anchor moved onto the code its own edit left: the
/// retained blob `blob` (replacing `from_blob`) at `range`, now at
/// `position` in the worktree, or outdated there.
pub(super) struct AnchorRebase {
    pub from_blob: String,
    pub commit: String,
    pub blob: String,
    pub range: ReviewLineRange,
    pub position: Option<ReviewLineRange>,
}

/// The rebased thread, or no change when it is gone or its anchor is no
/// longer `from_blob`.
pub(super) fn rebase_anchor(current: Option<&Record>, rebase: &AnchorRebase) -> Option<Value> {
    let record = current.filter(|record| !record.tombstoned())?;
    let mut stored: ReviewThreadInput = serde_json::from_value(record.visible().clone()).ok()?;
    if stored.original_blob_id != rebase.from_blob {
        return None;
    }

    stored.original_commit_id.clone_from(&rebase.commit);
    stored.original_blob_id.clone_from(&rebase.blob);
    stored.original_start_line = rebase.range.start_line;
    stored.original_line = rebase.range.line;
    stored.start_line = rebase.position.map(|position| position.start_line);
    stored.line = rebase.position.map(|position| position.line);
    stored.status = match rebase.position {
        Some(_) => ReviewThreadStatus::Open,
        None => ReviewThreadStatus::Outdated,
    };
    stored.outdated_noted = false;
    Some(stored.into_wire())
}

#[tauri::command]
#[specta::specta]
pub async fn put_review_thread(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    thread_id: Uuid,
    payload: ReviewThreadUpdate,
) -> Result<(), CommandError> {
    write_thread(&app, &state, &project_id, thread_id, move |current| {
        edit_review_thread(current, payload)
    })
    .await
}

/// A known tombstone makes deletion idempotent. An unknown ID is an error.
#[tauri::command]
#[specta::specta]
pub async fn tombstone_review_thread(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    thread_id: Uuid,
) -> Result<(), CommandError> {
    write_thread(&app, &state, &project_id, thread_id, |current| {
        let current = current.ok_or_else(|| thread_error("Review thread was not found."))?;
        if current.tombstoned() {
            return Ok(None);
        }

        let mut payload = current.visible().clone();
        payload
            .as_object_mut()
            .ok_or_else(error)?
            .insert("deleted".into(), json!(true));
        Ok(Some(payload))
    })
    .await
}

fn thread_error(message: &str) -> CommandError {
    CommandError {
        message: message.into(),
    }
}

fn link_error(error: ReviewThreadLinkError) -> CommandError {
    thread_error(error.message())
}

pub(super) struct ThreadWrite {
    access: CatalogAccess,
    store: DurableCatalog,
    project: String,
    id: EntityKey,
    anchor_repository: Option<(std::path::PathBuf, String)>,
}

impl ThreadWrite {
    pub(super) async fn open(
        state: &AppState,
        project: &str,
        id: Uuid,
    ) -> Result<Self, CommandError> {
        configured_project(state.project_config.get_projects(), project).ok_or_else(error)?;
        let access = CatalogAccess::open(state).await?.ok_or_else(error)?;
        let path = access.path(false).await?;
        let store = DurableCatalog::load(path)?;
        Ok(Self {
            access,
            store,
            project: project.into(),
            id: EntityKey::Thread(ThreadId(id)),
            anchor_repository: None,
        })
    }

    pub(super) fn can_create(&self, parent: &str) -> bool {
        self.store
            .catalog()
            .record(&self.project, &self.id)
            .is_none()
            && self
                .store
                .catalog()
                .chat(&self.project, parent)
                .is_some_and(|record| !record.tombstoned())
    }

    pub(super) fn retain_in(&mut self, common_dir: std::path::PathBuf, checkout: String) {
        self.anchor_repository = Some((common_dir, checkout));
    }

    /// A failed save can occur after activation. Release a staged ref only
    /// after confirming that this exact catalog has no record for the thread.
    pub(super) fn registration_absent(&self) -> bool {
        load(self.store.path())
            .is_ok_and(|catalog| catalog.record(&self.project, &self.id).is_none())
    }

    pub(super) async fn persist(
        &mut self,
        app: &AppHandle,
        payload: Value,
    ) -> Result<(), CommandError> {
        let project = &self.project;
        if delivery::parent_deleted(self.store.catalog(), project, &self.id, &payload) {
            return Err(thread_error("The parent chat has been deleted."));
        }
        let before = thread_changes(self.store.catalog(), project);
        let id = &self.id;
        let anchor = self.anchor_repository.take();
        let _ = self.store.apply(|catalog| {
            let mut changed = enqueue_entity(catalog, project, id, payload);
            if let (EntityKey::Thread(ThreadId(thread_id)), Some((path, checkout))) = (id, anchor) {
                let repos = catalog
                    .anchor_repositories
                    .entry(project.clone())
                    .or_default();
                if repos.get(thread_id) != Some(&path) {
                    repos.insert(*thread_id, path);
                    changed = Mutation::Changed;
                }
                let checkouts = catalog.anchor_checkouts.entry(project.clone()).or_default();
                if checkouts.get(thread_id) != Some(&checkout) {
                    checkouts.insert(*thread_id, checkout);
                    changed = Mutation::Changed;
                }
            }
            changed
        });
        self.store.commit(SaveTrigger::ReviewThreadEdit)?;
        let queued = thread_views(self.store.catalog(), project);

        // Reconnect replays transport failures with the same durable mutation ID.
        if deliver(
            &self.access.client,
            project,
            &self.access.machine,
            &mut self.store,
        )
        .await
        .is_err()
        {
            tracing::info!(project_id = project, "review_thread_catalog_offline");
            if self.store.reload().is_err() {
                tracing::warn!(project_id = project, "review_thread_catalog_reload_failed");
                publish_thread_delta(app, project, before.visible, queued);
                return Ok(());
            }
        }

        publish_thread_changes(app, project, before, &mut self.store).await;
        Ok(())
    }
}

pub(super) async fn write_thread(
    app: &AppHandle,
    state: &AppState,
    project: &str,
    id: Uuid,
    edit: impl FnOnce(Option<&Record>) -> Result<Option<Value>, CommandError>,
) -> Result<(), CommandError> {
    let mut write = ThreadWrite::open(state, project, id).await?;
    if let Some(payload) = edit(write.store.catalog().record(project, &write.id))? {
        write.persist(app, payload).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
