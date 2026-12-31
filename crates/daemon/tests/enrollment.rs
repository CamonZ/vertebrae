#![cfg(unix)]

#[path = "support/fake_sacrum.rs"]
#[allow(dead_code, reason = "the registration unit tests inject its faults")]
mod fake_sacrum;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use vertebrae_installer::daemon_control::{DaemonEnrollment, EnrollmentCheck};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use fake_sacrum::FakeSacrum;
use vertebrae_daemon::registration::RegisteredDaemon;

const FIRST_ID: &str = "33333333-3333-3333-3333-333333333333";
const SECOND_ID: &str = "44444444-4444-4444-4444-444444444444";

fn config_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/vertebrae")
    } else {
        home.join("config/vertebrae")
    }
}

/// The daemon as an installed binary. On macOS one inside this checkout would
/// use the checkout's own enrollment and data instead of `home`.
fn installed_daemon(home: &Path) -> PathBuf {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_vtb-daemon"));
    if !cfg!(target_os = "macos") {
        return built;
    }
    let installed = home.join("installed-vtb-daemon");
    if !installed.exists() {
        std::fs::copy(built, &installed).unwrap();
    }
    installed
}

async fn enroll(home: &Path, endpoint: &str, id: &str) -> Child {
    let mut child = Command::new(installed_daemon(home))
        .args([
            "enroll",
            "--endpoint",
            endpoint,
            "--daemon-id",
            id,
            "--token-stdin",
        ])
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"test-bootstrap-token\n")
        .await
        .unwrap();
    child
}

#[tokio::test]
async fn competing_process_does_not_exchange_or_overwrite_identity() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/daemon/exchange"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({
                    "daemon_id": FIRST_ID,
                    "access_token": "test-reconnect-token",
                    "access_token_expires_at": "2099-01-01T00:00:00Z",
                    "refresh_token": "test-refresh-token",
                    "refresh_token_expires_at": "2099-01-01T00:00:00Z",
                }))
                .set_delay(Duration::from_secs(1)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let first = enroll(home.path(), &server.uri(), FIRST_ID).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // The first process holds its storage lock while the remote exchange waits.
    let second = enroll(home.path(), &server.uri(), SECOND_ID).await;
    let second = second.wait_with_output().await.unwrap();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("cannot lock enrollment"));
    let first = first.wait_with_output().await.unwrap();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let saved = std::fs::read_to_string(config_dir(home.path()).join("daemon.toml")).unwrap();
    assert!(saved.contains(FIRST_ID));
    assert!(!saved.contains(SECOND_ID));
    assert!(!saved.contains("test-bootstrap-token"));
    assert!(saved.contains("test-refresh-token"));
    for token in ["test-reconnect-token", "test-refresh-token"] {
        assert!(!String::from_utf8_lossy(&first.stdout).contains(token));
        assert!(!String::from_utf8_lossy(&first.stderr).contains(token));
    }
    server.verify().await;
}

#[tokio::test]
async fn corrupt_config_is_reported_without_secret_contents() {
    let home = tempfile::tempdir().unwrap();
    let directory = config_dir(home.path());
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("daemon.toml"),
        "access_token = \"PRIVATE-CREDENTIAL\" trailing\n",
    )
    .unwrap();
    let output = enroll(home.path(), "http://127.0.0.1:1", FIRST_ID)
        .await
        .wait_with_output()
        .await
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to parse daemon config"));
    assert!(!stderr.contains("PRIVATE-CREDENTIAL"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE-CREDENTIAL"));
}

#[tokio::test]
async fn retired_identity_blocks_account_token_fallback() {
    let home = tempfile::tempdir().unwrap();
    let directory = config_dir(home.path());
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("config.toml"),
        "[sacrum]\nurl = \"https://sacrum.example.com\"\ntoken = \"account-token\"\n",
    )
    .unwrap();
    std::fs::write(
        directory.join("daemon.toml"),
        format!(
            "endpoint = \"https://sacrum.example.com\"\ndaemon_id = \"{FIRST_ID}\"\nretired = true\n"
        ),
    )
    .unwrap();
    std::fs::write(directory.join("daemon.lock"), "").unwrap();

    let log_path = home.path().join("daemon.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let mut daemon = Command::new(installed_daemon(home.path()))
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("VTB_WORKTREE_DAEMON_DIR", home.path().join("data"))
        .stdout(std::process::Stdio::from(log.try_clone().unwrap()))
        .stderr(std::process::Stdio::from(log))
        .spawn()
        .unwrap();

    let logged = wait_for_log(
        &log_path,
        "Standalone daemon identity is retired; WorkflowHost stopped while LocalHost remains active",
    )
    .await;
    // LocalHost stays alive after WorkflowHost retirement.
    assert!(daemon.try_wait().unwrap().is_none());
    let _ = daemon.kill().await;
    let _ = daemon.wait().await;

    assert!(!logged.contains("Connecting to Phoenix WebSocket"));
    assert!(
        std::fs::read_to_string(directory.join("config.toml"))
            .unwrap()
            .contains("account-token")
    );
    assert!(directory.join("daemon.lock").exists());
}

fn write_identity(directory: &Path, endpoint: &str, token: &str, expires_at: &str) {
    std::fs::write(
        directory.join("daemon.toml"),
        format!(
            "endpoint = \"{endpoint}\"\ndaemon_id = \"{FIRST_ID}\"\naccess_token = \"{token}\"\naccess_token_expires_at = \"{expires_at}\"\nrefresh_token = \"refresh-{token}\"\nrefresh_token_expires_at = \"{expires_at}\"\n"
        ),
    )
    .unwrap();
}

async fn wait_for_log(log: &Path, needle: &str) -> String {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let text = std::fs::read_to_string(log).unwrap_or_default();
            if text.contains(needle) {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "daemon did not log {needle:?}: {}",
            std::fs::read_to_string(log).unwrap_or_default()
        )
    })
}

#[tokio::test]
async fn expired_credential_waits_for_reenrollment_instead_of_exiting() {
    let home = tempfile::tempdir().unwrap();
    let directory = config_dir(home.path());
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("config.toml"),
        "[sacrum]\nurl = \"http://127.0.0.1:1\"\n",
    )
    .unwrap();
    // Port 1 refuses connections, so any connection attempt is visible in the log.
    write_identity(
        &directory,
        "http://127.0.0.1:1",
        "EXPIRED-CREDENTIAL",
        "2020-01-01T00:00:00Z",
    );
    let log_path = home.path().join("daemon.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let mut daemon = Command::new(installed_daemon(home.path()))
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("RUST_LOG", "info")
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    let text = wait_for_log(&log_path, "Daemon re-enrollment required").await;
    assert!(text.contains(FIRST_ID));
    assert!(text.contains("--replace-existing"));
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(daemon.try_wait().unwrap().is_none(), "daemon keeps running");
    let text = std::fs::read_to_string(&log_path).unwrap();
    assert_eq!(text.matches("Daemon re-enrollment required").count(), 1);
    assert!(!text.contains("Connecting to Phoenix WebSocket"));

    // `vtb-daemon enroll --replace-existing` writes a fresh credential.
    write_identity(
        &directory,
        "http://127.0.0.1:1",
        "FRESH-CREDENTIAL",
        "2099-01-01T00:00:00Z",
    );
    wait_for_log(&log_path, "Connecting to Phoenix WebSocket").await;
    let text = std::fs::read_to_string(&log_path).unwrap();
    assert!(text.contains("Daemon re-enrolled"));
    assert!(!text.contains("EXPIRED-CREDENTIAL"));
    assert!(!text.contains("FRESH-CREDENTIAL"));

    let pid = daemon.id().unwrap().to_string();
    let status = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .unwrap();
    assert!(status.success());
    let exit = tokio::time::timeout(Duration::from_secs(10), daemon.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        exit.success(),
        "shutdown during startup retries exits cleanly"
    );
}

#[tokio::test]
async fn enroll_replace_existing_succeeds_for_active_and_retired_different_daemon_id() {
    let home = tempfile::tempdir().unwrap();
    let directory = config_dir(home.path());
    std::fs::create_dir_all(&directory).unwrap();
    let server = MockServer::start().await;

    // 1. Replace an active enrollment with a different daemon_id.
    write_identity(
        &directory,
        &server.uri(),
        "OLD-ACTIVE-TOKEN",
        "2099-01-01T00:00:00Z",
    );
    Mock::given(method("POST"))
        .and(path("/api/daemon/exchange"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "daemon_id": SECOND_ID,
            "access_token": "replaced-active-access",
            "access_token_expires_at": "2099-01-01T00:00:00Z",
            "refresh_token": "replaced-active-refresh",
            "refresh_token_expires_at": "2099-01-01T00:00:00Z",
        })))
        .expect(1)
        .mount(&server)
        .await;

    let mut child = Command::new(installed_daemon(home.path()))
        .args([
            "enroll",
            "--endpoint",
            &server.uri(),
            "--daemon-id",
            SECOND_ID,
            "--token-stdin",
            "--replace-existing",
        ])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"bootstrap-active-replace\n")
        .await
        .unwrap();
    let output = child.wait_with_output().await.unwrap();
    assert!(
        output.status.success(),
        "replacing active different daemon_id failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let saved = std::fs::read_to_string(directory.join("daemon.toml")).unwrap();
    assert!(saved.contains(SECOND_ID));
    assert!(saved.contains("replaced-active-access"));
    assert!(!saved.contains(FIRST_ID));

    // 2. Replace a retired enrollment with a different daemon_id.
    std::fs::write(
        directory.join("daemon.toml"),
        format!(
            "endpoint = \"{}\"\ndaemon_id = \"{SECOND_ID}\"\nretired = true\n",
            server.uri()
        ),
    )
    .unwrap();
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/api/daemon/exchange"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "daemon_id": FIRST_ID,
            "access_token": "replaced-retired-access",
            "access_token_expires_at": "2099-01-01T00:00:00Z",
            "refresh_token": "replaced-retired-refresh",
            "refresh_token_expires_at": "2099-01-01T00:00:00Z",
        })))
        .expect(1)
        .mount(&server)
        .await;

    let mut child = Command::new(installed_daemon(home.path()))
        .args([
            "enroll",
            "--endpoint",
            &server.uri(),
            "--daemon-id",
            FIRST_ID,
            "--token-stdin",
            "--replace-existing",
        ])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"bootstrap-retired-replace\n")
        .await
        .unwrap();
    let output = child.wait_with_output().await.unwrap();
    assert!(
        output.status.success(),
        "replacing retired different daemon_id failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let saved = std::fs::read_to_string(directory.join("daemon.toml")).unwrap();
    assert!(saved.contains(FIRST_ID));
    assert!(saved.contains("replaced-retired-access"));
    assert!(!saved.contains("retired = true"));
    server.verify().await;
}

fn sign_in(home: &Path, sacrum: &FakeSacrum, account: &str) {
    let directory = config_dir(home);
    std::fs::create_dir_all(&directory).unwrap();
    let config = format!(
        "[sacrum]\nurl = \"{}\"\ntoken = \"{account}\"\n",
        sacrum.url()
    );
    std::fs::write(directory.join("config.toml"), config).unwrap();
}

/// Run a subcommand of the installed daemon, which must print only JSON even
/// while it logs.
async fn json_command<T: serde::de::DeserializeOwned>(home: &Path, args: &[&str]) -> T {
    let output = Command::new(installed_daemon(home))
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("VTB_TOKEN")
        .env_remove("VTB_URL")
        .env("RUST_LOG", "info")
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        let stdout = String::from_utf8_lossy(&output.stdout);
        panic!("{args:?} must print only JSON ({error}): {stdout:?}")
    })
}

#[tokio::test]
async fn a_headless_machine_registers_and_returns_to_each_accounts_daemon() {
    let home = tempfile::tempdir().unwrap();
    let sacrum = FakeSacrum::start().await;
    let mut registered = Vec::new();

    for (account, replace) in [
        ("account-a", false),
        ("account-b", true),
        ("account-a", true),
    ] {
        sign_in(home.path(), &sacrum, account);
        let mut args = vec!["register", "--computer", "Test Box"];
        args.extend(replace.then_some("--replace-existing"));
        let daemon: RegisteredDaemon = json_command(home.path(), &args).await;
        assert_eq!(daemon.display_name, "Test Box");
        assert_eq!(sacrum.daemons(account).len(), 1);

        let status: DaemonEnrollment = json_command(home.path(), &["enrollment-status"]).await;
        let enrolled = DaemonEnrollment::Enrolled {
            daemon_id: daemon.daemon_id.clone(),
            endpoint: sacrum.url(),
        };
        assert_eq!(status, enrolled);
        registered.push(daemon);
    }

    assert_eq!(registered[0], registered[2]);
    assert_eq!(registered[0].location_id, registered[1].location_id);
    assert_ne!(registered[0].daemon_id, registered[1].daemon_id);

    let checked = ["registered-name", "--daemon-id", &registered[0].daemon_id];
    let verified: serde_json::Value = json_command(home.path(), &checked).await;
    assert_eq!(
        verified,
        serde_json::json!({ "result": "verified", "registered_name": "Test Box" })
    );
    sign_in(home.path(), &sacrum, "account-b");
    let check: EnrollmentCheck = json_command(home.path(), &checked).await;
    assert_eq!(check, EnrollmentCheck::OtherAccount);
}

#[tokio::test]
async fn registering_over_an_enrollment_needs_replace_existing_and_leaves_it_working() {
    let home = tempfile::tempdir().unwrap();
    let sacrum = FakeSacrum::start().await;
    sign_in(home.path(), &sacrum, "account-a");
    let register = ["register", "--computer", "Test Box"];
    let _: RegisteredDaemon = json_command(home.path(), &register).await;
    let before = sacrum.daemons("account-a");

    let output = Command::new(installed_daemon(home.path()))
        .args(register)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .output()
        .await
        .unwrap();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("already enrolled"));
    assert_eq!(sacrum.daemons("account-a"), before);
}

async fn enroll_with_token(
    home: &Path,
    sacrum: &FakeSacrum,
    (id, token): (uuid::Uuid, String),
    options: &[&str],
) -> std::process::Output {
    let mut child = Command::new(installed_daemon(home))
        .args(["enroll", "--endpoint", &sacrum.url(), "--token-stdin"])
        .args(["--daemon-id", &id.to_string()])
        .args(options)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(token.as_bytes()).await.unwrap();
    drop(stdin);
    child.wait_with_output().await.unwrap()
}

#[tokio::test]
async fn a_token_enrollment_binds_the_location_only_when_asked() {
    let home = tempfile::tempdir().unwrap();
    let sacrum = FakeSacrum::start().await;
    let account = "account-a";

    let unbound = sacrum.issue(account, "Unbound");
    let output = enroll_with_token(home.path(), &sacrum, unbound, &[]).await;
    assert!(output.status.success());
    assert_eq!(sacrum.daemons(account)[0].location, None);

    let bind = ["--replace-existing", "--bind-location"];
    let bound = sacrum.issue(account, "Bound");
    let output = enroll_with_token(home.path(), &sacrum, bound, &bind).await;
    assert!(output.status.success());
    let location = sacrum.daemons(account)[1].location.expect("bound");
    assert!(String::from_utf8_lossy(&output.stdout).contains(&location.to_string()));

    // The location has a daemon, so another one cannot take it.
    let saved = std::fs::read(config_dir(home.path()).join("daemon.toml")).unwrap();
    let rival = sacrum.issue(account, "Rival");
    let secret = rival.1.clone();
    let output = enroll_with_token(home.path(), &sacrum, rival, &bind).await;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&location.to_string()), "{stderr}");
    assert!(!stderr.contains(&secret));
    assert_eq!(sacrum.daemons(account)[2].location, None);
    assert_eq!(
        std::fs::read(config_dir(home.path()).join("daemon.toml")).unwrap(),
        saved
    );
}
