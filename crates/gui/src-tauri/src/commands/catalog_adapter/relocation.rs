use super::*;
use crate::local_chat::session_projection::LocalChatSessionIndexEntry;

const MOVE: &str = r#"
mutation MoveChat($machine: Uuid4!, $chat: String!, $source: Uuid4!, $destination: Uuid4!,
                  $revision: Int!, $mutation: Uuid4!) {
    moveChatCatalog(installationId: $machine, chatId: $chat, sourceProjectId: $source,
                    destinationProjectId: $destination, expectedRevision: $revision,
                    mutationId: $mutation) {
        status entries { projectId chatId revision payload }
    }
}"#;

#[derive(Deserialize)]
struct MoveResult {
    status: String,
    entries: Vec<entity::WireEntry>,
}

fn move_error(err: vertebrae_sacrum_client::SacrumClientError) -> CommandError {
    if let vertebrae_sacrum_client::SacrumClientError::GraphqlError { items, .. } = err {
        for item in items {
            match item.code.as_deref() {
                Some("not_root") => return failed("Move the parent chat instead."),
                Some("project_links") => return failed(
                    "Remove task and gate links from this conversation and its child chats first.",
                ),
                Some("review_threads") => {
                    return failed("Chats with review threads cannot move between projects.")
                }
                Some("not_found") => return failed("The chat or project is no longer available."),
                _ => {}
            }
        }
    }

    failed("Could not confirm the move. Check your connection and retry.")
}

fn failed(message: &str) -> CommandError {
    CommandError {
        message: message.into(),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn move_local_chat(
    state: tauri::State<'_, AppState>,
    chat_id: String,
    source_path: String,
    destination_id: String,
    mutation_id: String,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    let source = project_id_for_path(&state, &source_path)?;
    let destination = configured_project(state.project_config.get_projects(), &destination_id)
        .filter(|p| p.project_id != source)
        .ok_or_else(|| failed("Choose another saved project."))?;
    let mutation = Uuid::parse_str(&mutation_id).map_err(|_| error())?;
    let access = CatalogAccess::open(&state).await?.ok_or_else(error)?;
    let mut store = DurableCatalog::load(access.path(true).await?)?;
    let root = store
        .catalog()
        .chat(&source, &chat_id)
        .filter(|row| !row.tombstoned() && !row.is_pending() && row.remote.revision > 0)
        .ok_or_else(|| failed("Sync this chat before moving it."))?;

    let result: MoveResult = access
        .client
        .execute(
            MOVE,
            json!({"machine": access.machine, "chat": chat_id, "source": source,
            "destination": destination_id, "revision": root.remote.revision, "mutation": mutation}),
            "moveChatCatalog",
        )
        .await
        .map_err(move_error)?;
    access.check_connection(&state).await?;

    apply_move(&mut store, &destination, &chat_id, result)
}

fn apply_move(
    store: &mut DurableCatalog,
    destination: &crate::project_config::SavedProject,
    chat: &str,
    result: MoveResult,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    if result.status != "accepted" {
        return Err(failed(
            "The chat changed. Refresh its history and try again.",
        ));
    }
    let project = &destination.project_id;
    if !result.entries.iter().any(|entry| entry.id == chat)
        || result
            .entries
            .iter()
            .any(|entry| entry.project.as_ref() != Some(project) || entry.revision == 0)
    {
        return Err(error());
    }

    let rows = result
        .entries
        .into_iter()
        .map(|entry| entry.into_entry(EntityKind::Chat))
        .collect::<Result<Vec<_>, _>>()?;
    let _ = store.observe(project, rows.iter().cloned());
    let mut sessions = Vec::new();
    for row in rows {
        let id = row.id.to_string();
        let record = store.catalog().record(project, &row.id).ok_or_else(error)?;
        let sidecar = store.catalog().sidecars.get(&key(project, &id));
        match hydrate_record(&id, record, &destination.path, None, sidecar) {
            Hydrated::Session(session) => sessions.push(*session),
            Hydrated::Deleted => {}
            Hydrated::Invalid => return Err(error()),
        }
    }

    store.commit(SaveTrigger::RecoveryExchange)?;
    Ok(sessions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::{generators as gs, TestCase};

    #[hegel::test]
    fn move_reply_and_realtime_echo_converge(tc: TestCase) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DurableCatalog::load(dir.path().join("catalog.json")).unwrap();
        let destination = crate::project_config::SavedProject {
            project_id: "new".into(),
            slug: "new".into(),
            path: "/new".into(),
        };
        let mut entries = Vec::new();
        let count = tc.draw(gs::integers::<u8>().min_value(1).max_value(8));
        for n in 0..count {
            let id = n.to_string();
            let mut payload = super::super::tests::payload(n);
            if n > 0 {
                payload["parent_chat_id"] = json!("0");
            }
            let original = Entry {
                id: EntityKey::chat(&id),
                revision: 1,
                payload: payload.clone(),
            };
            let _ = store.observe("old", [original.clone()]);
            let _ = store.apply(|catalog| {
                catalog.sidecars.insert(
                    key("old", &id),
                    migration::Sidecar {
                        project_path: Some("/old".into()),
                        association: Some(json!({"worktreePath":"/old/work","branch":"feature"})),
                        steering_turn_ids: Some(BTreeMap::from([("turn".into(), "native".into())])),
                        gate: None,
                        discussion: None,
                    },
                );
                Mutation::Changed
            });
            if tc.draw(gs::booleans()) {
                let _ = store.observe(
                    "new",
                    [Entry {
                        revision: 2,
                        ..original
                    }],
                );
            }
            entries.push(json!({"chatId":id, "projectId":"new", "revision":2, "payload":payload}));
        }

        let reply = json!({"status":"accepted","entries":entries});
        for _ in 0..2 {
            let result = serde_json::from_value(reply.clone()).unwrap();
            let sessions = apply_move(&mut store, &destination, "0", result).unwrap();
            assert_eq!(sessions.len(), usize::from(count));
            store.reload().unwrap();
            for session in sessions {
                assert_eq!(session.project_path.as_deref(), Some("/new"));
                assert_eq!(session.steering_turn_ids.unwrap()["turn"], "native");
                assert!(session.association.unwrap()["worktreePath"].is_null());
                assert!(store.catalog().chat("old", &session.id).is_none());
                assert_eq!(
                    store
                        .catalog()
                        .chat("new", &session.id)
                        .unwrap()
                        .remote
                        .revision,
                    2
                );
            }
        }
    }
}
