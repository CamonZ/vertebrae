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

fn entry(chat: &str, revision: u64, payload: Value) -> Entry {
    Entry {
        id: EntityKey::chat(chat),
        revision,
        payload,
    }
}

fn store(dir: &Path, catalog: &Catalog) -> DurableCatalog {
    let path = dir.join("catalog.json");
    save(&path, catalog).unwrap();
    DurableCatalog::load(path).unwrap()
}

fn client(server: &MockServer, token: &str) -> GraphqlClient {
    GraphqlClient::new(SacrumConfig {
        base_url: server.uri(),
        api_token: token.into(),
        project_id: "project".into(),
    })
}

#[tokio::test]
async fn installation_and_owner_survive_rotation_without_crossing_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let machine = installation(root).unwrap();
    assert!(!Uuid::parse_str(&machine).unwrap().is_nil());
    let expected = machine.clone();
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let query = body["query"].as_str().unwrap();
            let vars = &body["variables"];
            let data = if query.contains("registerChatInstallation") {
                assert_eq!(vars["id"], expected);
                let user = if request.headers["authorization"] == "Bearer b" {
                    "b"
                } else {
                    "a"
                };
                json!({"registerChatInstallation":{"id":expected,"userId":user}})
            } else if query.contains("reviewThreads(") {
                return empty_thread_snapshot();
            } else {
                assert_eq!(vars["m"], expected);
                if query.contains("putChatCatalog") {
                    accept(&body, 1)
                } else {
                    json!({"chatCatalog":{"entries":[],"nextCursor":null}})
                }
            };
            ResponseTemplate::new(200).set_body_json(json!({"data":data}))
        })
        .mount(&server)
        .await;
    let a = client(&server, "a");
    let scope = scope_identity(root, &a, &machine, true).await.unwrap();
    let mut catalog = Catalog::default();
    enqueue(&mut catalog, "project", "chat", payload(1));
    let path = state_path(root, &scope);
    save(&path, &catalog).unwrap();
    let mut store = DurableCatalog::load(path).unwrap();
    exchange(&a, "project", &machine, &mut store).await.unwrap();
    assert!(!store
        .catalog()
        .chat("project", "chat")
        .unwrap()
        .is_pending());

    for (token, online, same) in [
        ("rotated", true, true),
        ("rotated", false, true),
        ("b", true, false),
    ] {
        let owner = scope_identity(root, &client(&server, token), &machine, online)
            .await
            .unwrap();
        assert_eq!(owner == scope, same);
        let cached = load(&state_path(root, &owner)).unwrap();
        assert_eq!(cached.chat("project", "chat").is_some(), same);
    }
    assert!(
        scope_identity(root, &client(&server, "unknown"), &machine, false)
            .await
            .is_err()
    );
    assert_eq!(installation(root).unwrap(), machine);
}
#[tokio::test]
#[ignore = "requires an explicitly provisioned disposable Sacrum fixture"]
async fn real_backend_catalog_roundtrip_restart_and_tombstone() {
    let env = |key: &str| std::env::var(key).expect("disposable chat test environment required");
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

    let accepted = store.catalog().chat(&project, &chat).unwrap();
    assert_eq!(accepted.remote.payload, data);
    assert!(!accepted.is_pending());
    let mut restarted = DurableCatalog::load(path).unwrap();
    let rejected = restarted.catalog().chat(&project, &rejected_chat).unwrap();
    assert_eq!(rejected.desired(), Some(&invalid));
    assert_eq!(
        rejected.rejection_code(),
        Some(RejectionCode::InvalidPayload)
    );
    exchange(&client, &project, &machine, &mut restarted)
        .await
        .unwrap();
    let accepted = restarted.catalog().chat(&project, &chat).unwrap();
    assert_eq!(accepted.remote.payload, data);
    assert_eq!(accepted.remote.revision, 1);

    data["deleted"] = json!(true);
    restarted.apply(|catalog| enqueue(catalog, &project, &chat, data));
    restarted.commit(SaveTrigger::LocalEdit).unwrap();
    exchange(&client, &project, &machine, &mut restarted)
        .await
        .unwrap();
    restarted.apply(|catalog| enqueue(catalog, &project, &chat, payload(22)));
    let deleted = restarted.catalog().chat(&project, &chat).unwrap();
    assert!(deleted.tombstoned() && !deleted.is_pending());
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
fn legacy_import_yields_to_canonical_data() {
    let mut catalog = Catalog::default();
    enqueue(&mut catalog, "project", "chat", payload(1));
    catalog
        .record_mut("project", &EntityKey::chat("chat"))
        .unwrap()
        .set_origin(PendingOrigin::LegacyImport);
    let mut canonical = payload(9);
    canonical["classifications"] = json!([{"labels":[]}]);
    merge(&mut catalog, "project", entry("chat", 7, canonical.clone()));
    let record = catalog.chat("project", "chat").unwrap();
    assert!(!record.is_pending());
    assert_eq!(record.visible(), &canonical);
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
    assert_eq!(project_session(&sessions[0], None)["status"], "working");
    let live = std::collections::HashSet::from(["live".to_string()]);
    assert_eq!(reset_inactive_activity(&mut sessions, &live), vec!["stale"]);
    assert_eq!(project_session(&sessions[0], None)["status"], "working");
    assert_eq!(project_session(&sessions[1], None)["status"], "idle");
    assert!(reset_inactive_activity(&mut sessions, &live).is_empty());

    let reloaded: Vec<LocalChatSessionIndexEntry> =
        serde_json::from_slice(&serde_json::to_vec(&sessions).unwrap()).unwrap();
    assert_eq!(
        reloaded[0].activity_status,
        LocalChatActivityStatus::Working
    );
    assert_eq!(reloaded[1].activity_status, LocalChatActivityStatus::Idle);
}

#[test]
fn only_a_current_pr_crosses_the_boundary_and_keeps_its_local_details() {
    let local = json!({
        "host": "github.com", "owner": "Example", "repo": "demo", "number": 7,
        "title": "local", "state": "open", "url": "https://github.com/Example/demo/pull/7"
    });
    for path in [Value::Null, json!("/here")] {
        for branch in [Value::Null, json!("feature")] {
            for link in [Value::Null, local.clone()] {
                for stale in [false, true] {
                    let saved = if stale {
                        json!("other")
                    } else {
                        branch.clone()
                    };
                    let mut association = json!({
                        "worktreePath": path, "branch": "recording", "prBranch": branch,
                        "pullRequest": {"branch": saved,"worktreePath":path,"pr":link},
                        "prLinkHistory": [local]
                    });
                    if branch.is_null() {
                        association["branch"] = Value::Null;
                    }
                    let linked = !stale && !link.is_null();
                    let mut raw = payload(1)["metadata"].clone();
                    raw["id"] = json!("chat");
                    raw["association"] = association.clone();
                    let wire = project_session(&serde_json::from_value(raw).unwrap(), None);
                    assert_eq!(wire["metadata"]["pr_number"].as_u64(), linked.then_some(7));

                    for number in [0, 7, 9] {
                        let remote = json!({"pr_host":"github.com","pr_owner":"example","pr_repo":"demo","pr_number":number});
                        let result = projection::hydrate_association(
                            Some(&association),
                            None,
                            None,
                            serde_json::from_value(remote).ok(),
                        );
                        let current = &result["pullRequest"];
                        assert_eq!(result["prLinkHistory"], association["prLinkHistory"]);
                        if number == 0 {
                            if linked {
                                assert!(current.is_null())
                            } else {
                                assert_eq!(current, &association["pullRequest"])
                            }
                        } else {
                            assert_eq!(current["branch"], branch);
                            assert_eq!(current["worktreePath"], path);
                            assert_eq!(current["pr"]["number"], number);
                            assert_eq!(
                                current["pr"]["title"],
                                if linked && number == 7 { "local" } else { "" }
                            );
                        }
                    }
                }
            }
        }
    }
}

#[hegel::test]
fn projection_drops_arbitrary_git_fields_and_bookkeeping(tc: TestCase) {
    let marker = format!("private-{}", tc.draw(gs::integers::<u64>()));
    let task_id = "00000000-0000-4000-8000-000000000001";
    let mut raw = payload(1)["metadata"].clone();
    raw["id"] = json!("identity");
    raw["projectPath"] = json!(marker);
    raw["queuedMessages"] = json!([marker]);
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
        let mut unknown = raw.clone();
        unknown[field] = json!(marker);
        assert!(LocalChatSessionIndexEntry::deserialize(&unknown).is_err());
    }

    let session: LocalChatSessionIndexEntry = serde_json::from_value(raw).unwrap();
    let wire = project_session(&session, None);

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

#[hegel::test]
fn latest_intent_and_terminal_delete_survive_reordering_and_restart(tc: TestCase) {
    let mut catalog = Catalog::default();
    let mut model = BTreeMap::new();
    for revision in 1..=tc.draw(gs::integers::<u64>().min_value(1).max_value(80)) {
        let project = tc.draw(gs::integers::<u8>().max_value(2)).to_string();
        let chat = tc.draw(gs::integers::<u8>().max_value(3)).to_string();
        let key = (project.clone(), chat.clone());
        let value = tc.draw(gs::integers::<u8>());
        match tc.draw(gs::integers::<u8>().max_value(6)) {
            0..=2 => {
                if model.get(&key) != Some(&None) {
                    model.insert(key, Some(value));
                }
                enqueue(&mut catalog, &project, &chat, payload(value));
            }
            3 | 4 if model.contains_key(&key) => {
                model.insert(key, None);
                let mut deleted = payload(value);
                deleted["deleted"] = json!(true);
                if tc.draw(gs::booleans()) {
                    enqueue(&mut catalog, &project, &chat, deleted);
                } else {
                    merge(&mut catalog, &project, entry(&chat, revision, deleted));
                }
            }
            5 => {
                if let Some(record) = catalog.chat(&project, &chat) {
                    let row = entry(&chat, revision, record.visible().clone());
                    merge(&mut catalog, &project, row.clone());
                    merge(&mut catalog, &project, row);
                    merge(&mut catalog, &project, entry(&chat, 0, payload(0)));
                }
            }
            _ => catalog = storage::decode(&storage::encode(&catalog).unwrap()).unwrap(),
        }
        for ((project, chat), intent) in &model {
            let record = catalog.chat(project, chat).unwrap();
            assert_eq!(record.tombstoned(), intent.is_none());
            if let Some(value) = intent {
                assert_eq!(
                    record.visible()["metadata"]["label"],
                    format!("chat-{value}")
                )
            }
        }
    }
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

#[tokio::test]
async fn pages_and_live_changes_reconcile_without_losing_hidden_rows() {
    for complete in [true, false] {
        let (_server, client, requests) = counting_server(move |body| {
            assert!(body["query"]
                .as_str()
                .unwrap()
                .contains(&format!("includeCompleted:{complete}")));
            assert_eq!(body["variables"]["p"], "project");
            assert_eq!(body["variables"]["m"], "machine");
            let (id, mut data, next) = match body["variables"]["after"].as_str() {
                None => ("general", payload(1), Some("a")),
                Some("a") => ("other", payload(2), Some("b")),
                Some("b") => ("discussion", payload(3), None),
                _ => panic!("unexpected cursor"),
            };
            if id == "discussion" {
                data["metadata"]["kind"] = json!("discussion");
                data["parent_chat_id"] = json!("completed");
                data["review_thread_id"] = json!(Uuid::new_v4());
            }
            let row = json!({"chatId": id, "revision": 1, "payload": data});
            json!({"chatCatalog": {"entries": [row], "nextCursor": next}})
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let mut catalog = Catalog::default();
        merge(&mut catalog, "project", entry("completed", 1, payload(4)));
        enqueue(&mut catalog, "project", "pending", payload(5));
        let query = HistoryQuery::begin(&catalog, "project", "/work", complete);
        let rows = entity::fetch_pages(&client, "project", "machine", EntityKind::Chat, complete)
            .await
            .unwrap();
        assert_eq!(*requests.lock().unwrap(), ["scan"; 3]);
        merge(&mut catalog, "project", entry("incremental", 2, payload(6)));
        let mut store = store(dir.path(), &catalog);
        let history = query.merge(&mut store, rows).unwrap();
        let ids: Vec<_> = history.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["general", "incremental", "other", "pending"]);
        assert_eq!(history.excluded_ids, ["completed", "discussion"]);
        let saved = load(store.path()).unwrap();
        assert_eq!(saved.history_exclusions.contains_key("project"), !complete);
        assert!(saved.chat("project", "pending").unwrap().is_pending());
        assert_eq!(saved.records("project").count(), 6);
    }
}

#[tokio::test]
async fn lost_ack_is_settled_from_snapshot_after_restart() {
    let server = MockServer::start().await;
    let remote = std::sync::Mutex::new(None::<Value>);
    Mock::given(matchers::method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let query = body["query"].as_str().unwrap();
            if query.contains("reviewThreads(") {
                return empty_thread_snapshot();
            }
            let mut row = remote.lock().unwrap();
            if query.contains("putChatCatalog") {
                let vars = &body["variables"];
                assert!(row.is_none());
                assert_eq!(vars["r"], 0);
                let sent: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
                assert_eq!(sent, payload(7));
                *row = Some(json!({"chatId":vars["c"],"revision":1,"payload":sent}));
                return ResponseTemplate::new(503);
            }
            let entries: Vec<_> = row.iter().collect();
            ResponseTemplate::new(200).set_body_json(
                json!({"data":{"chatCatalog":{"entries":entries,"nextCursor":null}}}),
            )
        })
        .mount(&server)
        .await;
    let client = client(&server, "fixture");
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::default();
    enqueue(&mut catalog, "project", "chat", payload(7));
    let mutation = catalog.chat("project", "chat").unwrap().mutation_id();
    let mut store = store(dir.path(), &catalog);
    assert!(exchange(&client, "project", "machine", &mut store)
        .await
        .is_err());
    let path = store.path().to_owned();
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
    let record = restarted.catalog().chat("project", "chat").unwrap();
    assert_eq!(record.remote.revision, 1);
    assert!(!record.is_pending());

    assert!(!path.with_extension("expected.json").exists());
    let expected_path = write_expected_diagnostic(&path, restarted.catalog()).unwrap();
    let expected: Value = serde_json::from_slice(&fs::read(expected_path).unwrap()).unwrap();
    assert_eq!(expected["pending"], json!([]));
    assert_eq!(expected["projects"][0]["entries"][0]["payload"], payload(7));
}

#[tokio::test]
async fn edits_only_deliver_changes_and_recovery_verifies_imports() {
    let (_server, client, requests) = counting_server(|body| {
        let vars = &body["variables"];
        if body["query"].as_str().unwrap().contains("putChatCatalog") {
            assert_eq!(vars["p"], "project");
            if vars["c"] == "chat" {
                assert_eq!(vars["r"], 1);
                let sent: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
                assert_eq!(sent["classifications"][0]["tool_id"], "t");
            }
            return accept(body, 2);
        }
        let row = json!({"chatId": "chat", "revision": 1, "payload": payload(1)});
        json!({"chatCatalog": {"entries": [row], "nextCursor": null}})
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::default();
    migration::queue(&mut catalog, "project/chat", payload(1));
    let mut store = store(dir.path(), &catalog);
    sync_project(
        &client,
        "project",
        "machine",
        &mut store,
        &SyncRequest::Recover,
    )
    .await
    .unwrap();
    assert!(store.catalog().migration.verified.contains("project/chat"));
    assert_eq!(*requests.lock().unwrap(), ["scan"]);
    requests.lock().unwrap().clear();

    let mut changed = payload(1);
    changed["classifications"] = json!([{"tool_id":"t"}]);
    store.apply(|c| enqueue(c, "project", "chat", changed));
    store.apply(|c| migration::queue(c, "other/chat", payload(1)));
    let edit = SyncRequest::Edit {
        deleted_ids: &[],
        changed_ids: None,
    };
    for project in ["project", "other", "project"] {
        sync_project(&client, project, "machine", &mut store, &edit)
            .await
            .unwrap();
    }
    assert_eq!(*requests.lock().unwrap(), ["put"]);
    requests.lock().unwrap().clear();

    store.apply(|c| {
        migration::queue(c, "project/next", payload(5)).or(enqueue(
            c,
            "project",
            "next",
            payload(5),
        ))
    });
    sync_project(
        &client,
        "project",
        "machine",
        &mut store,
        &SyncRequest::Recover,
    )
    .await
    .unwrap();
    assert_eq!(*requests.lock().unwrap(), ["scan", "put", "scan"]);
}

#[tokio::test]
async fn conflicts_converge_or_retain_intent_with_bounded_retries() {
    for (limit, deleted) in [(1, false), (DELIVERY_ATTEMPTS, false), (1, true)] {
        let (_server, client, requests) = counting_server(move |body| {
            let revision = body["variables"]["r"].as_u64().unwrap();
            if revision > limit as u64 {
                return accept(body, revision + 1);
            }
            let mut remote = payload(9);
            remote["deleted"] = json!(deleted);
            let row = json!({"chatId": "chat", "revision": revision + 1, "payload": remote});
            json!({"putChatCatalog": {"status": "conflict", "entry": row}})
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let mut catalog = Catalog::default();
        merge(&mut catalog, "project", entry("chat", 1, payload(1)));
        enqueue(&mut catalog, "project", "chat", payload(2));
        let mut store = store(dir.path(), &catalog);
        deliver(&client, "project", "machine", &mut store)
            .await
            .unwrap();
        let saved = load(store.path()).unwrap();
        let row = saved.chat("project", "chat").unwrap();
        let count = requests.lock().unwrap().len();
        if deleted {
            assert_eq!(count, 1);
            assert!(row.tombstoned() && !row.is_pending());
        } else {
            assert_eq!(count, (limit + 1).min(DELIVERY_ATTEMPTS));
            assert_eq!(row.is_conflicted(), limit == DELIVERY_ATTEMPTS);
            assert_eq!(row.visible(), &payload(2));
        }
    }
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
fn cdc_preserves_local_state_and_settles_echoes() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::default();
    merge(&mut catalog, "project", entry("chat", 1, payload(1)));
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

    let mut store = store(dir.path(), &catalog);
    let mut apply = |id: &str, revision, data| {
        apply_chat_entry(&mut store, "project", "/repo", change(id, revision, data)).unwrap()
    };
    let row = apply("chat", 2, payload(5)).unwrap().session.unwrap();
    assert_eq!(row.metadata.label, "chat-5");
    assert_eq!(row.project_path.as_deref(), Some("/repo"));
    assert_eq!(row.steering_turn_ids.unwrap()["steer:1"], "turn-1");
    assert_eq!(row.association.unwrap()["worktreePath"], "local-only");
    assert_eq!(
        apply("new", 1, payload(6))
            .unwrap()
            .session
            .unwrap()
            .metadata
            .label,
        "chat-6"
    );
    for revision in [0, 1, 2] {
        assert!(apply("chat", revision, payload(8)).is_none());
    }

    store.apply(|c| enqueue(c, "project", "chat", payload(7)));
    let mutation = store
        .catalog()
        .chat("project", "chat")
        .unwrap()
        .mutation_id()
        .to_owned();
    for (revision, value) in [(3, 8), (4, 7)] {
        let change = change("chat", revision, payload(value));
        assert!(apply_chat_entry(&mut store, "project", "/repo", change)
            .unwrap()
            .is_none());
        let saved = load(store.path()).unwrap();
        let row = saved.chat("project", "chat").unwrap();
        assert_eq!(row.remote.revision, revision);
        assert_eq!(row.visible(), &payload(7));
        assert_eq!(row.is_pending(), value != 7);
        if row.is_pending() {
            assert_eq!(row.mutation_id(), mutation)
        }
    }

    let mut deleted = payload(7);
    deleted["deleted"] = json!(true);
    let update = apply_chat_entry(&mut store, "project", "/repo", change("chat", 5, deleted))
        .unwrap()
        .unwrap();
    assert!(update.session.is_none());
    assert!(store
        .catalog()
        .chat("project", "chat")
        .unwrap()
        .tombstoned());
}
#[test]
fn discussion_cdc_persists_transport_state_without_hydrating_regular_chat() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.json");
    let mut catalog = Catalog::default();
    merge(&mut catalog, "project", entry("main", 1, payload(1)));

    let thread_id = Uuid::new_v4();
    let mut index_entry = payload(2)["metadata"].clone();
    index_entry["id"] = json!("discussion");
    index_entry["discussionBinding"] = json!({
        "parentChatId": "main", "reviewThreadId": thread_id, "worktreePath": "/checkout",
    });
    let original: LocalChatSessionIndexEntry = serde_json::from_value(index_entry).unwrap();
    let discussion = project_session(&original, None);
    assert!(!discussion.to_string().contains("/checkout"));
    catalog.sidecars.insert(
        key("project", "discussion"),
        migration::from_session(&original),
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
    session.metadata.title = Some("Updated discussion".into());
    session.metadata.thread_total_tokens = Some(12);
    session.association = Some(json!({"ticketId": "should-not-project"}));
    let update = project_session(session, None);
    assert_eq!(update["metadata"]["kind"], "discussion");
    assert_eq!(update["metadata"]["title"], "Updated discussion");
    assert_eq!(update["metadata"]["threadTotalTokens"], 12);
    assert_eq!(update["review_thread_id"], discussion["review_thread_id"]);
    assert_eq!(update["parent_chat_id"], "main");
    assert!(update["task_id"].is_null());
}

#[test]
fn cdc_for_other_installations_or_unconfigured_projects_is_out_of_scope() {
    let projects = || {
        vec![CatalogProject {
            slug: "slug".into(),
            project_id: "project".into(),
            path: "/repo".into(),
        }]
    };
    assert!(change_scope(&change("chat", 1, payload(1)), "machine", projects()).is_some());
    assert!(change_scope(&change("chat", 1, payload(1)), "other-machine", projects()).is_none());
    let mut foreign = change("chat", 1, payload(1));
    foreign.project_id = "elsewhere".into();
    assert!(change_scope(&foreign, "machine", projects()).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn deliver_over_uds_fails_promptly_when_socket_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let catalog_path = dir.path().join("chat-catalog-scope.json");
    let mut store = DurableCatalog::load(catalog_path).unwrap();
    let _ = store.apply(|catalog| enqueue(catalog, "project", "chat-1", payload(1)));

    let missing_socket = dir.path().join("missing-daemon.sock");
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        deliver_over_uds(&missing_socket, "project", &mut store),
    )
    .await
    .expect("deliver_over_uds must not hang when the daemon socket is unavailable");

    assert!(result.is_err());
    assert!(store
        .catalog()
        .chat("project", "chat-1")
        .unwrap()
        .is_pending());
}

#[tokio::test]
async fn mid_flight_client_change_aborts_sync_save_move_and_history() {
    use wiremock::{matchers::method, Mock, MockServer, Request, Respond, ResponseTemplate};

    struct ClearClientOnTrigger {
        lock: Arc<tokio::sync::RwLock<Option<Arc<GraphqlClient>>>>,
        trigger: &'static str,
        body: Value,
    }

    impl Respond for ClearClientOnTrigger {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let text = std::str::from_utf8(&request.body).unwrap_or("");
            if text.contains(self.trigger) {
                let mut guard = self
                    .lock
                    .try_write()
                    .expect("network calls must not hold the live client lock");
                *guard = None;
            }
            ResponseTemplate::new(200).set_body_json(self.body.clone())
        }
    }

    let make_client = |uri: &str, token: &str| {
        Arc::new(GraphqlClient::new(vertebrae_sacrum_client::SacrumConfig {
            base_url: uri.into(),
            api_token: token.into(),
            project_id: "source".into(),
        }))
    };

    let seed_account = |root: &Path, client: &GraphqlClient, catalog: &Catalog| -> PathBuf {
        let machine = installation(root).unwrap();
        let owner = format!("{}/user-a", client.backend_identity());
        let scope = format!("{:x}", Sha256::digest(owner.as_bytes()));
        let mut aliases = BTreeMap::new();
        aliases.insert(client.connection_identity().to_owned(), scope.clone());
        durable_write(
            &root.join("chat-catalog-accounts.json"),
            &serde_json::to_vec(&aliases).unwrap(),
        )
        .unwrap();
        let path = state_path(root, &scope);
        save(&path, catalog).unwrap();
        let _ = machine;
        path
    };

    let projects = vec![
        CatalogProject {
            project_id: "source".into(),
            slug: "source".into(),
            path: "/source".into(),
        },
        CatalogProject {
            project_id: "dest".into(),
            slug: "dest".into(),
            path: "/dest".into(),
        },
    ];

    // 1. load_local_chat_project_history aborts when client is cleared during fetch_pages.
    {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let client_a = make_client(&server.uri(), "token-a");
        let lock = Arc::new(tokio::sync::RwLock::new(Some(Arc::clone(&client_a))));
        let catalog_path = seed_account(dir.path(), &client_a, &Catalog::default());

        Mock::given(method("POST"))
            .respond_with(ClearClientOnTrigger {
                lock: Arc::clone(&lock),
                trigger: "chatCatalogEntries",
                body: json!({
                    "data": {
                        "chatCatalogEntries": {
                            "entries": [{"chatId": "stale", "revision": 1, "payload": payload(1)}],
                            "nextCursor": null
                        }
                    }
                }),
            })
            .mount(&server)
            .await;

        let ctx = CatalogContext {
            client: &lock,
            projects: projects.clone(),
            root: Some(dir.path().to_path_buf()),
        };
        assert!(ctx.load_history("source".into(), true).await.is_err());
        assert!(load(&catalog_path)
            .unwrap()
            .chat("source", "stale")
            .is_none());
    }

    // 2. move_local_chat aborts when client is cleared during moveChatCatalog.
    {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let client_a = make_client(&server.uri(), "token-a");
        let lock = Arc::new(tokio::sync::RwLock::new(Some(Arc::clone(&client_a))));
        let mut initial = Catalog::default();
        let _ = merge(
            &mut initial,
            "source",
            Entry {
                id: EntityKey::chat("chat-move"),
                revision: 1,
                payload: payload(1),
            },
        );
        let catalog_path = seed_account(dir.path(), &client_a, &initial);

        Mock::given(method("POST"))
            .respond_with(ClearClientOnTrigger {
                lock: Arc::clone(&lock),
                trigger: "moveChatCatalog",
                body: json!({
                    "data": {
                        "moveChatCatalog": {
                            "status": "accepted",
                            "entries": [{
                                "projectId": "dest",
                                "chatId": "chat-move",
                                "revision": 2,
                                "payload": payload(1)
                            }]
                        }
                    }
                }),
            })
            .mount(&server)
            .await;

        let ctx = CatalogContext {
            client: &lock,
            projects: projects.clone(),
            root: Some(dir.path().to_path_buf()),
        };
        let res = ctx
            .move_chat(
                "chat-move".into(),
                "/source".into(),
                "dest".into(),
                Uuid::new_v4().to_string(),
            )
            .await;
        assert!(res.is_err());
        let after = load(&catalog_path).unwrap();
        assert!(after.chat("source", "chat-move").is_some());
        assert!(after.chat("dest", "chat-move").is_none());
    }

    // 3. synchronize (and save_pending, which calls access.sync) abort on mid-flight client change.
    for is_save in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let client_a = make_client(&server.uri(), "token-a");
        let lock = Arc::new(tokio::sync::RwLock::new(Some(Arc::clone(&client_a))));
        let mut initial = Catalog::default();
        if is_save {
            let _ = enqueue(&mut initial, "source", "chat-sync", payload(1));
        }
        let _catalog_path = seed_account(dir.path(), &client_a, &initial);

        Mock::given(method("POST"))
            .respond_with(ClearClientOnTrigger {
                lock: Arc::clone(&lock),
                trigger: "GraphQL",
                body: json!({
                    "data": {
                        "chatCatalogEntries": {
                            "entries": [],
                            "nextCursor": null
                        }
                    }
                }),
            })
            .mount(&server)
            .await;

        let client_b = make_client(&server.uri(), "token-b");
        let lock_swap = Arc::new(tokio::sync::RwLock::new(Some(Arc::clone(&client_a))));
        let swap_server = MockServer::start().await;
        struct SwapClient {
            lock: Arc<tokio::sync::RwLock<Option<Arc<GraphqlClient>>>>,
            replacement: Arc<GraphqlClient>,
        }
        impl Respond for SwapClient {
            fn respond(&self, _request: &Request) -> ResponseTemplate {
                let mut guard = self.lock.try_write().unwrap();
                *guard = Some(Arc::clone(&self.replacement));
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "chatCatalogEntries": {
                            "entries": [],
                            "nextCursor": null
                        },
                        "upsertChatCatalogBatch": {
                            "results": [{
                                "status": "accepted",
                                "entry": {
                                    "chatId": "chat-sync",
                                    "revision": 1,
                                    "payload": payload(1)
                                }
                            }]
                        }
                    }
                }))
            }
        }
        let client_a_swap = make_client(&swap_server.uri(), "token-a");
        *lock_swap.write().await = Some(Arc::clone(&client_a_swap));
        let _ = seed_account(dir.path(), &client_a_swap, &initial);
        Mock::given(method("POST"))
            .respond_with(SwapClient {
                lock: Arc::clone(&lock_swap),
                replacement: client_b,
            })
            .mount(&swap_server)
            .await;

        let ctx = CatalogContext {
            client: &lock_swap,
            projects: projects.clone(),
            root: Some(dir.path().to_path_buf()),
        };
        let mut sessions = Vec::new();
        let res = if is_save {
            save_pending(
                &ctx,
                &dir.path().join("local-chat-session-index.json"),
                &mut sessions,
                &[],
                SaveLocalChatSessionIndexInput {
                    sessions: Vec::new(),
                    deleted_ids: Vec::new(),
                    changed_ids: Some(Vec::new()),
                },
            )
            .await
            .map(|_| ())
        } else {
            synchronize(&ctx, &mut sessions, SyncRequest::Recover)
                .await
                .map(|_| ())
        };
        assert!(
            res.is_err(),
            "expected mid-flight account switch to abort (is_save={is_save})"
        );
    }
}
