#![allow(unused_must_use)]

use super::super::{
    apply_entry, deliver_catalog as deliver, deliver_or_log, enqueue, enqueue_entity,
    entity::fetch_pages,
    exchange,
    history::HistoryQuery,
    load, merge, save,
    storage::{decode, encode, retry_rejections},
    tests::{accept, empty_thread_snapshot, payload},
    write_expected_diagnostic, Catalog, DurableCatalog, EntityKey, EntityKind, Entry,
    ReviewThreadInput, SaveTrigger, ThreadId,
};
use super::*;
use hegel::{generators as gs, TestCase};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use vertebrae_sacrum_client::SacrumConfig;
use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

async fn server(
    respond: impl Fn(&Value) -> ResponseTemplate + Send + Sync + 'static,
) -> (MockServer, GraphqlClient) {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            if body["query"].as_str().unwrap().contains("reviewThreads(") {
                return empty_thread_snapshot();
            }
            respond(&body)
        })
        .mount(&server)
        .await;
    let client = GraphqlClient::new(SacrumConfig {
        base_url: server.uri(),
        api_token: "fixture".into(),
        project_id: "project".into(),
    });
    (server, client)
}

async fn writes(server: &MockServer) -> Vec<(String, String, String)> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter_map(|request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let vars = &body["variables"];
            Some((
                vars["p"].as_str()?.into(),
                vars["c"].as_str()?.into(),
                vars["n"].as_str()?.into(),
            ))
        })
        .collect()
}

async fn write_ids(server: &MockServer) -> Vec<String> {
    writes(server)
        .await
        .into_iter()
        .map(|(_, chat, _)| chat)
        .collect()
}

fn json_ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

fn accepted(body: &Value) -> ResponseTemplate {
    json_ok(json!({"data": accept(body, 1)}))
}

fn error_response(message: &str, code: Option<&str>) -> ResponseTemplate {
    let err = match code {
        Some(code) => json!({"message": message, "code": code}),
        None => json!({"message": message}),
    };
    json_ok(json!({"errors": [err]}))
}

fn catalog_response(entries: Value) -> ResponseTemplate {
    json_ok(json!({"data": {"chatCatalog": {"entries": entries, "nextCursor": null}}}))
}

fn catalog_file(catalog: &Catalog) -> (tempfile::TempDir, PathBuf, DurableCatalog) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(crate::account_catalog::TEST_DOCUMENT);
    save(&path, catalog).unwrap();
    let store = DurableCatalog::load(path.clone()).unwrap();
    (dir, path, store)
}

fn expected_diagnostics(path: &Path, catalog: &Catalog) -> Value {
    assert!(!path.with_extension("expected.json").exists());
    let expected_path = write_expected_diagnostic(path, catalog).unwrap();
    serde_json::from_slice(&fs::read(expected_path).unwrap()).unwrap()
}

fn thread_key(uuid: Uuid) -> EntityKey {
    EntityKey::Thread(ThreadId(uuid))
}

fn discussion_payload(id: u8, parent: &str) -> Value {
    let mut value = payload(id);
    value["metadata"]["kind"] = json!("discussion");
    value["parent_chat_id"] = json!(parent);
    value
}

fn deleted_payload(mut value: Value) -> Value {
    value["deleted"] = json!(true);
    value
}

fn merge_entry(
    catalog: &mut Catalog,
    project: &str,
    id: &EntityKey,
    revision: u64,
    payload: Value,
) -> super::super::Mutation {
    merge(
        catalog,
        project,
        Entry {
            id: id.clone(),
            revision,
            payload,
        },
    )
}

fn thread_payload(parent: &str) -> Value {
    json!({"parent_chat_id": parent, "path": "src/lib.rs", "deleted": false})
}

fn linked_discussion(parent: &str, thread: Uuid) -> Value {
    let mut discussion = discussion_payload(1, parent);
    discussion["review_thread_id"] = json!(thread);
    discussion
}

fn accept_catalog_entry(body: &Value) -> ResponseTemplate {
    if body["query"].as_str().unwrap().contains("putReviewThread") {
        let vars = &body["variables"];
        let payload: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
        return json_ok(json!({
            "data": {"putReviewThread": {"status": "accepted", "entry": {
                "threadId": vars["c"],
                "revision": vars["r"].as_u64().unwrap() + 1,
                "payload": payload
            }}}
        }));
    }
    accepted(body)
}

#[tokio::test]
async fn contracted_rejections_are_persisted_and_other_writes_continue() {
    for rejected_mask in 0..16 {
        let (server, client) = server(move |body| {
            let chat: u8 = body["variables"]["c"].as_str().unwrap().parse().unwrap();
            if rejected_mask & (1 << chat) != 0 {
                let code = if chat % 2 == 0 {
                    "invalid_payload"
                } else {
                    "not_found"
                };
                return error_response("rejected", Some(code));
            }
            accepted(body)
        })
        .await;
        let mut catalog = Catalog::default();
        for chat in 0..4 {
            let project = if chat < 2 { "project" } else { "other" };
            enqueue(&mut catalog, project, &chat.to_string(), payload(chat));
        }
        let (_dir, path, mut store) = catalog_file(&catalog);
        for project in ["project", "other"] {
            deliver(&client, project, "machine", &mut store)
                .await
                .unwrap();
        }

        assert_eq!(write_ids(&server).await, ["0", "1", "2", "3"]);
        let catalog = load(&path).unwrap();
        let diagnostics = expected_diagnostics(&path, &catalog);
        for chat in 0..4 {
            let project = if chat < 2 { "project" } else { "other" };
            let record = catalog.chat(project, &chat.to_string()).unwrap();
            if rejected_mask & (1 << chat) == 0 {
                assert_eq!(record.remote.payload, payload(chat));
                assert!(record.desired().is_none());
            } else {
                let code = if chat % 2 == 0 {
                    "invalid_payload"
                } else {
                    "not_found"
                };
                assert_eq!(record.desired(), Some(&payload(chat)));
                assert!(diagnostics["rejected"].as_array().unwrap().contains(
                    &json!({"project_id": project, "chat_id": chat.to_string(), "code": code})
                ));
            }
        }
    }
}

#[tokio::test]
async fn transport_errors_preserve_unsent_intents_after_partial_delivery() {
    let responses = [
        ResponseTemplate::new(503),
        error_response("unavailable", None),
        error_response("unavailable", Some("service_unavailable")),
    ];
    for response in responses {
        for failed_chat in ["a", "b", "c"] {
            let response = response.clone();
            let (server, client) = server(move |body| {
                if body["variables"]["c"] == failed_chat {
                    response.clone()
                } else {
                    accepted(body)
                }
            })
            .await;
            let mut catalog = Catalog::default();
            let chats = ["a", "b", "c"];
            for chat in chats {
                enqueue(&mut catalog, "project", chat, payload(1));
            }
            let (_dir, path, mut store) = catalog_file(&catalog);
            let original = load(&path).unwrap();
            assert!(deliver(&client, "project", "machine", &mut store)
                .await
                .is_err());

            let persisted = load(&path).unwrap();
            let failed_pos = chats.iter().position(|chat| *chat == failed_chat).unwrap();
            assert_eq!(write_ids(&server).await, chats[..=failed_pos]);
            for chat in chats {
                let record = persisted.chat("project", chat).unwrap();
                if chat < failed_chat {
                    assert_eq!(record.remote.payload, payload(1));
                    assert!(record.desired().is_none());
                } else {
                    assert_eq!(
                        serde_json::to_vec(record).unwrap(),
                        serde_json::to_vec(&original.chat("project", chat).unwrap()).unwrap()
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn recovery_delivers_main_chats_before_discussions_and_parents_before_children() {
    let (server, client) = server(|body| {
        if body["variables"]["c"].is_null() {
            return catalog_response(json!([]));
        }
        accepted(body)
    })
    .await;
    let mut catalog = Catalog::default();
    enqueue(
        &mut catalog,
        "project",
        "a-discussion",
        discussion_payload(1, "z-parent"),
    );
    let mut child = payload(2);
    child["parent_chat_id"] = json!("z-parent");
    enqueue(&mut catalog, "project", "b-chat", child);
    enqueue(&mut catalog, "project", "y-unrelated-main", payload(3));
    enqueue(&mut catalog, "project", "z-parent", payload(4));

    let (_dir, _path, mut store) = catalog_file(&catalog);
    exchange(&client, "project", "machine", &mut store)
        .await
        .unwrap();
    assert_eq!(
        write_ids(&server).await,
        ["y-unrelated-main", "z-parent", "b-chat", "a-discussion"]
    );
    assert!(store
        .catalog()
        .records("project")
        .all(|(_, record)| record.desired().is_none()));
}

#[tokio::test]
async fn rejected_child_is_discarded_once_recovery_observes_remote_parent_tombstone() {
    let deleted = deleted_payload(payload(3));
    let (server, client) = server(move |body| match body["variables"]["c"].as_str() {
        None => catalog_response(json!([{"chatId": "parent", "revision": 2, "payload": deleted}])),
        Some("child") => error_response("not found", Some("not_found")),
        Some(_) => accepted(body),
    })
    .await;
    let mut catalog = Catalog::default();
    let child = discussion_payload(1, "parent");
    enqueue(&mut catalog, "project", "child", child.clone());
    let (_dir, path, mut store) = catalog_file(&catalog);

    deliver(&client, "project", "machine", &mut store)
        .await
        .unwrap();
    assert_eq!(
        store.catalog().chat("project", "child").unwrap().desired(),
        Some(&child)
    );

    let mut ordinary_child = payload(2);
    ordinary_child["parent_chat_id"] = json!("parent");
    store.apply(|catalog| enqueue(catalog, "project", "ordinary-child", ordinary_child.clone()));
    exchange(&client, "project", "machine", &mut store)
        .await
        .unwrap();

    let mut store = DurableCatalog::load(path).unwrap();
    assert!(store.catalog().chat("project", "child").is_none());
    assert_eq!(
        store
            .catalog()
            .chat("project", "parent")
            .unwrap()
            .remote
            .payload["deleted"],
        true
    );
    store.apply(|catalog| enqueue(catalog, "project", "child", child));
    deliver(&client, "project", "machine", &mut store)
        .await
        .unwrap();
    assert_eq!(write_ids(&server).await, ["child", "ordinary-child"]);
    assert!(store.catalog().chat("project", "child").is_none());
    assert_eq!(
        store
            .catalog()
            .chat("project", "ordinary-child")
            .unwrap()
            .remote
            .payload,
        ordinary_child
    );
}

#[tokio::test]
async fn recovery_retries_the_same_mutation_only_in_the_recovered_project() {
    let (server, client) = server(|body| {
        if body["variables"]["c"].is_null() {
            return catalog_response(json!([]));
        }
        accepted(body)
    })
    .await;
    let mut catalog = Catalog::default();
    for project in ["project", "other"] {
        enqueue(&mut catalog, project, "chat", payload(1));
        apply_outcome(
            &mut catalog,
            project,
            &EntityKey::chat("chat"),
            Outcome::Rejected(RejectionCode::NotFound),
        );
    }
    let (_dir, path, mut store) = catalog_file(&catalog);
    let mutation = store
        .catalog()
        .chat("project", "chat")
        .unwrap()
        .mutation_id()
        .to_owned();
    store.apply(|catalog| enqueue(catalog, "project", "chat", payload(1)));
    deliver(&client, "project", "machine", &mut store)
        .await
        .unwrap();
    assert!(writes(&server).await.is_empty());

    exchange(&client, "project", "machine", &mut store)
        .await
        .unwrap();
    assert_eq!(
        writes(&server).await,
        [("project".into(), "chat".into(), mutation)]
    );
    let catalog = load(&path).unwrap();
    let project_chat = catalog.chat("project", "chat").unwrap();
    assert!(project_chat.desired().is_none());
    assert!(project_chat.rejection_code().is_none());
    assert_eq!(
        catalog.chat("other", "chat").unwrap().rejection_code(),
        Some(RejectionCode::NotFound)
    );
}

#[test]
fn ordering_matches_an_exhaustive_small_graph_oracle() {
    let names = ["a", "b", "c"];
    for graph in 0..125 {
        let parents = [graph % 5, graph / 5 % 5, graph / 25];
        for pending in 0..8 {
            for discussions in 0..8 {
                let mut catalog = Catalog::default();
                let mut expected = BTreeSet::new();
                for (node, chat) in names.into_iter().enumerate() {
                    let mut desired = payload(1);
                    desired["parent_chat_id"] = match parents[node] {
                        3 => json!("missing"),
                        4 => Value::Null,
                        parent => json!(names[parent]),
                    };
                    if discussions & (1 << node) != 0 {
                        desired["metadata"]["kind"] = json!("discussion");
                    }
                    if pending & (1 << node) != 0 {
                        enqueue(&mut catalog, "project", chat, desired.clone());
                        expected.insert(node);
                    } else {
                        catalog.upsert("project", &EntityKey::chat(chat));
                    }
                    enqueue(&mut catalog, "other", chat, desired);
                }
                let actual = pending_order(&catalog, "project");
                assert_eq!(actual.len(), expected.len());
                for id in actual {
                    let node = names
                        .iter()
                        .position(|chat| id == EntityKey::chat(*chat))
                        .unwrap();
                    let ready: Vec<_> = expected
                        .iter()
                        .copied()
                        .filter(|candidate| !expected.contains(&parents[*candidate]))
                        .collect();
                    if ready.is_empty() {
                        let mut ancestor = parents[node];
                        assert!(
                            (0..names.len()).any(|_| {
                                if ancestor == node {
                                    return true;
                                }
                                ancestor = parents[ancestor];
                                false
                            }),
                            "graph {parents:?}, pending {expected:?}, node {node}"
                        );
                    } else {
                        assert!(ready.contains(&node));
                        if discussions & (1 << node) != 0 {
                            assert!(ready.iter().all(|chat| discussions & (1 << chat) != 0));
                        }
                    }
                    assert!(expected.remove(&node));
                }
                assert!(expected.is_empty());
            }
        }
    }
}

#[hegel::test]
fn delivery_model_tracks_recovery_edits_transport_and_parent_deletion(tc: TestCase) {
    let mut catalog = Catalog::default();
    let mut intent = [None; 2];
    let mut acknowledged = [None; 2];
    let mut rejected = [false; 2];
    let mut parent_deleted = false;
    let mut local_tombstone = false;
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(50));
    for _ in 0..count {
        let op = tc.draw(gs::integers::<u8>().max_value(6));
        let node = tc.draw(gs::integers::<usize>().max_value(1));
        let value = tc.draw(gs::integers::<u8>().max_value(3));
        let chat = ["a", "b"][node];
        match op {
            0..=1 => {
                enqueue(
                    &mut catalog,
                    "project",
                    chat,
                    discussion_payload(value, "parent"),
                );
                if !parent_deleted && intent[node].or(acknowledged[node]) != Some(value) {
                    intent[node] = Some(value);
                    rejected[node] = false;
                }
            }
            2 if intent[node].is_some() => {
                apply_outcome(
                    &mut catalog,
                    "project",
                    &EntityKey::chat(chat),
                    Outcome::Rejected(RejectionCode::NotFound),
                );
                rejected[node] = true;
            }
            3..=5 => {
                if op == 4 {
                    retry_rejections(&mut catalog, "project");
                    rejected.fill(false);
                }
                let writes = pending_order(&catalog, "project");
                let mut all_ids: Vec<_> = (0..2)
                    .filter(|&n| intent[n].is_some() && !rejected[n])
                    .map(|n| EntityKey::chat(["a", "b"][n]))
                    .collect();
                if local_tombstone {
                    all_ids.insert(0, EntityKey::chat("parent"));
                }
                assert_eq!(writes, all_ids);
                let stop = if op == 5 {
                    usize::from(value).min(writes.len())
                } else {
                    writes.len()
                };
                for id in writes.into_iter().take(stop) {
                    let Some(record) = catalog.record("project", &id) else {
                        continue;
                    };
                    let Some(payload) = record.desired() else {
                        continue;
                    };
                    let entry = Entry {
                        id: id.clone(),
                        revision: record.remote.revision + 1,
                        payload: payload.clone(),
                    };
                    if entry.id.to_string() == "parent" {
                        parent_deleted = true;
                        local_tombstone = false;
                        intent.fill(None);
                        rejected.fill(false);
                    } else {
                        let n = usize::from(entry.id.to_string() == "b");
                        acknowledged[n] = intent[n].take();
                    }
                    apply_outcome(&mut catalog, "project", &id, Outcome::Accepted(entry));
                }
            }
            6 if !parent_deleted => {
                let deleted = deleted_payload(payload(0));
                if value % 2 == 0 {
                    enqueue(&mut catalog, "project", "parent", deleted);
                    local_tombstone = true;
                } else {
                    merge_entry(
                        &mut catalog,
                        "project",
                        &EntityKey::chat("parent"),
                        1,
                        deleted,
                    );
                    local_tombstone = false;
                    parent_deleted = true;
                    intent.fill(None);
                    rejected.fill(false);
                }
            }
            _ => {}
        }

        for (node, chat) in ["a", "b"].into_iter().enumerate() {
            match catalog.chat("project", chat) {
                Some(record) => {
                    assert_eq!(
                        record.desired().map(|p| p["metadata"]["label"].clone()),
                        intent[node].map(|value| json!(format!("chat-{value}")))
                    );
                    assert_eq!(record.rejection_code().is_some(), rejected[node]);
                    assert_eq!(
                        record.remote.payload["metadata"]["label"]
                            .as_str()
                            .map(str::to_owned),
                        acknowledged[node].map(|value| format!("chat-{value}"))
                    );
                }
                None => assert!(intent[node].is_none() && acknowledged[node].is_none()),
            }
        }
    }
}

#[tokio::test]
async fn durable_mixed_intents_replay_in_reference_order_across_passes() {
    let thread = Uuid::new_v4();
    let thread_id = thread_key(thread);
    let mut catalog = Catalog::default();
    let thread_input: ReviewThreadInput = serde_json::from_value(json!({
        "parentChatId": "z-parent", "path": "src/lib.rs", "side": "RIGHT",
        "homeKind": "worktree", "toolUseId": null,
        "originalCommitId": "a".repeat(40), "originalBlobId": "b".repeat(40),
        "originalStartLine": 2, "originalLine": 4, "startLine": 2, "line": 4,
        "status": "open", "outdatedNoted": false, "originKind": "local", "originRef": null,
        "selectedText": "private selection", "review_images": "private file"
    }))
    .unwrap();
    enqueue_entity(
        &mut catalog,
        "project",
        &thread_id,
        thread_input.into_wire(),
    );
    enqueue(
        &mut catalog,
        "project",
        "a-discussion",
        linked_discussion("z-parent", thread),
    );
    enqueue(&mut catalog, "project", "z-parent", payload(1));
    let (_dir, path, mut store) = catalog_file(&catalog);
    let durable = path.clone();

    let rejected_once = AtomicBool::new(false);
    let (server, client) = server(move |body| {
        if body["variables"]["c"] == "z-parent" && !rejected_once.swap(true, Ordering::Relaxed) {
            let disk = load(&durable).unwrap();
            assert!(disk
                .record("project", &thread_key(thread))
                .unwrap()
                .desired()
                .is_some());
            assert!(disk
                .chat("project", "a-discussion")
                .unwrap()
                .desired()
                .is_some());
            return ResponseTemplate::new(503);
        }
        if body["query"].as_str().unwrap().contains("putReviewThread") {
            let wire: Value =
                serde_json::from_str(body["variables"]["v"].as_str().unwrap()).unwrap();
            let fields: BTreeSet<_> = wire
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(
                fields,
                [
                    "deleted",
                    "home_kind",
                    "line",
                    "links",
                    "origin_kind",
                    "origin_ref",
                    "original_blob_id",
                    "original_commit_id",
                    "original_line",
                    "original_start_line",
                    "outdated_noted",
                    "parent_chat_id",
                    "path",
                    "side",
                    "start_line",
                    "status",
                    "tool_use_id",
                ]
                .into_iter()
                .collect()
            );
        }
        accept_catalog_entry(body)
    })
    .await;

    assert!(deliver(&client, "project", "machine", &mut store)
        .await
        .is_err());

    let mut restarted = DurableCatalog::load(path.clone()).unwrap();
    assert_eq!(
        deliver(&client, "project", "machine", &mut restarted)
            .await
            .unwrap(),
        3
    );
    assert_eq!(
        write_ids(&server).await,
        ["z-parent", "z-parent", &thread.to_string(), "a-discussion"]
    );
    assert!(load(&path)
        .unwrap()
        .record("project", &thread_id)
        .unwrap()
        .desired()
        .is_none());
}

#[tokio::test]
async fn rejected_thread_preserves_intent_without_blocking_independent_writes() {
    let rejected = Uuid::new_v4();
    let rejected_id = rejected.to_string();
    let good = Uuid::new_v4();
    let (server, client) = server(move |body| {
        let vars = &body["variables"];
        if vars["c"] == rejected_id && vars["v"].as_str().unwrap().contains("src/lib.rs") {
            return error_response("invalid thread", Some("invalid_payload"));
        }
        accept_catalog_entry(body)
    })
    .await;

    let mut catalog = Catalog::default();
    enqueue(&mut catalog, "project", "parent", payload(1));
    enqueue(&mut catalog, "other", "unrelated", payload(2));
    for thread in [rejected, good] {
        enqueue_entity(
            &mut catalog,
            "project",
            &thread_key(thread),
            thread_payload("parent"),
        );
    }
    enqueue(
        &mut catalog,
        "project",
        "blocked",
        linked_discussion("parent", rejected),
    );
    enqueue(
        &mut catalog,
        "project",
        "discussion",
        linked_discussion("parent", good),
    );
    let (_dir, path, mut store) = catalog_file(&catalog);

    for project in ["project", "other", "project"] {
        deliver(&client, project, "machine", &mut store)
            .await
            .unwrap();
    }

    let disk = load(&path).unwrap();
    let rejected_row = disk.record("project", &thread_key(rejected)).unwrap();
    assert_eq!(rejected_row.desired(), Some(&thread_payload("parent")));
    assert_eq!(
        rejected_row.rejection_code(),
        Some(RejectionCode::InvalidPayload)
    );
    assert!(disk.chat("project", "blocked").unwrap().desired().is_some());
    assert!(disk
        .chat("project", "discussion")
        .unwrap()
        .desired()
        .is_none());
    assert!(disk.chat("other", "unrelated").unwrap().desired().is_none());
    assert_eq!(
        write_ids(&server)
            .await
            .iter()
            .filter(|id| *id == &rejected.to_string())
            .count(),
        1
    );

    let diagnostics = expected_diagnostics(&path, &disk);
    assert_eq!(
        diagnostics["rejected"],
        json!([{"project_id": "project", "thread_id": rejected, "code": "invalid_payload"}])
    );

    let mut corrected = thread_payload("parent");
    corrected["path"] = json!("src/main.rs");
    store.apply(|catalog| enqueue_entity(catalog, "project", &thread_key(rejected), corrected));
    store.commit(SaveTrigger::LocalEdit).unwrap();

    assert_eq!(
        deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap(),
        2
    );
    assert!(store
        .catalog()
        .chat("project", "blocked")
        .unwrap()
        .desired()
        .is_none());
}

#[test]
fn tombstones_discard_pending_descendants_for_both_entity_kinds() {
    let mut catalog = Catalog::default();
    let thread = Uuid::new_v4();
    let thread_id = thread_key(thread);
    let thread_intent = thread_payload("parent");
    let discussion = linked_discussion("parent", thread);
    merge_entry(
        &mut catalog,
        "project",
        &thread_id,
        1,
        thread_intent.clone(),
    );

    let mut updated = thread_intent.clone();
    updated["path"] = json!("src/main.rs");
    enqueue_entity(&mut catalog, "project", &thread_id, updated);
    enqueue(&mut catalog, "project", "discussion", discussion.clone());
    let parent = EntityKey::chat("parent");
    enqueue(&mut catalog, "project", "parent", payload(1));

    apply_outcome(
        &mut catalog,
        "project",
        &parent,
        Outcome::Accepted(Entry {
            id: parent.clone(),
            revision: 2,
            payload: deleted_payload(payload(1)),
        }),
    );
    assert!(catalog
        .record("project", &thread_id)
        .unwrap()
        .desired()
        .is_none());
    assert!(pending_order(&catalog, "project").is_empty());
    assert!(catalog.chat("project", "discussion").is_none());

    enqueue(&mut catalog, "other", "discussion", discussion.clone());
    merge_entry(&mut catalog, "other", &thread_id, 1, thread_intent.clone());
    let (_dir, _path, mut store) = catalog_file(&catalog);
    assert!(apply_entry(
        &mut store,
        "other",
        Entry {
            id: thread_id.clone(),
            revision: 1,
            payload: deleted_payload(thread_intent.clone()),
        },
    )
    .unwrap());
    store.apply(|catalog| enqueue(catalog, "other", "discussion", discussion));
    assert!(store.catalog().chat("other", "discussion").is_none());
    store.apply(|catalog| merge_entry(catalog, "other", &thread_id, 2, thread_intent));
    assert_eq!(
        store
            .catalog()
            .record("other", &thread_id)
            .unwrap()
            .remote
            .payload["deleted"],
        true
    );
}

#[hegel::test]
fn mixed_graph_waits_for_both_references(tc: TestCase) {
    let thread = Uuid::from_u128(1);
    let thread_id = thread_key(thread);
    let main = EntityKey::chat("main");
    let secondary = EntityKey::chat("secondary");
    let discussion = EntityKey::chat("discussion");
    let entries = [
        (
            discussion,
            linked_discussion("secondary", thread),
            vec![secondary.clone(), thread_id.clone()],
        ),
        (secondary, payload(2), vec![]),
        (thread_id, thread_payload("main"), vec![main.clone()]),
        (main, payload(1), vec![]),
    ];

    let selected = tc.draw(gs::integers::<u8>().max_value(15));
    let mut catalog = Catalog::default();
    for (index, (id, payload, _)) in entries.iter().enumerate() {
        if selected & (1 << index) != 0 {
            enqueue_entity(&mut catalog, "project", id, payload.clone());
        }
        enqueue_entity(&mut catalog, "other", id, payload.clone());
    }

    let mut waiting: BTreeMap<_, _> = entries
        .iter()
        .enumerate()
        .filter(|(index, _)| selected & (1 << index) != 0)
        .map(|(_, (id, _, parents))| (id.clone(), parents))
        .collect();

    let order = pending_order(&catalog, "project");
    assert_eq!(order.len(), waiting.len());
    for id in order {
        let parents = waiting
            .remove(&id)
            .expect("order contains each selected row once");
        assert!(parents.iter().all(|parent| !waiting.contains_key(parent)));
    }
}

#[tokio::test]
async fn conflicted_missing_thread_keeps_live_revision_and_pending_intent() {
    let (server, client) = server(|body| {
        if body["query"].as_str().unwrap().contains("putReviewThread") {
            return json_ok(json!({
                "data": {"putReviewThread": {"status": "conflict", "entry": null}}
            }));
        }
        accepted(body)
    })
    .await;
    let mut catalog = Catalog::default();
    let thread = thread_key(Uuid::new_v4());
    merge_entry(
        &mut catalog,
        "project",
        &thread,
        8,
        thread_payload("parent"),
    );

    let mut desired = thread_payload("parent");
    desired["path"] = json!("src/new.rs");
    enqueue_entity(&mut catalog, "project", &thread, desired.clone());
    let mutation = catalog
        .record("project", &thread)
        .unwrap()
        .mutation_id()
        .to_owned();
    let (_dir, path, mut store) = catalog_file(&catalog);

    assert_eq!(
        deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap(),
        1
    );

    let disk = load(&path).unwrap();
    let record = disk.record("project", &thread).unwrap();
    assert_eq!(record.remote.revision, 8);
    assert_eq!(record.remote.payload, thread_payload("parent"));
    assert_eq!(record.mutation_id(), mutation);
    assert_eq!(record.desired(), Some(&desired));
    assert!(record.is_conflicted() && !record.tombstoned());
    assert_eq!(writes(&server).await.len(), 1);

    let diagnostics = expected_diagnostics(&path, &disk);
    assert_eq!(diagnostics["pending_threads"], json!([thread.to_string()]));
    assert_eq!(
        diagnostics["conflicted_threads"],
        json!([thread.to_string()])
    );
}

#[hegel::test]
fn mixed_outbox_model_preserves_terminal_ordering_and_project_isolation(tc: TestCase) {
    let uuid = Uuid::from_u128(7);
    let main = EntityKey::chat("main");
    let thread = thread_key(uuid);
    let discussion = EntityKey::chat("discussion");
    let main_payload = payload(1);
    let original_thread = thread_payload("main");
    let mut edited_thread = original_thread.clone();
    edited_thread["path"] = json!("src/updated.rs");
    let edited_discussion = linked_discussion("main", uuid);

    let mut catalog = Catalog::default();
    for project in ["project", "other"] {
        for (id, payload) in [(&main, &main_payload), (&thread, &original_thread)] {
            merge_entry(&mut catalog, project, id, 2, payload.clone());
        }
    }
    enqueue_entity(
        &mut catalog,
        "other",
        &discussion,
        edited_discussion.clone(),
    );

    let (mut main_deleted, mut thread_deleted) = (false, false);
    let (mut thread_pending, mut discussion_pending, mut thread_rejected) = (false, false, false);

    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(30));
    for _ in 0..count {
        match tc.draw(gs::integers::<u8>().max_value(7)) {
            0 => {
                enqueue_entity(&mut catalog, "project", &thread, edited_thread.clone());
                thread_pending = !main_deleted && !thread_deleted;
            }
            1 => {
                enqueue_entity(
                    &mut catalog,
                    "project",
                    &discussion,
                    edited_discussion.clone(),
                );
                discussion_pending = !main_deleted && !thread_deleted;
            }
            2 if thread_pending => {
                apply_outcome(
                    &mut catalog,
                    "project",
                    &thread,
                    Outcome::Rejected(RejectionCode::InvalidPayload),
                );
                thread_rejected = true;
            }
            3 => {
                retry_rejections(&mut catalog, "project");
                thread_rejected = false;
            }
            4 => {
                merge_entry(
                    &mut catalog,
                    "project",
                    &main,
                    3,
                    deleted_payload(main_payload.clone()),
                );
                main_deleted = true;
                (thread_pending, discussion_pending, thread_rejected) = (false, false, false);
            }
            5 => {
                merge_entry(
                    &mut catalog,
                    "project",
                    &thread,
                    2,
                    deleted_payload(original_thread.clone()),
                );
                thread_deleted = true;
                (thread_pending, discussion_pending, thread_rejected) = (false, false, false);
            }
            6 => catalog = decode(&encode(&catalog).unwrap()).unwrap(),
            7 => {
                merge_entry(&mut catalog, "project", &thread, 1, edited_thread.clone());
                merge_entry(&mut catalog, "project", &thread, 2, original_thread.clone());
            }
            _ => {}
        }

        let thread_record = catalog.record("project", &thread).unwrap();
        assert_eq!(thread_record.remote.payload["deleted"], thread_deleted);
        assert_eq!(thread_record.desired().is_some(), thread_pending);
        assert_eq!(thread_record.rejection_code().is_some(), thread_rejected);
        assert_eq!(
            catalog
                .record("project", &discussion)
                .is_some_and(|record| record.desired().is_some()),
            discussion_pending
        );

        let expected: Vec<_> = [
            (thread_pending && !thread_rejected, thread.clone()),
            (discussion_pending, discussion.clone()),
        ]
        .into_iter()
        .filter_map(|(pending, id)| pending.then_some(id))
        .collect();
        assert_eq!(pending_order(&catalog, "project"), expected);
        assert_eq!(
            pending_order(&catalog, "other").as_slice(),
            std::slice::from_ref(&discussion)
        );
    }
}

#[tokio::test]
async fn acp_outbox_recovery_preserves_the_original_association_and_mutation() {
    let completed = Arc::new(Mutex::new(None));
    let (server, client) = server(move |body| {
        let query = body["query"].as_str().unwrap();
        if query.contains("chatCatalog(") {
            let entries: Vec<Value> = if query.contains("includeCompleted:true") {
                completed.lock().unwrap().iter().cloned().collect()
            } else {
                assert!(query.contains("includeCompleted:false"));
                vec![]
            };
            return catalog_response(json!(entries));
        }
        let vars = &body["variables"];
        if vars["c"] == "still-invalid" {
            return error_response("rejected", Some("invalid_payload"));
        }
        let revision = vars["r"].as_u64().unwrap();
        if vars["c"] == "retry-update" && revision == 4 {
            return json_ok(json!({"data": {
                "putChatCatalog": {"status": "conflict", "entry": {
                    "chatId": "retry-update", "revision": 5, "payload": payload(1)
                }}
            }}));
        }
        let data = accept(body, revision + 1);
        if vars["c"] == "retry-update" {
            assert_eq!(revision, 5);
            *completed.lock().unwrap() = Some(data["putChatCatalog"]["entry"].clone());
        }
        json_ok(json!({"data": data}))
    })
    .await;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(crate::account_catalog::TEST_DOCUMENT);
    let mut catalog = Catalog::default();
    let mut expected = Vec::new();
    for (chat, project, harness, revision, rejection, should_send) in [
        (
            "still-invalid",
            "project",
            "acp",
            0,
            Some(RejectionCode::InvalidPayload),
            true,
        ),
        ("new", "project", "acp", 0, None, true),
        (
            "retry-new",
            "project",
            "acp",
            0,
            Some(RejectionCode::InvalidPayload),
            true,
        ),
        (
            "retry-update",
            "project",
            "acp",
            4,
            Some(RejectionCode::InvalidPayload),
            true,
        ),
        (
            "other-harness",
            "project",
            "codex",
            0,
            Some(RejectionCode::InvalidPayload),
            false,
        ),
        (
            "missing",
            "project",
            "acp",
            0,
            Some(RejectionCode::NotFound),
            false,
        ),
        (
            "other-project",
            "other",
            "acp",
            0,
            Some(RejectionCode::InvalidPayload),
            false,
        ),
    ] {
        let id = EntityKey::chat(chat);
        if revision != 0 {
            merge_entry(&mut catalog, project, &id, revision, payload(1));
        }
        let ticket = Uuid::new_v4().to_string();
        let mut desired = payload(2);
        desired["task_id"] = json!(ticket);
        desired["metadata"]["harness"] = json!(harness);
        enqueue(&mut catalog, project, chat, desired);
        let record = catalog.record_mut(project, &id).unwrap();
        if let Some(code) = rejection {
            record.mark_rejected(code);
        }
        if should_send {
            expected.push((id, revision, ticket, record.mutation_id().to_owned()));
        }
    }
    let mut legacy: Value = serde_json::from_slice(&encode(&catalog).unwrap()).unwrap();
    legacy["version"] = json!(2);
    crate::account_catalog::transport_write(&path, &serde_json::to_vec(&legacy).unwrap()).unwrap();

    let mut store = DurableCatalog::load(path.clone()).unwrap();
    deliver_or_log(&client, "project", "machine", &mut store).await;
    let mut store = DurableCatalog::load(path.clone()).unwrap();
    assert_eq!(
        deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap(),
        0
    );

    let mut catalog = load(&path).unwrap();
    let mut observed = writes(&server).await;
    observed.sort();
    let mut expected_writes = Vec::new();
    for (id, revision, ticket, mutation) in expected {
        let record = catalog.record("project", &id).unwrap();
        expected_writes.push(("project".into(), id.to_string(), mutation.clone()));
        if id.to_string() == "still-invalid" {
            assert_eq!(record.rejection_code(), Some(RejectionCode::InvalidPayload));
            assert_eq!(record.visible()["task_id"], ticket);
            retry_rejections(&mut catalog, "project");
            assert_eq!(
                catalog.record("project", &id).unwrap().rejection_code(),
                Some(RejectionCode::InvalidPayload)
            );
            continue;
        }
        if id.to_string() == "retry-update" {
            let rebased = observed
                .iter()
                .find(|(_, chat, attempt)| chat == "retry-update" && attempt != &mutation)
                .unwrap();
            expected_writes.push(rebased.clone());
            assert_eq!(record.remote.revision, revision + 2);
        } else {
            assert_eq!(record.remote.revision, revision + 1);
        }
        assert_eq!(record.remote.payload["task_id"], ticket);
        assert_eq!(record.remote.payload["metadata"]["harness"], "acp");
        assert!(record.desired().is_none());
        assert!(record.rejection_code().is_none());
    }
    expected_writes.sort();
    assert_eq!(observed, expected_writes);

    for include_completed in [false, true] {
        let query = HistoryQuery::begin(store.catalog(), "project", "/work", include_completed);
        let snapshot = fetch_pages(
            &client,
            "project",
            "machine",
            EntityKind::Chat,
            include_completed,
        )
        .await
        .unwrap();
        let history = query.merge(&mut store, snapshot).unwrap();
        assert_eq!(
            history.excluded_ids.iter().any(|id| id == "retry-update"),
            !include_completed
        );
        assert_eq!(
            history
                .sessions
                .iter()
                .any(|chat| chat.id == "retry-update" && chat.association.is_some()),
            include_completed
        );
    }
}

#[tokio::test]
async fn stale_write_follows_the_authoritative_owner_without_retrying_the_source() {
    let (server, client) = server(|body| {
        assert!(body["query"].as_str().unwrap().contains("projectId revision"));
        json_ok(json!({"data":{"putChatCatalog":{
            "status":"conflict","entry":{"id":"chat","projectId":"new","revision":2,"payload":payload(1)}
        }}}))
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let mut store =
        DurableCatalog::load(dir.path().join(crate::account_catalog::TEST_DOCUMENT)).unwrap();
    store.apply(|catalog| enqueue(catalog, "old", "chat", payload(2)));
    deliver(&client, "old", "machine", &mut store)
        .await
        .unwrap();
    store.reload().unwrap();
    assert_eq!(writes(&server).await.len(), 1);
    assert!(store.catalog().chat("old", "chat").is_none());
    let row = store.catalog().chat("new", "chat").unwrap();
    assert_eq!(row.remote.revision, 2);
    assert_eq!(row.desired(), Some(&payload(2)));
}
