//! Installs a release package with the real `vtb-daemon install` into its own
//! home, and lets the real daemon prove that it runs.
//!
//! `support/machine.rs` stands in for everything else.
#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "support/machine.rs"]
mod machine;

use std::fs;
use std::process::Stdio;
use std::time::{Duration, Instant};

use machine::{DATA, DEFINITION, MACOS, Machine, TOOLS, is_alive, write_executable};
use vertebrae_installer::sha256_file;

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
