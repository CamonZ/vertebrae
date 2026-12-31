//! Real `vtb-daemon` processes on separate homes, reconciling their projects
//! with a Sacrum that applies the rules of `docs/daemon-lifecycle.md` there.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use hegel::{HealthCheck, TestCase, generators as gs};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Child;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::Request;
use uuid::Uuid;
use vertebrae_sacrum_client::ProjectSection;

#[path = "support/core.rs"]
mod core;

use core::{config_dir, git, project_registry, spawn_core};

const CORES: [&str; 2] = [
    "33333333-3333-3333-3333-333333333333",
    "44444444-4444-4444-4444-444444444444",
];
const PROJECTS: [&str; 2] = [
    "11111111-1111-1111-1111-111111111111",
    "22222222-2222-2222-2222-222222222222",
];
const TASK: &str = "55555555-5555-5555-5555-555555555555";
const WAIT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, PartialEq)]
struct Membership {
    enabled: bool,
    generation: String,
    sequence: Option<u64>,
    observed: Option<Observed>,
    /// The connection the last report came in on.
    connection: usize,
}

/// `None` for a checkout reported as not ready, else its revision.
type Observed = Option<String>;

#[derive(Default)]
struct State {
    memberships: BTreeMap<(String, String), Membership>,
    connections: BTreeMap<String, (usize, mpsc::UnboundedSender<Push>)>,
    joined: BTreeMap<String, usize>,
    /// Memberships were sent on this connection.
    listed: BTreeMap<String, usize>,
    refused: Vec<String>,
    executions: Vec<(String, String, String)>,
    without_locations: bool,
    /// Disable and enable again whatever is listed next, behind its report.
    reenable: bool,
    /// Replies sent ahead of every answer that the daemon must not act on.
    forged: Vec<Forged>,
    /// Every answer each daemon got, on any connection.
    answered: BTreeMap<String, Vec<Value>>,
}

#[derive(Clone, Copy, Debug)]
enum Forged {
    OtherDaemon,
    ProjectTopic,
    OtherRef,
    NoRef,
    /// Everything answered so far, also on earlier connections.
    Earlier,
}

enum Push {
    RunStep(Value),
    Disconnect,
}

struct Sacrum {
    url: String,
    state: watch::Sender<Arc<Mutex<State>>>,
}

impl Sacrum {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = watch::Sender::new(Arc::<Mutex<State>>::default());
        let serving = state.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, serving.clone()));
            }
        });
        Self { url, state }
    }

    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        change_state(&self.state, change)
    }

    async fn until(&self, what: &str, done: impl Fn(&State) -> bool) {
        let mut changes = self.state.subscribe();
        let reached = changes.wait_for(|state| done(&state.lock().unwrap()));
        if tokio::time::timeout(WAIT, reached).await.is_err() {
            let state = self.state.borrow().lock().unwrap().memberships.clone();
            panic!("timed out waiting for {what}: {state:#?}");
        }
    }

    fn set(&self, core: &str, project: &str, enabled: bool) {
        self.change(|state| state.set(core, project, enabled));
    }

    fn membership(&self, core: &str, project: &str) -> Membership {
        self.change(|state| {
            state
                .memberships
                .get(&key(core, project))
                .cloned()
                .unwrap_or_default()
        })
    }

    fn push(&self, core: &str, push: Push) {
        self.change(|state| state.connections[core].1.send(push).unwrap());
    }

    /// Drop every connection and wait for the daemons to report again.
    async fn reconnect(&self) {
        let before = self.change(|state| state.joined.clone());
        for core in before.keys() {
            self.push(core, Push::Disconnect);
        }
        self.until("reconciliation after reconnecting", |state| {
            before
                .iter()
                .all(|(core, connection)| state.reconciled(core, *connection))
        })
        .await;
    }

    /// Dispatch a step that runs `sh -c <command>` in the project's checkout.
    fn run(&self, core: &str, project: &str, command: &str) -> String {
        let id = Uuid::new_v4().to_string();
        let script = format!(
            "#{{ said: vtb::cmd::run(\"sh\", [\"-c\", {}], #{{}}).stdout }}",
            json!(command)
        );
        self.push(
            core,
            Push::RunStep(json!({
                "id": id, "task_id": TASK, "project_id": project,
                "step_type": "execute", "version": 1, "script": script,
                "output_schema": {"type": "object", "required": ["said"]},
                "context": {
                    "task": {}, "execution": {}, "inputs": {},
                    "steps": {}, "workflow": {}, "artifacts": {}
                },
            })),
        );
        id
    }

    async fn status(&self, id: &str, status: &str) -> String {
        self.until(&format!("{id} to be {status}"), |state| {
            state.executions.iter().any(|(execution, now, _)| {
                assert!(execution != id || now != "failed", "{:?}", state.executions);
                execution == id && now == status
            })
        })
        .await;

        self.change(|state| {
            let found = state
                .executions
                .iter()
                .find(|(execution, now, _)| execution == id && now == status);
            found.unwrap().2.clone()
        })
    }
}

fn key(core: &str, project: &str) -> (String, String) {
    (core.to_owned(), project.to_owned())
}

fn change_state<T>(
    state: &watch::Sender<Arc<Mutex<State>>>,
    change: impl FnOnce(&mut State) -> T,
) -> T {
    let mut changed = None;
    state.send_modify(|state| changed = Some(change(&mut state.lock().unwrap())));
    changed.unwrap()
}

impl State {
    fn set(&mut self, core: &str, project: &str, enabled: bool) {
        let membership = self.memberships.entry(key(core, project)).or_default();
        if membership.enabled != enabled {
            *membership = Membership {
                enabled,
                generation: Uuid::new_v4().to_string(),
                ..Membership::default()
            };
        }
    }

    fn of<'a>(&'a self, core: &'a str) -> impl Iterator<Item = (&'a str, &'a Membership)> {
        self.memberships
            .iter()
            .filter(move |((of, _), membership)| of == core && membership.enabled)
            .map(|((_, project), membership)| (project.as_str(), membership))
    }

    /// Whether `core` reported everything it was asked for after `connection`.
    fn reconciled(&self, core: &str, connection: usize) -> bool {
        self.listed.get(core).is_some_and(|now| *now > connection)
            && self
                .of(core)
                .all(|(_, membership)| membership.connection > connection)
    }

    fn list(&mut self, core: &str) -> Value {
        self.listed.insert(core.into(), self.connections[core].0);
        let listed: Vec<_> = self
            .of(core)
            .map(|(project, membership)| {
                json!({
                    "project_id": project,
                    "generation": membership.generation,
                    "sequence": membership.sequence,
                })
            })
            .collect();

        if std::mem::take(&mut self.reenable) {
            for membership in &listed {
                let project = membership["project_id"].as_str().unwrap();
                self.set(core, project, false);
                self.set(core, project, true);
            }
        }
        json!({"locations": listed})
    }

    fn report(&mut self, core: &str, report: &Value) -> Result<Value, &'static str> {
        let mut fields: Vec<_> = report.as_object().unwrap().keys().collect();
        fields.sort();
        let expected = ["generation", "project_id", "ready", "revision", "sequence"];
        assert_eq!(fields, expected, "a report carries nothing local");

        let connection = self.connections[core].0;
        let project = report["project_id"].as_str().unwrap();
        let sequence = report["sequence"].as_u64().unwrap();
        let observed = report["revision"].as_str().map(str::to_owned);
        assert_eq!(report["ready"], observed.is_some());

        let membership = self.memberships.get_mut(&key(core, project)).unwrap();
        if !membership.enabled
            || report["generation"] != membership.generation
            || membership.sequence.is_some_and(|last| sequence <= last)
        {
            return Err("stale_report");
        }
        membership.sequence = Some(sequence);
        membership.observed = Some(observed);
        membership.connection = connection;
        Ok(json!({"sequence": sequence}))
    }

    /// The answer to `request`, behind the replies forged for it.
    fn replies(&mut self, core: &str, request: &Value) -> Vec<Value> {
        let mut replies = Vec::new();
        for forged in &self.forged {
            let own_topic = &request[2];
            let (msg_ref, topic) = match forged {
                Forged::OtherDaemon => {
                    let other = CORES.into_iter().find(|other| *other != core).unwrap();
                    (request[1].clone(), json!(format!("daemon:{other}")))
                }
                Forged::ProjectTopic => (
                    request[1].clone(),
                    json!(format!("project:{}", PROJECTS[0])),
                ),
                Forged::OtherRef => (json!("not-asked"), own_topic.clone()),
                Forged::NoRef => (Value::Null, own_topic.clone()),
                Forged::Earlier => {
                    replies.extend(self.answered.get(core).into_iter().flatten().cloned());
                    continue;
                }
            };

            let locations: Vec<_> = self
                .of(core)
                .map(|(project, _)| {
                    json!({"project_id": project, "generation": Uuid::new_v4(), "sequence": null})
                })
                .collect();
            let listed = json!({"status": "ok", "response": {"locations": locations}});
            let refused = json!({"status": "error", "response": {"reason": "not_found"}});
            for payload in [listed, refused] {
                replies.push(json!([request[0], msg_ref, topic, "phx_reply", payload]));
            }
        }

        let answer = self.answer(core, request[3].as_str().unwrap(), &request[4]);
        let reply = json!([request[0], request[1], request[2], "phx_reply", answer]);
        self.answered
            .entry(core.into())
            .or_default()
            .push(reply.clone());
        replies.push(reply);
        replies
    }

    fn answer(&mut self, core: &str, event: &str, payload: &Value) -> Value {
        let answer = match event {
            "phx_join" => {
                self.joined.insert(core.into(), self.connections[core].0);
                Ok(json!({}))
            }
            "project_locations" | "checkout_report" if self.without_locations => {
                Err("unsupported_operation")
            }
            "project_locations" => Ok(self.list(core)),
            "checkout_report" => self.report(core, payload),
            _ => Ok(json!({"accepted": true})),
        };
        match answer {
            Ok(response) => json!({"status": "ok", "response": response}),
            Err(reason) => {
                self.refused.push(reason.into());
                json!({"status": "error", "response": {"reason": reason}})
            }
        }
    }
}

async fn serve(stream: TcpStream, state: watch::Sender<Arc<Mutex<State>>>) {
    let mut head = [0; 512];
    let read = stream.peek(&mut head).await.unwrap_or(0);
    if String::from_utf8_lossy(&head[..read]).starts_with("GET /socket") {
        serve_channel(stream, state).await;
    } else {
        serve_graphql(stream, state).await;
    }
}

#[expect(
    clippy::result_large_err,
    reason = "tungstenite fixes the handshake callback's error type"
)]
async fn serve_channel(stream: TcpStream, state: watch::Sender<Arc<Mutex<State>>>) {
    let mut core = String::new();
    let accepted = tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response| {
        let query = request.uri().query().unwrap();
        core = CORES
            .into_iter()
            .find(|core| query.contains(core))
            .unwrap()
            .into();
        Ok(response)
    });
    let Ok(mut socket) = accepted.await else {
        return;
    };
    let (sender, mut pushes) = mpsc::unbounded_channel();
    change_state(&state, |state| {
        let connection = state.connections.get(&core).map_or(1, |(last, _)| last + 1);
        state.connections.insert(core.clone(), (connection, sender));
    });

    loop {
        let sent = tokio::select! {
            push = pushes.recv() => match push {
                Some(Push::RunStep(step)) => {
                    vec![json!([null, null, format!("daemon:{core}"), "run_step", step])]
                }
                Some(Push::Disconnect) | None => return,
            },
            frame = socket.next() => {
                let Some(Ok(frame)) = frame else { return };
                let Ok(text) = frame.to_text() else { continue };
                let Ok(message) = serde_json::from_str::<Value>(text) else { continue };
                if message[2] == "phoenix" {
                    continue;
                }
                change_state(&state, |state| state.replies(&core, &message))
            }
        };
        for frame in sent {
            if socket.send(Message::text(frame.to_string())).await.is_err() {
                return;
            }
        }
    }
}

async fn serve_graphql(mut stream: TcpStream, state: watch::Sender<Arc<Mutex<State>>>) {
    let mut request = Vec::new();
    let body = loop {
        if stream.read_buf(&mut request).await.unwrap_or(0) == 0 {
            return;
        }
        let text = String::from_utf8_lossy(&request);
        let Some((_, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        if let Ok(body) = serde_json::from_str::<Value>(body) {
            break body;
        }
    };

    let variables = &body["variables"];
    let mut data = json!({"create_session_log": {"id": Uuid::new_v4()}});
    if let (Some(id), Some(status)) = (variables["id"].as_str(), variables["status"].as_str()) {
        let output = variables["output"].as_str().unwrap_or_default();
        change_state(&state, |state| {
            state
                .executions
                .push((id.into(), status.into(), output.into()));
        });
        data = json!({"update_step_execution": {"id": id, "status": status}});
    }
    let answer = json!({ "data": data }).to_string();
    let _ = stream
        .write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .as_bytes(),
        )
        .await;
}

/// One machine: a daemon, its registry and the checkouts on its disk.
struct Core {
    id: &'static str,
    home: tempfile::TempDir,
    _daemon: Child,
}

impl Core {
    async fn boot(id: &'static str, sacrum: &Sacrum) -> Self {
        let home = tempfile::tempdir().unwrap();
        let daemon = spawn_core(home.path(), id, &sacrum.url);
        sacrum
            .until("the daemon to connect", |state| {
                state.reconciled(id, 0) || state.refused.len() == 1
            })
            .await;
        Self {
            id,
            home,
            _daemon: daemon,
        }
    }

    fn checkout(&self, name: &str) -> PathBuf {
        let path = self.home.path().canonicalize().unwrap().join(name);
        if !path.exists() {
            std::fs::create_dir(&path).unwrap();
            git(&path, &["init", "-q"]);
            std::fs::write(path.join("work.txt"), "committed").unwrap();
            git(&path, &["add", "work.txt"]);
            git(&path, &["commit", "-q", "-m", name]);
        }
        path
    }

    fn configure(&self, project: &str, checkout: Option<PathBuf>) {
        self.write_config("");
        let registry = project_registry(self.home.path());
        let slug = format!("p{project}");
        match checkout {
            Some(path) => {
                let checkout = ProjectSection {
                    id: project.into(),
                    path: path.to_str().unwrap().into(),
                };
                registry.register(&slug, &checkout).unwrap();
            }
            None => {
                registry.remove(&slug).unwrap();
            }
        }
    }

    fn write_config(&self, content: &str) {
        let path = config_dir(self.home.path()).join("config.toml");
        let new = path.with_extension("new");
        std::fs::write(&new, content).unwrap();
        std::fs::rename(new, path).unwrap();
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.home.path().join("daemon.log")).unwrap()
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Enable,
    Disable,
    /// Map the project to one of its two checkouts.
    Configure(usize),
    Remove,
    Commit,
    /// Leave uncommitted, staged and untracked work in both checkouts.
    Dirty,
    /// Move the checkouts away, or back.
    Move,
    BreakConfig,
}

/// What a project should look like on one core, kept apart from the daemon.
#[derive(Default)]
struct Expected {
    enabled: bool,
    configured: Option<usize>,
    away: bool,
    revisions: [String; 2],
    work: Option<String>,
}

fn apply(action: Action, step: usize, core: &Core, project: usize, expected: &mut Expected) {
    let checkouts = [0, 1].map(|n| {
        core.home
            .path()
            .canonicalize()
            .unwrap()
            .join(format!("p{project}-{n}"))
    });
    let id = PROJECTS[project];
    match action {
        Action::Enable | Action::Disable => {
            expected.enabled = matches!(action, Action::Enable);
        }
        Action::Configure(n) => {
            expected.configured = Some(n);
            core.configure(id, Some(checkouts[n].clone()));
        }
        Action::Remove => {
            expected.configured = None;
            core.configure(id, None);
        }
        Action::Commit | Action::Dirty if expected.away => {}
        Action::Commit => {
            for (checkout, revision) in checkouts.iter().zip(&mut expected.revisions) {
                let message = format!("step {step}");
                git(
                    checkout,
                    &["commit", "-q", "--allow-empty", "--only", "-m", &message],
                );
                *revision = git(checkout, &["rev-parse", "HEAD"]);
            }
        }
        Action::Dirty => {
            let work = format!("work of step {step}");
            for checkout in &checkouts {
                std::fs::write(checkout.join("work.txt"), &work).unwrap();
                git(checkout, &["add", "work.txt"]);
                std::fs::write(checkout.join("untracked.txt"), &work).unwrap();
            }
            expected.work = Some(work);
        }
        Action::Move => {
            for checkout in &checkouts {
                let away = checkout.with_extension("away");
                let (from, to) = if expected.away {
                    (&away, checkout)
                } else {
                    (checkout, &away)
                };
                std::fs::rename(from, to).unwrap();
            }
            expected.away = !expected.away;
        }
        Action::BreakConfig => core.write_config("[projects"),
    }
}

fn check_files(core: &Core, project: usize, expected: &Expected) {
    for (n, revision) in expected.revisions.iter().enumerate() {
        let mut checkout = core.home.path().join(format!("p{project}-{n}"));
        if expected.away {
            assert!(!checkout.exists(), "a missing checkout was replaced");
            checkout.set_extension("away");
        }
        assert_eq!(&git(&checkout, &["rev-parse", "HEAD"]), revision);
        if let Some(work) = &expected.work {
            let read = |name: &str| std::fs::read_to_string(checkout.join(name)).unwrap();
            assert_eq!(&read("work.txt"), work);
            assert_eq!(&read("untracked.txt"), work);
            assert_eq!(&git(&checkout, &["show", ":work.txt"]), work);
        }
    }
}

/// Whatever happens to memberships, configurations and checkouts, after a
/// reconnect each core has reported exactly its own state, without a restart
/// and without touching files.
#[hegel::test(test_cases = 6, suppress_health_check = [HealthCheck::TooSlow])]
fn cores_converge_on_their_own_state(tc: TestCase) {
    let actions = vec![
        Action::Enable,
        Action::Enable,
        Action::Disable,
        Action::Configure(0),
        Action::Configure(1),
        Action::Remove,
        Action::Commit,
        Action::Dirty,
        Action::Move,
        Action::BreakConfig,
    ];
    let steps = tc.draw(gs::integers::<usize>().min_value(6).max_value(14));
    let history: Vec<_> = (0..steps)
        .map(|_| {
            (
                tc.draw(gs::integers::<usize>().max_value(1)),
                tc.draw(gs::integers::<usize>().max_value(1)),
                tc.draw(gs::sampled_from(actions.clone())),
            )
        })
        .collect();

    runtime().block_on(converge(history));
}

/// The ticket's scenario, whatever the generator draws: a shared project that
/// is ready on one core and fails on the other, then recovers.
#[test]
fn a_shared_project_fails_on_one_core_only() {
    runtime().block_on(converge(vec![
        (0, 0, Action::Enable),
        (1, 0, Action::Enable),
        (0, 0, Action::Configure(0)),
        (1, 0, Action::Configure(1)),
        (0, 0, Action::Dirty),
        (1, 0, Action::Commit),
        (1, 0, Action::Move),
        (0, 0, Action::BreakConfig),
        (0, 1, Action::Enable),
        (1, 0, Action::Move),
        (0, 0, Action::Remove),
        (0, 0, Action::Disable),
        (0, 0, Action::Enable),
    ]));
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

async fn converge(history: Vec<(usize, usize, Action)>) {
    let sacrum = Sacrum::start().await;
    let (first, second) =
        tokio::join!(Core::boot(CORES[0], &sacrum), Core::boot(CORES[1], &sacrum));
    let cores = [first, second];
    let mut expected: [[Expected; 2]; 2] = Default::default();
    for (core, projects) in cores.iter().zip(&mut expected) {
        for (project, expected) in projects.iter_mut().enumerate() {
            expected.revisions = [0, 1].map(|n| {
                git(
                    &core.checkout(&format!("p{project}-{n}")),
                    &["rev-parse", "HEAD"],
                )
            });
        }
    }

    for (step, (at, project, action)) in history.into_iter().enumerate() {
        apply(
            action,
            step,
            &cores[at],
            project,
            &mut expected[at][project],
        );
        if matches!(action, Action::Enable | Action::Disable) {
            sacrum.set(
                CORES[at],
                PROJECTS[project],
                matches!(action, Action::Enable),
            );
        }
        sacrum.reconnect().await;

        for (core, projects) in cores.iter().zip(&expected) {
            for (project, expected) in projects.iter().enumerate() {
                let revision = expected
                    .configured
                    .filter(|_| !expected.away)
                    .map(|n| expected.revisions[n].clone());
                assert_eq!(
                    sacrum.membership(core.id, PROJECTS[project]).observed,
                    expected.enabled.then_some(revision),
                    "core {} project {project} after step {step} {action:?}\n{}",
                    core.id,
                    core.log()
                );
                check_files(core, project, expected);
            }
        }
    }
}

#[tokio::test]
async fn projects_are_added_moved_and_removed_while_connected() {
    let sacrum = Sacrum::start().await;
    let core = Core::boot(CORES[0], &sacrum).await;
    let [project, other] = PROJECTS;
    let (first, second) = (core.checkout("first"), core.checkout("second"));

    core.configure(project, Some(first.clone()));
    let running = "touch started; while [ ! -e finish ]; do sleep 0.02; done; pwd -P";
    let long = sacrum.run(core.id, project, running);
    sacrum.status(&long, "in_progress").await;

    core.configure(project, Some(second.clone()));
    let moved = sacrum.run(core.id, project, "pwd -P");
    let output = sacrum.status(&moved, "completed").await;
    assert!(output.contains(second.to_str().unwrap()), "{output}");

    // Its running step is left to finish where it started.
    core.configure(project, None);
    core.configure(other, Some(second.clone()));
    let ignored = sacrum.run(core.id, project, "pwd -P");
    let added = sacrum.run(core.id, other, "pwd -P");
    sacrum.status(&added, "completed").await;
    std::fs::write(first.join("finish"), "").unwrap();
    let output = sacrum.status(&long, "completed").await;
    assert!(output.contains(first.to_str().unwrap()), "{output}");

    core.configure(project, Some(first.clone()));
    let mut again = None;
    for _ in 0..5 {
        // The actor of the removed project may still be stopping.
        let id = sacrum.run(core.id, project, "pwd -P");
        let completed = sacrum.status(&id, "completed");
        again = tokio::time::timeout(Duration::from_secs(2), completed)
            .await
            .ok();
        if again.is_some() {
            break;
        }
    }
    let again = again.expect("the project is served again");
    assert!(again.contains(first.to_str().unwrap()), "{again}");

    sacrum.change(|state| {
        assert!(state.executions.iter().all(|(id, ..)| *id != ignored));
        assert_eq!(state.connections[CORES[0]].0, 1, "no reconnect was needed");
    });
}

#[tokio::test]
async fn a_refused_report_neither_reconnects_nor_revives_the_old_membership() {
    let sacrum = Sacrum::start().await;
    let core = Core::boot(CORES[0], &sacrum).await;
    let checkout = core.checkout("app");
    core.configure(PROJECTS[0], Some(checkout.clone()));
    sacrum.set(core.id, PROJECTS[0], true);
    sacrum.change(|state| state.reenable = true);
    sacrum.push(core.id, Push::Disconnect);

    sacrum
        .until("the refusal", |state| state.refused == ["stale_report"])
        .await;
    let step = sacrum.run(core.id, PROJECTS[0], "pwd -P");
    sacrum.status(&step, "completed").await;
    assert_eq!(sacrum.membership(core.id, PROJECTS[0]).observed, None);
    sacrum.change(|state| assert_eq!(state.connections[CORES[0]].0, 2));

    sacrum.reconnect().await;
    let revision = git(&checkout, &["rev-parse", "HEAD"]);
    assert_eq!(
        sacrum.membership(core.id, PROJECTS[0]).observed,
        Some(Some(revision))
    );
}

/// Replies for another topic, daemon or request, and those of earlier
/// connections, neither stand in for an answer nor end the connection.
#[hegel::test(test_cases = 8, suppress_health_check = [HealthCheck::TooSlow])]
fn only_the_reply_to_a_request_is_acted_on(tc: TestCase) {
    let forgeries = vec![
        Forged::OtherDaemon,
        Forged::ProjectTopic,
        Forged::OtherRef,
        Forged::NoRef,
        Forged::Earlier,
    ];
    let connections = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
    let history = (0..connections)
        .map(|_| tc.draw(gs::vecs(gs::sampled_from(forgeries.clone())).max_size(4)))
        .collect();

    runtime().block_on(ignore_forged(history));
}

/// Each forgery alone, whatever the generator draws.
#[test]
fn each_forged_reply_is_ignored() {
    for forged in [
        Forged::OtherDaemon,
        Forged::ProjectTopic,
        Forged::OtherRef,
        Forged::NoRef,
        Forged::Earlier,
    ] {
        runtime().block_on(ignore_forged(vec![vec![forged]; 2]));
    }
}

async fn ignore_forged(history: Vec<Vec<Forged>>) {
    let sacrum = Sacrum::start().await;
    let core = Core::boot(CORES[0], &sacrum).await;
    let checkout = core.checkout("app");
    let revision = git(&checkout, &["rev-parse", "HEAD"]);
    core.configure(PROJECTS[0], Some(checkout));

    let connections = history.len() + 1;
    for forged in history {
        sacrum.change(|state| {
            state.forged = forged;
            // Earlier answers now list a generation that is over.
            state.set(core.id, PROJECTS[0], false);
            state.set(core.id, PROJECTS[0], true);
        });
        sacrum.reconnect().await;

        let observed = sacrum.membership(core.id, PROJECTS[0]).observed;
        assert_eq!(observed, Some(Some(revision.clone())));
    }

    let step = sacrum.run(core.id, PROJECTS[0], "pwd -P");
    sacrum.status(&step, "completed").await;
    sacrum.change(|state| {
        assert!(state.refused.is_empty(), "{:?}", state.refused);
        assert_eq!(state.connections[core.id].0, connections);
    });
}

#[tokio::test]
async fn sequences_grow_past_32_bits_and_stop_before_they_repeat() {
    let sacrum = Sacrum::start().await;
    let mut core = Core::boot(CORES[0], &sacrum).await;
    let checkout = core.checkout("app");
    core.configure(PROJECTS[0], Some(checkout.clone()));
    let last_reported = |last: u64| {
        sacrum.change(|state| {
            state.set(CORES[0], PROJECTS[0], true);
            let membership = state.memberships.get_mut(&key(CORES[0], PROJECTS[0]));
            membership.unwrap().sequence = Some(last);
        });
    };

    let above_u32 = u64::from(u32::MAX) + 1;
    last_reported(above_u32);
    sacrum.reconnect().await;
    let accepted = sacrum.membership(core.id, PROJECTS[0]);
    let revision = git(&checkout, &["rev-parse", "HEAD"]);
    assert_eq!(accepted.sequence, Some(above_u32 + 1));
    assert_eq!(accepted.observed, Some(Some(revision)));

    last_reported(u64::MAX);
    git(
        &checkout,
        &["commit", "-q", "--allow-empty", "-m", "unreported"],
    );
    sacrum.push(core.id, Push::Disconnect);
    let exhausted = async {
        while !core.log().contains("Checkout report sequence exhausted") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(WAIT, exhausted)
        .await
        .expect("the daemon says why it does not report");

    let step = sacrum.run(core.id, PROJECTS[0], "pwd -P");
    sacrum.status(&step, "completed").await;
    let kept = sacrum.membership(core.id, PROJECTS[0]);
    assert_eq!(kept.sequence, Some(u64::MAX));
    assert_eq!(kept.observed, accepted.observed);
    sacrum.change(|state| {
        assert!(state.refused.is_empty(), "{:?}", state.refused);
        assert_eq!(state.connections[CORES[0]].0, 3, "no extra reconnect");
    });
}

#[tokio::test]
async fn a_sacrum_without_project_locations_keeps_dispatching() {
    let sacrum = Sacrum::start().await;
    sacrum.change(|state| state.without_locations = true);
    let core = Core::boot(CORES[0], &sacrum).await;
    let checkout = core.checkout("app");
    core.configure(PROJECTS[0], Some(checkout));

    let step = sacrum.run(core.id, PROJECTS[0], "pwd -P");
    sacrum.status(&step, "completed").await;
    sacrum.change(|state| {
        assert_eq!(state.refused, ["unsupported_operation"]);
        assert_eq!(state.connections[CORES[0]].0, 1);
    });
}

/// The daemon compares a checkout with its remote's default branch, asks again
/// when new work arrives, and runs that work also when the remote is gone.
#[tokio::test]
async fn new_work_asks_the_remote_again_and_runs_without_it() {
    let sacrum = Sacrum::start().await;
    let core = Core::boot(CORES[0], &sacrum).await;
    let remote = core.checkout("remote");
    git(&remote, &["checkout", "-q", "-b", "develop"]);
    git(core.home.path(), &["clone", "-q", "remote", "app"]);
    let commit = |message| {
        git(&remote, &["commit", "-q", "--allow-empty", "-m", message]);
        git(&remote, &["rev-parse", "HEAD"])
    };
    let logged = async |text: &str| {
        let found = async {
            while !core.log().contains(text) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let waited = tokio::time::timeout(WAIT, found).await;
        assert!(waited.is_ok(), "{text} is not in\n{}", core.log());
    };

    let first = commit("first");
    core.configure(PROJECTS[0], Some(core.checkout("app")));
    sacrum.reconnect().await;
    logged(&first).await;

    // The next periodic fetch is minutes away.
    let second = commit("second");
    let step = sacrum.run(core.id, PROJECTS[0], "pwd -P");
    sacrum.status(&step, "completed").await;
    logged(&second).await;

    std::fs::rename(&remote, core.home.path().join("away")).unwrap();
    let step = sacrum.run(core.id, PROJECTS[0], "pwd -P");
    sacrum.status(&step, "completed").await;
    logged("Checkout freshness is unknown").await;
}
