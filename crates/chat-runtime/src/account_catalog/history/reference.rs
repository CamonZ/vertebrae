//! The full scan that history reads replaced: decode the whole account
//! document, hydrate every chat of the project, then drop the hidden ones.
//! Tests compare the visibility projection with it, benchmarks time it.

use super::super::*;

pub(super) struct FullScan {
    pub history: LocalChatProjectHistory,
    pub rows_hydrated: usize,
}

pub(super) fn known_ids(catalog: &Catalog, project: &str) -> BTreeSet<EntityKey> {
    catalog.records(project).map(|(id, _)| id.clone()).collect()
}

/// Merge `snapshot` into `catalog` and list the project's chats. `known` holds
/// the rows that existed before the snapshot was requested.
pub(super) fn read(
    catalog: &mut Catalog,
    project: &str,
    path: &str,
    mut known: BTreeSet<EntityKey>,
    snapshot: &BTreeMap<EntityKey, Entry>,
) -> FullScan {
    known.retain(|id| !snapshot.contains_key(id));
    for entry in snapshot.values() {
        let _ = merge(catalog, project, entry.clone());
    }

    let mut sessions = Vec::new();
    let rows_hydrated = hydrate(catalog, project, path, &mut sessions);
    let eligible: BTreeSet<_> = sessions
        .iter()
        .filter(|session| {
            let id = EntityKey::chat(&session.id);
            !known.contains(&id)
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
    FullScan {
        history: LocalChatProjectHistory {
            sessions,
            excluded_ids,
        },
        rows_hydrated,
    }
}

/// Searches and retains the whole vector once per record.
pub(super) fn hydrate(
    catalog: &Catalog,
    project: &str,
    path: &str,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
) -> usize {
    let mut rows = 0;
    for (id, record) in catalog.records(project) {
        let EntityKey::Chat(chat) = id else {
            continue;
        };
        rows += 1;
        let previous = sessions.iter().find(|s| s.id == chat.0);
        let sidecar = catalog.sidecars.get(&key(project, &chat.0));
        let hydrated = hydrate_record(&chat.0, record, path, previous, sidecar);
        if matches!(hydrated, Hydrated::Invalid) {
            continue;
        }
        sessions.retain(|s| s.id != chat.0);
        if let Hydrated::Session(session) = hydrated {
            sessions.push(*session);
        }
    }
    rows
}
