//! `vtb upgrade` as its own process, without a project or Sacrum, beside a
//! daemon whose answers are written here.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// A daemon that installs whatever it is asked to, one step per question.
#[derive(Clone)]
struct Daemon {
    status: Arc<Mutex<Value>>,
    /// What the next questions find, the last one first.
    later: Arc<Mutex<Vec<Value>>>,
    asked: Arc<Mutex<Vec<Value>>>,
}

fn status(progress: Value) -> Value {
    json!({
        "version": "0.3.0", "build": "aaaaaaa", "disabled": null, "check_error": null,
        "available": { "version": "0.4.0", "build": "bbbbbbb", "download_bytes": 90_000_000 },
        "progress": progress,
    })
}

fn updated() -> Value {
    json!({
        "version": "0.4.0", "build": "bbbbbbb", "disabled": null, "check_error": null,
        "available": null, "progress": { "state": "installed", "version": "0.4.0" },
    })
}

impl Daemon {
    fn new(now: Value, mut later: Vec<Value>) -> Self {
        later.reverse();
        Self {
            status: Arc::new(Mutex::new(now)),
            later: Arc::new(Mutex::new(later)),
            asked: Arc::default(),
        }
    }

    /// Answer under a new address and token, like a daemon that just started.
    async fn start(&self, data: &Path, token: &str) -> MockServer {
        let server = MockServer::start().await;
        let daemon = self.clone();
        let bearer = format!("Bearer {token}");
        Mock::given(move |request: &Request| request.headers["authorization"] == bearer.as_str())
            .respond_with(move |request: &Request| daemon.answer(request))
            .mount(&server)
            .await;

        let descriptor = json!({
            "protocol_version": 1, "host": "127.0.0.1", "port": server.address().port(),
            "http_url": server.uri(), "ws_url": "", "boot_epoch": 1, "pid": 1,
            "bearer_token": token,
        });
        std::fs::create_dir_all(data.join("ipc")).unwrap();
        std::fs::write(data.join("ipc/local-server.json"), descriptor.to_string()).unwrap();
        server
    }

    fn answer(&self, request: &Request) -> ResponseTemplate {
        let question: Value = request.body_json().unwrap();
        self.asked.lock().unwrap().push(question.clone());
        let mut status = self.status.lock().unwrap();

        let busy = ["downloading", "waiting", "installing"]
            .contains(&status["progress"]["state"].as_str().unwrap());
        if question["op"] == "install_update" && busy {
            return ResponseTemplate::new(200).set_body_json(json!({
                "status": "error",
                "error": { "kind": "other", "message": "Another update is not finished yet" },
            }));
        }
        if question["op"] != "check_for_update"
            && let Some(next) = self.later.lock().unwrap().pop()
        {
            *status = next;
        }
        ResponseTemplate::new(200).set_body_json(json!({
            "status": "ok", "data": { "value": status.clone() },
        }))
    }

    fn installs(&self) -> Vec<Value> {
        let asked = self.asked.lock().unwrap();
        let installs = asked.iter().filter(|each| each["op"] == "install_update");
        installs.map(|each| each["params"].clone()).collect()
    }
}

fn vtb(data: &Path, args: &[&str]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_vtb"));
    command
        .arg("upgrade")
        .args(args)
        .current_dir(data)
        .env("HOME", data)
        .env("VTB_WORKTREE_DAEMON_DIR", data)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for setting in ["XDG_CONFIG_HOME", "VTB_URL", "VTB_TOKEN", "VTB_PROJECT_ID"] {
        command.env_remove(setting);
    }
    command
}

async fn run(data: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let output = vtb(data, args).output().await.unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.code(),
        text(output.stdout),
        text(output.stderr),
    )
}

#[tokio::test]
async fn an_update_is_checked_and_installed_through_a_daemon_restart() {
    let data = tempfile::tempdir().unwrap();
    let waiting = json!({ "state": "waiting", "version": "0.4.0", "reason": "chat" });
    let installing = json!({ "state": "installing", "version": "0.4.0" });
    let daemon = Daemon::new(
        status(json!({ "state": "none" })),
        vec![status(waiting.clone()), status(waiting), status(installing)],
    );
    let old = daemon.start(data.path(), "old").await;

    let (code, said, _) = run(data.path(), &["check"]).await;
    assert_eq!(code, Some(0));
    assert!(
        said.contains("0.4.0 (bbbbbbb) is available, 90 MB"),
        "{said}"
    );
    assert!(daemon.installs().is_empty());

    let mut install = vtb(data.path(), &["install", "--json"]).spawn().unwrap();
    let mut progress = BufReader::new(install.stderr.take().unwrap()).lines();
    let mut next = async || {
        let line = tokio::time::timeout(Duration::from_secs(30), progress.next_line());
        line.await.unwrap().unwrap().unwrap()
    };
    assert!(next().await.contains("once running chats end"));
    assert_eq!(next().await, "Installing 0.4.0");

    drop(old);
    std::fs::remove_file(data.path().join("ipc/local-server.json")).unwrap();
    assert_eq!(next().await, "Waiting for the daemon to restart");
    *daemon.status.lock().unwrap() = updated();
    let _new = daemon.start(data.path(), "new").await;

    let output = install.wait_with_output().await.unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        updated()
    );
    assert_eq!(
        daemon.installs(),
        [json!({ "version": "0.4.0", "build": "bbbbbbb" })]
    );
}

#[tokio::test]
async fn an_update_that_the_app_started_is_followed_and_not_installed_twice() {
    let data = tempfile::tempdir().unwrap();
    let downloading = json!({
        "state": "downloading", "version": "0.4.0", "received_bytes": 1, "total_bytes": 2,
    });
    let daemon = Daemon::new(status(downloading), vec![updated()]);
    let _server = daemon.start(data.path(), "token").await;

    let (code, said, _) = run(data.path(), &["install"]).await;
    assert_eq!(code, Some(0));
    assert!(
        said.starts_with("Vertebrae 0.4.0 (bbbbbbb) is installed."),
        "{said}"
    );
    assert!(daemon.installs().is_empty());
}

#[tokio::test]
async fn an_update_that_did_not_succeed_fails_the_command() {
    for (state, said) in [
        ("failed", "nothing was installed: no space"),
        ("rolled_back", "the previous release was restored: no space"),
        ("held", "did not prove to work: no space"),
    ] {
        let data = tempfile::tempdir().unwrap();
        let end = json!({ "state": state, "version": "0.4.0", "reason": "no space" });
        let daemon = Daemon::new(
            status(json!({ "state": "none" })),
            vec![
                status(json!({ "state": "installing", "version": "0.4.0" })),
                status(end),
            ],
        );
        let _server = daemon.start(data.path(), "token").await;

        let (code, text, _) = run(data.path(), &["install"]).await;
        assert_eq!(code, Some(1), "{text}");
        assert!(text.contains(said), "{text}");

        // Looking at it is no failure.
        let (code, text, _) = run(data.path(), &["status"]).await;
        assert_eq!(code, Some(0), "{text}");
        assert!(text.contains(said), "{text}");
    }
}

#[tokio::test]
async fn nothing_is_installed_without_a_daemon_or_a_newer_release() {
    let data = tempfile::tempdir().unwrap();
    let (code, _, error) = run(data.path(), &["install"]).await;
    assert_eq!(code, Some(1));
    assert!(
        error.contains("daemon on this machine did not answer"),
        "{error}"
    );

    let daemon = Daemon::new(updated(), vec![]);
    let _server = daemon.start(data.path(), "token").await;
    let (code, said, _) = run(data.path(), &["install"]).await;
    assert_eq!(code, Some(0));
    assert!(said.contains("No newer release is known"), "{said}");

    let mut disabled = updated();
    disabled["disabled"] = json!("This daemon is not a release");
    *daemon.status.lock().unwrap() = disabled;
    let (code, said, _) = run(data.path(), &["install"]).await;
    assert_eq!(code, Some(1));
    assert!(
        said.contains("cannot update itself. This daemon is not a release"),
        "{said}"
    );
    assert!(daemon.installs().is_empty());
}
