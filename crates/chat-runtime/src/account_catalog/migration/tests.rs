#![allow(unused_must_use)]

use super::*;
use crate::account_catalog::entity::Remote;
use std::sync::{Arc, Mutex};
use vertebrae_sacrum_client::SacrumConfig;
use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

fn session(id: &str) -> LocalChatSessionIndexEntry {
    serde_json::from_value(json!({
        "id": id,
        "label": "Legacy conversation",
        "titleUserMessageCount": 1,
        "harness": "codex",
        "createdAt": "2026-01-01T00:00:00Z",
        "updatedAt": "2026-01-01T00:00:00Z",
        "projectPath": "/local/project",
        "providerResumeId": "provider-resume",
        "messageCount": 2,
        "lifecycle": "idle",
        "status": "open",
        "association": {"ticketId": null, "worktreePath": "/private/worktree", "processedAtCount": 9}
    })).unwrap()
}

fn queue_session(catalog: &mut Catalog, session: &LocalChatSessionIndexEntry) -> Value {
    let id = key("project", &session.id);
    let mut payload = project_session(session, None);
    payload["classifications"] = json!([{
        "tool_id": "a".repeat(64),
        "input_hash": "b".repeat(64),
        "classifier_fingerprint": "c".repeat(64),
        "labels": []
    }]);
    catalog.sidecars.insert(id.clone(), from_session(session));
    queue(catalog, &id, payload.clone());
    enqueue(catalog, "project", &session.id, payload.clone());
    payload
}

#[tokio::test]
async fn interrupted_readback_retains_sources_then_restart_verifies_and_retires_only_catalog_data()
{
    let root = tempfile::tempdir().unwrap();
    let index = root.path().join("local-chat-session-index.json");
    let chat = session("chat");
    let unsupported =
        json!({"id": "preview", "harness": "future_test_harness", "providerDetails": ["opaque"]});
    let source = json!({"version": 1, "sessions": [chat, unsupported]}).to_string();
    transport_write(&index, source.as_bytes()).unwrap();
    let annotations = root.path().join("local-chat-annotations");
    fs::create_dir(&annotations).unwrap();
    let git_record = json!({
        "session_id": "chat", "tool_id": "tool", "kind": "worktree_delta",
        "payload": {"patch": "private patch"}, "recorded_at": "2026-01-01T00:00:00Z"
    })
    .to_string();
    fs::write(annotations.join("chat.jsonl"), &git_record).unwrap();

    #[derive(Default)]
    struct Server {
        entry: Option<Entry>,
        offline: bool,
        writes: usize,
    }
    let server = MockServer::start().await;
    let remote = Arc::new(Mutex::new(Server::default()));
    let model = remote.clone();
    Mock::given(matchers::method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let mut remote = model.lock().unwrap();
            if remote.offline {
                return ResponseTemplate::new(503);
            }
            let query = body["query"].as_str().unwrap();
            if query.contains("reviewThreads(") {
                return super::super::tests::empty_thread_snapshot();
            }
            if query.contains("putChatCatalog") {
                remote.writes += 1;
                let payload: Value =
                    serde_json::from_str(body["variables"]["v"].as_str().unwrap()).unwrap();
                assert!(!payload.to_string().contains("private"));
                remote.entry = Some(Entry {
                    id: EntityKey::chat("chat"),
                    revision: 1,
                    payload,
                });
                let entry = remote.entry.as_ref().unwrap();
                return ResponseTemplate::new(200).set_body_json(json!({
                    "data": {"putChatCatalog": {"status": "accepted", "entry": {"chatId": entry.id.to_string(), "revision": entry.revision, "payload": entry.payload}}}
                }));
            }
            ResponseTemplate::new(200).set_body_json(json!({
                "data": {"chatCatalog": {
                    "entries": remote.entry.iter().map(|entry| json!({"chatId": entry.id.to_string(), "revision": entry.revision, "payload": entry.payload})).collect::<Vec<_>>(), "nextCursor": null
                }}
            }))
        })
        .mount(&server)
        .await;
    let client = GraphqlClient::new(SacrumConfig {
        base_url: server.uri(),
        api_token: "fixture".into(),
        project_id: "project".into(),
    });
    let path = root.path().join(crate::account_catalog::TEST_DOCUMENT);
    let mut catalog = Catalog::default();
    let expected = queue_session(&mut catalog, &chat);
    save(&path, &catalog).unwrap();
    let mut store = DurableCatalog::load(path.clone()).unwrap();

    exchange(&client, "project", "machine", &mut store)
        .await
        .unwrap();
    remote.lock().unwrap().offline = true;
    assert!(finish(&client, "project", "machine", &mut store, None)
        .await
        .is_err());
    assert_eq!(
        String::from_utf8(transport_read(&index).unwrap().unwrap()).unwrap(),
        source
    );
    assert!(store.catalog().migration.verified.is_empty());

    let mut restarted = DurableCatalog::load(path.clone()).unwrap();
    remote.lock().unwrap().offline = false;
    finish(&client, "project", "machine", &mut restarted, None)
        .await
        .unwrap();

    let remaining: Value = serde_json::from_slice(
        &crate::account_catalog::transport_read(&index)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(remaining, json!({"version": 1, "sessions": [unsupported]}));
    assert_eq!(remote.lock().unwrap().writes, 1);
    assert_eq!(
        restarted
            .catalog()
            .chat("project", "chat")
            .unwrap()
            .remote
            .payload,
        expected
    );
    assert_eq!(
        load(&path).unwrap().sidecars["project/chat"],
        from_session(&chat)
    );
    assert!(can_retire(restarted.catalog(), &chat));
    let mut recovered = Vec::new();
    hydrate_snapshot(
        restarted.catalog(),
        "project",
        "/local/project",
        &mut recovered,
    );
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].metadata.label, "Legacy conversation");
    assert_eq!(
        recovered[0].metadata.provider_resume_id.as_deref(),
        Some("provider-resume")
    );
    assert_eq!(
        recovered[0].association.as_ref().unwrap()["worktreePath"],
        "/private/worktree"
    );
    assert_eq!(
        recovered[0].association.as_ref().unwrap()["processedAtCount"],
        9
    );
    assert_eq!(
        restarted
            .catalog()
            .chat("project", "chat")
            .unwrap()
            .remote
            .payload["classifications"][0]["labels"],
        json!([])
    );
    assert_eq!(
        fs::read_to_string(annotations.join("chat.jsonl")).unwrap(),
        git_record
    );
    assert_eq!(
        inventory_annotations(root.path(), "chat")
            .unwrap()
            .local_only,
        1
    );

    // Crash after checkpointing but before cleanup: retry without a network connection.
    transport_write(&index, source.as_bytes()).unwrap();
    remote.lock().unwrap().offline = true;
    finish(&client, "project", "machine", &mut restarted, None)
        .await
        .unwrap();
    let remaining: Value = serde_json::from_slice(
        &crate::account_catalog::transport_read(&index)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(remaining, json!({"version": 1, "sessions": [unsupported]}));
}

#[test]
fn reconciliation_refuses_missing_stale_changed_and_pending_records() {
    let mut catalog = Catalog::default();
    let chat = session("chat");
    let payload = queue_session(&mut catalog, &chat);
    let entry = Entry {
        id: EntityKey::chat("chat"),
        revision: 2,
        payload: payload,
    };
    let snapshot = BTreeMap::from([(EntityKey::chat("chat"), entry.clone())]);

    let _ = reconcile(&mut catalog, "project", &snapshot);
    assert!(catalog.migration.verified.is_empty());
    let record = catalog
        .record_mut("project", &EntityKey::chat("chat"))
        .unwrap();
    record.remote = Remote {
        revision: entry.revision,
        payload: entry.payload.clone(),
    };
    record.clear_intent();

    let _ = reconcile(&mut catalog, "project", &BTreeMap::new());
    assert!(catalog.migration.verified.is_empty());
    let mut wrong = entry.clone();
    wrong.payload["classifications"] = json!([]);
    let _ = reconcile(
        &mut catalog,
        "project",
        &BTreeMap::from([(EntityKey::chat("chat"), wrong)]),
    );
    assert!(catalog.migration.verified.is_empty());
    let mut stale = entry;
    stale.revision = 1;
    reconcile(
        &mut catalog,
        "project",
        &BTreeMap::from([(EntityKey::chat("chat"), stale)]),
    );
    assert!(catalog.migration.verified.is_empty());

    reconcile(&mut catalog, "project", &snapshot);
    assert!(can_retire(&catalog, &chat));
    assert!(catalog.migration.pending.is_empty());
}

#[test]
fn cleanup_preserves_foreign_unmapped_unknown_and_malformed_sources() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local-chat-session-index.json");
    let mut catalog = Catalog::default();
    let chat = session("chat");
    queue_session(&mut catalog, &chat);
    catalog.migration.version = VERSION;
    catalog.migration.verified.insert("project/chat".into());
    let mut unknown = serde_json::to_value(session("future")).unwrap();
    unknown["futureField"] = json!("retain");
    let unsupported_harness = json!({
        "id": "preview", "harness": "future_test_harness", "providerDetails": {"opaque": true}
    });
    let foreign = session("foreign");
    let unmapped = session("unmapped");
    let mut nullable = serde_json::to_value(&chat).unwrap();
    nullable["queuedMessages"] = Value::Null;
    let rows = vec![
        nullable,
        serde_json::to_value(&foreign).unwrap(),
        serde_json::to_value(&unmapped).unwrap(),
        unknown,
        unsupported_harness.clone(),
    ];
    transport_write(
        &path,
        json!({"version": 1, "sessions": rows})
            .to_string()
            .as_bytes(),
    )
    .unwrap();

    cleanup_index(root.path(), &catalog).unwrap();
    let remaining: Value = serde_json::from_slice(
        &crate::account_catalog::transport_read(&path)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(remaining["sessions"].as_array().unwrap().len(), 4);
    assert_eq!(remaining["sessions"][0]["id"], "foreign");
    assert_eq!(remaining["sessions"][1]["id"], "unmapped");
    assert_eq!(remaining["sessions"][2]["futureField"], "retain");

    assert_eq!(remaining["sessions"][3], unsupported_harness);

    transport_write(&path, br#"{"version":2,"sessions":[]}"#).unwrap();
    assert!(cleanup_index(root.path(), &catalog).is_err());
    assert_eq!(
        serde_json::from_slice::<Value>(&transport_read(&path).unwrap().unwrap()).unwrap(),
        json!({"version":2,"sessions":[]})
    );
}

#[test]
fn annotation_inventory_retains_unknown_and_damaged_records_without_inventing_classifications() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("local-chat-annotations");
    fs::create_dir(&directory).unwrap();
    let source = format!(
        "{}\n{{damaged\n",
        json!({
            "session_id": "chat", "tool_id": "tool", "kind": "future_kind",
            "payload": {"secret": "local"}, "recorded_at": "2026-01-01T00:00:00Z"
        })
    );
    let path = directory.join("chat.jsonl");
    fs::write(&path, &source).unwrap();

    let inventory = inventory_annotations(root.path(), "chat").unwrap();
    assert_eq!(
        inventory,
        AnnotationInventory {
            local_only: 0,
            unsupported: 1,
            malformed: 1,
            unavailable: false
        }
    );
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[tokio::test]
async fn a_failed_later_page_cannot_verify_a_matching_earlier_page() {
    let root = tempfile::tempdir().unwrap();
    let index = root.path().join("local-chat-session-index.json");
    let chat = session("chat");
    let source = json!({"version": 1, "sessions": [&chat]}).to_string();
    transport_write(&index, source.as_bytes()).unwrap();
    let path = root.path().join(crate::account_catalog::TEST_DOCUMENT);
    let mut catalog = Catalog::default();
    let payload = queue_session(&mut catalog, &chat);
    let record = catalog
        .record_mut("project", &EntityKey::chat("chat"))
        .unwrap();
    record.clear_intent();
    record.remote = Remote {
        revision: 1,
        payload: payload.clone(),
    };
    save(&path, &catalog).unwrap();
    let mut store = DurableCatalog::load(path.clone()).unwrap();

    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            if !body["variables"]["after"].is_null() {
                return ResponseTemplate::new(503);
            }
            ResponseTemplate::new(200).set_body_json(json!({
                "data": {"chatCatalog": {
                    "entries": [{"chatId": "chat", "revision": 1, "payload": payload}],
                    "nextCursor": "another-page"
                }}
            }))
        })
        .expect(2)
        .mount(&server)
        .await;
    let client = GraphqlClient::new(SacrumConfig {
        base_url: server.uri(),
        api_token: "fixture".into(),
        project_id: "project".into(),
    });

    assert!(finish(&client, "project", "machine", &mut store, None)
        .await
        .is_err());
    assert!(load(&path).unwrap().migration.verified.is_empty());
    assert_eq!(
        String::from_utf8(transport_read(&index).unwrap().unwrap()).unwrap(),
        source
    );
}

#[test]
fn terminal_deletion_wins_during_import_without_retaining_a_conflict() {
    let mut catalog = Catalog::default();
    let chat = session("chat");
    let mut deleted = queue_session(&mut catalog, &chat);
    catalog
        .record_mut("project", &EntityKey::chat("chat"))
        .unwrap()
        .mark_conflicted(false);
    deleted["deleted"] = json!(true);
    let entry = Entry {
        id: EntityKey::chat("chat"),
        revision: 8,
        payload: deleted,
    };

    let _ = merge(&mut catalog, "project", entry.clone());
    let _ = reconcile(
        &mut catalog,
        "project",
        &BTreeMap::from([(EntityKey::chat("chat"), entry)]),
    );

    assert!(can_retire(&catalog, &chat));
    assert!(catalog.chat("project", "chat").unwrap().desired().is_none());
    assert!(!catalog.chat("project", "chat").unwrap().is_conflicted());
    let _ = enqueue(
        &mut catalog,
        "project",
        "chat",
        project_session(&chat, None),
    );
    assert!(catalog.chat("project", "chat").unwrap().desired().is_none());
}

#[tokio::test]
async fn competing_process_locks_wait_for_the_current_writer_to_release() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local-chat-session-index.json");
    let guard = lock_index(&path).await.unwrap();

    let waiting = lock_index(&path);
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(40), &mut waiting)
            .await
            .is_err()
    );

    drop(guard);
    assert!(waiting.await.is_ok());
}

#[test]
fn a_newer_catalog_shape_is_preserved_instead_of_silently_downgraded() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(crate::account_catalog::TEST_DOCUMENT);
    let mut data = serde_json::to_value(Catalog::default()).unwrap();
    data["futureField"] = json!({"important": "retain"});
    let source = data.to_string();
    transport_write(&path, source.as_bytes()).unwrap();

    assert!(load(&path).is_err());
    assert_eq!(
        String::from_utf8(transport_read(&path).unwrap().unwrap()).unwrap(),
        source
    );
}

#[test]
fn cold_hydration_restores_a_nullable_association_title_with_the_worktree() {
    let chat = session("chat");
    let mut catalog = Catalog::default();
    queue_session(&mut catalog, &chat);

    let mut recovered = Vec::new();
    hydrate_snapshot(&catalog, "project", "/local/project", &mut recovered);

    let association = recovered[0].association.as_ref().unwrap();
    assert_eq!(association.get("ticketTitle"), Some(&Value::Null));
    assert_eq!(association["worktreePath"], "/private/worktree");
    assert_eq!(association["processedAtCount"], 9);
}
