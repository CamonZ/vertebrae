//! Property, model, and workload tests for catalog disk-write reduction,
//! batched delivery crash recovery, and on-demand reconciliation diagnostics.

use super::{
    apply_entry, apply_local_projection, deliver, enqueue, expected_diagnostic, installation, key,
    load, project_session,
    tests::{payload, provision},
    write_expected_diagnostic, ChatView, DurableCatalog, EntityKey, Entry, HistoryQuery, Mutation,
    SaveTrigger, SyncRequest,
};
use super::{CatalogMetadata, LocalChatActivityStatus, LocalChatSessionIndexEntry};
use hegel::{generators as gs, HealthCheck, TestCase};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{Arc, Mutex},
};
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

/// When the account document was last written.
fn saved_at(path: &Path) -> String {
    rusqlite::Connection::open(path.with_file_name(crate::store::LOCAL_CHAT_DB_FILENAME))
        .unwrap()
        .query_row(
            "SELECT updated_at FROM catalog_sidecars WHERE kind='catalog_document'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn make_session(project_path: &str, id: &str, label: &str) -> LocalChatSessionIndexEntry {
    LocalChatSessionIndexEntry {
        id: id.into(),
        project_path: Some(project_path.into()),
        metadata: CatalogMetadata {
            permission_mode: None,
            label: label.into(),
            title: Some(format!("Title {label}")),
            title_status: None,
            title_confidence: None,
            title_user_message_count: 1,
            harness: crate::LocalChatHarnessKind::Claude,
            provider_id: None,
            model: Some("claude-sonnet".into()),
            selected_model_id: None,
            selected_reasoning_effort: None,
            selected_speed_tier: None,
            selected_personality: None,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),

            provider_resume_id: None,
            provider_parent_resume_id: None,
            thread_total_tokens: None,
            message_count: 1,
            has_user_message: Some(true),
            lifecycle: "idle".into(),
            status: "open".into(),
        },
        activity_status: LocalChatActivityStatus::Idle,

        association: None,
        gate: None,
        parent_chat_id: None,
        discussion_binding: None,
        steering_turn_ids: None,
        queued_messages: None,
    }
}

/// Independent oracle reconstructing the expected reconciliation diagnostic
/// directly from the raw persisted JSON catalog file on disk.
fn independent_diagnostic_oracle(root: &Path, catalog_path: &Path) -> Value {
    let raw: Value = serde_json::from_slice(
        &crate::account_catalog::transport_read(catalog_path)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    let mut projects = Vec::new();
    let mut pending = Vec::new();
    let mut conflicted = Vec::new();
    let mut pending_threads = Vec::new();
    let mut conflicted_threads = Vec::new();
    let mut rejected = Vec::new();

    if let Some(map) = raw["projects"].as_object() {
        for (project_id, records) in map {
            let mut entries = Vec::new();
            for (entity_key, record) in records.as_object().unwrap() {
                let desired = record.get("desired").filter(|v| !v.is_null());
                let visible = desired.unwrap_or(&record["remote"]["payload"]);
                let is_conflicted = record["conflicted"].as_bool().unwrap_or(false);
                let rejection = record.get("rejection_code").and_then(Value::as_str);

                if let Some(chat_id) = entity_key.strip_prefix("chat:") {
                    entries.push(json!({
                        "chat_id": chat_id,
                        "revision": record["remote"]["revision"],
                        "payload": visible,
                    }));
                    if desired.is_some() {
                        pending.push(json!(chat_id));
                    }
                    if is_conflicted {
                        conflicted.push(json!(chat_id));
                    }
                    if let Some(code) = rejection {
                        rejected.push(json!({
                            "project_id": project_id,
                            "chat_id": chat_id,
                            "code": code,
                        }));
                    }
                } else if let Some(thread_id) = entity_key.strip_prefix("thread:") {
                    if desired.is_some() {
                        pending_threads.push(json!(thread_id));
                    }
                    if is_conflicted {
                        conflicted_threads.push(json!(thread_id));
                    }
                    if let Some(code) = rejection {
                        rejected.push(json!({
                            "project_id": project_id,
                            "thread_id": thread_id,
                            "code": code,
                        }));
                    }
                }
            }
            if !entries.is_empty() {
                projects.push(json!({
                    "project_id": project_id,
                    "entries": entries,
                }));
            }
        }
    }

    let installation_id = installation(root).unwrap();
    let migration_pending: Vec<_> = raw["migration"]["pending"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    json!({
        "installation_id": installation_id,
        "projects": projects,
        "pending": pending,
        "conflicted": conflicted,
        "pending_threads": pending_threads,
        "conflicted_threads": conflicted_threads,
        "rejected": rejected,
        "unmapped": raw["unmapped"],
        "migration_version": raw["migration"]["version"],
        "migration_pending": migration_pending,
        "migration_verified": raw["migration"]["verified"],
        "annotations_retained": raw["annotations"],
    })
}

#[hegel::test(suppress_health_check = [HealthCheck::TooSlow])]
fn write_reduction_model_preserves_state_and_elides_noop_saves(tc: TestCase) {
    let dir = tempfile::tempdir().unwrap();
    provision(dir.path());
    let path = dir.path().join(crate::account_catalog::TEST_DOCUMENT);
    super::save(&path, &super::Catalog::default()).unwrap();
    let mut store = DurableCatalog::load(path.clone()).unwrap();

    // Independent oracle tracking per-(project, chat) remote revision, remote payload,
    // and latest desired payload.
    let mut oracle_remote: BTreeMap<(String, String), (u64, Value)> = BTreeMap::new();
    let mut oracle_desired: BTreeMap<(String, String), Value> = BTreeMap::new();

    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(28));
    for step in 0..steps {
        let project = if tc.draw(gs::booleans()) { "p0" } else { "p1" };
        let project_path = format!("/work/{project}");
        let chat = format!("{project}-c{}", tc.draw(gs::integers::<u8>().max_value(2)));
        let op = tc.draw(gs::integers::<u8>().max_value(6));

        match op {
            // 0: New or modified local projection.
            0 => {
                let label = format!("v{}", tc.draw(gs::integers::<u8>().max_value(4)));
                let session = make_session(&project_path, &chat, &label);
                let proj = project_session(&session, None);
                let is_tombstoned = oracle_remote
                    .get(&(project.into(), chat.clone()))
                    .is_some_and(|(_, p)| p["deleted"] == true)
                    || oracle_desired
                        .get(&(project.into(), chat.clone()))
                        .is_some_and(|p| p["deleted"] == true);
                let visible_before = oracle_desired
                    .get(&(project.into(), chat.clone()))
                    .or_else(|| {
                        oracle_remote
                            .get(&(project.into(), chat.clone()))
                            .map(|(_, p)| p)
                    })
                    .cloned();

                let refs = [&session];
                let edit = SyncRequest::Edit {
                    deleted_ids: &[],
                    changed_ids: Some(std::slice::from_ref(&chat)),
                };
                let _ = store.apply(|catalog| {
                    apply_local_projection(catalog, dir.path(), project, &refs, &edit)
                });
                store.commit(SaveTrigger::LocalEdit).unwrap();
                let saves = store.take_saves();

                if !is_tombstoned && visible_before.as_ref() != Some(&proj) {
                    oracle_desired.insert((project.into(), chat.clone()), proj);
                    assert_eq!(saves.len(), 1);
                    assert_eq!(saves[0].0, SaveTrigger::LocalEdit);
                }

                // Repeating the exact same local projection MUST produce zero saves.
                let repeated = store.apply(|catalog| {
                    apply_local_projection(catalog, dir.path(), project, &refs, &edit)
                });
                assert_eq!(repeated, Mutation::Unchanged);
                assert!(!store.commit(SaveTrigger::LocalEdit).unwrap());
                assert!(store.take_saves().is_empty());
            }
            // 1: Unchanged history merge (must cause zero replacements on repeat).
            1 => {
                let include_completed = tc.draw(gs::booleans());
                let mut snapshot = BTreeMap::new();
                for ((p, c), (rev, pay)) in &oracle_remote {
                    if p == project {
                        snapshot.insert(
                            EntityKey::chat(c),
                            Entry {
                                id: EntityKey::chat(c),
                                revision: *rev,
                                payload: pay.clone(),
                            },
                        );
                    }
                }
                for pass in 0..2 {
                    let view = ChatView::open(&path).unwrap();
                    let query =
                        HistoryQuery::begin(&view, project, &project_path, include_completed)
                            .unwrap();
                    let before = saved_at(&path);
                    query.merge(&view, snapshot.clone()).unwrap();
                    if pass == 1 {
                        assert_eq!(saved_at(&path), before);
                    }
                    store.reload().unwrap();
                }
            }
            // 2: Newer remote CDC event + duplicate/stale replay.
            2 => {
                let current_rev = oracle_remote
                    .get(&(project.into(), chat.clone()))
                    .map(|(r, _)| *r)
                    .unwrap_or(0);
                let current_deleted = oracle_remote
                    .get(&(project.into(), chat.clone()))
                    .is_some_and(|(_, p)| p["deleted"] == true);
                if current_deleted {
                    continue;
                }
                let next_rev = current_rev + 1;
                let mut remote_payload = payload((step % 200) as u8);
                if tc.draw(gs::booleans()) && next_rev > 1 {
                    remote_payload["deleted"] = json!(true);
                }
                let entry = Entry {
                    id: EntityKey::chat(&chat),
                    revision: next_rev,
                    payload: remote_payload.clone(),
                };
                let _ = apply_entry(&mut store, project, entry.clone()).unwrap();
                let saves = store.take_saves();
                assert_eq!(saves.len(), 1);
                assert_eq!(saves[0].0, SaveTrigger::RealtimeCdc);

                if remote_payload["deleted"] == true
                    || oracle_desired.get(&(project.into(), chat.clone())) == Some(&remote_payload)
                {
                    oracle_desired.remove(&(project.into(), chat.clone()));
                }
                oracle_remote.insert((project.into(), chat.clone()), (next_rev, remote_payload));

                // Duplicate CDC event MUST cause zero replacements.
                assert!(!apply_entry(&mut store, project, entry).unwrap());
                assert!(store.take_saves().is_empty());

                // Stale CDC event MUST also cause zero replacements.
                if next_rev > 1 {
                    let stale = Entry {
                        id: EntityKey::chat(&chat),
                        revision: next_rev - 1,
                        payload: payload(0),
                    };
                    assert!(!apply_entry(&mut store, project, stale).unwrap());
                    assert!(store.take_saves().is_empty());
                }
            }
            // 3: Explicit deletion (tombstone) + repeated deletion.
            3 => {
                let exists = store.catalog().chat(project, &chat).is_some();
                let delete = SyncRequest::Edit {
                    deleted_ids: std::slice::from_ref(&chat),
                    changed_ids: None,
                };
                let _ = store.apply(|catalog| {
                    apply_local_projection(catalog, dir.path(), project, &[], &delete)
                });
                store.commit(SaveTrigger::LocalEdit).unwrap();
                let _ = store.take_saves();
                if exists {
                    if let Some(desired) = store
                        .catalog()
                        .chat(project, &chat)
                        .and_then(|record| record.desired())
                        .cloned()
                    {
                        oracle_desired.insert((project.into(), chat.clone()), desired);
                    }
                }
                // Repeated deletion MUST cause zero replacements.
                let repeated = store.apply(|catalog| {
                    apply_local_projection(catalog, dir.path(), project, &[], &delete)
                });
                assert_eq!(repeated, Mutation::Unchanged);
                assert!(!store.commit(SaveTrigger::LocalEdit).unwrap());
                assert!(store.take_saves().is_empty());
            }
            // 4: Restart (reload from disk) & verify state against oracle.
            4 => {
                store.reload().unwrap();
                assert!(store.take_saves().is_empty());
                for ((p, c), (rev, pay)) in &oracle_remote {
                    let record = store.catalog().chat(p, c).expect("persisted remote record");
                    assert_eq!(record.remote.revision, *rev);
                    assert_eq!(&record.remote.payload, pay);
                }
                for ((p, c), desired) in &oracle_desired {
                    let record = store
                        .catalog()
                        .chat(p, c)
                        .expect("persisted pending intent");
                    assert_eq!(record.desired(), Some(desired));
                }
            }
            // 5..=6: Verify routine sync never wrote expected.json, and on-demand diagnostic matches oracle.
            _ => {
                assert!(!path.with_extension("expected.json").exists());
                let diag = expected_diagnostic(dir.path(), store.catalog()).unwrap();
                let oracle = independent_diagnostic_oracle(dir.path(), &path);
                assert_eq!(diag, oracle);
            }
        }
    }

    // Final on-demand diagnostic write check.
    assert!(!path.with_extension("expected.json").exists());
    let expected_path = write_expected_diagnostic(&path, store.catalog()).unwrap();
    let written: Value = serde_json::from_slice(&fs::read(expected_path).unwrap()).unwrap();
    assert_eq!(written, independent_diagnostic_oracle(dir.path(), &path));
}

#[derive(Default)]
struct FakeBackend {
    // (project, chat) -> (revision, payload, last_mutation_id)
    rows: BTreeMap<(String, String), (u64, Value, String)>,
}

impl FakeBackend {
    fn put(
        &mut self,
        project: &str,
        chat: &str,
        expected_rev: u64,
        mutation_id: &str,
        payload: Value,
    ) -> Value {
        let key = (project.to_owned(), chat.to_owned());
        if let Some((rev, existing_payload, last_mut)) = self.rows.get(&key) {
            if last_mut == mutation_id {
                return json!({
                    "data": {
                        "putChatCatalog": {
                            "status": "accepted",
                            "entry": {"id": chat, "revision": rev, "payload": existing_payload}
                        }
                    }
                });
            }
            if *rev != expected_rev {
                return json!({
                    "data": {
                        "putChatCatalog": {
                            "status": "conflict",
                            "entry": {"id": chat, "revision": rev, "payload": existing_payload}
                        }
                    }
                });
            }
            let next_rev = rev + 1;
            self.rows
                .insert(key, (next_rev, payload.clone(), mutation_id.to_owned()));
            return json!({
                "data": {
                    "putChatCatalog": {
                        "status": "accepted",
                        "entry": {"id": chat, "revision": next_rev, "payload": payload}
                    }
                }
            });
        }

        if expected_rev != 0 {
            return json!({
                "data": {
                    "putChatCatalog": {
                        "status": "conflict",
                        "entry": null
                    }
                }
            });
        }
        self.rows
            .insert(key, (1, payload.clone(), mutation_id.to_owned()));
        json!({
            "data": {
                "putChatCatalog": {
                    "status": "accepted",
                    "entry": {"id": chat, "revision": 1, "payload": payload}
                }
            }
        })
    }
}

#[hegel::test(suppress_health_check = [HealthCheck::TooSlow])]
fn batched_delivery_bounds_writes_and_recovers_from_lost_ack_crash(tc: TestCase) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let simulate_crash = tc.draw(gs::booleans());
    let delete_last = tc.draw(gs::booleans());

    runtime.block_on(async {
        let backend = Arc::new(Mutex::new(FakeBackend::default()));
        let server = MockServer::start().await;
        let backend_handle = backend.clone();
        Mock::given(matchers::method("POST"))
            .respond_with(move |req: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                let vars = &body["variables"];
                let project = vars["p"].as_str().unwrap();
                let chat = vars["c"].as_str().unwrap();
                let rev = vars["r"].as_u64().unwrap();
                let mutation_id = vars["n"].as_str().unwrap();
                let payload: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
                let reply =
                    backend_handle
                        .lock()
                        .unwrap()
                        .put(project, chat, rev, mutation_id, payload);
                ResponseTemplate::new(200).set_body_json(reply)
            })
            .mount(&server)
            .await;

        let client = GraphqlClient::new(SacrumConfig {
            base_url: server.uri(),
            api_token: "token".into(),
            project_id: "project".into(),
        });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(crate::account_catalog::TEST_DOCUMENT);
        let mut store = DurableCatalog::load(path.clone()).unwrap();

        let mut expected_payloads = BTreeMap::new();
        for i in 0..count {
            let chat_id = format!("chat-{i}");
            let mut p = payload(i as u8);
            if delete_last && i + 1 == count {
                p["deleted"] = json!(true);
            }
            assert_eq!(
                store.apply(|catalog| enqueue(catalog, "project", &chat_id, p.clone())),
                Mutation::Changed
            );
            expected_payloads.insert(chat_id, p);
        }
        store.commit(SaveTrigger::LocalEdit).unwrap();
        let pre_delivery_bytes = crate::account_catalog::transport_read(&path)
            .unwrap()
            .unwrap();
        let _ = store.take_saves();

        // Deliver the entire batch: must perform at most 1 catalog replacement.
        let sent = deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap();
        assert_eq!(sent, count);
        let saves = store.take_saves();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].0, SaveTrigger::DeliveryBatch);
        assert!(!path.with_extension("expected.json").exists());

        if simulate_crash {
            // Simulate a crash after Sacrum committed all mutations but before
            // the client persisted the DeliveryBatch replacement.
            crate::account_catalog::transport_write(&path, &pre_delivery_bytes).unwrap();
            store.reload().unwrap();
            let _ = store.take_saves();

            let retried = deliver(&client, "project", "machine", &mut store)
                .await
                .unwrap();
            assert_eq!(retried, count);
            let retry_saves = store.take_saves();
            assert_eq!(retry_saves.len(), 1);
            assert_eq!(retry_saves[0].0, SaveTrigger::DeliveryBatch);
        }

        let server_state = backend.lock().unwrap();
        let persisted = load(&path).unwrap();
        for (chat_id, expected_payload) in &expected_payloads {
            let (server_rev, server_payload, _) = server_state
                .rows
                .get(&("project".into(), chat_id.clone()))
                .expect("committed on server");
            assert_eq!(*server_rev, 1);
            assert_eq!(server_payload, expected_payload);

            let record = persisted
                .chat("project", chat_id)
                .expect("persisted on disk");
            assert!(!record.is_pending());
            assert_eq!(record.remote.revision, 1);
            assert_eq!(&record.remote.payload, expected_payload);
            assert_eq!(
                store
                    .catalog()
                    .chat("project", chat_id)
                    .unwrap()
                    .remote
                    .revision,
                1
            );
        }

        // Delivering again with an empty outbox causes zero replacements.
        let sent_again = deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap();
        assert_eq!(sent_again, 0);
        assert!(store.take_saves().is_empty());
    });
}

#[tokio::test]
async fn representative_workload_reports_saves_and_bytes_by_trigger() {
    let backend = Arc::new(Mutex::new(FakeBackend::default()));
    let server = MockServer::start().await;
    let backend_handle = backend.clone();
    Mock::given(matchers::method("POST"))
        .respond_with(move |req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).unwrap();
            let vars = &body["variables"];
            let project = vars["p"].as_str().unwrap();
            let chat = vars["c"].as_str().unwrap();
            let rev = vars["r"].as_u64().unwrap();
            let mutation_id = vars["n"].as_str().unwrap();
            let payload: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
            let reply =
                backend_handle
                    .lock()
                    .unwrap()
                    .put(project, chat, rev, mutation_id, payload);
            ResponseTemplate::new(200).set_body_json(reply)
        })
        .mount(&server)
        .await;

    let client = GraphqlClient::new(SacrumConfig {
        base_url: server.uri(),
        api_token: "token".into(),
        project_id: "project-0".into(),
    });

    let dir = tempfile::tempdir().unwrap();
    provision(dir.path());
    let path = dir.path().join(crate::account_catalog::TEST_DOCUMENT);

    // Seed a realistic 5-project catalog with 40 chats per project (200 chats total).
    let mut store = DurableCatalog::load(path.clone()).unwrap();
    let project_count = 5usize;
    let chats_per_project = 40usize;
    let mut all_sessions = Vec::new();
    let mut initial_snapshot = BTreeMap::new();

    let _ = store.apply(|catalog| {
        for p in 0..project_count {
            let project_id = format!("project-{p}");
            let project_path = format!("/work/{project_id}");
            for c in 0..chats_per_project {
                let chat_id = format!("p{p}-chat-{c:03}");
                let session = make_session(&project_path, &chat_id, &format!("Session {p}-{c}"));
                let proj = project_session(&session, None);
                let record = catalog.upsert(&project_id, &EntityKey::chat(&chat_id));
                record.remote.revision = 1;
                record.remote.payload = proj.clone();
                let _ = super::update(
                    &mut catalog.sidecars,
                    key(&project_id, &chat_id),
                    super::migration::from_session(&session),
                );
                let _ = super::update(
                    &mut catalog.annotations,
                    key(&project_id, &chat_id),
                    super::migration::AnnotationInventory::default(),
                );
                catalog
                    .migration
                    .verified
                    .insert(key(&project_id, &chat_id));
                backend.lock().unwrap().rows.insert(
                    (project_id.clone(), chat_id.clone()),
                    (1, proj.clone(), "seed".into()),
                );
                if p == 0 {
                    initial_snapshot.insert(
                        EntityKey::chat(&chat_id),
                        Entry {
                            id: EntityKey::chat(&chat_id),
                            revision: 1,
                            payload: proj,
                        },
                    );
                }
                all_sessions.push((project_id.clone(), session));
            }
        }
        catalog.migration.version = super::migration::VERSION;
        Mutation::Changed
    });
    store.commit(SaveTrigger::LocalEdit).unwrap();
    let _ = store.take_saves();

    let catalog_bytes = crate::account_catalog::transport_read(&path)
        .unwrap()
        .unwrap()
        .len();
    let expected_bytes =
        serde_json::to_vec(&expected_diagnostic(dir.path(), store.catalog()).unwrap())
            .unwrap()
            .len();

    // 1. 5x unchanged history merges for project-0.
    let before_reads = saved_at(&path);
    for _ in 0..5 {
        let view = ChatView::open(&path).unwrap();
        HistoryQuery::begin(&view, "project-0", "/work/project-0", false)
            .unwrap()
            .merge(&view, initial_snapshot.clone())
            .unwrap();
    }
    assert_eq!(saved_at(&path), before_reads);

    // 2. 5x repeated unchanged local projections across all 5 projects.
    let no_filter = SyncRequest::Edit {
        deleted_ids: &[],
        changed_ids: None,
    };
    for _ in 0..5 {
        for p in 0..project_count {
            let project_id = format!("project-{p}");
            let refs: Vec<_> = all_sessions
                .iter()
                .filter(|(pid, _)| pid == &project_id)
                .map(|(_, s)| s)
                .collect();
            let _ = store.apply(|catalog| {
                apply_local_projection(catalog, dir.path(), &project_id, &refs, &no_filter)
            });
            store.commit(SaveTrigger::LocalEdit).unwrap();
        }
    }

    // 3. 5x duplicate realtime CDC events.
    let dup_entry = initial_snapshot.values().next().unwrap().clone();
    for _ in 0..5 {
        assert!(!apply_entry(&mut store, "project-0", dup_entry.clone()).unwrap());
    }

    // 4. 1 real local edit in project-0 + delivery ack.
    let mut edited = all_sessions[0].1.clone();
    edited.metadata.label = "Updated title".into();
    let edited_refs = [&edited];
    let single_edit = SyncRequest::Edit {
        deleted_ids: &[],
        changed_ids: Some(std::slice::from_ref(&edited.id)),
    };
    assert_eq!(
        store.apply(|catalog| {
            apply_local_projection(catalog, dir.path(), "project-0", &edited_refs, &single_edit)
        }),
        Mutation::Changed
    );
    store.commit(SaveTrigger::LocalEdit).unwrap();
    assert_eq!(
        deliver(&client, "project-0", "machine", &mut store)
            .await
            .unwrap(),
        1
    );

    // 5. 10 offline edits in project-0 + reconnect batch delivery.
    let mut batch_sessions = Vec::new();
    let mut batch_ids = Vec::new();
    for i in 1..=10 {
        let mut s = all_sessions[i].1.clone();
        s.metadata.label = format!("Offline edit {i}");
        batch_ids.push(s.id.clone());
        batch_sessions.push(s);
    }
    let batch_refs: Vec<_> = batch_sessions.iter().collect();
    let batch_edit = SyncRequest::Edit {
        deleted_ids: &[],
        changed_ids: Some(&batch_ids),
    };
    assert_eq!(
        store.apply(|catalog| {
            apply_local_projection(catalog, dir.path(), "project-0", &batch_refs, &batch_edit)
        }),
        Mutation::Changed
    );
    store.commit(SaveTrigger::LocalEdit).unwrap();
    assert_eq!(
        deliver(&client, "project-0", "machine", &mut store)
            .await
            .unwrap(),
        10
    );

    let events = store.take_saves();
    let mut by_trigger: BTreeMap<SaveTrigger, (usize, usize)> = BTreeMap::new();
    for (trigger, bytes) in &events {
        let entry = by_trigger.entry(*trigger).or_default();
        entry.0 += 1;
        entry.1 += *bytes;
    }

    assert!(!path.with_extension("expected.json").exists());
    assert_eq!(by_trigger.get(&SaveTrigger::HistoryMerge), None);
    assert_eq!(by_trigger.get(&SaveTrigger::RealtimeCdc), None);
    assert_eq!(
        by_trigger.get(&SaveTrigger::LocalEdit).map(|e| e.0),
        Some(2)
    );
    assert_eq!(
        by_trigger.get(&SaveTrigger::DeliveryBatch).map(|e| e.0),
        Some(2)
    );
    assert_eq!(events.len(), 4);

    let after_bytes: usize = events.iter().map(|(_, b)| *b).sum();
    let before_saves = 5 + (5 * project_count) + (project_count + 1) + (project_count + 10);
    let before_bytes = before_saves * (catalog_bytes + expected_bytes);
    eprintln!(
        "workload summary: catalog={catalog_bytes}B expected={expected_bytes}B | \
         before: {before_saves} catalog + {before_saves} expected.json ({} files, {before_bytes}B) | \
         after: {} catalog + 0 expected.json ({after_bytes}B) | by_trigger={by_trigger:?}",
        before_saves * 2,
        events.len(),
    );
    assert!(after_bytes * 10 < before_bytes);
}

#[hegel::test(suppress_health_check = [HealthCheck::TooSlow])]
fn latest_chat_revision_owns_the_session_across_restarts(tc: TestCase) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(crate::account_catalog::TEST_DOCUMENT);
    let mut store = DurableCatalog::load(path.clone()).unwrap();
    let session = make_session("/a", "chat", "original");
    let mut latest = 0;
    let mut owner = "a";

    let _ = store.apply(|catalog| {
        apply_local_projection(
            catalog,
            dir.path(),
            owner,
            &[&session],
            &SyncRequest::Recover,
        )
    });
    store.commit(SaveTrigger::LocalEdit).unwrap();

    let revisions = (0..12).map(|_| tc.draw(gs::integers::<u8>().min_value(1).max_value(9)));
    for revision in [1, 2, 1].into_iter().chain(revisions) {
        let project = if revision % 2 == 0 { "b" } else { "a" };
        let entry = Entry {
            id: EntityKey::chat("chat"),
            revision: u64::from(revision),
            payload: payload(revision),
        };
        let changed = apply_entry(&mut store, project, entry).unwrap();
        assert_eq!(changed, revision > latest);

        if revision > latest {
            latest = revision;
            owner = project;
        }

        store.reload().unwrap();
        let other = if owner == "a" { "b" } else { "a" };
        let stale = make_session(&format!("/{other}"), "chat", "stale");
        let edit = SyncRequest::Edit {
            deleted_ids: &[],
            changed_ids: None,
        };
        let mutation = store
            .apply(|catalog| apply_local_projection(catalog, dir.path(), other, &[&stale], &edit));

        assert_eq!(mutation, Mutation::Unchanged);
        let catalog = store.catalog();
        assert!(catalog.chat(other, "chat").is_none());
        assert_eq!(
            catalog.chat(owner, "chat").unwrap().visible(),
            &payload(latest)
        );
        assert!(catalog.sidecars.contains_key(&key(owner, "chat")));
        assert!(!catalog.sidecars.contains_key(&key(other, "chat")));
    }
}
