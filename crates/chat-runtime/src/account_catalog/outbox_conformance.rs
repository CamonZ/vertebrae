//! Runs production delivery and recovery through schedules of
//! `verification/catalog-outbox/CatalogOutbox.tla` and records each run as a
//! trace of that model. `scripts/check-catalog-outbox-tla.sh --conform` checks
//! the traces, and the tests here assert the model's promises directly.

use super::{
    deliver, exchange, tests::payload, Catalog, DurableCatalog, EntityKey, Entry, Record,
    SaveTrigger, ThreadId, TEST_DOCUMENT,
};
use crate::{store::LocalChatStore, CatalogSyncEngine};
use hegel::{generators as gs, HealthCheck, TestCase};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
    task::AbortHandle,
};
use uuid::Uuid;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

const LIMIT: Duration = Duration::from_secs(20);
const PROJECTS: [&str; 2] = ["a", "b"];

/// An entity of the model: `CatalogOutbox.tla` has the same names and parents.
struct Entity {
    name: &'static str,
    project: &'static str,
    chat: Option<&'static str>,
    thread: Option<&'static str>,
    is_thread: bool,
}

const fn entity(
    name: &'static str,
    project: &'static str,
    chat: Option<&'static str>,
    thread: Option<&'static str>,
    is_thread: bool,
) -> Entity {
    Entity {
        name,
        project,
        chat,
        thread,
        is_thread,
    }
}

const ENTITIES: [Entity; 9] = [
    entity("main", "a", None, None, false),
    entity("thread", "a", Some("main"), None, true),
    entity("discussion", "a", Some("main"), Some("thread"), false),
    entity("invalid", "a", Some("main"), None, true),
    entity("invalidChat", "a", Some("main"), Some("invalid"), false),
    entity("known", "a", None, None, false),
    entity("orphan", "a", Some("known"), None, true),
    entity("orphanChat", "a", Some("known"), Some("orphan"), false),
    entity("otherMain", "b", None, None, false),
];

fn find(name: &str) -> &'static Entity {
    ENTITIES.iter().find(|entity| entity.name == name).unwrap()
}

impl Entity {
    fn key(&self) -> EntityKey {
        if !self.is_thread {
            return EntityKey::chat(self.name);
        }
        // Production orders siblings by ID: "invalid" goes before "thread".
        let position = match self.name {
            "invalid" => 1,
            "thread" => 2,
            _ => 3,
        };
        EntityKey::Thread(ThreadId(Uuid::from_u128(position)))
    }

    fn parents(&self) -> impl Iterator<Item = &'static str> {
        self.chat.into_iter().chain(self.thread)
    }

    fn payload(&self, edit: u64) -> Value {
        if self.is_thread {
            return json!({
                "parent_chat_id": self.chat, "path": format!("edit-{edit}"), "deleted": false
            });
        }
        let mut value = payload(0);
        value["metadata"]["label"] = json!(format!("edit-{edit}"));
        if let Some(thread) = self.thread {
            value["metadata"]["kind"] = json!("discussion");
            value["parent_chat_id"] = json!(self.chat);
            value["review_thread_id"] = json!(find(thread).key().to_string());
        }
        value
    }
}

fn edit_of(payload: &Value) -> u64 {
    [&payload["path"], &payload["metadata"]["label"]]
        .iter()
        .find_map(|name| name.as_str()?.strip_prefix("edit-")?.parse().ok())
        .expect("payloads carry their edit")
}

/// The model's `disk`, read from the saved catalog.
fn disk(catalog: &Catalog) -> Value {
    let record = |entity: &Entity| match catalog.record(entity.project, &entity.key()) {
        None => json!({"rev": 0, "dead": false, "want": 0, "rejected": false}),
        Some(record) => json!({
            "rev": record.remote.revision,
            "dead": record.remote.payload["deleted"] == true,
            "want": record.desired().map_or(0, edit_of),
            "rejected": record.rejection_code().is_some(),
        }),
    };
    Value::Object(Map::from_iter(
        ENTITIES
            .iter()
            .map(|entity| (entity.name.to_owned(), record(entity))),
    ))
}

#[derive(Clone)]
struct Row {
    revision: u64,
    payload: Value,
    mutations: BTreeSet<String>,
}

impl Row {
    fn deleted(&self) -> bool {
        self.payload["deleted"] == true
    }
}

/// What goes wrong at one request of a pass.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    /// The link drops before Sacrum gets the request.
    LoseRequest,
    /// Sacrum handles the request, but the link drops before the reply.
    LoseReply,
    /// Sacrum handles the request and the daemon dies.
    Crash,
    /// The request is held up while the user edits and delivers this entity.
    Overtake(&'static str),
}

const FAULTS: [Fault; 6] = [
    Fault::LoseRequest,
    Fault::LoseReply,
    Fault::Crash,
    Fault::Overtake("main"),
    Fault::Overtake("thread"),
    Fault::Overtake("invalid"),
];

struct State {
    rows: BTreeMap<&'static str, Row>,
    up: bool,
    /// The fault and how many requests go through before it.
    fault: Option<(usize, Fault)>,
    /// The token of the pass each worker runs. A request that a pass left
    /// behind when it ended is not answered.
    passes: BTreeMap<&'static str, String>,
    /// Entities written before one of their parents.
    early: Vec<&'static str>,
    trace: Vec<Value>,
}

/// Sacrum's catalog writes and reads, and the link to them.
struct Sacrum {
    state: Mutex<State>,
    crashed: Notify,
    held: Notify,
    release: Notify,
}

impl State {
    fn server(&self) -> Value {
        let row = |entity: &Entity| match self.rows.get(entity.name) {
            None => json!({"rev": 0, "edit": 0, "dead": false}),
            Some(row) => json!({
                "rev": row.revision, "edit": edit_of(&row.payload), "dead": row.deleted()
            }),
        };
        Value::Object(Map::from_iter(
            ENTITIES
                .iter()
                .map(|entity| (entity.name.to_owned(), row(entity))),
        ))
    }

    fn log(&mut self, action: &str, params: &[&str], mut state: Value) {
        state["up"] = json!(self.up);
        state["server"] = self.server();
        let mut line = json!({"action": action, "state": state});
        // The checker takes no parameters for an action without any.
        if !params.is_empty() {
            line["params"] = json!(params);
        }
        self.trace.push(line);
    }

    fn cut(&mut self) {
        self.up = false;
        self.log("Cut", &[], json!({}));
    }

    fn put(&mut self, entity: &Entity, vars: &Value) -> Value {
        let payload: Value = serde_json::from_str(vars["v"].as_str().unwrap()).unwrap();
        let mutation = vars["n"].as_str().unwrap();
        let expected = vars["r"].as_u64().unwrap();
        let refuse = |code: &str| json!({"errors": [{"message": code, "code": code}]});
        let reply = |status: &str, row: &Row| {
            let (mutation, id) = if entity.is_thread {
                ("putReviewThread", "threadId")
            } else {
                ("putChatCatalog", "chatId")
            };
            json!({"data": {(mutation): {"status": status, "entry": {
                (id): vars["c"], "revision": row.revision, "payload": row.payload
            }}}})
        };
        if let Some(row) = self.rows.get(entity.name) {
            if row.mutations.contains(mutation) {
                return reply("accepted", row);
            }
            if row.deleted() || row.revision != expected {
                return reply("conflict", row);
            }
        }
        if entity.name == "invalid" && edit_of(&payload) == 1 {
            return refuse("invalid_payload");
        }
        for parent in entity.parents() {
            match self.rows.get(parent) {
                Some(row) if row.deleted() => return refuse("not_found"),
                Some(_) => {}
                // Accepted, so that the trace shows it. The run fails later.
                None => self.early.push(entity.name),
            }
        }
        assert_eq!(self.rows.contains_key(entity.name), expected > 0);
        let row = self.rows.entry(entity.name).or_insert(Row {
            revision: 0,
            payload: Value::Null,
            mutations: BTreeSet::new(),
        });
        row.revision += 1;
        row.payload = payload;
        row.mutations.insert(mutation.to_owned());
        reply("accepted", row)
    }

    fn snapshot(&self, project: &str, threads: bool) -> Value {
        let entries: Vec<_> = ENTITIES
            .iter()
            .filter(|entity| entity.project == project && entity.is_thread == threads)
            .filter_map(|entity| {
                let row = self.rows.get(entity.name)?;
                Some(json!({
                    "id": entity.key().to_string(),
                    "revision": row.revision, "payload": row.payload
                }))
            })
            .collect();
        let field = if threads {
            "reviewThreads"
        } else {
            "chatCatalog"
        };
        json!({"data": {(field): {"entries": entries, "nextCursor": null}}})
    }

    /// Answers a request and records it. The token names the pass.
    fn handle(&mut self, worker: &str, body: &Value) -> Value {
        let (query, vars) = (body["query"].as_str().unwrap(), &body["variables"]);
        if query.contains("putChatCatalog(") || query.contains("putReviewThread(") {
            let entity = ENTITIES
                .iter()
                .find(|entity| vars["c"] == entity.key().to_string())
                .unwrap();
            assert_eq!(vars["p"], entity.project);
            let answer = self.put(entity, vars);
            self.log("Write", &[worker, entity.name], json!({}));
            return answer;
        }
        let threads = query.contains("reviewThreads(");
        let answer = self.snapshot(vars["p"].as_str().unwrap(), threads);
        let kind = if threads { "thread" } else { "chat" };
        self.log("Read", &[worker, kind], json!({}));
        answer
    }
}

impl Sacrum {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// `None` when the link is down or drops.
    async fn answer(&self, token: &str, body: &Value) -> Option<Value> {
        let (worker, _) = token.split_once('-')?;
        let fault = {
            let mut state = self.state();
            if !state.up || state.passes.get(worker).is_none_or(|pass| pass != token) {
                return None;
            }
            // Only the pass that the schedule started meets its fault.
            match state.fault.take() {
                Some((0, fault)) => Some(fault),
                Some((after, fault)) => {
                    state.fault = Some((after - 1, fault));
                    None
                }
                None => None,
            }
        };
        match fault {
            Some(Fault::Overtake(_)) => {
                self.held.notify_one();
                self.release.notified().await;
            }
            Some(Fault::LoseRequest) => {
                self.state().cut();
                return None;
            }
            _ => {}
        }
        let answer = self.state().handle(worker, body);
        match fault {
            Some(Fault::LoseReply) => {
                self.state().cut();
                None
            }
            Some(Fault::Crash) => {
                {
                    let mut state = self.state();
                    state.passes.clear();
                    state.log("Crash", &[], json!({}));
                }
                self.crashed.notify_one();
                std::future::pending().await
            }
            _ => Some(answer),
        }
    }

    async fn serve(self: Arc<Self>, mut stream: TcpStream) {
        let mut request = Vec::new();
        let (head, body) = loop {
            let mut buffer = [0; 8192];
            let count = stream.read(&mut buffer).await.unwrap();
            if count == 0 {
                return;
            }
            request.extend_from_slice(&buffer[..count]);
            let Some(end) = request.windows(4).position(|end| end == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map_or(0, |length| length.trim().parse().unwrap());
            if let Some(body) = request.get(end + 4..end + 4 + length) {
                break (head, serde_json::from_slice(body).unwrap());
            }
        };
        let token = head
            .lines()
            .find_map(|line| line.strip_prefix("authorization: bearer "))
            .expect("requests carry their pass");
        let (status, body) = match self.answer(token, &body).await {
            Some(answer) => ("200 OK", answer.to_string()),
            None => ("503 Service Unavailable", String::new()),
        };
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        // The daemon may have given up on the request.
        let _ = stream.write_all(response.as_bytes()).await;
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Edit(&'static str, Option<(usize, Fault)>),
    Background(Option<(usize, Fault)>),
    Cut,
    Restore(Option<(usize, Fault)>),
    /// The other daemon deletes the chat both know.
    Delete,
    LoseCache,
}

struct Peer {
    sacrum: Arc<Sacrum>,
    server: AbortHandle,
    base_url: String,
    path: PathBuf,
    engine: CatalogSyncEngine,
    edits: BTreeMap<&'static str, u64>,
    _home: tempfile::TempDir,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Peer {
    async fn start() -> Self {
        let known = find("known");
        let seeded = Entry {
            id: known.key(),
            revision: 1,
            payload: known.payload(0),
        };
        let row = Row {
            revision: 1,
            payload: seeded.payload.clone(),
            mutations: BTreeSet::new(),
        };
        let sacrum = Arc::new(Sacrum {
            state: Mutex::new(State {
                rows: BTreeMap::from([(known.name, row)]),
                up: true,
                fault: None,
                passes: BTreeMap::new(),
                early: Vec::new(),
                trace: Vec::new(),
            }),
            crashed: Notify::new(),
            held: Notify::new(),
            release: Notify::new(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let accepting = sacrum.clone();
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(accepting.clone().serve(stream));
            }
        })
        .abort_handle();

        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(TEST_DOCUMENT);
        let store = LocalChatStore::open_installation(home.path());
        let engine = CatalogSyncEngine::new(Arc::new(store.unwrap()));
        let mut saved = DurableCatalog::load(path.clone()).unwrap();
        let _ = saved.observe(known.project, [seeded]);
        saved.commit(SaveTrigger::LocalEdit).unwrap();
        let peer = Self {
            sacrum,
            server,
            base_url,
            path,
            engine,
            edits: BTreeMap::new(),
            _home: home,
        };
        peer.observe(true);
        peer
    }

    /// A client for the next pass of a worker.
    fn client(&self, worker: &'static str) -> GraphqlClient {
        let token = format!("{worker}-{}", Uuid::new_v4());
        let mut state = self.sacrum.state();
        state.passes.insert(worker, token.clone());
        GraphqlClient::new(SacrumConfig::new(
            self.base_url.clone(),
            token,
            String::new(),
        ))
    }

    fn saved(&self) -> DurableCatalog {
        DurableCatalog::load(self.path.clone()).unwrap()
    }

    /// Records what Sacrum and the peer hold after a pass. `idle` is whether
    /// no other pass is still running.
    fn observe(&self, idle: bool) {
        let disk = disk(self.saved().catalog());
        let mut state = self.sacrum.state();
        let ended = json!({"project": ""});
        let mut seen = json!({
            "up": state.up, "server": state.server(), "disk": disk,
            "pass": {"locked": ended, "...": 0},
        });
        if idle {
            seen["pass"] = json!({"locked": ended, "background": ended});
        }
        // A recovery that the link interrupted still has to run.
        if state.up {
            seen["asked"] = json!([]);
        }
        state.trace.push(json!({"state": seen}));
    }

    /// Runs a pass until it ends or the daemon dies. Returns whether it ended.
    async fn pass(&self, fault: Option<(usize, Fault)>, work: impl Future) -> bool {
        self.sacrum.state().fault = fault;
        let ended = tokio::time::timeout(LIMIT, async {
            tokio::select! {
                _ = work => true,
                () = self.sacrum.crashed.notified() => false,
            }
        })
        .await
        .expect("a pass ends");
        self.sacrum.state().fault = None;
        ended
    }

    /// Whether the user can still edit this entity.
    fn editable(&self, entity: &Entity) -> bool {
        let saved = self.saved();
        let record = |name: &str| {
            let entity = find(name);
            saved.catalog().record(entity.project, &entity.key())
        };
        self.edits.get(entity.name).copied().unwrap_or(0) < 2
            && !record(entity.name).is_some_and(Record::tombstoned)
            && entity.parents().all(|parent| {
                record(parent).is_some_and(|record| {
                    !record.tombstoned() && (record.remote.revision > 0 || record.is_pending())
                })
            })
    }

    async fn edit(&mut self, entity: &Entity, fault: Option<(usize, Fault)>, idle: bool) {
        if !self.editable(entity) {
            return;
        }
        let edit = self.edits.entry(entity.name).or_default();
        *edit += 1;
        let payload = entity.payload(*edit);
        let mut saved = self.saved();
        let changed = saved.apply(|catalog| {
            super::enqueue_entity(catalog, entity.project, &entity.key(), payload)
        });
        assert!(changed.is_changed());
        saved.commit(SaveTrigger::LocalEdit).unwrap();
        let disk = disk(saved.catalog());
        self.sacrum
            .state()
            .log("Edit", &[entity.name], json!({"disk": disk}));
        let client = self.client("locked");
        let delivery = deliver(&client, entity.project, "machine", &mut saved);
        if self.pass(fault, delivery).await {
            self.observe(idle);
        }
    }

    async fn background(&mut self, fault: Option<(usize, Fault)>) {
        let scope = super::document_key(&self.path).unwrap();
        let engine = CatalogSyncEngine::new(self.engine.store.clone());
        let client = self.client("background");
        let sync = engine.sync_scope(&client, &scope, "machine", None);
        let Some((_, Fault::Overtake(name))) = fault else {
            if self.pass(fault, sync).await {
                self.observe(true);
            }
            return;
        };

        self.sacrum.state().fault = fault;
        let sacrum = self.sacrum.clone();
        tokio::time::timeout(LIMIT, async {
            tokio::pin!(sync);
            tokio::select! {
                // It made fewer requests than the fault waits for.
                _ = &mut sync => {}
                () = sacrum.held.notified() => {
                    self.edit(find(name), None, false).await;
                    sacrum.release.notify_one();
                    let _ = sync.await;
                }
            }
        })
        .await
        .expect("a background pass ends");
        self.sacrum.state().fault = None;
        self.observe(true);
    }

    /// Reconnects, or answers a client's request, by recovering each project.
    async fn recover(&self, fault: Option<(usize, Fault)>) {
        let mut saved = self.saved();
        let client = self.client("locked");
        let recovery = async {
            for project in PROJECTS {
                let _ = exchange(&client, project, "machine", &mut saved).await;
            }
        };
        if self.pass(fault, recovery).await {
            self.observe(true);
        }
    }

    async fn run(&mut self, op: Op) {
        let up = self.sacrum.state().up;
        match op {
            Op::Edit(name, fault) => self.edit(find(name), fault, true).await,
            Op::Background(fault) => self.background(fault).await,
            Op::Cut if up => self.sacrum.state().cut(),
            Op::Restore(fault) if !up => {
                {
                    let mut state = self.sacrum.state();
                    state.up = true;
                    state.log("Restore", &[], json!({}));
                }
                self.recover(fault).await;
            }
            Op::Delete => {
                let mut state = self.sacrum.state();
                if state.rows["known"].deleted() {
                    return;
                }
                for name in ["known", "orphan", "orphanChat"] {
                    if let Some(row) = state.rows.get_mut(name) {
                        row.revision += 1;
                        row.payload["deleted"] = json!(true);
                    }
                }
                state.log("Delete", &["known"], json!({}));
            }
            Op::LoseCache => {
                let saved = self.saved();
                let mut records = PROJECTS.iter().flat_map(|p| saved.catalog().records(p));
                if records.any(|(_, record)| record.is_pending()) {
                    return;
                }
                super::save(&self.path, &Catalog::default()).unwrap();
                let disk = disk(self.saved().catalog());
                let lost = json!({"disk": disk});
                self.sacrum.state().log("LoseCache", &[], lost);
                self.recover(None).await;
            }
            Op::Cut | Op::Restore(_) => {}
        }
    }

    /// Checks what the user is promised once the link is back for good.
    fn assert_settled(&self) {
        let saved = self.saved();
        let state = self.sacrum.state();
        assert!(state.early.is_empty(), "before a parent: {:?}", state.early);
        for entity in &ENTITIES {
            let edits = self.edits.get(entity.name).copied().unwrap_or(0);
            let row = state.rows.get(entity.name);
            let record = saved.catalog().record(entity.project, &entity.key());
            let refused = |name: &str| name == "invalid" && self.edits.get(name) == Some(&1);
            let trace = || {
                let steps = state.trace.iter().filter(|step| step["action"].is_string());
                let steps: Vec<_> = steps
                    .map(|step| format!("{}({})", step["action"], step["params"]))
                    .collect();
                format!("{} after {}", entity.name, steps.join(" "))
            };

            if refused(entity.name) || entity.parents().any(refused) {
                assert!(row.is_none(), "{}", trace());
                let kept = record.and_then(Record::desired).map_or(0, edit_of);
                assert_eq!(kept, edits, "{}", trace());
                let marked = record.is_some_and(|record| record.rejection_code().is_some());
                assert_eq!(marked, refused(entity.name), "{}", trace());
                if marked {
                    let id = entity.key().to_string();
                    let expected = json!([
                        {"project_id": "a", "thread_id": id, "code": "invalid_payload"}
                    ]);
                    let home = self.path.parent().unwrap();
                    let report = super::expected_diagnostic(home, saved.catalog()).unwrap();
                    assert_eq!(report["rejected"], expected, "{}", trace());
                }
                continue;
            }
            assert!(!record.is_some_and(Record::is_pending), "{}", trace());
            let Some(row) = row else {
                let gone = entity.chat == Some("known") && state.rows["known"].deleted();
                assert!(edits == 0 || gone, "lost {}", trace());
                assert!(record.is_none(), "{}", trace());
                continue;
            };
            let record = record.expect("the peer knows every row");
            assert_eq!(record.remote.revision, row.revision, "{}", trace());
            assert_eq!(record.remote.payload, row.payload, "{}", trace());
            if !row.deleted() {
                assert_eq!(edit_of(&row.payload), edits, "lost {}", trace());
                let seeded = u64::from(entity.name == "known");
                assert!(row.revision <= edits + seeded, "repeated {}", trace());
            }
        }
    }
}

/// Runs a schedule in production, reconnects, and checks the outcome. Saves the
/// trace if asked to. Returns the entities written, in order.
fn check(name: &str, schedule: &[Op]) -> Vec<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut peer = Peer::start().await;
        for op in schedule.iter().chain(&[Op::Cut, Op::Restore(None)]) {
            peer.run(*op).await;
        }
        let trace = std::mem::take(&mut peer.sacrum.state().trace);
        // Saved before the checks, so that a failing run can be examined.
        if let Some(directory) = std::env::var_os("VTB_CATALOG_OUTBOX_TRACES") {
            let lines: String = trace.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(PathBuf::from(directory).join(name), lines).unwrap();
        }
        let writes = trace
            .iter()
            .filter(|line| line["action"] == "Write")
            .map(|line| line["params"][1].as_str().unwrap().to_owned())
            .collect();
        peer.sacrum.state().trace = trace;
        peer.assert_settled();
        writes
    })
}

const BACKLOG: [Op; 9] = [
    Op::Cut,
    Op::Edit("main", None),
    Op::Edit("invalid", None),
    Op::Edit("invalidChat", None),
    Op::Edit("thread", None),
    Op::Edit("discussion", None),
    Op::Edit("orphan", None),
    Op::Edit("orphanChat", None),
    Op::Edit("otherMain", None),
];

#[test]
fn a_backlog_survives_a_refusal_a_deletion_and_every_lost_request_or_reply() {
    // Two reads and four writes in the first project, then the second.
    for fault in [Fault::LoseRequest, Fault::LoseReply, Fault::Crash] {
        for request in 0..9 {
            let mut schedule = BACKLOG.to_vec();
            schedule.push(Op::Delete);
            schedule.push(Op::Restore(Some((request, fault))));
            schedule.push(Op::Background(None));
            let count = |writes: &[String], name| writes.iter().filter(|w| *w == name).count();
            let writes = check(&format!("backlog-{fault:?}-{request}.jsonl"), &schedule);
            // Every pass here reads first, so it settles writes whose reply was
            // lost.
            for name in ["main", "thread", "discussion", "otherMain"] {
                assert_eq!(count(&writes, name), 1, "{name}: {fault:?} at {request}");
            }
            assert_eq!(count(&writes, "invalidChat"), 0);

            schedule.push(Op::Edit("invalid", None));
            let name = format!("corrected-{fault:?}-{request}.jsonl");
            let writes = check(&name, &schedule);
            assert_eq!(count(&writes, "invalidChat"), 1, "{fault:?} at {request}");
        }
    }
}

#[test]
fn a_background_pass_never_writes_an_older_edit_over_a_newer_one() {
    for request in 0..6 {
        let schedule = [
            Op::Edit("main", None),
            Op::Edit("thread", Some((0, Fault::LoseRequest))),
            Op::Restore(Some((0, Fault::Crash))),
            Op::Background(Some((request, Fault::Overtake("thread")))),
        ];
        check(&format!("overtaken-{request}.jsonl"), &schedule);
    }
}

#[test]
fn a_lost_cache_recovers_deletions_and_accepts_new_edits() {
    let schedule = [
        Op::Edit("main", None),
        Op::Edit("orphan", None),
        Op::Delete,
        Op::Background(None),
        Op::LoseCache,
        Op::Edit("orphan", None),
        Op::Edit("main", None),
    ];
    check("lost-cache.jsonl", &schedule);
}

#[hegel::test(suppress_health_check = [HealthCheck::TooSlow])]
fn random_schedules_lose_no_edit_and_settle(tc: TestCase) {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
    let mut schedule = Vec::new();
    for _ in 0..count {
        let kind = tc.draw(gs::integers::<u8>().max_value(9));
        let entity = tc.draw(gs::integers::<usize>().max_value(ENTITIES.len() - 1));
        let request = tc.draw(gs::integers::<usize>().max_value(5));
        let fault = tc.draw(gs::integers::<usize>().max_value(FAULTS.len() * 2 - 1));
        let any = FAULTS.get(fault).map(|fault| (request, *fault));
        // An edit waits for the passes that hold the catalog lock.
        let locked = any.filter(|(_, fault)| !matches!(fault, Fault::Overtake(_)));
        schedule.push(match kind {
            0..=4 => Op::Edit(ENTITIES[entity].name, locked),
            5..=6 => Op::Background(any),
            7 => Op::Cut,
            8 => Op::Restore(locked),
            _ if entity % 2 == 0 => Op::Delete,
            _ => Op::LoseCache,
        });
    }
    let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    check(&format!("random-{run}.jsonl"), &schedule);
}
