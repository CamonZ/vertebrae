//! What the app does to the installed daemon when it starts, with real daemons
//! that run as the service.
#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "support/machine.rs"]
mod machine;

use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use machine::{DEFINITION, Machine, TOOLS, is_alive, signal, write_executable};
use vertebrae_installer::daemon_control::{
    daemon_is_running, ensure_daemon_running, install_daemon_binary, install_daemon_service,
    other_running_release, refresh_managed_components,
};
use vertebrae_installer::{BinaryRelease, DaemonRelease, inspect_daemon_binary};

/// The environment belongs to one test at a time.
static ENVIRONMENT: Mutex<()> = Mutex::new(());

/// A machine on which a daemon runs, and the tools bundled with another app.
struct Lab {
    machine: Machine,
    bundled: PathBuf,
    _environment: MutexGuard<'static, ()>,
}

impl Lab {
    fn new() -> Self {
        let environment = ENVIRONMENT.lock().unwrap_or_else(PoisonError::into_inner);
        let machine = Machine::new();
        // SAFETY: nothing else in this process uses the environment meanwhile.
        unsafe {
            env::set_var("PATH", machine.search_path());
            env::set_var("HOME", machine.home());
            env::set_var("manager", machine.root.path().join("manager"));
        }
        machine.assert_installs(&machine.package("installed"));

        let bundled = machine.package("bundled");
        let real = machine.root.path().join("installed/vtb-daemon");
        std::fs::remove_file(bundled.join("vtb-daemon")).unwrap();
        let daemon = format!("#!/bin/sh\nexec '{}' \"$@\"\n", real.display());
        write_executable(&bundled.join("vtb-daemon"), &daemon);
        Self {
            machine,
            bundled,
            _environment: environment,
        }
    }

    fn pid(&self) -> String {
        self.machine.pid().unwrap()
    }

    /// How often the service manager was told to start or stop the daemon.
    fn changes(&self) -> usize {
        let calls = self.machine.calls();
        let changes = ["bootstrap", "bootout", "kickstart", "start", "stop"];
        calls
            .split_whitespace()
            .filter(|word| changes.contains(word))
            .count()
    }

    fn release(&self) -> DaemonRelease {
        let daemon = self.machine.tool("vtb-daemon");
        let BinaryRelease::Known(release) = inspect_daemon_binary(&daemon).unwrap() else {
            panic!("the installed daemon has no release");
        };
        release
    }

    fn refresh(&self) -> bool {
        let sources = TOOLS.map(|tool| (tool, self.bundled.join(tool)));
        let components = sources
            .each_ref()
            .map(|(tool, path)| (*tool, path.as_path()));
        refresh_managed_components(&components).unwrap()
    }
}

fn ensure() -> Result<(), String> {
    ensure_daemon_running(Path::new("no-script"), "no-target", &Mutex::new(()))
}

#[test]
fn a_daemon_that_answers_late_keeps_running() {
    let lab = Lab::new();
    let (daemon, changes) = (lab.pid(), lab.changes());

    assert!(signal("-STOP", &daemon));
    std::thread::scope(|scope| {
        let ensured = scope.spawn(ensure);
        // Longer than one readiness check may take.
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!ensured.is_finished());
        assert!(signal("-CONT", &daemon));
        ensured.join().unwrap().unwrap();
    });

    assert_eq!(lab.pid(), daemon);
    assert!(is_alive(&daemon));
    assert_eq!(lab.changes(), changes);
}

#[test]
fn only_a_stopped_daemon_is_replaced_and_started() {
    let lab = Lab::new();
    let (daemon, changes, files) = (lab.pid(), lab.changes(), lab.machine.files());

    assert!(!lab.refresh());
    ensure().unwrap();
    assert_eq!(lab.pid(), daemon);
    assert!(is_alive(&daemon));
    assert_eq!(lab.changes(), changes);
    assert_eq!(lab.machine.files(), files);

    assert!(signal("-9", &daemon));
    // Linux shows a killed process as ended while its threads still hold the lock.
    while daemon_is_running().unwrap() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(lab.refresh());
    assert_ne!(lab.machine.files(), files);
    ensure().unwrap();
    ensure().unwrap();
    assert_ne!(lab.pid(), daemon);
    assert!(is_alive(&lab.pid()));
    assert_eq!(lab.changes(), changes + 1);
}

#[test]
fn setup_adds_what_is_missing_beside_a_running_daemon() {
    let lab = Lab::new();
    let (daemon, changes, files) = (lab.pid(), lab.changes(), lab.machine.files());
    let link = lab.machine.tool("vtb-daemon");
    let staged = std::fs::read_link(&link).unwrap();
    let definition = lab.machine.home().join(DEFINITION);
    let install = || {
        let binary = install_daemon_binary(&lab.bundled.join("vtb-daemon")).unwrap();
        install_daemon_service(&binary).unwrap();
    };

    std::fs::remove_file(&link).unwrap();
    std::fs::remove_file(&definition).unwrap();
    install();
    assert_eq!(lab.machine.files(), files);

    std::fs::remove_file(&staged).unwrap();
    install();
    assert!(staged.exists());
    assert_ne!(lab.machine.files(), files);

    assert_eq!(lab.pid(), daemon);
    assert!(is_alive(&daemon));
    assert_eq!(lab.changes(), changes);
}

#[test]
fn a_running_daemon_of_another_release_is_named() {
    let lab = Lab::new();
    let release = lab.release();
    assert_eq!(other_running_release(&release), None);

    let app = DaemonRelease {
        build: "another".to_string(),
        ..release.clone()
    };
    let running = format!("{} ({})", release.version, release.build);
    assert_eq!(other_running_release(&app), Some(running));
}
