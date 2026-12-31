//! Real worktree daemons, registered the way the GUI does it, whose computer
//! switches between accounts of one Sacrum.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use hegel::{HealthCheck, TestCase, generators as gs};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use uuid::Uuid;
use vertebrae_installer::daemon_control::{self, DaemonEnrollment};
use vertebrae_project_registry::ProjectRegistry;
use vertebrae_sacrum_client::ProjectSection;

#[path = "support/fake_sacrum.rs"]
#[allow(dead_code, reason = "the registration unit tests inject its faults")]
mod fake_sacrum;
#[path = "support/installed_daemon.rs"]
mod installed_daemon;

use fake_sacrum::{FakeDaemon, FakeSacrum};
use installed_daemon::installed_daemon;

const WAIT: Duration = Duration::from_secs(30);
const ACCOUNTS: [&str; 2] = ["account-a", "account-b"];
const NEIGHBOUR: &str = "account-c";
const PROJECT: &str = "11111111-1111-1111-1111-111111111111";
const TASK: &str = "55555555-5555-5555-5555-555555555555";

const SCRIPT_ENV: &str = "VTB_TEST_SCRIPT";
const BINARY_ENV: &str = "VTB_TEST_BINARY";
const OUTPUT: &str = "registered: ";

/// Not a test of its own. The tests run it with one computer's environment, to
/// make the call that the GUI's registration command makes.
#[test]
#[ignore = "started by the other tests"]
fn register_process() {
    let (Some(script), Some(binary)) = (std::env::var_os(SCRIPT_ENV), std::env::var_os(BINARY_ENV))
    else {
        return;
    };
    let outcome = daemon_control::register_computer(
        Path::new(&script),
        Path::new(&binary),
        "Studio".to_string(),
        &std::sync::Mutex::new(()),
    );
    println!(
        "\n{OUTPUT}{}",
        json!(outcome.map(|status| status.enrollment))
    );
}

/// A step execution's status, and the daemon that authenticated to report it.
#[derive(Clone, Debug, PartialEq)]
struct Report {
    daemon: Uuid,
    execution: String,
    status: String,
}

#[derive(Default)]
struct State {
    /// The daemons that joined their channel and are still connected.
    connected: BTreeMap<Uuid, mpsc::UnboundedSender<Value>>,
    joins: Vec<Uuid>,
    reports: Vec<Report>,
}

/// [`FakeSacrum`] for registration, beside the channel and the reports of the
/// daemons that it enrolled.
struct Sacrum {
    url: String,
    accounts: Arc<FakeSacrum>,
    state: Arc<watch::Sender<State>>,
}

impl Sacrum {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let accounts = Arc::new(FakeSacrum::start().await);
        let state = Arc::new(watch::Sender::new(State::default()));

        let (enrolled, serving) = (Arc::clone(&accounts), Arc::clone(&state));
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, Arc::clone(&enrolled), Arc::clone(&serving)));
            }
        });
        Self {
            url,
            accounts,
            state,
        }
    }

    async fn until(&self, what: &str, done: impl Fn(&State) -> bool) {
        let mut changes = self.state.subscribe();
        let reached = tokio::time::timeout(WAIT, changes.wait_for(|state| done(state))).await;
        if reached.is_err() {
            let state = self.state.borrow();
            let connected: Vec<_> = state.connected.keys().collect();
            panic!(
                "timed out waiting for {what}: {connected:?} connected, joins {:?}, reports {:?}",
                state.joins, state.reports
            );
        }
    }

    fn reports_of(&self, execution: &str) -> Vec<Report> {
        let state = self.state.borrow();
        let reports = state.reports.iter();
        reports
            .filter(|report| report.execution == execution)
            .cloned()
            .collect()
    }

    /// Dispatch a step that runs `sh -c <command>` in the project's checkout.
    fn dispatch(&self, daemon: Uuid, command: &str) -> String {
        let id = Uuid::new_v4().to_string();
        let script = format!(
            "#{{ said: vtb::cmd::run(\"sh\", [\"-c\", {}], #{{}}).stdout }}",
            json!(command)
        );
        let step = json!({
            "id": id, "task_id": TASK, "project_id": PROJECT,
            "step_type": "execute", "version": 1, "script": script,
            "output_schema": {"type": "object", "required": ["said"]},
            "context": {
                "task": {}, "execution": {}, "inputs": {},
                "steps": {}, "workflow": {}, "artifacts": {}
            },
        });
        self.state.borrow().connected[&daemon].send(step).unwrap();
        id
    }

    async fn reported(&self, daemon: Uuid, execution: &str, status: &str) {
        let expected = Report {
            daemon,
            execution: execution.to_owned(),
            status: status.to_owned(),
        };
        self.until(&format!("{expected:?}"), |state| {
            state.reports.contains(&expected)
        })
        .await;
    }
}

/// The daemon that `id` and its latest access token authenticate.
fn authenticate(accounts: &FakeSacrum, id: &str, token: &str) -> Option<FakeDaemon> {
    let id = Uuid::parse_str(id).ok()?;
    ACCOUNTS
        .into_iter()
        .chain([NEIGHBOUR])
        .flat_map(|account| accounts.daemons(account))
        .find(|daemon| daemon.id == id && daemon.access.as_deref() == Some(token))
}

async fn serve(stream: TcpStream, accounts: Arc<FakeSacrum>, state: Arc<watch::Sender<State>>) {
    let mut start = [0; 11];
    let read = stream.peek(&mut start).await.unwrap_or(0);
    if start[..read] == *b"GET /socket" {
        serve_channel(stream, &accounts, &state).await;
    } else {
        serve_http(stream, &accounts, &state).await;
    }
}

#[expect(
    clippy::result_large_err,
    reason = "tungstenite fixes the handshake callback's error type"
)]
async fn serve_channel(stream: TcpStream, accounts: &FakeSacrum, state: &watch::Sender<State>) {
    let mut daemon = None;
    let accepted = tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response| {
        let query: BTreeMap<_, _> = request
            .uri()
            .query()
            .unwrap_or_default()
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .collect();
        daemon = query
            .get("daemon_id")
            .zip(query.get("access_token"))
            .and_then(|(id, token)| authenticate(accounts, id, token));
        if daemon.is_some() {
            return Ok::<Response, ErrorResponse>(response);
        }
        let refused = Response::builder().status(401).body(None).unwrap();
        Err(refused)
    });
    let Ok(mut socket) = accepted.await else {
        return;
    };
    let daemon = daemon.unwrap().id;
    let (sender, mut steps) = mpsc::unbounded_channel();

    loop {
        let sent = tokio::select! {
            Some(step) = steps.recv() => {
                json!([null, null, format!("daemon:{daemon}"), "run_step", step])
            }
            frame = socket.next() => {
                let Some(Ok(frame)) = frame else { break };
                let Ok(text) = frame.to_text() else { continue };
                let Ok(message) = serde_json::from_str::<Value>(text) else { continue };
                if message[2] == "phoenix" {
                    continue;
                }
                let response = match message[3].as_str().unwrap() {
                    "phx_join" => {
                        state.send_modify(|state| {
                            state.connected.insert(daemon, sender.clone());
                            state.joins.push(daemon);
                        });
                        json!({})
                    }
                    "project_locations" => json!({ "locations": [] }),
                    _ => json!({ "accepted": true }),
                };
                let reply = json!({ "status": "ok", "response": response });
                json!([message[0], message[1], message[2], "phx_reply", reply])
            }
        };
        if socket.send(Message::text(sent.to_string())).await.is_err() {
            break;
        }
    }
    state.send_modify(|state| {
        state.connected.remove(&daemon);
    });
}

async fn serve_http(
    mut stream: TcpStream,
    accounts: &FakeSacrum,
    state: &watch::Sender<State>,
) -> Option<()> {
    let mut request = Vec::new();
    let (head, body) = loop {
        if stream.read_buf(&mut request).await.ok()? == 0 {
            return None;
        }
        let text = String::from_utf8_lossy(&request);
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        if let Ok(body) = serde_json::from_str::<Value>(body) {
            break (head.to_owned(), body);
        }
    };
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (found, value) = line.split_once(": ")?;
            found.eq_ignore_ascii_case(name).then_some(value)
        })
    };
    let token = header("authorization").and_then(|value| value.strip_prefix("Bearer "));

    let (status, answer) = if let Some(id) = header("x-daemon-id") {
        let daemon = authenticate(accounts, id, token.unwrap());
        (200, answer_daemon(daemon.unwrap().id, &body, state))
    } else {
        let path = head.split(' ').nth(1).unwrap();
        forward(accounts, path, token, &body).await
    };
    let answer = answer.to_string();
    let response = format!(
        "HTTP/1.1 {status} Answer\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    );
    stream.write_all(response.as_bytes()).await.ok()
}

fn answer_daemon(daemon: Uuid, body: &Value, state: &watch::Sender<State>) -> Value {
    let variables = &body["variables"];
    let (Some(id), Some(status)) = (variables["id"].as_str(), variables["status"].as_str()) else {
        return json!({ "data": { "create_session_log": { "id": Uuid::new_v4() } } });
    };
    state.send_modify(|state| {
        state.reports.push(Report {
            daemon,
            execution: id.to_owned(),
            status: status.to_owned(),
        });
    });
    json!({ "data": { "update_step_execution": { "id": id, "status": status } } })
}

/// Let [`FakeSacrum`] answer what registration asks. The daemon also lists the
/// account's chats and projects, which these accounts do not have.
async fn forward(
    accounts: &FakeSacrum,
    path: &str,
    token: Option<&str>,
    body: &Value,
) -> (u16, Value) {
    let registers = [
        "query ListDaemonLocations",
        "mutation CreateDaemon",
        "mutation RotateDaemonCredentials",
        "mutation UnregisterDaemon",
    ];
    let query = body["query"].as_str().unwrap_or_default();
    if path != "/api/daemon/exchange" && !registers.iter().any(|name| query.contains(name)) {
        return (200, json!({ "errors": [{ "message": "not served" }] }));
    }

    let mut request = reqwest::Client::new()
        .post(format!("{}{path}", accounts.url()))
        .json(body);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();
    (response.status().as_u16(), response.json().await.unwrap())
}

/// A checkout with its own home, daemon and project.
struct Checkout {
    _temp: tempfile::TempDir,
    home: PathBuf,
    script: PathBuf,
    project: PathBuf,
}

impl Checkout {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        // macOS only accepts a home that is inside the checkout.
        let home = root.join("test-output/macos-gui-home");
        let project = root.join("project");
        for directory in [&home, &project, &root.join("scripts")] {
            std::fs::create_dir_all(directory).unwrap();
        }

        std::fs::write(root.join(".git"), "gitdir: elsewhere\n").unwrap();
        let script = root.join("scripts/worktree-daemon.py");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/worktree-daemon.py");
        std::fs::copy(source, &script).unwrap();
        Self {
            _temp: temp,
            home,
            script,
            project,
        }
    }

    fn data(&self) -> PathBuf {
        self.home.join("daemon")
    }

    fn sign_in(&self, sacrum: &Sacrum, account: &str) {
        let directory = if cfg!(target_os = "macos") {
            self.home.join("Library/Application Support/vertebrae")
        } else {
            self.home.join("config/vertebrae")
        };
        std::fs::create_dir_all(&directory).unwrap();
        let config = directory.join("config.toml");
        std::fs::write(
            &config,
            format!("[sacrum]\nurl = {:?}\ntoken = {account:?}\n", sacrum.url),
        )
        .unwrap();

        let checkout = ProjectSection {
            id: PROJECT.into(),
            path: self.project.to_str().unwrap().into(),
        };
        ProjectRegistry::in_data_dir(&self.data())
            .with_config(&config)
            .register("app", &checkout)
            .unwrap();
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("SHELL", "/bin/sh")
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("XDG_DATA_HOME", self.home.join("data"))
            .env(daemon_control::WORKTREE_DAEMON_DIR_ENV, self.data())
            // Otherwise the launcher creates a Codex home in /tmp.
            .env(
                "VTB_HOST_LOGINS_CHECKOUT",
                self.script.ancestors().nth(2).unwrap(),
            )
            .env("CODEX_HOME", self.home.join("codex"))
            .current_dir(&self.home);
        command
    }

    async fn control(&self, action: &str) -> String {
        let output = self
            .command(Path::new("python3"))
            .args([&self.script, &self.data()])
            .arg(action)
            .arg(installed_daemon(&self.home))
            .output()
            .await
            .unwrap();
        assert!(output.status.success(), "{action}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    async fn pid(&self) -> u32 {
        self.control("status").await.parse().unwrap()
    }

    /// Register as the GUI does, and return the daemon ID it would show.
    async fn register(&self) -> Uuid {
        match self.register_with(&self.script).await.unwrap() {
            DaemonEnrollment::Enrolled { daemon_id, .. } => daemon_id.parse().unwrap(),
            other => panic!("{other:?}"),
        }
    }

    async fn register_with(&self, script: &Path) -> Result<DaemonEnrollment, String> {
        let output = self
            .command(&std::env::current_exe().unwrap())
            .args(["register_process", "--exact", "--ignored", "--nocapture"])
            .env(SCRIPT_ENV, script)
            .env(BINARY_ENV, installed_daemon(&self.home))
            .output()
            .await
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout
            .lines()
            .find_map(|line| line.strip_prefix(OUTPUT))
            .unwrap_or_else(|| panic!("no registration: {output:?}"));

        serde_json::from_str(line).unwrap()
    }

    /// Dispatch a step that runs until `finish-<name>` appears, and return its
    /// execution and the PID of its shell.
    async fn occupy(&self, sacrum: &Sacrum, daemon: Uuid, name: &str) -> (String, u32) {
        let execution = sacrum.dispatch(
            daemon,
            &format!(
                "echo $$ > new-{name}; mv new-{name} {name}; while [ ! -e finish-{name} ]; do sleep 0.02; done"
            ),
        );
        sacrum.reported(daemon, &execution, "in_progress").await;

        let started = self.project.join(name);
        let pid = tokio::time::timeout(WAIT, async {
            while !started.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            std::fs::read_to_string(&started).unwrap()
        });
        let pid = pid.await.expect("the step starts");
        (execution, pid.trim().parse().unwrap())
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        let _ = std::process::Command::new("python3")
            .args([&self.script, &self.data()])
            .arg("stop")
            .status();
    }
}

fn is_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Signing in to an account, by index, and registering again.
#[derive(Clone, Copy, Debug)]
struct Switch {
    account: usize,
    /// Whether the daemon runs a step meanwhile.
    busy: bool,
}

/// After every switch, only the daemon of the account signed in last is
/// connected and runs steps. The oracle knows one daemon ID per account.
async fn switch_accounts(history: Vec<Switch>) {
    let sacrum = Sacrum::start().await;

    let neighbour = Checkout::new();
    neighbour.sign_in(&sacrum, NEIGHBOUR);
    let neighbour_id = neighbour.register().await;
    let joined = |state: &State| state.connected.contains_key(&neighbour_id);
    sacrum.until("the other checkout to connect", joined).await;
    let neighbour_pid = neighbour.pid().await;
    let (undisturbed, _) = neighbour.occupy(&sacrum, neighbour_id, "undisturbed").await;

    // The first registration reaches a daemon that already runs, unenrolled.
    let checkout = Checkout::new();
    checkout.control("ensure").await;
    let mut pid = checkout.pid().await;
    let mut enrolled: Option<Uuid> = None;
    let mut known = [None; ACCOUNTS.len()];

    for (index, switch) in history.into_iter().enumerate() {
        let interrupted = match enrolled {
            Some(daemon) if switch.busy => {
                let name = format!("busy-{index}");
                Some((daemon, checkout.occupy(&sacrum, daemon, &name).await))
            }
            _ => None,
        };

        let account = ACCOUNTS[switch.account];
        checkout.sign_in(&sacrum, account);
        let daemon = checkout.register().await;
        assert_eq!(
            daemon,
            *known[switch.account].get_or_insert(daemon),
            "{account} got another daemon at {index}"
        );
        let records = sacrum.accounts.daemons(account);
        assert_eq!(records.len(), 1, "{records:?}");

        let now = checkout.pid().await;
        if enrolled.is_some() {
            assert_ne!(now, pid, "the daemon did not restart at {index}");
            assert!(!is_alive(pid), "two daemons run at {index}");
        } else {
            assert_eq!(now, pid, "a first registration needs no restart");
        }
        assert!(is_alive(now));
        pid = now;
        enrolled = Some(daemon);

        sacrum
            .until("only the new account's daemon to be connected", |state| {
                state
                    .connected
                    .keys()
                    .all(|id| [daemon, neighbour_id].contains(id))
                    && state.connected.contains_key(&daemon)
                    && state.joins.last() == Some(&daemon)
            })
            .await;
        if let Some((owner, (execution, shell))) = interrupted {
            assert!(!is_alive(shell), "a step outlived its daemon at {index}");
            for report in sacrum.reports_of(&execution) {
                assert_eq!(report.daemon, owner, "{report:?}");
                assert_ne!(report.status, "completed");
            }
        }

        let step = sacrum.dispatch(daemon, "pwd -P");
        sacrum.reported(daemon, &step, "completed").await;
    }

    assert_eq!(neighbour.pid().await, neighbour_pid);
    std::fs::write(neighbour.project.join("finish-undisturbed"), "").unwrap();
    sacrum
        .reported(neighbour_id, &undisturbed, "completed")
        .await;
    let state = sacrum.state.borrow();
    let joins = state.joins.iter().filter(|id| **id == neighbour_id);
    assert_eq!(joins.count(), 1, "the other checkout reconnected");
}

fn there_and_back(busy: bool) -> Vec<Switch> {
    [0, 1, 0].map(|account| Switch { account, busy }).to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_daemon_follows_the_account_there_and_back() {
    switch_accounts(there_and_back(false)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_daemon_follows_the_account_there_and_back() {
    switch_accounts(there_and_back(true)).await;
}

/// A daemon that keeps the old account must not look like a finished switch, and
/// registering again finishes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_restart_is_reported_and_can_be_retried() {
    let sacrum = Sacrum::start().await;
    let checkout = Checkout::new();
    checkout.sign_in(&sacrum, ACCOUNTS[0]);
    let first = checkout.register().await;
    let pid = checkout.pid().await;

    let stuck = checkout.home.join("stuck.py");
    std::fs::write(&stuck, "raise SystemExit('Daemon is still stopping.')").unwrap();
    checkout.sign_in(&sacrum, ACCOUNTS[1]);
    let error = checkout.register_with(&stuck).await.unwrap_err();
    assert!(
        error.contains("did not restart: Daemon is still stopping."),
        "{error}"
    );
    assert_eq!(checkout.pid().await, pid);

    let second = checkout.register().await;
    assert_ne!(second, first);
    assert_ne!(checkout.pid().await, pid);
    assert_eq!(sacrum.accounts.daemons(ACCOUNTS[1]).len(), 1);
    sacrum
        .until("only the new account's daemon to be connected", |state| {
            state.connected.keys().eq([&second])
        })
        .await;
}

#[hegel::test(test_cases = 4, suppress_health_check = [HealthCheck::TooSlow])]
fn a_daemon_follows_any_history_of_accounts(tc: TestCase) {
    let length = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
    let history = (0..length)
        .map(|_| Switch {
            account: tc.draw(gs::integers::<usize>().max_value(1)),
            busy: tc.draw(gs::booleans()),
        })
        .collect();

    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(switch_accounts(history));
}
