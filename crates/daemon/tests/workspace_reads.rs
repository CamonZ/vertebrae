//! Two installations with identically named checkouts and chats, reading each
//! other's work through a Sacrum that applies "Remote workspace reads v1" from
//! `docs/client-taskrun-contract.md` there.
#![cfg(unix)]

#[path = "support/core.rs"]
mod core;
#[path = "support/read_broker.rs"]
mod read_broker;

use std::path::{Path, PathBuf};
use std::time::Duration;

use core::{config_dir, data_dir, git, project_registry, spawn_core};
use hegel::{HealthCheck, TestCase, generators as gs};
use read_broker::{Broker, CORES, PROJECT, TASK, USER, Workspace};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::process::Child;
use uuid::Uuid;
use vertebrae_chat_runtime::store::{ConversationRecord, LocalChatStore};
use vertebrae_sacrum_client::ProjectSection;
use vertebrae_sacrum_client::client::connection_identity;

const NOW: &str = "2026-01-01T00:00:00Z";
const TOKEN: &str = "account-token";
/// Ends a test whose daemon hangs: it gives up on a read itself after 15 seconds.
const WATCHDOG: Duration = Duration::from_secs(30);

/// One installation. Everything in it is named as on the others and says whose
/// it is.
struct Installation {
    location: Uuid,
    home: tempfile::TempDir,
    daemon: Child,
    http: reqwest::Client,
}

impl Installation {
    async fn boot(index: usize, broker: &Broker) -> Self {
        let home = tempfile::tempdir().unwrap();
        let owner = CORES[index];
        let data = home.path().canonicalize().unwrap();
        let app = data.join("app");
        std::fs::create_dir(&app).unwrap();
        git(&app, &["init", "-q", "-b", "main"]);
        std::fs::write(app.join("work.txt"), "committed\n").unwrap();
        git(&app, &["add", "."]);
        git(&app, &["commit", "-q", "-m", "first"]);
        std::fs::write(app.join("work.txt"), format!("main checkout of {owner}\n")).unwrap();
        git(
            &app,
            &["worktree", "add", "-q", "-b", "task", "../app-task"],
        );
        std::fs::write(
            data.join("app-task/work.txt"),
            format!("worktree of {owner}\n"),
        )
        .unwrap();

        let config = config_dir(home.path());
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.toml"),
            format!(
                "[sacrum]\nurl = \"{}\"\ntoken = \"{TOKEN}\"\n\
                 [projects.app]\nid = \"{PROJECT}\"\npath = {app:?}\n",
                broker.url
            ),
        )
        .unwrap();

        let location = seed_chat(&data_dir(home.path()), &broker.url, owner);
        broker.change(|state| state.enable(owner, location));
        let joins = broker.change(|state| state.account_joins);
        let daemon = spawn_core(home.path(), owner, &broker.url);
        // Once its event stream is open, only a read opens an account socket.
        broker
            .until("the core to offer reads", |state| {
                state.offers_reads(owner) && state.account_joins > joins
            })
            .await;
        Self {
            location,
            home,
            daemon,
            http: reqwest::Client::builder()
                .timeout(WATCHDOG)
                .build()
                .unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().canonicalize().unwrap().join(name)
    }

    /// Ask this installation's own daemon, as its GUI does.
    async fn read(&self, broker: &Broker, location: Uuid, operation: &str) -> Value {
        let descriptor = data_dir(self.home.path()).join("ipc/local-server.json");
        let descriptor: Value =
            serde_json::from_slice(&std::fs::read(descriptor).unwrap()).unwrap();
        let url = format!("{}/api/v1/rpc", descriptor["http_url"].as_str().unwrap());
        self.http
            .post(url)
            .bearer_auth(descriptor["bearer_token"].as_str().unwrap())
            .json(&json!({ "op": "read_remote_workspace", "params": {
                "connection_id": connection_identity(&broker.url, TOKEN),
                "target": { "project_id": PROJECT, "task_id": TASK, "location_id": location },
                "operation": operation,
            }}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    /// Every row of the chat database.
    fn saved(&self) -> Vec<String> {
        let database = data_dir(self.home.path()).join("local-chat.db");
        let conn = rusqlite::Connection::open(database).unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();

        let mut rows = Vec::new();
        for table in tables {
            let mut query = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let columns = query.column_count();
            let mut found = query.query([]).unwrap();
            while let Some(row) = found.next().unwrap() {
                let values: Vec<rusqlite::types::Value> =
                    (0..columns).map(|at| row.get(at).unwrap()).collect();
                rows.push(format!("{table}: {values:?}"));
            }
        }
        rows
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.home.path().join("daemon.log")).unwrap()
    }
}

/// Save a chat linked to the task, and return the installation's location.
fn seed_chat(data_dir: &Path, url: &str, owner: &str) -> Uuid {
    std::fs::create_dir_all(data_dir).unwrap();
    let store = LocalChatStore::open_installation(data_dir).unwrap();
    store
        .upsert_conversation(&ConversationRecord::new("chat", "acp", NOW))
        .unwrap();
    let said = json!({"kind": "user", "text": format!("chat of {owner}"), "timestamp": NOW});
    store
        .append_acp_transcript_entry("chat", &said, NOW)
        .unwrap();

    let backend = format!("{:x}", Sha256::digest(format!("{url}/graphql")));
    let account = format!("{:x}", Sha256::digest(format!("{backend}/{USER}")));
    let payload = json!({
        "metadata": {
            "label": "Chat", "title": "Fix it", "titleUserMessageCount": 1, "harness": "acp",
            "createdAt": NOW, "updatedAt": NOW, "messageCount": 1, "lifecycle": "idle",
            "status": "idle",
        },
        "task_id": TASK,
    });
    let record = json!({
        "remote": {"revision": 1, "payload": payload}, "desired": null, "mutation_id": "",
    });
    let document = json!({
        "version": 3, "projects": {PROJECT: {"chat:chat": record}}, "unmapped": [],
    });
    store.save_catalog_document(&account, &document).unwrap();
    store.installation_id().unwrap()
}

fn error_code(answer: &Value) -> &str {
    answer["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("expected an error, got {answer}"))
}

fn assert_from(answer: &Value, owner: &str) {
    let text = answer.to_string();
    for core in CORES {
        assert_eq!(text.contains(core), core == owner, "{owner}: {text}");
    }
}

#[tokio::test]
async fn identically_named_work_is_read_from_the_location_that_owns_it() {
    let broker = Broker::start().await;
    let here = Installation::boot(0, &broker).await;
    let there = Installation::boot(1, &broker).await;
    let before = here.saved();

    for (index, owner) in [(1, &there), (0, &here)] {
        broker.assign(CORES[index], Some(&owner.path("app-task")));
        for (operation, kind) in [("changes", "changes"), ("conversation", "conversations")] {
            let answer = here.read(&broker, owner.location, operation).await;
            let read = &answer["data"]["value"]["answer"];
            assert_eq!(read["outcome"]["kind"], kind, "{answer}\n{}", owner.log());
            assert_eq!(read["target"]["location_id"], json!(owner.location));
            assert_from(&answer, CORES[index]);
            assert!(!answer.to_string().contains("main checkout"), "{answer}");
        }

        // The other location does not own the task, whatever it has on disk.
        let other = if index == 1 { &here } else { &there };
        let refused = here.read(&broker, other.location, "changes").await;
        assert_eq!(error_code(&refused), "location_unavailable");
    }
    assert_eq!(here.saved(), before, "a remote answer was saved here");
}

#[tokio::test]
async fn an_unanswered_read_shows_nothing_and_stops_at_the_owner() {
    let broker = Broker::start().await;
    let here = Installation::boot(0, &broker).await;
    let mut there = Installation::boot(1, &broker).await;
    broker.assign(CORES[1], Some(&there.path("app-task")));

    broker.hold_tasks(true);
    let (late, ()) = tokio::join!(
        here.read(&broker, there.location, "changes"),
        expire_held_read(&broker, 1),
    );
    assert_eq!(error_code(&late), "location_timed_out");
    assert!(!late.to_string().contains(CORES[0]), "{late}");
    broker
        .until("the owner to stop the expired read", |state| {
            state.lookups_abandoned == 1
        })
        .await;

    tokio::select! {
        answer = here.read(&broker, there.location, "conversation") => panic!("{answer}"),
        () = broker.until("the owner to start", |state| state.lookups_held == 2) => {}
    }
    broker
        .until("the owner to stop the abandoned read", |state| {
            state.lookups_abandoned == 2
        })
        .await;
    broker.change(|state| assert_eq!(state.cancelled, state.pushed));
    broker.hold_tasks(false);

    // The read is given up before its own connection is open.
    broker.change(|state| state.holds_handshakes = true);
    tokio::select! {
        answer = here.read(&broker, there.location, "changes") => panic!("{answer}"),
        () = broker.until("the handshake", |state| state.handshakes_held == 1) => {}
    }
    broker
        .until("the handshake to be given up", |state| {
            state.handshakes_abandoned == 1
        })
        .await;
    broker.change(|state| {
        state.holds_handshakes = false;
        assert_eq!(state.pushed.len(), 2, "an unopened read reached the owner");
    });

    let answer = here.read(&broker, there.location, "changes").await;
    assert_from(&answer, CORES[1]);
    broker.settle(CORES[1]).await;
    broker.change(|state| {
        assert_eq!(state.pushed.len(), 3);
        assert_eq!(state.results.len(), 1, "a cancelled read was answered");
        assert_eq!(state.results[&state.pushed[2]].len(), 1);
    });

    there.daemon.kill().await.unwrap();
    broker
        .until("the core to disconnect", |state| {
            !state.offers_reads(CORES[1])
        })
        .await;
    for operation in ["changes", "conversation"] {
        let offline = here.read(&broker, there.location, operation).await;
        assert_eq!(error_code(&offline), "location_unavailable");
        assert!(!offline.to_string().contains(CORES[0]), "{offline}");
    }
}

/// Let Sacrum give up on the last read once the owner started its `lookup`th
/// held lookup.
async fn expire_held_read(broker: &Broker, lookup: usize) {
    broker
        .until("the owner to start", |state| state.lookups_held == lookup)
        .await;
    broker.change(|state| {
        let id = state.pushed.last().unwrap().clone();
        state.expired.insert(id);
    });
}

/// The owner can answer before it learns that nobody waits any more.
#[tokio::test]
async fn an_answer_racing_its_cancellation_is_not_shown() {
    let broker = Broker::start().await;
    let core = Installation::boot(0, &broker).await;
    broker.assign(CORES[0], Some(&core.path("app-task")));

    // The cancellation is under way until the owner has answered.
    broker.hold_tasks(true);
    broker.change(|state| state.withholds_cancellations = true);
    let (late, ()) = tokio::join!(
        core.read(&broker, core.location, "changes"),
        expire_held_read(&broker, 1),
    );
    assert_eq!(error_code(&late), "location_timed_out");
    broker.hold_tasks(false);
    broker
        .until("the late answer", |state| {
            state.results.contains_key(&state.pushed[0])
        })
        .await;
    let answered = broker.change(|state| {
        state.withholds_cancellations = false;
        state.cancelled[0].clone()
    });
    broker.cancel(CORES[0], &answered);

    // The cancellation and the work it stops are let go together.
    broker.hold_tasks(true);
    let (raced, ()) = tokio::join!(core.read(&broker, core.location, "changes"), async {
        expire_held_read(&broker, 2).await;
        broker.hold_tasks(false);
    });
    assert_eq!(error_code(&raced), "location_timed_out");
    broker
        .until("the cancellation", |state| state.cancelled.len() == 2)
        .await;

    let answer = core.read(&broker, core.location, "changes").await;
    assert_from(&answer, CORES[0]);
    broker.settle(CORES[0]).await;
    broker.change(|state| {
        let replies = |read: usize| state.results.get(&state.pushed[read]).map_or(0, Vec::len);
        assert_eq!(state.pushed.len(), 3);
        assert_eq!(replies(0), 1, "the late answer");
        assert!(replies(1) <= 1, "the raced read was answered twice");
        assert_eq!(replies(2), 1, "the read still wanted");
    });
}

/// The owner checks every read itself, even if Sacrum lets it through.
#[tokio::test]
async fn the_owner_refuses_what_is_not_its_own() {
    let broker = Broker::start().await;
    let core = Installation::boot(0, &broker).await;
    let worktree = core.path("app-task");
    broker.assign(CORES[0], Some(&worktree));
    let valid = broker.request(CORES[0], core.location, "changes");
    let answer = broker.ask(CORES[0], valid.clone()).await;
    assert_eq!(
        answer["outcome"]["kind"],
        "changes",
        "{answer}\n{}",
        core.log()
    );

    let foreign = json!(Uuid::from_u128(99));
    for field in ["project_id", "location_id", "daemon_id", "generation"] {
        for operation in ["changes", "conversation"] {
            let mut request = valid.clone();
            request["request_id"] = json!(Uuid::new_v4());
            request["operation"] = json!(operation);
            request[field] = foreign.clone();
            let answer = broker.ask(CORES[0], request).await;
            assert_eq!(
                answer["outcome"]["value"], "out_of_scope",
                "{field}: {answer}"
            );
        }
    }

    // Another account's chats stay hidden even for the right task.
    let mut stranger = broker.request(CORES[0], core.location, "conversation");
    stranger["user_id"] = foreign;
    let answer = broker.ask(CORES[0], stranger).await;
    assert_eq!(
        answer["outcome"],
        json!({"kind": "conversations", "value": []})
    );

    let elsewhere = core.path("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    git(&elsewhere, &["init", "-q"]);
    let refusals = [
        (CORES[1], Some(worktree.clone()), "out_of_scope"),
        (CORES[0], None, "no_worktree"),
        (CORES[0], Some(elsewhere), "no_worktree"),
        (CORES[0], Some(core.path("app/../app-task")), "no_worktree"),
        (CORES[0], Some("app-task".into()), "no_worktree"),
    ];
    for (daemon, path, reason) in refusals {
        broker.assign(daemon, path.as_deref());
        let request = broker.request(CORES[0], core.location, "changes");
        let answer = broker.ask(CORES[0], request).await;
        assert_eq!(answer["outcome"]["value"], reason, "{path:?}: {answer}");
    }

    broker.change(|state| {
        state.workspace = Workspace {
            daemon: CORES[0].into(),
            path: Some(worktree),
        }
    });
    let copy = ProjectSection {
        id: PROJECT.into(),
        path: core.path("elsewhere").to_str().unwrap().into(),
    };
    project_registry(core.home.path())
        .register("copy", &copy)
        .unwrap();
    let request = broker.request(CORES[0], core.location, "changes");
    let answer = broker.ask(CORES[0], request).await;
    assert_eq!(
        answer["outcome"]["value"], "out_of_scope",
        "ambiguous: {answer}"
    );
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Ask,
    /// Push the last read again.
    Repeat,
    Cancel(usize),
    Reconnect,
}

/// Whatever the order, the owner answers each read that is still wanted once,
/// and never one that was cancelled or whose connection is gone.
#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn only_wanted_reads_are_answered_and_only_once(tc: TestCase) {
    let actions = vec![
        Action::Ask,
        Action::Ask,
        Action::Repeat,
        Action::Cancel(0),
        Action::Cancel(1),
        Action::Reconnect,
    ];
    let steps = tc.draw(gs::integers::<usize>().min_value(3).max_value(12));
    let history: Vec<_> = (0..steps)
        .map(|_| tc.draw(gs::sampled_from(actions.clone())))
        .collect();

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(replay(history));
}

async fn replay(history: Vec<Action>) {
    let broker = Broker::start().await;
    let core = Installation::boot(0, &broker).await;
    broker.assign(CORES[0], Some(&core.path("app-task")));
    broker.hold_tasks(true);

    let mut wanted: Vec<Value> = Vec::new();
    for action in history {
        match action {
            Action::Ask => {
                let request = broker.request(CORES[0], core.location, "changes");
                broker.push(CORES[0], "workspace_read", request.clone());
                wanted.push(request);
            }
            Action::Repeat => {
                if let Some(request) = wanted.last() {
                    broker.push(CORES[0], "workspace_read", request.clone());
                }
            }
            Action::Cancel(at) if at < wanted.len() => {
                let request = wanted.remove(at);
                broker.cancel(CORES[0], request["request_id"].as_str().unwrap());
            }
            Action::Cancel(_) => {}
            Action::Reconnect => {
                wanted.clear();
                broker.reconnect(CORES[0]).await;
            }
        }
    }
    broker.settle(CORES[0]).await;
    broker.hold_tasks(false);

    let mut expected: Vec<String> = wanted
        .iter()
        .map(|request| request["request_id"].as_str().unwrap().to_owned())
        .collect();
    broker
        .until("every wanted answer", |state| {
            expected.iter().all(|id| state.results.contains_key(id))
        })
        .await;
    let last = broker.request(CORES[0], core.location, "conversation");
    expected.push(last["request_id"].as_str().unwrap().to_owned());
    broker.ask(CORES[0], last).await;
    broker.settle(CORES[0]).await;

    expected.sort();
    broker.change(|state| {
        let answered: Vec<_> = state.results.keys().cloned().collect();
        assert_eq!(answered, expected);
        assert!(state.results.values().all(|answers| answers.len() == 1));
    });
}
