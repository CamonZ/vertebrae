//! Runs real daemons from two checkouts and a regular install that share one
//! home, and checks each client reaches only its own daemon.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vertebrae_installer::daemon_control::{self, LocalServerConnection};
use vertebrae_installer::daemon_probe::{probe_daemon, resolve_socket_path};

const LIMIT: Duration = Duration::from_secs(30);
const ACTION: &str = "VTB_TEST_CLIENT_ACTION";
const OUTPUT: &str = "client: ";
const OVERRIDE: &str = "VTB_WORKTREE_DAEMON_DIR";

/// Not a test of its own. The tests copy this executable next to a daemon and
/// run it as that daemon's client, through the calls the GUI makes.
#[test]
#[ignore = "started by the other tests"]
fn client_process() {
    let outcome = match std::env::var(ACTION).as_deref() {
        Ok("start") => daemon_control::ensure_daemon_running(
            &checkout_script(),
            "aarch64-apple-darwin",
            &std::sync::Mutex::new(()),
        )
        .map(|()| Value::Null),
        Ok("connect") => daemon_control::read_local_server_connection()
            .map(|connection| serde_json::to_value(connection).unwrap()),
        Ok("app-data") => vertebrae_installer::data_dir()
            .map(|directory| json!(directory))
            .map_err(|error| error.to_string()),
        _ => return,
    };
    println!("\n{OUTPUT}{}", json!(outcome));
}

fn checkout_script() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .nth(3)
        .unwrap()
        .join("scripts/worktree-daemon.py")
}

/// A directory holding a daemon and its client, sharing `home`.
struct Instance {
    home: PathBuf,
    client: PathBuf,
    cwd: PathBuf,
    override_directory: Option<&'static str>,
}

impl Instance {
    fn new(home: &Path, binaries: &Path) -> Self {
        std::fs::create_dir_all(binaries).unwrap();
        std::fs::create_dir_all(home).unwrap();
        std::fs::copy(
            env!("CARGO_BIN_EXE_vtb-daemon"),
            binaries.join("vtb-daemon"),
        )
        .unwrap();
        let client = binaries.join("client");
        std::fs::copy(std::env::current_exe().unwrap(), &client).unwrap();
        Self {
            home: home.to_path_buf(),
            client,
            cwd: home.to_path_buf(),
            override_directory: None,
        }
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        for name in ["VTB_WORKTREE_ROOT", "VTB_URL", "VTB_TOKEN", OVERRIDE] {
            command.env_remove(name);
        }
        command.env("HOME", &self.home).current_dir(&self.cwd);
        if let Some(directory) = self.override_directory {
            command.env(OVERRIDE, directory);
        }
        command
    }

    fn client(&self, action: &str) -> Result<Value, String> {
        let output = self
            .command(&self.client)
            .args(["client_process", "--exact", "--ignored", "--nocapture"])
            .env(ACTION, action)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout
            .lines()
            .find_map(|line| line.strip_prefix(OUTPUT))
            .unwrap_or_else(|| panic!("no client output: {output:?}"));
        serde_json::from_str::<Result<Value, String>>(line).unwrap()
    }

    /// The enrollment state the daemon binary beside this client reports.
    fn enrollment(&self) -> String {
        let output = self
            .command(&self.client.with_file_name("vtb-daemon"))
            .arg("enrollment-status")
            .output()
            .unwrap();
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        status["state"].as_str().unwrap().to_owned()
    }

    /// The daemon this instance's client finds, once it is listening.
    fn connection(&self) -> LocalServerConnection {
        let deadline = Instant::now() + LIMIT;
        loop {
            match self.client("connect") {
                Ok(connection) => return serde_json::from_value(connection).unwrap(),
                Err(error) if Instant::now() > deadline => panic!("{error}"),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }

    async fn rpc(&self, request: Value) -> Value {
        let connection = self.connection();
        let response: Value = reqwest::Client::new()
            .post(format!("{}/api/v1/rpc", connection.http_url))
            .bearer_auth(connection.bearer_token)
            .json(&request)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(response["status"], "ok", "{response}");
        response
    }

    async fn save_chat(&self, id: &str) {
        self.rpc(json!({
            "op": "save_local_chat_session_index",
            "params": { "input": { "sessions": [{
                "id": id,
                "label": id,
                "harness": "acp",
                "titleUserMessageCount": 0,
                "messageCount": 1,
                "createdAt": "2026-12-26T12:00:00Z",
                "updatedAt": "2026-12-26T12:00:00Z",
                "projectPath": "/tmp/project",
                "providerResumeId": "resume-1",
                "status": "open",
                "lifecycle": "idle",
            }]}},
        }))
        .await;
    }

    /// Which of the `known` chats this instance's daemon returns.
    async fn chats<'a>(&self, known: &[&'a str]) -> Vec<&'a str> {
        let index = self
            .rpc(json!({ "op": "load_local_chat_session_index" }))
            .await
            .to_string();
        known
            .iter()
            .copied()
            .filter(|id| index.contains(&format!("\"{id}\"")))
            .collect()
    }
}

/// A checkout with the parts the launch path needs.
struct Checkout {
    root: PathBuf,
    instance: Instance,
}

impl Checkout {
    fn new(root: PathBuf, home: &Path) -> Self {
        let scripts = root.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(root.join(".git"), "gitdir: elsewhere\n").unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/worktree-daemon.py"),
            scripts.join("worktree-daemon.py"),
        )
        .unwrap();
        let root = root.canonicalize().unwrap();
        let instance = Instance::new(home, &root.join("target/debug"));
        Self { root, instance }
    }

    fn data(&self) -> PathBuf {
        match self.instance.override_directory {
            Some(directory) => self.instance.cwd.join(directory),
            None => self.root.join("test-output/macos-gui-home/daemon"),
        }
    }

    fn start(&self) {
        self.instance.client("start").unwrap();
    }

    fn stop(&self) -> std::process::Output {
        self.instance
            .command(Path::new("python3"))
            .arg(self.root.join("scripts/worktree-daemon.py"))
            .arg(self.data())
            .arg("stop")
            .output()
            .unwrap()
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Installed {
    instance: Instance,
    data: PathBuf,
    daemon: Child,
}

impl Installed {
    /// Starts the binary directly, as launchd does. Going through launchd
    /// itself would replace the developer's own daemon.
    fn start(home: &Path) -> Self {
        let data = home.join("Library/Application Support/Vertebrae");
        let instance = Instance::new(home, &data.join("bin"));
        let daemon = instance
            .command(&data.join("bin/vtb-daemon"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            instance,
            data,
            daemon,
        }
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// Checks the daemon a client reached keeps its files in `data`, and returns
/// its socket.
fn assert_rooted_in(data: &Path, connection: &LocalServerConnection) -> PathBuf {
    for file in ["local-chat.db", "vtb-daemon.lock", "ipc/local-server.json"] {
        assert!(data.join(file).is_file(), "{file} not in {data:?}");
    }
    let socket = resolve_socket_path(data);
    probe_daemon(&socket, connection.pid, Duration::from_secs(5)).unwrap();
    socket
}

fn executable_of(pid: u32) -> PathBuf {
    let output = Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .unwrap();
    PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
        .canonicalize()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn checkouts_and_the_installed_app_keep_separate_daemons() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let home = base.join("home");
    // Retired, so the installed daemon holds an identity but stays offline.
    // Create the data directory first: on a case-insensitive volume the config
    // directory is the same one, and the first name sticks.
    let config = home.join("Library/Application Support/vertebrae");
    std::fs::create_dir_all(config.with_file_name("Vertebrae")).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("daemon.toml"),
        "endpoint = \"https://sacrum.invalid\"\ndaemon_id = \"33333333-3333-3333-3333-333333333333\"\nretired = true\n",
    )
    .unwrap();
    let installed = Installed::start(&home);
    let regular = installed.instance.connection();

    let a = Checkout::new(base.join("checkout A"), &home);
    // Too long for a socket path, so this one uses the short fallback.
    let b = Checkout::new(base.join("checkout B ".repeat(8).trim_end()), &home);

    // The installed daemon is running, and must not answer for a checkout.
    for checkout in [&a, &b] {
        let error = checkout.instance.client("connect").unwrap_err();
        let expected = checkout.data().join("ipc/local-server.json");
        assert!(error.contains(expected.to_str().unwrap()), "{error}");
    }

    a.start();
    b.start();
    let (in_a, in_b) = (a.instance.connection(), b.instance.connection());

    let sockets = [
        assert_rooted_in(&installed.data, &regular),
        assert_rooted_in(&a.data(), &in_a),
        assert_rooted_in(&b.data(), &in_b),
    ];
    assert_ne!(sockets[0], sockets[1]);
    assert_ne!(sockets[0], sockets[2]);
    assert_ne!(sockets[1], sockets[2]);
    assert!(sockets[2].starts_with("/tmp"), "{sockets:?}");

    assert_eq!(regular.pid, installed.daemon.id());
    assert_eq!(
        executable_of(regular.pid),
        installed.data.join("bin/vtb-daemon")
    );
    assert_eq!(executable_of(in_a.pid), a.data().join("vtb-daemon-dev"));
    assert_eq!(executable_of(in_b.pid), b.data().join("vtb-daemon-dev"));

    for checkout in [&a, &b] {
        assert_eq!(
            checkout.instance.client("app-data").unwrap(),
            json!(
                checkout
                    .root
                    .join("test-output/macos-gui-home/Library/Application Support/Vertebrae")
            )
        );
    }

    assert_eq!(installed.instance.enrollment(), "retired");
    assert_eq!(a.instance.enrollment(), "not_enrolled");
    assert_eq!(b.instance.enrollment(), "not_enrolled");

    let instances = [&installed.instance, &a.instance, &b.instance];
    let chats = ["chat-regular", "chat-a", "chat-b"];
    for (instance, chat) in instances.into_iter().zip(chats) {
        instance.save_chat(chat).await;
    }
    for (instance, chat) in instances.into_iter().zip(chats) {
        assert_eq!(instance.chats(&chats).await, [chat]);
    }

    // Restart A. Its data survives, and the others never notice.
    let stopped = a.stop();
    assert!(stopped.status.success(), "{stopped:?}");
    if let Ok(stale) = a.instance.client("connect") {
        assert_eq!(stale["pid"], in_a.pid, "reached another daemon");
    }
    a.start();
    let deadline = Instant::now() + LIMIT;
    while a.instance.connection().pid == in_a.pid {
        assert!(Instant::now() < deadline, "A did not restart");
        std::thread::sleep(Duration::from_millis(100));
    }
    for (instance, chat) in instances.into_iter().zip(chats) {
        assert_eq!(instance.chats(&chats).await, [chat]);
    }
    assert_eq!(installed.instance.connection().pid, regular.pid);
    assert_eq!(b.instance.connection().pid, in_b.pid);

    let stopped = b.stop();
    assert!(stopped.status.success(), "{stopped:?}");
    // The daemon removes its socket, leaving the short directory empty.
    std::fs::remove_dir(sockets[2].parent().unwrap()).unwrap();
}

/// A relative override names one directory for the client and the daemon, and
/// a daemon staged outside its checkout still avoids the installed app's data.
#[test]
fn an_explicit_directory_replaces_the_checkout_default() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let home = base.join("home");
    let mut checkout = Checkout::new(base.join("checkout"), &home);
    checkout.instance.cwd = base.clone();
    checkout.instance.override_directory = Some("custom data");

    checkout.start();
    let connection = checkout.instance.connection();

    assert_eq!(checkout.data(), base.join("custom data"));
    assert_rooted_in(&checkout.data(), &connection);
    assert_eq!(
        executable_of(connection.pid),
        checkout.data().join("vtb-daemon-dev")
    );
    assert!(
        !checkout
            .root
            .join("test-output/macos-gui-home/daemon")
            .exists()
    );
    assert!(
        !home
            .join("Library/Application Support/Vertebrae/local-chat.db")
            .exists()
    );
}
