//! Review threads and discussions synchronized between two daemon homes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_chat_runtime::store::LEGACY_INSTALLATION_ID_FILENAME;
use vertebrae_daemon::local_server::{
    LocalServerRequest, LocalServerResult, ReviewThreadChangedDto, WsEventPayload, WsTopic,
};

use crate::DaemonWorld;
use crate::steps::setup::{create_daemon, create_project, create_project_and_daemon};
use crate::support::local_api::{LocalApiClient, LocalApiError};
use crate::support::outbox_trace::{Entity, OutboxTrace};
use crate::support::sacrum_link::{CatalogRequest, SacrumLink};

const LIMIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(50);

pub struct ReviewSync {
    projects: [Project; 2],
    installation: Uuid,
    link: SacrumLink,
    first: LocalApiClient,
    peer: LocalApiClient,
    /// Main chat that a scenario deletes, in the first project.
    deleted_chat: String,
    /// Thread under `deleted_chat`.
    deleted_thread: Uuid,
    /// Threads that outlive the deletion, by position of their project.
    surviving: [BTreeSet<Uuid>; 2],
    /// Discussions the peer queued offline, by position of their project.
    queued: Vec<Discussion>,
    /// Thread that Sacrum rejects, in the first project.
    invalid_thread: Uuid,
    /// Queued discussion under `deleted_chat`.
    orphan: Discussion,
    /// Requests over the link before the peer went offline.
    seen_requests: usize,
    /// The peer's delivery, for comparison with the outbox model.
    trace: OutboxTrace,
    /// Requests over the link that `trace` covers.
    traced_requests: usize,
    /// The peer's last report of its outbox that a step waited for.
    held: Value,
}

struct Project {
    id: String,
    path: String,
}

/// A main chat, a review thread in it and the discussion of that thread.
struct Discussion {
    parent: String,
    thread: Uuid,
    chat: String,
}

impl Discussion {
    fn under(parent: String) -> Self {
        Self {
            parent,
            thread: Uuid::new_v4(),
            chat: new_chat(),
        }
    }
}

/// Entries of one project. `chats` and `threads` leave out deleted ones.
#[derive(Debug, Default)]
struct SacrumCatalog {
    chats: BTreeMap<String, Entry>,
    threads: BTreeMap<String, Entry>,
    /// Revision and deletion of every entry.
    rows: BTreeMap<String, (u64, bool)>,
}

#[derive(Debug)]
struct Entry {
    revision: u64,
    payload: Value,
}

impl ReviewSync {
    /// Entity IDs written since the peer went offline, in the order of their
    /// first attempt. Recovery retries rejected writes, so later ones repeat.
    fn first_writes(&self, project: &str) -> Vec<String> {
        let mut order = Vec::new();
        for request in &self.link.requests()[self.seen_requests..] {
            if let CatalogRequest::Write {
                project: owner,
                entity,
            } = request
                && owner == project
                && !order.contains(entity)
            {
                order.push(entity.clone());
            }
        }
        order
    }

    async fn sacrum_catalog(
        &self,
        client: &vertebrae_sacrum_client::GraphqlClient,
        project: &Project,
    ) -> SacrumCatalog {
        let mut catalog = SacrumCatalog::default();
        for (query, field, id, entries) in [
            (
                "query($p:Uuid4!,$m:Uuid4!){chatCatalog(projectId:$p,installationId:$m,includeCompleted:true){entries{chatId revision payload}}}",
                "chatCatalog",
                "chatId",
                &mut catalog.chats,
            ),
            (
                "query($p:Uuid4!,$m:Uuid4!){reviewThreads(projectId:$p,installationId:$m){entries{threadId revision payload}}}",
                "reviewThreads",
                "threadId",
                &mut catalog.threads,
            ),
        ] {
            let variables = json!({"p": project.id, "m": self.installation});
            let page: Value = client
                .execute(query, variables, field)
                .await
                .unwrap_or_else(|error| panic!("read {field} from Sacrum: {error}"));
            for entry in page["entries"].as_array().expect("catalog entries") {
                let entry_id = entry[id].as_str().expect("entry ID").to_owned();
                let revision = entry["revision"].as_u64().expect("entry revision");
                let deleted = entry["payload"]["deleted"] == true;
                catalog.rows.insert(entry_id.clone(), (revision, deleted));
                if deleted {
                    continue;
                }
                entries.insert(
                    entry_id,
                    Entry {
                        revision,
                        payload: entry["payload"].clone(),
                    },
                );
            }
        }
        catalog
    }

    /// Whether the scenario loses a reply rather than refusing a thread.
    fn loses_reply(&self) -> bool {
        self.invalid_thread.is_nil()
    }

    /// The entities that `trace` covers. Which project a reconnect visits first
    /// is only fixed right after a background sync, so the scenario that loses a
    /// reply covers the first project alone.
    fn traced_entities(&self) -> Vec<Entity> {
        let named = |names: [&'static str; 3], item: &Discussion| {
            let ids = [
                item.parent.clone(),
                item.thread.to_string(),
                item.chat.clone(),
            ];
            names
                .into_iter()
                .zip(ids)
                .map(|(name, id)| Entity { name, id })
                .collect::<Vec<_>>()
        };
        let mut entities = named(["main", "thread", "discussion"], &self.queued[0]);
        if !self.loses_reply() {
            entities.push(Entity {
                name: "invalid",
                id: self.invalid_thread.to_string(),
            });
            entities.extend(named(["known", "orphan", "orphanChat"], &self.orphan));
            entities.extend(named(
                ["otherMain", "otherThread", "otherDiscussion"],
                &self.queued[1],
            ));
        }
        entities
    }

    /// Adds the writes that reached Sacrum since the last call to `trace`, then
    /// what Sacrum and the peer hold. `cut` is whether the link dropped at the
    /// last write.
    async fn trace_delivery(&mut self, client: &vertebrae_sacrum_client::GraphqlClient, cut: bool) {
        let entities = self.traced_entities();
        let requests = self.link.requests();
        let written = requests[self.traced_requests..]
            .iter()
            .filter_map(|request| match request {
                CatalogRequest::Write { entity, .. } => Some(entity.clone()),
                CatalogRequest::ReadThreads { .. } => None,
            });
        self.trace.sends(&entities, written);
        self.traced_requests = requests.len();
        if cut {
            self.trace.link(false);
        }

        let mut rows = BTreeMap::new();
        for project in &self.projects {
            rows.extend(self.sacrum_catalog(client, project).await.rows);
        }
        let report = &self.held;
        let mut pending = ids(&report["pending"]);
        pending.extend(ids(&report["pending_threads"]));
        let refused: BTreeSet<_> = report["rejected"]
            .as_array()
            .expect("list of refusals")
            .iter()
            .filter_map(|refusal| {
                refusal["thread_id"]
                    .as_str()
                    .or(refusal["chat_id"].as_str())
            })
            .collect();
        self.trace.observe(
            &entities,
            |entity| rows.get(&entity.id).copied().unwrap_or_default(),
            |entity| {
                (
                    pending.contains(&entity.id),
                    refused.contains(entity.id.as_str()),
                )
            },
        );
    }
}

fn sync(world: &mut DaemonWorld) -> &mut ReviewSync {
    world.review_sync.as_mut().expect("two daemons are running")
}

fn ok<T>(result: Result<T, LocalApiError>) -> T {
    result.unwrap_or_else(|error| panic!("{error}"))
}

fn new_chat() -> String {
    format!("chat-{}", Uuid::new_v4())
}

fn wire<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("fixture matches the local API")
}

async fn save_chat(
    client: &mut LocalApiClient,
    project: &Project,
    id: &str,
    discussion: Option<&Discussion>,
) {
    let binding = discussion.map(|discussion| {
        json!({"parentChatId": discussion.parent, "reviewThreadId": discussion.thread})
    });
    let input = wire(json!({"changedIds": [id], "sessions": [{
        "id": id, "label": id, "harness": "claude", "projectPath": project.path,
        "discussionBinding": binding,
        "titleUserMessageCount": 0, "messageCount": 1, "lifecycle": "idle", "status": "open",
        "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-01T00:00:00Z"
    }]}));
    ok(client
        .rpc(LocalServerRequest::SaveLocalChatSessionIndex { input })
        .await);
}

async fn delete_chat(client: &mut LocalApiClient, id: &str) {
    let input = wire(json!({"sessions": [], "deletedIds": [id]}));
    ok(client
        .rpc(LocalServerRequest::SaveLocalChatSessionIndex { input })
        .await);
}

async fn put_thread(
    client: &mut LocalApiClient,
    project: &Project,
    thread_id: Uuid,
    parent: &str,
    line: u32,
) {
    let payload = wire(json!({"kind": "anchor", "anchor": {
        "parentChatId": parent, "path": "selection.ts", "side": "RIGHT",
        "homeKind": "worktree", "originalCommitId": "a".repeat(40),
        "originalBlobId": "b".repeat(40), "originalStartLine": 1,
        "originalLine": 2, "startLine": 1, "line": line, "status": "open",
        "outdatedNoted": false, "originKind": "local", "toolUseId": null, "originRef": null,
        "links": []
    }}));
    ok(client
        .rpc(LocalServerRequest::PutReviewThread {
            project_id: project.id.clone(),
            thread_id,
            payload,
        })
        .await);
}

async fn queue_discussion(client: &mut LocalApiClient, project: &Project, item: &Discussion) {
    put_thread(client, project, item.thread, &item.parent, 2).await;
    save_chat(client, project, &item.chat, Some(item)).await;
}

async fn thread_ids(client: &mut LocalApiClient, project: &Project) -> BTreeSet<Uuid> {
    let request = LocalServerRequest::ListReviewThreads {
        project_id: project.id.clone(),
    };
    let LocalServerResult::ReviewThreads(threads) = ok(client.rpc(request).await) else {
        panic!("ListReviewThreads did not return threads");
    };
    threads.into_iter().map(|thread| thread.thread_id).collect()
}

/// Accept the saved (`live`) or deleted state of `thread` in `project`.
fn thread_change(
    project: &str,
    thread: Uuid,
    live: bool,
) -> impl Fn(&WsEventPayload) -> Option<ReviewThreadChangedDto> {
    move |event| match event {
        WsEventPayload::ReviewThreadChanged(change)
            if change.project_id == project
                && change.thread_id == thread
                && change.thread.is_some() == live =>
        {
            Some(change.clone())
        }
        _ => None,
    }
}

async fn expect_thread(client: &mut LocalApiClient, project: &Project, thread: Uuid, live: bool) {
    let waiting_for = format!("review_thread_changed for {thread}, live={live}");
    ok(client
        .wait_for_event(
            &waiting_for,
            LIMIT,
            thread_change(&project.id, thread, live),
        )
        .await);
}

/// The peer's own report of what it still has to deliver.
async fn outbox(peer: &mut LocalApiClient) -> Value {
    let request = LocalServerRequest::ExportLocalChatCatalogDiagnostic;
    let LocalServerResult::String(path) = ok(peer.rpc(request).await) else {
        panic!("the catalog diagnostic did not return its path");
    };
    let body = std::fs::read(path).expect("read the catalog diagnostic");
    serde_json::from_slice(&body).expect("the catalog diagnostic is JSON")
}

fn ids(value: &Value) -> BTreeSet<String> {
    value
        .as_array()
        .expect("list of IDs")
        .iter()
        .map(|id| id.as_str().expect("ID").to_owned())
        .collect()
}

/// Wait until the peer's outbox holds exactly `chats` and `threads`, of which
/// Sacrum refused `rejected`. Returns the report that said so.
async fn expect_outbox(
    peer: &mut LocalApiClient,
    chats: &[&str],
    threads: &[Uuid],
    rejected: Value,
) -> Value {
    let expected = (
        chats.iter().map(|id| (*id).to_owned()).collect(),
        threads.iter().map(Uuid::to_string).collect(),
        rejected,
    );
    let deadline = Instant::now() + LIMIT;
    loop {
        let report = outbox(peer).await;
        let held = (
            ids(&report["pending"]),
            ids(&report["pending_threads"]),
            report["rejected"].clone(),
        );
        if held == expected {
            return report;
        }
        assert!(
            Instant::now() < deadline,
            "the peer holds {held:?} instead of {expected:?} after {LIMIT:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !done().await {
        assert!(Instant::now() < deadline, "{what} took over {LIMIT:?}");
        tokio::time::sleep(POLL).await;
    }
}

/// Leave the ID for the daemon to import when it first starts.
fn share_installation(data_dir: &Path, installation: Uuid) {
    std::fs::write(
        data_dir.join(LEGACY_INSTALLATION_ID_FILENAME),
        installation.to_string(),
    )
    .expect("write the shared installation ID");
}

async fn connect(daemon: &crate::support::standalone_daemon::StandaloneDaemon) -> LocalApiClient {
    ok(LocalApiClient::connect(&ok(daemon.local_api_endpoint().await)).await)
}

#[given("two daemons share two projects but not their caches")]
pub async fn two_daemons(world: &mut DaemonWorld) {
    world.daemon_has_account_token = true;
    let (daemon_id, enrollment_token, first_project) = create_project_and_daemon(world).await;
    let second_project = create_project(world).await;
    let projects = [("first", first_project), ("second", second_project)].map(|(name, id)| {
        let path = world.capture_dir.join("projects").join(name);
        std::fs::create_dir_all(&path).expect("create project directory");
        Project {
            id,
            path: path.to_str().expect("UTF-8 path").to_owned(),
        }
    });
    let mappings = projects
        .each_ref()
        .map(|project| (project.id.as_str(), project.path.as_str()));
    let registered = DaemonWorld::registration_logs(&mappings);
    // Sacrum scopes catalogs by installation, so both homes need the same one.
    let installation = Uuid::new_v4();

    world
        .enroll_standalone_daemon(&daemon_id, &enrollment_token, &mappings)
        .await;
    share_installation(&world.standalone_daemon().data_dir(), installation);
    world.launch_enrolled_daemon(&registered).await;

    // Homes enrolled from here on reach Sacrum over the link: only the peer.
    let link = SacrumLink::open(&world.sacrum_url).await;
    world.daemon_sacrum_url = Some(link.url());
    let (peer_id, peer_token) = create_daemon(world).await;
    world
        .enroll_peer_daemon(&peer_id, &peer_token, &mappings)
        .await;
    let peer = world.peer_daemon.as_ref().expect("peer is enrolled");
    share_installation(&peer.data_dir(), installation);
    world.launch_peer_daemon(&registered).await;

    let mut clients = Vec::new();
    for daemon in [&world.daemon, &world.peer_daemon] {
        let mut client = connect(daemon.as_ref().expect("daemon is running")).await;
        ok(client.subscribe_realtime().await);
        // Registers the account with this home, which later offline edits need.
        ok(client
            .rpc(LocalServerRequest::RecoverLocalChatSessionIndex)
            .await);
        for project in &projects {
            assert_eq!(thread_ids(&mut client, project).await, BTreeSet::new());
        }
        clients.push(client);
    }
    let [first, peer] = clients.try_into().ok().expect("two clients");
    let deleted_chat = new_chat();
    world.review_sync = Some(ReviewSync {
        projects,
        installation,
        link,
        first,
        peer,
        orphan: Discussion::under(deleted_chat.clone()),
        deleted_chat,
        deleted_thread: Uuid::new_v4(),
        surviving: Default::default(),
        queued: Vec::new(),
        invalid_thread: Uuid::nil(),
        seen_requests: 0,
        trace: OutboxTrace::start(),
        traced_requests: 0,
        held: Value::Null,
    });
}

#[when("the first daemon saves review threads in both projects")]
pub async fn save_threads(world: &mut DaemonWorld) {
    let sync = sync(world);
    let [project, other] = &sync.projects;
    let (kept_chat, other_chat) = (new_chat(), new_chat());
    save_chat(&mut sync.first, project, &sync.deleted_chat, None).await;
    save_chat(&mut sync.first, project, &kept_chat, None).await;
    save_chat(&mut sync.first, other, &other_chat, None).await;

    put_thread(
        &mut sync.first,
        project,
        sync.deleted_thread,
        &sync.deleted_chat,
        2,
    )
    .await;
    for (position, parent) in [(0, &kept_chat), (0, &kept_chat), (1, &other_chat)] {
        let thread = Uuid::new_v4();
        put_thread(&mut sync.first, &sync.projects[position], thread, parent, 2).await;
        sync.surviving[position].insert(thread);
    }
}

#[then("the peer receives every thread in its own project")]
pub async fn peer_receives_threads(world: &mut DaemonWorld) {
    let sync = sync(world);
    expect_thread(&mut sync.peer, &sync.projects[0], sync.deleted_thread, true).await;
    let mut expected = sync.surviving.clone();
    for (project, threads) in sync.projects.iter().zip(&expected) {
        for thread in threads {
            expect_thread(&mut sync.peer, project, *thread, true).await;
        }
    }
    expected[0].insert(sync.deleted_thread);
    for (project, threads) in sync.projects.iter().zip(&expected) {
        assert_eq!(thread_ids(&mut sync.peer, project).await, *threads);
    }
}

#[when("the first daemon deletes one of the main chats")]
#[when("the first daemon deletes the known chat")]
pub async fn delete_main_chat(world: &mut DaemonWorld) {
    let sync = sync(world);
    delete_chat(&mut sync.first, &sync.deleted_chat).await;
    sync.trace.step("Delete", "known");
}

#[then("only that chat's thread is deleted from both daemons and Sacrum")]
pub async fn cascade_reaches_everyone(world: &mut DaemonWorld) {
    let graphql = world.graphql();
    let sync = sync(world);
    // The first daemon deleted only the chat. Sacrum deletes its thread.
    for client in [&mut sync.first, &mut sync.peer] {
        expect_thread(client, &sync.projects[0], sync.deleted_thread, false).await;
        for (project, threads) in sync.projects.iter().zip(&sync.surviving) {
            assert_eq!(thread_ids(client, project).await, *threads);
            for thread in threads {
                assert!(
                    !client.has_buffered_event(thread_change(&project.id, *thread, false)),
                    "{thread} was announced as deleted"
                );
            }
        }
    }
    for (project, threads) in sync.projects.iter().zip(&sync.surviving) {
        let stored = sync.sacrum_catalog(&graphql, project).await;
        assert_eq!(
            stored.threads.into_keys().collect::<BTreeSet<_>>(),
            threads.iter().map(Uuid::to_string).collect()
        );
    }
}

#[when("the peer restarts offline without its catalog cache")]
pub async fn restart_without_cache(world: &mut DaemonWorld) {
    let peer = world.peer_daemon.as_mut().expect("peer is running");
    peer.stop().await;
    let database = rusqlite::Connection::open(peer.data_dir().join("local-chat.db"))
        .expect("open the peer's chat database");
    // The account's document is keyed by a SHA-256 scope; others have names.
    let lost = database
        .execute(
            "DELETE FROM catalog_sidecars WHERE kind = 'catalog_document' AND length(sidecar_key) = 64",
            [],
        )
        .expect("delete the peer's catalog");
    assert_eq!(lost, 1, "the peer cached one account catalog");
    drop(database);

    sync(world).link.cut();
    world.launch_peer_daemon(&[]).await;
    let mut client = connect(world.peer_daemon.as_ref().expect("peer is running")).await;
    ok(client.subscribe(WsTopic::Realtime).await);
    sync(world).peer = client;
}

#[then("the peer lists no review threads")]
pub async fn peer_lost_threads(world: &mut DaemonWorld) {
    let sync = sync(world);
    for project in &sync.projects {
        assert_eq!(
            thread_ids(&mut sync.peer, project).await,
            BTreeSet::new(),
            "the peer still has its cache"
        );
    }
}

#[when("the peer reconnects to Sacrum")]
pub async fn reconnect(world: &mut DaemonWorld) {
    let sync = sync(world);
    sync.trace.link(true);
    sync.link.restore();
}

#[when("a client asks the peer to recover its catalog")]
pub async fn recover_peer(world: &mut DaemonWorld) {
    // A restarted daemon does not recover on its first connection.
    ok(sync(world)
        .peer
        .rpc(LocalServerRequest::RecoverLocalChatSessionIndex)
        .await);
}

#[then("the peer announces recovery and lists the surviving threads")]
pub async fn peer_recovers(world: &mut DaemonWorld) {
    let sync = sync(world);
    for (project, threads) in sync.projects.iter().zip(&sync.surviving) {
        let waiting_for = format!("review_thread_catalog_recovered for {}", project.id);
        ok(sync
            .peer
            .wait_for_event(&waiting_for, LIMIT, |event| match event {
                WsEventPayload::ReviewThreadCatalogRecovered(recovered) => {
                    (recovered.project_id == project.id).then_some(())
                }
                _ => None,
            })
            .await);
        assert_eq!(thread_ids(&mut sync.peer, project).await, *threads);
    }
}

#[then("the peer refuses to edit the deleted thread without writing to Sacrum")]
pub async fn deleted_thread_is_terminal(world: &mut DaemonWorld) {
    let sync = sync(world);
    let project = &sync.projects[0];
    let writes = sync.first_writes(&project.id);
    let refused = sync
        .peer
        .rpc(LocalServerRequest::PutReviewThread {
            project_id: project.id.clone(),
            thread_id: sync.deleted_thread,
            payload: wire(json!({"kind": "outdated_note"})),
        })
        .await;
    // An unknown thread gets another message, so recovery kept the tombstone.
    match refused {
        Err(LocalApiError::Rpc { message, .. }) => {
            assert_eq!(message, "Review thread has been deleted.");
        }
        Err(error) => panic!("expected a refusal: {error}"),
        Ok(_) => panic!("the peer edited a deleted thread"),
    }
    assert_eq!(sync.first_writes(&project.id), writes);
    assert!(!writes.contains(&sync.deleted_thread.to_string()));
    assert_eq!(thread_ids(&mut sync.peer, project).await, sync.surviving[0]);
}

#[given("both daemons know a main chat")]
pub async fn shared_main_chat(world: &mut DaemonWorld) {
    let sync = sync(world);
    save_chat(&mut sync.first, &sync.projects[0], &sync.deleted_chat, None).await;
    let chat = &sync.deleted_chat;
    ok(sync
        .peer
        .wait_for_event("chat_catalog_entry_changed", LIMIT, |event| match event {
            WsEventPayload::ChatCatalogEntryChanged(change) => {
                (change.session_id == *chat).then_some(())
            }
            _ => None,
        })
        .await);
}

#[when("the peer goes offline right after a background sync")]
pub async fn go_offline_after_sync(world: &mut DaemonWorld) {
    let sync = sync(world);
    // The peer also syncs every 15 seconds, without announcing what it drops.
    // Leaving right after one of those makes the reconnect do the delivery.
    // It only reads projects with a cached entry: here, the shared main chat's.
    let background_read = CatalogRequest::ReadThreads {
        project: sync.projects[0].id.clone(),
    };
    let before = sync.link.requests().len();
    wait_until("a background sync", async || {
        sync.link.requests()[before..].contains(&background_read)
    })
    .await;
    go_offline(world).await;
}

#[when("the peer goes offline")]
pub async fn go_offline(world: &mut DaemonWorld) {
    let sync = sync(world);
    sync.link.cut();
    let peer = &mut sync.peer;
    wait_until("the peer's disconnect", async || {
        let status = ok(peer.rpc(LocalServerRequest::RealtimeStatus).await);
        matches!(status, LocalServerResult::RealtimeStatus(status) if !status.connected)
    })
    .await;
    sync.seen_requests = sync.link.requests().len();
    sync.traced_requests = sync.seen_requests;
    sync.trace.link(false);
}

#[when("the peer queues a discussion in each project")]
pub async fn queue_discussions(world: &mut DaemonWorld) {
    let sync = sync(world);
    for project in &sync.projects {
        let item = Discussion::under(new_chat());
        save_chat(&mut sync.peer, project, &item.parent, None).await;
        queue_discussion(&mut sync.peer, project, &item).await;
        sync.queued.push(item);
    }
    for name in ["main", "thread", "discussion"] {
        sync.trace.step("Edit", name);
    }
}

#[when("the peer queues an invalid thread and a discussion under the known chat")]
pub async fn queue_undeliverable(world: &mut DaemonWorld) {
    let sync = sync(world);
    let project = &sync.projects[0];
    let Discussion { parent, thread, .. } = &sync.queued[0];
    // Threads of one chat go by ID. This one goes first, so that its refusal
    // is followed by the other thread.
    sync.invalid_thread = std::iter::repeat_with(Uuid::new_v4)
        .find(|id| id < thread)
        .expect("an endless supply of IDs");
    put_thread(&mut sync.peer, project, sync.invalid_thread, parent, 0).await;
    queue_discussion(&mut sync.peer, project, &sync.orphan).await;
    for name in ["otherMain", "otherThread", "otherDiscussion"] {
        sync.trace.step("Edit", name);
    }
    for name in ["invalid", "orphan", "orphanChat"] {
        sync.trace.step("Edit", name);
    }
}

#[then("the peer holds all of them and Sacrum has none")]
pub async fn everything_is_queued(world: &mut DaemonWorld) {
    let graphql = world.graphql();
    let sync = sync(world);
    let [one, two] = sync.queued.as_slice() else {
        panic!("one discussion per project");
    };
    let orphan = &sync.orphan;
    sync.held = expect_outbox(
        &mut sync.peer,
        &[&one.parent, &one.chat, &two.parent, &two.chat, &orphan.chat],
        &[one.thread, two.thread, orphan.thread, sync.invalid_thread],
        json!([]),
    )
    .await;
    let [first, second] = &sync.projects;
    let stored = sync.sacrum_catalog(&graphql, first).await;
    assert!(stored.chats.keys().eq([&sync.deleted_chat]));
    assert!(stored.threads.is_empty());
    let stored = sync.sacrum_catalog(&graphql, second).await;
    assert!(stored.chats.is_empty() && stored.threads.is_empty());
    sync.trace_delivery(&graphql, false).await;
}

#[then("the peer keeps only the invalid thread, marked as rejected")]
pub async fn only_invalid_remains(world: &mut DaemonWorld) {
    let sync = sync(world);
    let rejected = json!([{
        "project_id": sync.projects[0].id,
        "thread_id": sync.invalid_thread,
        "code": "invalid_payload",
    }]);
    sync.held = expect_outbox(&mut sync.peer, &[], &[sync.invalid_thread], rejected).await;
}

#[then("the peer drops the discussion whose main chat was deleted")]
pub async fn orphan_is_dropped(world: &mut DaemonWorld) {
    let sync = sync(world);
    let project = &sync.projects[0];
    expect_thread(&mut sync.peer, project, sync.orphan.thread, false).await;
    let listed = thread_ids(&mut sync.peer, project).await;
    assert_eq!(
        listed,
        BTreeSet::from([sync.queued[0].thread, sync.invalid_thread])
    );
}

#[then("each project's writes reached Sacrum in dependency order")]
pub async fn writes_are_ordered(world: &mut DaemonWorld) {
    let sync = sync(world);
    let [one, two] = sync.queued.as_slice() else {
        panic!("one discussion per project");
    };
    // Threads of one chat have no order between them, so they go by ID.
    let siblings = BTreeSet::from([one.thread, sync.invalid_thread]);
    let mut expected = vec![one.parent.clone()];
    expected.extend(siblings.iter().map(Uuid::to_string));
    expected.push(one.chat.clone());
    // The orphan is absent: recovery reads the deletion before it writes.
    assert_eq!(sync.first_writes(&sync.projects[0].id), expected);
    assert_eq!(
        sync.first_writes(&sync.projects[1].id),
        [two.parent.clone(), two.thread.to_string(), two.chat.clone()]
    );

    let requests = sync.link.requests();
    let position = |id: &str| {
        requests
            .iter()
            .position(
                |request| matches!(request, CatalogRequest::Write { entity, .. } if entity == id),
            )
            .expect("entity was written")
    };
    assert!(
        position(&sync.invalid_thread.to_string()) < position(&two.parent),
        "the second project was meant to follow the rejection"
    );
    // Every pass starts by reading the project, and a later pass would hide a
    // rejection that held up the entries behind it.
    let after_rejection =
        &requests[position(&sync.invalid_thread.to_string())..position(&one.chat)];
    let next_pass = CatalogRequest::ReadThreads {
        project: sync.projects[0].id.clone(),
    };
    assert!(
        !after_rejection.contains(&next_pass),
        "the rejection held up the discussion until another pass"
    );
}

#[then("Sacrum and the first daemon have exactly the valid discussions")]
pub async fn discussions_are_delivered(world: &mut DaemonWorld) {
    let graphql = world.graphql();
    let sync = sync(world);
    for (project, item) in sync.projects.iter().zip(&sync.queued) {
        let thread = item.thread.to_string();
        let stored = sync.sacrum_catalog(&graphql, project).await;
        assert_eq!(
            stored.chats.keys().collect::<BTreeSet<_>>(),
            BTreeSet::from([&item.parent, &item.chat])
        );
        assert_eq!(
            stored.chats[&item.chat].payload["review_thread_id"],
            thread.as_str()
        );
        assert!(stored.threads.keys().eq([&thread]));
        assert_eq!(
            stored.threads[&thread].payload["parent_chat_id"],
            item.parent.as_str()
        );

        expect_thread(&mut sync.first, project, item.thread, true).await;
        assert_eq!(
            thread_ids(&mut sync.first, project).await,
            BTreeSet::from([item.thread])
        );
    }

    sync.trace_delivery(&graphql, false).await;
    if sync.loses_reply() {
        let committed = include_str!(
            "../../../../verification/catalog-outbox/traces/two-daemon-lost-reply.jsonl"
        );
        sync.trace
            .assert_matches("two-daemon-lost-reply.jsonl", committed);
    } else {
        let committed =
            include_str!("../../../../verification/catalog-outbox/traces/two-daemon-refusal.jsonl");
        sync.trace
            .assert_matches("two-daemon-refusal.jsonl", committed);
    }
}

#[then("the peer's chat index links each discussion to its main chat")]
pub async fn index_keeps_bindings(world: &mut DaemonWorld) {
    let sync = sync(world);
    let request = LocalServerRequest::LoadLocalChatSessionIndex;
    let LocalServerResult::LocalChatSessionIndex(sessions) = ok(sync.peer.rpc(request).await)
    else {
        panic!("LoadLocalChatSessionIndex did not return sessions");
    };
    // The desktop app keeps sessions with this link out of the chat history.
    let links: BTreeMap<_, _> = sessions
        .into_iter()
        .map(|session| {
            let link = session
                .discussion_binding
                .map(|link| (link.parent_chat_id, link.review_thread_id));
            (session.id, link)
        })
        .collect();
    for item in &sync.queued {
        assert_eq!(links.get(&item.parent), Some(&None));
        let link = (item.parent.clone(), item.thread);
        assert_eq!(links.get(&item.chat), Some(&Some(link)));
    }
}

#[when("the peer reconnects but loses the reply to its first thread")]
pub async fn reconnect_and_lose_reply(world: &mut DaemonWorld) {
    let sync = sync(world);
    sync.link.lose_reply_to(&sync.queued[0].thread.to_string());
    sync.trace.link(true);
    sync.link.restore();
    wait_until("the lost reply", async || !sync.link.is_up()).await;
}

#[then("Sacrum has that thread while the peer still holds it and its discussion")]
pub async fn write_is_unacknowledged(world: &mut DaemonWorld) {
    let graphql = world.graphql();
    let sync = sync(world);
    let item = &sync.queued[0];
    let thread = item.thread.to_string();
    let stored = sync.sacrum_catalog(&graphql, &sync.projects[0]).await;
    assert!(stored.threads.keys().eq([&thread]));
    assert!(!stored.chats.contains_key(&item.chat));
    // The peer saves what was acknowledged once it notices the cut.
    let mut report = Value::Null;
    wait_until("the end of the interrupted delivery", async || {
        report = outbox(&mut sync.peer).await;
        !ids(&report["pending"]).contains(&item.parent)
    })
    .await;
    assert!(ids(&report["pending_threads"]).contains(&thread));
    assert!(ids(&report["pending"]).contains(&item.chat));
    sync.held = report;
    sync.trace_delivery(&graphql, true).await;
}

#[then("the peer has nothing left to deliver")]
pub async fn outbox_is_empty(world: &mut DaemonWorld) {
    let sync = sync(world);
    sync.held = expect_outbox(&mut sync.peer, &[], &[], json!([])).await;
}

#[then("Sacrum applied each queued write once")]
pub async fn writes_apply_once(world: &mut DaemonWorld) {
    let graphql = world.graphql();
    let sync = sync(world);
    for project in &sync.projects {
        let stored = sync.sacrum_catalog(&graphql, project).await;
        for (id, entry) in stored.chats.iter().chain(&stored.threads) {
            assert_eq!(entry.revision, 1, "revision of {id}");
        }
    }
}
