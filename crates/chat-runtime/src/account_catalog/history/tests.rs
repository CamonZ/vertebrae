use super::super::{
    tests::{accept, empty_thread_snapshot, payload, provision},
    *,
};
use crate::store::{chat_visibility::read_stats, LocalChatStore, LOCAL_CHAT_DB_FILENAME};
use std::sync::Mutex as SyncMutex;
use vertebrae_sacrum_client::SacrumConfig;
use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

type Completed = Arc<SyncMutex<bool>>;

fn ids(sessions: &[LocalChatSessionIndexEntry]) -> Vec<&str> {
    sessions.iter().map(|chat| chat.id.as_str()).collect()
}

/// Account "a" holds two chats in project "p", the first linked to a ticket,
/// and one in project "q". Any other account is empty.
async fn sacrum(completed: Completed) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let query = body["query"].as_str().unwrap();
            let owner = request.headers["authorization"] == "Bearer a";
            let data = if query.contains("registerChatInstallation") {
                let user = if owner { "a" } else { "b" };
                json!({"registerChatInstallation": {"id": body["variables"]["id"], "userId": user}})
            } else if query.contains("reviewThreads(") {
                return empty_thread_snapshot();
            } else if query.contains("putChatCatalog") {
                accept(&body, 1)
            } else {
                let hides = query.contains("includeCompleted:false") && *completed.lock().unwrap();
                let chats: &[&str] = match body["variables"]["p"].as_str().unwrap() {
                    _ if !owner => &[],
                    "p" if hides => &["open"],
                    "p" => &["linked", "open"],
                    _ => &["other"],
                };
                let entries: Vec<_> = chats
                    .iter()
                    .map(|id| json!({"id": id, "revision": 1, "payload": payload(1)}))
                    .collect();
                json!({"chatCatalog": {"entries": entries, "nextCursor": null}})
            };
            ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
        })
        .mount(&server)
        .await;
    server
}

fn connection(uri: &str, token: &str) -> tokio::sync::RwLock<Option<Arc<GraphqlClient>>> {
    tokio::sync::RwLock::new(Some(Arc::new(GraphqlClient::new(SacrumConfig {
        base_url: uri.into(),
        api_token: token.into(),
        project_id: "p".into(),
    }))))
}

fn context<'a>(
    client: &'a tokio::sync::RwLock<Option<Arc<GraphqlClient>>>,
    root: &Path,
) -> CatalogContext<'a> {
    let projects = ["p", "q"].map(|id| CatalogProject {
        project_id: id.into(),
        slug: id.into(),
        path: format!("/{id}"),
    });
    CatalogContext {
        client,
        projects: projects.into(),
        root: Some(root.into()),
    }
}

#[tokio::test]
async fn history_follows_a_ticket_while_every_chat_stays_available_offline() {
    let dir = tempfile::tempdir().unwrap();
    provision(dir.path());
    let completed = Completed::default();
    let server = sacrum(completed.clone()).await;
    let client = connection(&server.uri(), "a");
    let ctx = context(&client, dir.path());

    assert!(ctx.load_exclusions("p".into()).await.unwrap().is_empty());
    let history = ctx.load_history("p".into(), false).await.unwrap();
    assert_eq!(ids(&history.sessions), ["linked", "open"]);
    ctx.load_history("q".into(), false).await.unwrap();
    read_stats::take();

    *completed.lock().unwrap() = true;
    let history = ctx.load_history("p".into(), false).await.unwrap();
    assert_eq!(ids(&history.sessions), ["open"]);
    assert_eq!(history.excluded_ids, ["linked"]);
    let full = ctx.load_history("p".into(), true).await.unwrap();
    assert_eq!(ids(&full.sessions), ["linked", "open"]);
    assert!(full.excluded_ids.is_empty());
    assert_eq!(ctx.load_exclusions("p".into()).await.unwrap(), ["linked"]);
    assert!(ctx.load_exclusions("q".into()).await.unwrap().is_empty());

    // Open tabs and All projects need the hidden chats of every project.
    let mut cached = vec![];
    hydrate_cached(&ctx, &mut cached).await.unwrap();
    assert_eq!(ids(&cached), ["linked", "open", "other"]);
    assert_eq!(read_stats::take().document_bytes, 0);

    let other_account = connection(&server.uri(), "b");
    let other = context(&other_account, dir.path());
    let history = other.load_history("p".into(), true).await.unwrap();
    assert!(history.sessions.is_empty() && history.excluded_ids.is_empty());
    assert!(other.load_exclusions("p".into()).await.unwrap().is_empty());

    server.reset().await;
    assert!(ctx.load_history("p".into(), false).await.is_err());
    assert_eq!(ctx.load_exclusions("p".into()).await.unwrap(), ["linked"]);
}

#[tokio::test]
async fn a_history_read_delivers_pending_edits_first() {
    let dir = tempfile::tempdir().unwrap();
    provision(dir.path());
    let server = sacrum(Completed::default()).await;
    let client = connection(&server.uri(), "a");
    let ctx = context(&client, dir.path());
    let access = CatalogAccess::open(&ctx).await.unwrap().unwrap();
    let path = access.path(true).await.unwrap();
    drop(access);
    let mut catalog = Catalog::default();
    let _ = enqueue(&mut catalog, "p", "draft", payload(2));
    save(&path, &catalog).unwrap();

    let history = ctx.load_history("p".into(), false).await.unwrap();

    let record = load(&path).unwrap().chat("p", "draft").cloned().unwrap();
    assert!(!record.is_pending());
    assert_eq!(record.remote.revision, 1);
    // Sacrum's answer does not list it, as after its ticket was completed.
    assert_eq!(history.excluded_ids, ["draft"]);
}

fn exclusions(path: &Path) -> Vec<String> {
    ChatView::open(path).unwrap().exclusions("p").unwrap()
}

#[test]
fn an_upgraded_database_keeps_its_exclusions_and_a_lost_document_drops_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(TEST_DOCUMENT);
    let mut catalog = Catalog::default();
    let mut deleted = payload(1);
    deleted["deleted"] = json!(true);
    for (id, payload) in [
        ("shown", payload(1)),
        ("done", payload(1)),
        ("z-deleted", deleted),
    ] {
        let _ = enqueue(&mut catalog, "p", id, payload);
    }
    catalog
        .history_exclusions
        .insert("p".into(), vec!["z-deleted".into(), "done".into()]);
    save(&path, &catalog).unwrap();

    let database = dir.path().join(LOCAL_CHAT_DB_FILENAME);
    let raw = rusqlite::Connection::open(&database).unwrap();
    raw.execute_batch(
        "DROP TRIGGER catalog_document_insert_stales_chat_view;
         DROP TRIGGER catalog_document_update_stales_chat_view;
         DROP TRIGGER catalog_document_delete_drops_chat_view;
         DROP TABLE catalog_chat_views;
         DROP TABLE catalog_chats;
         DROP TABLE catalog_deliverable_projects;
         DROP TABLE project_checkouts;
         DROP TABLE checkout_roots;
         DROP TABLE removed_projects;
         PRAGMA user_version = 10;",
    )
    .unwrap();
    assert_eq!(exclusions(&path), ["z-deleted", "done"]);

    // The document's own list is adopted once and never overrides a newer read.
    let view = ChatView::open(&path).unwrap();
    view.set_exclusions("p", &BTreeMap::new()).unwrap();
    raw.execute(
        "UPDATE catalog_sidecars SET updated_at='later' WHERE kind='catalog_document'",
        [],
    )
    .unwrap();
    assert!(exclusions(&path).is_empty());

    raw.execute(
        "DELETE FROM catalog_sidecars WHERE kind='catalog_document'",
        [],
    )
    .unwrap();
    let view = ChatView::open(&path).unwrap();
    assert!(view.visibility("p").unwrap().is_empty());
    assert!(!view.has_deliverable_changes("p").unwrap());
}

#[test]
fn older_documents_are_upgraded_and_damaged_ones_fail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(TEST_DOCUMENT);
    let legacy = json!({
        "records": {"p/old": {
            "remote": {"chatId": "old", "revision": 3, "payload": payload(1)},
            "desired": null, "mutation_id": "m",
        }},
        "unmapped": [],
    });
    transport_write(&path, &serde_json::to_vec(&legacy).unwrap()).unwrap();
    let rows = ChatView::open(&path).unwrap().visibility("p").unwrap();
    assert_eq!((rows[0].chat_id.as_str(), rows[0].revision), ("old", 3));

    let damaged = br#"{"version":3,"unmapped":[],"projects":{"p":{"chat:old":{"remote":1}}}}"#;
    transport_write(&path, damaged).unwrap();
    assert!(ChatView::open(&path).is_err());
}

/// Every read of the view is a search of an index, not a scan of the table.
#[test]
fn view_reads_use_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let store = LocalChatStore::open(dir.path().join(LOCAL_CHAT_DB_FILENAME)).unwrap();
    let raw = rusqlite::Connection::open(store.path()).unwrap();
    for (query, index) in [
        (
            "SELECT chat_id, state, revision, discussion_parent FROM catalog_chats
             WHERE scope='s' AND project_id='p' ORDER BY chat_id",
            "COVERING INDEX idx_catalog_chats_visibility (scope=? AND project_id=?)",
        ),
        (
            "SELECT chat_id FROM catalog_chats WHERE scope='s' AND project_id='p'
             AND exclusion IS NOT NULL ORDER BY exclusion, chat_id",
            "COVERING INDEX idx_catalog_chats_exclusion (scope=? AND project_id=?",
        ),
        (
            "SELECT record_json FROM catalog_chats WHERE scope='s' AND chat_id='c'",
            "INDEX idx_catalog_chats_id (scope=? AND chat_id=?)",
        ),
    ] {
        let plan: Vec<String> = raw
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap()
            .query_map([], |row| row.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(plan.len() == 1 && plan[0].contains(index), "{plan:?}");
    }
}
