use super::*;
use crate::store::chat_visibility::{ChatVisibility, Exclusion};
use projection::ChatState;

/// Read one project's history without reconciling missing rows as deletions.
/// `include_completed: false` hides chats linked to completed tasks.
pub async fn load_local_chat_project_history(
    ctx: &CatalogContext<'_>,
    project_id: String,
    include_completed: bool,
) -> Result<LocalChatProjectHistory, CommandError> {
    let project = configured_project(ctx.projects.clone(), &project_id).ok_or_else(error)?;
    let Some(access) = CatalogAccess::open(ctx).await? else {
        return Ok(LocalChatProjectHistory::default());
    };
    let path = access.path(true).await?;
    let client = access.client.clone();
    let machine = access.machine.clone();
    let view = ChatView::open(&path)?;
    // A project revisited after an offline write should retry its outbox.
    // Delivery is mutation-only and its failures leave the intents on disk.
    if view.has_deliverable_changes(&project_id)? {
        let mut store = view.load_document()?;
        deliver_or_log(&client, &project_id, &machine, &mut store).await;
    }
    let query = HistoryQuery::begin(&view, &project_id, &project.path, include_completed)?;
    drop(access);

    let snapshot = entity::fetch_pages(
        &client,
        &project_id,
        &machine,
        EntityKind::Chat,
        include_completed,
    )
    .await?;

    let access = CatalogAccess::open(ctx).await?.ok_or_else(error)?;
    if access.client.connection_identity() != client.connection_identity() {
        return Err(error());
    }
    query.merge(&ChatView::open(&path)?, snapshot)
}

/// Chats the last active-only history read hid, read from disk without
/// contacting Sacrum. Empty until the project's first history read.
pub async fn load_cached_local_chat_project_exclusions(
    ctx: &CatalogContext<'_>,
    project_id: String,
) -> Result<Vec<String>, CommandError> {
    let Some(access) = CatalogAccess::open(ctx).await? else {
        return Ok(vec![]);
    };
    let Ok(path) = access.path(false).await else {
        return Ok(vec![]);
    };
    ChatView::open(&path)?.exclusions(&project_id)
}

pub(crate) struct HistoryQuery<'a> {
    project: &'a str,
    path: &'a str,
    include_completed: bool,
    known: BTreeSet<String>,
}

impl<'a> HistoryQuery<'a> {
    pub(crate) fn begin(
        view: &ChatView,
        project: &'a str,
        path: &'a str,
        include_completed: bool,
    ) -> Result<Self, CommandError> {
        let known = view
            .visibility(project)?
            .into_iter()
            .map(|chat| chat.chat_id)
            .collect();
        Ok(Self {
            project,
            path,
            include_completed,
            known,
        })
    }

    /// Save what the snapshot changed and list the project's chats. The account
    /// document is only loaded when a chat in the snapshot differs from it.
    pub(crate) fn merge(
        self,
        view: &ChatView,
        snapshot: BTreeMap<EntityKey, Entry>,
    ) -> Result<LocalChatProjectHistory, CommandError> {
        let received: BTreeSet<_> = snapshot
            .keys()
            .filter_map(|id| match id {
                EntityKey::Chat(chat) => Some(chat.0.clone()),
                EntityKey::Thread(_) => None,
            })
            .collect();
        let mut chats = view.chats(received.iter().map(String::as_str))?;
        let is_news = snapshot
            .values()
            .any(|entry| merge(&mut chats, self.project, entry.clone()).is_changed());
        if is_news {
            let mut store = view.load_document()?;
            let _ = store.observe(self.project, snapshot.into_values());
            store.commit(SaveTrigger::HistoryMerge)?;
            chats = view.chats(received.iter().map(String::as_str))?;
        }

        let rows = view.visibility(self.project)?;
        let (shown, excluded) = self.partition(&rows, &received);
        let unread = shown.iter().filter(|id| !received.contains(**id));
        let local = view.chats(unread.copied())?;
        let sessions = shown
            .iter()
            .filter_map(|id| {
                let chats = if received.contains(*id) {
                    &chats
                } else {
                    &local
                };
                let record = chats.chat(self.project, id)?;
                let sidecar = chats.sidecars.get(&key(self.project, id));
                match hydrate_record(id, record, self.path, None, sidecar) {
                    Hydrated::Session(session) => Some(*session),
                    Hydrated::Deleted | Hydrated::Invalid => None,
                }
            })
            .collect();

        if !self.include_completed {
            view.set_exclusions(self.project, &excluded)?;
        }
        let mut excluded: Vec<_> = excluded.into_iter().collect();
        excluded.sort_by_key(|(_, reason)| *reason);
        Ok(LocalChatProjectHistory {
            sessions,
            excluded_ids: excluded.into_iter().map(|(id, _)| id.to_owned()).collect(),
        })
    }

    /// Split the project's chats into those to show and those hidden. A chat
    /// that existed before the read and is absent from Sacrum's answer is
    /// hidden, unless Sacrum has never seen it.
    fn partition<'r>(
        &self,
        rows: &'r [ChatVisibility],
        received: &BTreeSet<String>,
    ) -> (Vec<&'r str>, BTreeMap<&'r str, Exclusion>) {
        let eligible: BTreeSet<&str> = rows
            .iter()
            .filter(|chat| {
                chat.state == ChatState::Listed
                    && (received.contains(&chat.chat_id)
                        || chat.revision == 0
                        || !self.known.contains(&chat.chat_id))
            })
            .map(|chat| chat.chat_id.as_str())
            .collect();

        let mut shown = Vec::with_capacity(eligible.len());
        let mut excluded = BTreeMap::new();
        for chat in rows {
            let id = chat.chat_id.as_str();
            let has_parent = chat
                .discussion_parent
                .as_deref()
                .is_none_or(|parent| eligible.contains(parent));
            match chat.state {
                ChatState::Listed if eligible.contains(id) && has_parent => shown.push(id),
                ChatState::Listed => {
                    excluded.insert(id, Exclusion::Hidden);
                }
                ChatState::Deleted => {
                    excluded.insert(id, Exclusion::Deleted);
                }
                ChatState::Unreadable => {}
            }
        }
        (shown, excluded)
    }
}

#[cfg(test)]
mod bench;
#[cfg(test)]
mod properties;
#[cfg(test)]
mod reference;
#[cfg(test)]
mod tests;
