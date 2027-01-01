//! Installs a release package with the real `vtb-daemon install` into its own
//! home, and lets the real daemon prove that it runs.
//!
//! Only the service manager and the three other tools are stand-ins. The fake
//! manager starts the program that the written service definition names, and
//! refuses to load a service twice, as launchd does.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;
use vertebrae_installer::sha256_file;
use vertebrae_test_executables::fake_executable;

const TOOLS: [&str; 4] = ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"];
const MACOS: bool = cfg!(target_os = "macos");
const DATA: &str = if MACOS {
    "Library/Application Support/Vertebrae"
} else {
    ".local/share/vertebrae"
};
const DEFINITION: &str = if MACOS {
    "Library/LaunchAgents/com.vertebrae.daemon.plist"
} else {
    ".config/systemd/user/vertebrae-daemon.service"
};

/// Shared by both fake managers. `$manager` keeps their state.
const SERVICE: &str = r#"#!/bin/sh
echo "$(basename "$0") $*" >> "$manager/calls"
alive() {
  [ -s "$manager/pid" ] && kill -0 "$(cat "$manager/pid")" 2>/dev/null &&
    ! grep -qs '^State:.Z' "/proc/$(cat "$manager/pid")/status"
}
end() {
  if alive; then
    kill "$(cat "$manager/pid")"
    while alive; do sleep 0.05; done
  fi
  rm -f "$manager/pid"
}
begin() {
  if [ -e "$manager/fail-once" ]; then rm "$manager/fail-once"; echo "start refused" >&2; exit 5; fi
  "$1" >> "$manager/daemon.log" 2>&1 < /dev/null &
  echo $! > "$manager/pid"
}
[ ! -e "$manager/unavailable" ] || { echo "Failed to connect to bus" >&2; exit 1; }
"#;

const LAUNCHCTL: &str = r#"
case $1 in
  print-disabled) [ ! -e "$manager/disabled" ] || echo '"com.vertebrae.daemon" => disabled' ;;
  list)
    [ -e "$manager/loaded" ] || { echo "Could not find service" >&2; exit 113; }
    if alive; then echo "\"PID\" = $(cat "$manager/pid");"; fi
    echo "\"Label\" = \"$2\";" ;;
  bootstrap)
    [ ! -e "$manager/loaded" ] || { echo "already loaded" >&2; exit 5; }
    program=$(/usr/bin/plutil -extract ProgramArguments.0 raw -o - "$3") || exit 5
    begin "$program"
    touch "$manager/loaded" ;;
  bootout) end; rm "$manager/loaded" ;;
  *) exit 64 ;;
esac
"#;

const SYSTEMCTL: &str = r#"
unit="$HOME/.config/systemd/user/vertebrae-daemon.service"
shift
case $1 in
  show)
    [ -e "$unit" ] || { echo LoadState=not-found; exit 0; }
    echo LoadState=loaded
    if alive; then echo ActiveState=active; echo "MainPID=$(cat "$manager/pid")"
    else echo ActiveState=inactive; echo MainPID=0; fi ;;
  daemon-reload) ;;
  enable) touch "$manager/enabled" ;;
  restart) end; begin "$(sed -n 's/^ExecStart=//p' "$unit" | sed "s|%h|$HOME|")" ;;
  stop) end ;;
  *) exit 64 ;;
esac
"#;

struct Machine {
    root: TempDir,
    version: String,
}

impl Machine {
    fn new() -> Self {
        // macOS needs a place outside this checkout, whose own data the daemon
        // would use. Linux needs the file system that holds the built daemon.
        let root = if MACOS {
            tempfile::tempdir().unwrap()
        } else {
            tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
        };
        for directory in ["home", "bin", "manager"] {
            fs::create_dir(root.path().join(directory)).unwrap();
        }

        let (name, script) = if MACOS {
            ("launchctl", LAUNCHCTL)
        } else {
            ("systemctl", SYSTEMCTL)
        };
        let bin = root.path().join("bin");
        fake_executable(&bin, name, &format!("{SERVICE}{script}")).unwrap();
        fake_executable(
            &bin,
            "loginctl",
            "#!/bin/sh\n[ ! -e \"$manager/no-linger\" ] || { echo denied >&2; exit 1; }\n\
             echo \"loginctl $*\" >> \"$manager/calls\"\n",
        )
        .unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_vtb-daemon"))
            .arg("--version")
            .output()
            .unwrap();
        let version = String::from_utf8(output.stdout).unwrap();
        let version = version.trim().strip_prefix("vtb-daemon ").unwrap().into();
        Self { root, version }
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn manager(&self, file: &str) -> PathBuf {
        self.root.path().join("manager").join(file)
    }

    fn tool(&self, name: &str) -> PathBuf {
        self.home().join(".local/bin").join(name)
    }

    /// An unpacked package whose tools other than the daemon carry `mark`.
    fn package(&self, mark: &str) -> PathBuf {
        let package = self.root.path().join(mark);
        fs::create_dir(&package).unwrap();
        for name in TOOLS {
            let path = package.join(name);
            if name != "vtb-daemon" {
                let script = format!("#!/bin/sh\n# {mark}\necho '{name} {}'\n", self.version);
                write_executable(&path, &script);
            } else if MACOS {
                fs::copy(env!("CARGO_BIN_EXE_vtb-daemon"), path).unwrap();
            } else {
                // Running a file that this process wrote can fail with ETXTBSY.
                fs::hard_link(env!("CARGO_BIN_EXE_vtb-daemon"), path).unwrap();
            }
        }
        package
    }

    fn command(&self, program: &Path) -> Command {
        let path = std::env::join_paths(
            std::iter::once(self.root.path().join("bin"))
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut command = Command::new(program);
        for name in [
            "VTB_WORKTREE_ROOT",
            "VTB_WORKTREE_DAEMON_DIR",
            "VTB_URL",
            "VTB_TOKEN",
            "XDG_CONFIG_HOME",
        ] {
            command.env_remove(name);
        }
        command
            .env("HOME", self.home())
            .env("PATH", path)
            .env("manager", self.root.path().join("manager"))
            .current_dir(self.root.path())
            .stdin(Stdio::null());
        command
    }

    fn install(&self, package: &Path) -> Output {
        self.command(&package.join("vtb-daemon"))
            .arg("install")
            .output()
            .unwrap()
    }

    fn assert_installs(&self, package: &Path) -> String {
        let output = self.install(package);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    fn assert_refuses(&self, package: &Path, reason: &str) {
        let output = self.install(package);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success());
        assert!(stderr.contains(reason), "{stderr}");
    }

    fn pid(&self) -> Option<String> {
        fs::read_to_string(self.manager("pid")).ok()
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.manager("calls")).unwrap_or_default()
    }

    /// Digests of every file below the home, except what a running daemon writes.
    fn files(&self) -> BTreeMap<PathBuf, String> {
        let mut files = BTreeMap::new();
        for directory in [".local/bin", ".config", "Library/LaunchAgents"] {
            collect(&self.home().join(directory), &mut files);
        }
        collect(&self.home().join(DATA).join("bin"), &mut files);
        files
    }

    /// Ask the daemon a question in the way `vtb` does.
    async fn ask_daemon(&self) -> Value {
        let descriptor = self.home().join(DATA).join("ipc/local-server.json");
        let daemon: Value = serde_json::from_slice(&fs::read(descriptor).unwrap()).unwrap();
        assert_eq!(daemon["pid"].to_string(), self.pid().unwrap().trim());

        reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!(
                "{}/api/v1/rpc",
                daemon["http_url"].as_str().unwrap()
            ))
            .bearer_auth(daemon["bearer_token"].as_str().unwrap())
            .json(&json!({ "op": "compare_revisions", "params": { "projects": [] } }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

/// Write an executable from another process, so no process that a parallel test
/// starts inherits the open file, which would fail its launch with ETXTBSY.
fn write_executable(path: &Path, script: &str) {
    let status = Command::new("/bin/sh")
        .args(["-c", "printf %s \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .arg(script)
        .status()
        .unwrap();
    assert!(status.success());
}

impl Drop for Machine {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            signal("-9", &pid);
        }
    }
}

fn collect(path: &Path, files: &mut BTreeMap<PathBuf, String>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            collect(&entry.unwrap().path(), files);
        }
    } else if path.exists() {
        files.insert(path.to_path_buf(), sha256_file(path).unwrap());
    }
}

/// Whether the process runs. An ended one stays a zombie in a container whose
/// first process does not reap it.
fn is_alive(pid: &str) -> bool {
    let zombie = fs::read_to_string(format!("/proc/{}/status", pid.trim()))
        .is_ok_and(|status| status.contains("State:\tZ"));
    !zombie && signal("-0", pid)
}

fn signal(signal: &str, pid: &str) -> bool {
    Command::new("/bin/sh")
        .args([
            "-c",
            "kill \"$1\" \"$2\" 2>/dev/null",
            "sh",
            signal,
            pid.trim(),
        ])
        .status()
        .unwrap()
        .success()
}

#[tokio::test]
async fn installing_again_replaces_the_tools_and_keeps_one_service_and_all_settings() {
    let machine = Machine::new();

    let first = machine.package("first");
    machine.assert_installs(&first);
    for name in TOOLS {
        let staged = machine.home().join(DATA).join("bin").join(name);
        assert_eq!(fs::read_link(machine.tool(name)).unwrap(), staged);
        assert_eq!(
            sha256_file(&staged).unwrap(),
            sha256_file(&first.join(name)).unwrap()
        );
    }
    assert_eq!(machine.ask_daemon().await["status"], "ok");

    let chats = rusqlite::Connection::open(machine.home().join(DATA).join("local-chat.db"));
    let chats = chats.unwrap();
    chats
        .execute_batch("CREATE TABLE kept (value); INSERT INTO kept VALUES ('chat');")
        .unwrap();

    // What a user may have changed since, including in the service itself.
    let config = machine.home().join(".config/vertebrae/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "# mine\n").unwrap();
    let definition = machine.home().join(DEFINITION);
    let customized = fs::read_to_string(&definition)
        .unwrap()
        .replace(
            "<key>RunAtLoad</key>",
            "<key>EnvironmentVariables</key><dict><key>MINE</key><string>1</string></dict><key>RunAtLoad</key>",
        )
        .replace("Restart=on-failure", "Environment=MINE=1\nRestart=on-failure");
    assert!(customized.contains("MINE"));
    fs::write(&definition, customized).unwrap();

    let old = machine.pid().unwrap();
    let second = machine.package("second");
    machine.assert_installs(&second);

    assert_eq!(
        sha256_file(&machine.tool("vtb")).unwrap(),
        sha256_file(&second.join("vtb")).unwrap()
    );
    assert!(!is_alive(&old));
    assert!(is_alive(&machine.pid().unwrap()));
    assert_eq!(machine.ask_daemon().await["status"], "ok");

    assert_eq!(fs::read_to_string(config).unwrap(), "# mine\n");
    assert!(fs::read_to_string(definition).unwrap().contains("MINE"));
    let kept: String = chats
        .query_row("SELECT value FROM kept", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, "chat");
}

#[test]
fn a_package_with_an_unusable_tool_changes_nothing() {
    for installed in [false, true] {
        let machine = Machine::new();
        if installed {
            machine.assert_installs(&machine.package("installed"));
        }
        let (files, pid) = (machine.files(), machine.pid());
        let calls = machine.calls();

        // The daemon runs the installation, so a foreign one cannot even start.
        let package = machine.package("package");
        for tool in ["vtb", "vtb-gate", "vtb-scorer"] {
            let path = package.join(tool);
            let usable = fs::read_to_string(&path).unwrap();

            fs::remove_file(&path).unwrap();
            let unusable = format!("{tool} does not run on this computer");
            machine.assert_refuses(&package, &unusable);

            // How a shell ends for a file of another platform.
            write_executable(&path, "#!/bin/sh\nexit 126\n");
            machine.assert_refuses(&package, &unusable);

            write_executable(&path, &format!("#!/bin/sh\necho '{tool} 9.9.9'\n"));
            machine.assert_refuses(&package, &format!("{tool} reports '{tool} 9.9.9'"));

            write_executable(&path, &usable);
        }

        assert_eq!(machine.files(), files);
        assert_eq!(machine.pid(), pid);
        assert_eq!(machine.calls(), calls, "the service manager was used");
        assert_eq!(machine.home().join(DATA).exists(), installed);
    }
}

#[test]
fn a_service_that_cannot_be_managed_changes_nothing() {
    let machine = Machine::new();
    let package = machine.package("package");

    fs::write(machine.manager("unavailable"), "").unwrap();
    machine.assert_refuses(&package, "Failed to connect to bus");
    fs::remove_file(machine.manager("unavailable")).unwrap();

    if MACOS {
        fs::write(machine.manager("disabled"), "").unwrap();
        machine.assert_refuses(&package, "the daemon service is disabled");
        fs::remove_file(machine.manager("disabled")).unwrap();
    }

    let output = machine
        .command(&package.join("vtb-daemon"))
        .args(["--data-dir", "elsewhere", "install"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!machine.home().join(DATA).exists());

    // A daemon that someone started by hand would keep the service from starting.
    let mut daemon = machine
        .command(&package.join("vtb-daemon"))
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !machine
        .home()
        .join(DATA)
        .join("ipc/local-server.json")
        .exists()
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    machine.assert_refuses(&package, "runs outside the service");
    assert!(daemon.try_wait().unwrap().is_none());
    daemon.kill().unwrap();
    daemon.wait().unwrap();

    assert!(!machine.home().join(".local/bin").exists());
    assert!(!machine.home().join(DEFINITION).exists());
}

#[tokio::test]
async fn a_failed_start_restores_all_previous_tools_and_their_daemon() {
    let machine = Machine::new();
    machine.assert_installs(&machine.package("good"));
    let tools = || {
        let mut files = machine.files();
        files.remove(&machine.home().join(DEFINITION));
        files
    };
    let good = tools();

    fs::write(machine.manager("fail-once"), "").unwrap();
    machine.assert_refuses(&machine.package("bad"), "start refused");

    assert_eq!(tools(), good);
    assert_eq!(machine.ask_daemon().await["status"], "ok");
}

#[test]
fn a_failed_first_start_is_finished_by_installing_again() {
    let machine = Machine::new();
    let package = machine.package("package");

    fs::write(machine.manager("fail-once"), "").unwrap();
    machine.assert_refuses(&package, "start refused");

    fs::write(machine.manager("no-linger"), "").unwrap();
    let warnings = machine.assert_installs(&package);
    assert_eq!(warnings.contains("stops when you log out"), !MACOS);
    assert!(is_alive(&machine.pid().unwrap()));
}
