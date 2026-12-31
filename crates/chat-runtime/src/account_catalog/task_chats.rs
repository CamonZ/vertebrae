//! The saved chats of one task, read for another of the account's machines.

use super::*;
use crate::store::LocalChatStore;

/// This machine's chats for a task, most recently updated first. Discussions
/// and deleted chats are left out. Nothing is fetched or synchronized.
pub fn load_task_chats(
    store: &LocalChatStore,
    backend_identity: &str,
    user_id: &str,
    project: &CatalogProject,
    task_id: &str,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    let root = store.path().parent().ok_or_else(error)?;
    let path = state_path(root, &account_scope(backend_identity, user_id));
    let catalog = ChatView::open_in(store.clone(), &path)?.project_chats(&project.project_id)?;

    let mut chats: Vec<_> = catalog
        .records(&project.project_id)
        .filter_map(|(id, record)| {
            let EntityKey::Chat(chat) = id else {
                return None;
            };
            if record.visible()["task_id"] != task_id {
                return None;
            }
            let sidecar = catalog.sidecars.get(&key(&project.project_id, &chat.0));
            match hydrate_record(&chat.0, record, &project.path, None, sidecar) {
                Hydrated::Session(session) => Some(*session),
                Hydrated::Deleted | Hydrated::Invalid => None,
            }
        })
        .filter(|chat| chat.discussion_binding.is_none())
        .collect();
    chats.sort_by(|a, b| b.metadata.updated_at.cmp(&a.metadata.updated_at));
    Ok(chats)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BACKEND: &str = "backend";

    fn project() -> CatalogProject {
        CatalogProject {
            project_id: "project".into(),
            slug: "slug".into(),
            path: "/repo".into(),
        }
    }

    fn payload(task: &str, updated_at: &str) -> Value {
        json!({
            "metadata": {
                "label": "Chat", "title": null, "title_status": null, "harness": "claude",
                "titleUserMessageCount": 0, "createdAt": "2026-01-01T00:00:00Z",
                "updatedAt": updated_at, "messageCount": 1, "lifecycle": "idle",
                "status": "idle",
            },
            "task_id": task,
        })
    }

    #[test]
    fn only_the_accounts_live_chats_of_the_task_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalChatStore::open(dir.path().join(LOCAL_CHAT_DB_FILENAME)).unwrap();
        let mut discussion = payload("task", "2026-01-09T00:00:00Z");
        discussion["metadata"]["kind"] = json!("discussion");
        discussion["parent_chat_id"] = json!("old");
        discussion["review_thread_id"] = json!(Uuid::from_u128(7));

        let save_for = |user: &str, chats: Vec<(&str, &str, Value)>| {
            let mut catalog = Catalog::default();
            for (project, chat, payload) in chats {
                let _ = enqueue(&mut catalog, project, chat, payload);
            }
            save(
                &state_path(dir.path(), &account_scope(BACKEND, user)),
                &catalog,
            )
            .unwrap();
        };
        save_for(
            "me",
            vec![
                ("project", "old", payload("task", "2026-01-02T00:00:00Z")),
                ("project", "new", payload("task", "2026-01-03T00:00:00Z")),
                (
                    "project",
                    "other-task",
                    payload("elsewhere", "2026-01-04T00:00:00Z"),
                ),
                (
                    "project",
                    "gone",
                    json!({"deleted": true, "task_id": "task"}),
                ),
                ("project", "discussion", discussion),
                (
                    "other-project",
                    "foreign",
                    payload("task", "2026-01-05T00:00:00Z"),
                ),
            ],
        );
        save_for(
            "someone-else",
            vec![("project", "theirs", payload("task", "2026-01-06T00:00:00Z"))],
        );

        let listed = |user: &str| -> Vec<String> {
            load_task_chats(&store, BACKEND, user, &project(), "task")
                .unwrap()
                .into_iter()
                .map(|chat| chat.id)
                .collect()
        };
        assert_eq!(listed("me"), ["new", "old"]);
        assert_eq!(listed("someone-else"), ["theirs"]);
        assert!(listed("a-stranger").is_empty());
    }
}
