use super::*;

#[derive(Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalChatProjectHistory {
    pub(super) sessions: Vec<LocalChatSessionIndexEntry>,
    pub(super) excluded_ids: Vec<String>,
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
        return Ok(LocalChatProjectHistory::default());
    };
    let path = access.path(true).await?;
    let client = access.client.clone();
    let machine = access.machine.clone();
    let mut store = DurableCatalog::load(path.clone())?;
    // A project revisited after an offline write should retry its outbox.
    // Delivery is mutation-only and its failures leave the intents on disk.
    deliver_or_log(&client, &project_id, &machine, &mut store).await;
    let query = HistoryQuery::begin(
        store.catalog(),
        &project_id,
        &project.path,
        include_completed,
    );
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
    query.merge(&mut store, snapshot)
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

pub(super) struct HistoryQuery<'a> {
    project: &'a str,
    path: &'a str,
    include_completed: bool,
    known: BTreeSet<EntityKey>,
}

impl<'a> HistoryQuery<'a> {
    pub(super) fn begin(
        catalog: &Catalog,
        project: &'a str,
        path: &'a str,
        include_completed: bool,
    ) -> Self {
        let known = catalog.records(project).map(|(id, _)| id.clone()).collect();
        Self {
            project,
            path,
            include_completed,
            known,
        }
    }

    pub(super) fn merge(
        mut self,
        store: &mut DurableCatalog,
        snapshot: BTreeMap<EntityKey, Entry>,
    ) -> Result<LocalChatProjectHistory, CommandError> {
        self.known.retain(|id| !snapshot.contains_key(id));
        let _ = store.observe(self.project, snapshot.into_values());
        let history = self.visible(store.catalog());
        if !self.include_completed {
            let _ = store.apply(|catalog| {
                catalog.set_history_exclusions(self.project, history.excluded_ids.clone())
            });
        }
        store.commit(SaveTrigger::HistoryMerge)?;
        Ok(history)
    }

    fn visible(&self, catalog: &Catalog) -> LocalChatProjectHistory {
        let project = self.project;
        let mut sessions = Vec::new();
        hydrate_snapshot(catalog, project, self.path, &mut sessions);
        let eligible: BTreeSet<_> = sessions
            .iter()
            .filter(|session| {
                let id = EntityKey::chat(&session.id);
                !self.known.contains(&id)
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
                EntityKey::Chat(_) | EntityKey::Thread(_) => None,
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
        LocalChatProjectHistory {
            sessions,
            excluded_ids,
        }
    }
}
