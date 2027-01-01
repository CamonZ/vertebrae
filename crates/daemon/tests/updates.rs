//! The daemon's update service against a release server, up to a new daemon
//! that runs as the service.
//!
//! The installed release 0.0.9 is a stand-in that answers the readiness probe
//! and hands `apply-update` to the real `vtb-daemon`. The release it is updated
//! to contains the real one, so the real installer, journal, readiness probe
//! and recovery run. The update service runs in the test, because a daemon only
//! trusts the release key and GitHub.
#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "support/machine.rs"]
mod machine;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs};

use machine::{DATA, Machine, TOOLS, is_alive, write_executable};
use tokio::sync::{Mutex, MutexGuard, watch};
use vertebrae_daemon::updates::{ActiveWork, UpdateProgress, UpdateSource, UpdateStatus, Updates};
use vertebrae_daemon::{LocalHost, ResourceMonitor};
use vertebrae_installer::bundle_manifest::{BUNDLE_TARGET, signing::TestSigner};
use vertebrae_installer::{BinaryRelease, DaemonRelease, inspect_daemon_binary};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

const OLD: &str = "0.0.9";

/// The environment belongs to one test at a time.
static ENVIRONMENT: Mutex<()> = Mutex::const_new(());

const OLD_DAEMON: &str = r#"#!/usr/bin/env python3
import fcntl, json, os, signal, socket, struct, sys

release = json.loads('''RELEASE''')
arguments = sys.argv[1:]
if arguments == ["--version"]:
    print("vtb-daemon", release["version"])
    sys.exit()
if arguments == ["release-info"]:
    print(json.dumps(release))
    sys.exit()
if arguments:
    os.execv("REAL", ["vtb-daemon", *arguments])

signal.signal(signal.SIGTERM, lambda *_: os._exit(0))
host_lock = open("DATA/vtb-daemon.lock", "a")
fcntl.flock(host_lock, fcntl.LOCK_EX)
if os.path.exists("SOCKET"):
    os.remove("SOCKET")
server = socket.socket(socket.AF_UNIX)
server.bind("SOCKET")
server.listen()
while True:
    client, _ = server.accept()
    client.recv(65536)
    answer = json.dumps({"readiness": "ready", "release": release}).encode()
    client.sendall(struct.pack(">I", len(answer)) + answer)
    client.close()
"#;

/// A machine with 0.0.9 installed, and a server that offers the built daemon.
struct Lab {
    machine: Machine,
    server: MockServer,
    signer: TestSigner,
    installed: DaemonRelease,
    offered: DaemonRelease,
    data: tempfile::TempDir,
    _environment: MutexGuard<'static, ()>,
}

/// The update service of the installed daemon.
struct Running {
    updates: Arc<Updates>,
    resources: Arc<ResourceMonitor>,
    _stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Lab {
    async fn new() -> Option<Self> {
        // Releases exist for fewer targets than tests run on.
        BUNDLE_TARGET?;
        let environment = ENVIRONMENT.lock().await;
        let machine = Machine::new();
        // SAFETY: nothing else in this process uses the environment meanwhile.
        unsafe {
            env::set_var("PATH", machine.search_path());
            env::set_var("HOME", machine.home());
            env::set_var("manager", machine.root.path().join("manager"));
        }

        let real = PathBuf::from(env!("CARGO_BIN_EXE_vtb-daemon"));
        let BinaryRelease::Known(offered) = inspect_daemon_binary(&real).unwrap() else {
            panic!("the built daemon has no release");
        };
        let installed = DaemonRelease {
            version: OLD.to_string(),
            build: "old".to_string(),
            ..offered.clone()
        };
        let lab = Self {
            machine,
            server: MockServer::start().await,
            signer: TestSigner::new(1),
            installed,
            offered,
            data: tempfile::tempdir().unwrap(),
            _environment: environment,
        };
        lab.install_old(&real);
        Some(lab)
    }

    fn install_old(&self, real: &Path) {
        let data = self.machine.home().join(DATA);
        fs::create_dir_all(data.join("ipc")).unwrap();
        fs::write(data.join("drafts"), "mine").unwrap();
        let socket = vertebrae_installer::daemon_probe::resolve_socket_path(&data);
        fs::create_dir_all(socket.parent().unwrap()).unwrap();

        // Outside the checkout on macOS, because the real daemon would use the
        // data of the checkout it is in.
        let helper = self.machine.package("helper").join("vtb-daemon");
        assert!(real.exists() && helper.exists());
        let daemon = OLD_DAEMON
            .replace("RELEASE", &serde_json::to_string(&self.installed).unwrap())
            .replace("REAL", helper.to_str().unwrap())
            .replace("SOCKET", socket.to_str().unwrap())
            .replace("DATA", data.to_str().unwrap());
        fs::create_dir_all(data.join("bin")).unwrap();
        fs::create_dir_all(self.machine.home().join(".local/bin")).unwrap();
        for tool in TOOLS {
            let staged = data.join("bin").join(tool);
            if tool == "vtb-daemon" {
                write_executable(&staged, &daemon);
            } else {
                write_executable(&staged, &format!("#!/bin/sh\necho '{tool} {OLD}'\n"));
            }
            std::os::unix::fs::symlink(&staged, self.machine.tool(tool)).unwrap();
        }
    }

    /// Serve a signed release with a package for each distribution. The one
    /// for this machine is `package`, after it was signed as `signed`.
    async fn publish(&self, signed: &[u8], package: &[u8]) {
        let target = BUNDLE_TARGET.unwrap();
        let base = "https://github.com/downloads";
        let manifest = self.signer.manifest(
            "release",
            &self.offered,
            &[
                (
                    "desktop",
                    "aarch64-apple-darwin",
                    &format!("{base}/desktop"),
                    b"app",
                ),
                ("headless", target, &format!("{base}/headless"), signed),
                (
                    "headless",
                    "other-target",
                    &format!("{base}/other"),
                    b"other",
                ),
            ],
        );
        let manifest_path = "/CamonZ/vertebrae/releases/download/channel-release/bundles-v1.json";
        for (address, body) in [
            (manifest_path, manifest.to_string().into_bytes()),
            ("/downloads/headless", package.to_vec()),
        ] {
            Mock::given(path(address))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
                .mount(&self.server)
                .await;
        }
    }

    /// The headless archive of the built daemon.
    fn archive(&self) -> Vec<u8> {
        self.machine.package("vertebrae-headless");
        let archive = self.machine.root.path().join("archive");
        let packed = Command::new("tar")
            .env("COPYFILE_DISABLE", "1")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(self.machine.root.path())
            .arg("vertebrae-headless")
            .status()
            .unwrap();
        assert!(packed.success());
        fs::read(archive).unwrap()
    }

    fn start(&self) -> Running {
        let host = Arc::new(LocalHost::in_data_dir(self.data.path()).unwrap());
        let source = UpdateSource {
            client: Ok(reqwest::Client::builder().no_proxy().build().unwrap()),
            trusted_keys: vec![self.signer.public_key()],
            server: Some(self.server.uri()),
        };
        let updates = Updates::with_source(Arc::clone(&host), self.installed.clone(), source);
        let updates = Arc::new(updates);
        let (stop, stopped) = watch::channel(false);
        Running {
            resources: Arc::clone(host.resources()),
            task: tokio::spawn(Arc::clone(&updates).run(stopped)),
            updates,
            _stop: stop,
        }
    }

    /// Which packages were downloaded.
    async fn downloads(&self) -> Vec<String> {
        let requests = self.server.received_requests().await.unwrap();
        let paths = requests
            .iter()
            .map(|request| request.url.path().to_string());
        paths
            .filter(|path| path.starts_with("/downloads"))
            .collect()
    }

    fn files(&self) -> BTreeMap<PathBuf, String> {
        let mut files = self.machine.files();
        files.retain(|file, _| file.parent().unwrap().ends_with("bin"));
        files
    }

    fn assert_user_data_is_kept(&self) {
        let drafts = self.machine.home().join(DATA).join("drafts");
        assert_eq!(fs::read_to_string(drafts).unwrap(), "mine");
    }
}

impl Running {
    async fn until(&self, done: impl Fn(&UpdateProgress) -> bool) -> UpdateStatus {
        for _ in 0..1200 {
            let status = self.updates.status();
            if done(&status.progress) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the update stays at {:?}", self.updates.status());
    }

    async fn approve(&self, release: &DaemonRelease) {
        let offer = self.updates.check().await;
        let available = offer.available.expect(&format!("{:?}", offer.check_error));
        assert_eq!(available.version, release.version);
        assert_eq!(available.build, release.build);
        self.updates
            .install(release.version.clone(), release.build.clone())
            .unwrap();
    }
}

fn ended(progress: &UpdateProgress) -> bool {
    matches!(
        progress,
        UpdateProgress::Installed { .. }
            | UpdateProgress::Failed { .. }
            | UpdateProgress::RolledBack { .. }
            | UpdateProgress::Held { .. }
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_release_replaces_the_daemon_once_running_work_ended() {
    let Some(lab) = Lab::new().await else { return };
    let archive = lab.archive();
    lab.publish(&archive, &archive).await;
    let before = lab.files();
    let running = lab.start();

    // Looking for a release installs nothing, and another one is refused.
    let offer = running.updates.check().await;
    assert_eq!(offer.version, OLD);
    assert!(running.updates.install("9.9.9".into(), "x".into()).is_err());
    assert!(lab.downloads().await.is_empty());

    let step = running.resources.reserve_for_tests().await;
    running.approve(&lab.offered).await;
    let waiting = UpdateProgress::Waiting {
        version: lab.offered.version.clone(),
        reason: ActiveWork::WorkflowStep,
    };
    running.until(|progress| *progress == waiting).await;
    assert_eq!(lab.downloads().await, ["/downloads/headless"]);
    assert_eq!(lab.files(), before);
    assert_eq!(lab.machine.calls(), "", "the service was touched");

    drop(step);
    let status = running.until(ended).await;
    let version = lab.offered.version.clone();
    assert_eq!(status.progress, UpdateProgress::Installed { version });

    let package = lab.machine.root.path().join("vertebrae-headless");
    for tool in TOOLS {
        let digest = |file: &Path| vertebrae_installer::sha256_file(file).unwrap();
        assert_eq!(digest(&lab.machine.tool(tool)), digest(&package.join(tool)));
    }
    assert!(is_alive(&lab.machine.pid().unwrap()));
    assert_eq!(lab.machine.ask_daemon().await["status"], "ok");
    lab.assert_user_data_is_kept();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_package_is_not_installed() {
    let Some(lab) = Lab::new().await else { return };
    let archive = lab.archive();
    let before = lab.files();
    let mut changed = archive.clone();
    changed[archive.len() / 2] ^= 1;
    lab.publish(&archive, &changed).await;
    let running = lab.start();

    running.approve(&lab.offered).await;
    let status = running.until(ended).await;
    let UpdateProgress::Failed { reason, .. } = status.progress else {
        panic!("{status:?}");
    };
    assert!(reason.contains("SHA-256 verification failed"), "{reason}");
    assert_eq!(lab.files(), before);
    assert_eq!(lab.machine.calls(), "", "the service was touched");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_that_does_not_start_is_replaced_by_the_previous_one() {
    let Some(lab) = Lab::new().await else { return };
    let archive = lab.archive();
    lab.publish(&archive, &archive).await;
    let new = lab
        .machine
        .root
        .path()
        .join("vertebrae-headless/vtb-daemon");
    fs::write(lab.machine.manager("refused"), new.to_str().unwrap()).unwrap();
    let before = lab.files();
    let running = lab.start();

    running.approve(&lab.offered).await;
    let status = running.until(ended).await;
    let UpdateProgress::RolledBack { reason, .. } = status.progress else {
        panic!("{status:?}");
    };
    assert!(reason.contains("start refused"), "{reason}");
    assert!(!reason.contains("did not start again"), "{reason}");
    assert_eq!(lab.files(), before);
    assert!(is_alive(&lab.machine.pid().unwrap()));
    lab.assert_user_data_is_kept();
}
