//! The daemon's update service against a release server, up to a new daemon
//! that runs as the service.
//!
//! The installed release 0.0.9 is a stand-in that answers the readiness probe
//! and the question for its release on the local server, and hands `apply-update` to the real `vtb-daemon`. The release it is updated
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
import fcntl, http.server, json, os, signal, socket, struct, sys, threading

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
class LocalServer(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers["content-length"]))
        answer = json.dumps({"status": "ok", "data": {"value": release}}).encode()
        self.send_response(200 if self.headers["authorization"] == "Bearer old" else 401)
        self.send_header("content-length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

local = http.server.HTTPServer(("127.0.0.1", 0), LocalServer)
with open("DATA/ipc/local-server.json", "w") as descriptor:
    json.dump({
        "protocol_version": 1, "host": "127.0.0.1", "port": local.server_port,
        "http_url": f"http://127.0.0.1:{local.server_port}", "ws_url": "",
        "boot_epoch": 1, "pid": os.getpid(), "bearer_token": "old",
    }, descriptor)
threading.Thread(target=local.serve_forever, daemon=True).start()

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
        self.publish_for(signed, b"app", "headless", package).await;
    }

    async fn publish_for(&self, headless: &[u8], desktop: &[u8], served: &str, package: &[u8]) {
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
                    desktop,
                ),
                ("headless", target, &format!("{base}/headless"), headless),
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
            (
                &manifest_path.to_string(),
                manifest.to_string().into_bytes(),
            ),
            (&format!("/downloads/{served}"), package.to_vec()),
        ] {
            Mock::given(path(address.as_str()))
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

/// Updates that the app asks for, with a stand-in for the app and for what
/// macOS opens and shows.
#[cfg(target_os = "macos")]
mod desktop {
    use std::io::Read;
    use std::process::{Child, Stdio};

    use super::*;

    /// Opens nothing. It notes what the app would find at that moment.
    const OPEN: &str = r#"#!/usr/bin/env python3
import json, os, sys, urllib.request

def release():
    with open(os.environ["HOME"] + "/DATA/ipc/local-server.json") as file:
        server = json.load(file)
    request = urllib.request.Request(
        server["http_url"] + "/api/v1/rpc",
        json.dumps({"op": "update_status"}).encode(),
        {"authorization": "Bearer " + server["bearer_token"], "content-type": "application/json"},
    )
    direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return json.load(direct.open(request, timeout=10))["data"]["value"]["version"]

try:
    found = release()
except Exception as error:
    found = f"no daemon: {error}"
with open(os.environ["manager"] + "/opened", "a") as log:
    print(os.path.basename(sys.argv[1]), found, file=log)
"#;

    const OSASCRIPT: &str = r#"#!/bin/sh
for message; do :; done
echo "$message" >> "$manager/alerts"
"#;

    /// Starts the built daemon, once the test allows it.
    const NEW_DAEMON: &str = r#"#!/bin/sh
if [ $# -eq 0 ]; then while [ -e "$manager/hold" ]; do sleep 0.05; done; fi
exec "REAL" "$@"
"#;

    /// An app that is open while it is updated.
    struct OpenApp {
        lab: Lab,
        running: Running,
        process: Child,
    }

    impl Drop for OpenApp {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    impl OpenApp {
        async fn new() -> Option<Self> {
            let lab = Lab::new().await?;
            let bin = lab.machine.root.path().join("bin");
            write_executable(&bin.join("open"), &OPEN.replace("DATA", DATA));
            write_executable(&bin.join("osascript"), OSASCRIPT);

            let tools = lab.machine.home().join(DATA).join("bin");
            let app = installed_app(&lab);
            write_app(&app, &tools, OLD);
            let program = app.join("Contents/MacOS/Vertebrae");
            fs::copy(env::current_exe().unwrap(), &program).unwrap();
            vertebrae_installer::bundle_update::record_desktop_app(&program).unwrap();
            let process = Command::new(&program)
                .args(["--ignored", "--exact", "desktop::stays_open"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();

            let image = disk_image(&lab);
            lab.publish_for(b"headless", &image, "desktop", &image)
                .await;
            let running = lab.start();
            Some(Self {
                lab,
                running,
                process,
            })
        }

        async fn approve(&self) {
            self.running.approve(&self.lab.offered).await;
        }

        async fn waits_for(&self, reason: ActiveWork) {
            let version = self.lab.offered.version.clone();
            let waiting = UpdateProgress::Waiting { version, reason };
            self.running.until(|progress| *progress == waiting).await;
        }

        /// What the app does once only its restart is left.
        async fn restart(&mut self) {
            self.waits_for(ActiveWork::OpenApp).await;
            self.assert_untouched();
            self.process.kill().unwrap();
            self.process.wait().unwrap();
        }

        /// The app still runs, and was neither closed nor opened.
        fn assert_untouched(&mut self) {
            assert!(self.process.try_wait().unwrap().is_none());
            assert_eq!(self.noted("opened"), "");
        }

        fn noted(&self, file: &str) -> String {
            fs::read_to_string(self.lab.machine.manager(file)).unwrap_or_default()
        }

        /// What was noted, once something was.
        async fn until_noted(&self, file: &str) -> String {
            for _ in 0..1200 {
                let noted = self.noted(file);
                if noted.ends_with('\n') {
                    return noted;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("nothing in {file}: {:?}", self.running.updates.status());
        }

        /// The app was opened once, and found the daemon of `version`.
        async fn assert_opened_once(&self, version: &str) {
            let expected = format!("Vertebrae.app {version}\n");
            assert_eq!(self.until_noted("opened").await, expected);

            // A daemon that starts later finds nothing left to do.
            let later = self.lab.start();
            later.updates.check().await;
            assert!(vertebrae_installer::bundle_update::reopen_closed_app().unwrap());
            assert_eq!(self.noted("opened"), expected);
            assert_eq!(self.noted("alerts"), "");
        }
    }

    fn installed_app(lab: &Lab) -> PathBuf {
        lab.machine.home().join("Applications/Vertebrae.app")
    }

    fn write_app(app: &Path, tools: &Path, version: &str) {
        let programs = app.join("Contents/MacOS");
        fs::create_dir_all(&programs).unwrap();
        for tool in TOOLS {
            fs::copy(tools.join(tool), programs.join(tool)).unwrap();
        }
        let plist = format!(
            "<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key>\
             <string>com.vertebrae.app</string><key>CFBundleShortVersionString</key>\
             <string>{version}</string></dict></plist>"
        );
        fs::write(app.join("Contents/Info.plist"), plist).unwrap();
    }

    fn new_tools(lab: &Lab) -> PathBuf {
        lab.machine.root.path().join("new")
    }

    fn disk_image(lab: &Lab) -> Vec<u8> {
        let root = lab.machine.root.path();
        let tools = lab.machine.package("new");
        let real = root.join("helper/vtb-daemon");
        let daemon = NEW_DAEMON.replace("REAL", real.to_str().unwrap());
        fs::remove_file(tools.join("vtb-daemon")).unwrap();
        write_executable(&tools.join("vtb-daemon"), &daemon);

        let version = &lab.offered.version;
        write_app(&root.join("image/Vertebrae.app"), &tools, version);
        let image = root.join("image.dmg");
        let created = Command::new("/usr/bin/hdiutil")
            .args(["create", "-quiet", "-format", "UDZO", "-srcfolder"])
            .arg(root.join("image"))
            .arg(&image)
            .status()
            .unwrap();
        assert!(created.success());
        fs::read(image).unwrap()
    }

    /// Run as the open app, until the test kills it or ends.
    #[test]
    #[ignore = "only other tests run it"]
    fn stays_open() {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_open_app_restarts_last_once_the_new_daemon_serves_it() {
        let Some(mut app) = OpenApp::new().await else {
            return;
        };
        let version = app.lab.offered.version.clone();
        fs::write(app.lab.machine.manager("hold"), "").unwrap();
        let before = app.lab.files();

        // Running work delays the update. The open app does not.
        let step = app.running.resources.reserve_for_tests().await;
        app.approve().await;
        app.waits_for(ActiveWork::WorkflowStep).await;
        assert_eq!(app.lab.machine.calls(), "", "the service was touched");
        assert_eq!(app.lab.files(), before);
        drop(step);

        // Everything is replaced, and the new daemon runs but is not ready.
        for _ in 0..1200 {
            if app.lab.machine.pid().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let daemon = app.lab.machine.pid();
        assert!(is_alive(daemon.as_ref().unwrap()));
        assert_ne!(app.lab.files(), before);
        let installing = UpdateProgress::Installing {
            version: version.clone(),
        };
        assert_eq!(app.running.updates.status().progress, installing);
        app.assert_untouched();

        // Only the restart is left, so no other update starts before it.
        fs::remove_file(app.lab.machine.manager("hold")).unwrap();
        app.waits_for(ActiveWork::OpenApp).await;
        assert_eq!(app.lab.machine.ask_daemon().await["status"], "ok");
        app.running.updates.check().await;
        let build = app.lab.offered.build.clone();
        let refused = app.running.updates.install(version.clone(), build);
        assert!(refused.unwrap_err().contains("not finished"));

        app.restart().await;
        let status = app.running.until(ended).await;
        let installed = UpdateProgress::Installed {
            version: version.clone(),
        };
        assert_eq!(status.progress, installed);
        app.assert_opened_once(&version).await;
        app.lab.assert_user_data_is_kept();

        // The app makes sure of its daemon when it starts, and must not
        // disconnect itself by that.
        let machine = &app.lab.machine;
        let starts = machine.calls().matches("bootstrap").count();
        vertebrae_installer::daemon_control::ensure_daemon_running(
            Path::new("no-script"),
            "no-target",
            &std::sync::Mutex::new(()),
        )
        .unwrap();
        assert_eq!(machine.pid(), daemon);
        assert_eq!(machine.calls().matches("bootstrap").count(), starts);
        assert_eq!(machine.ask_daemon().await["status"], "ok");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_open_app_stays_open_after_a_rollback() {
        let Some(mut app) = OpenApp::new().await else {
            return;
        };
        let new = new_tools(&app.lab).join("vtb-daemon");
        let refused = app.lab.machine.manager("refused");
        fs::write(refused, new.to_str().unwrap()).unwrap();

        app.approve().await;
        let status = app.running.until(ended).await;
        let UpdateProgress::RolledBack { reason, .. } = status.progress else {
            panic!("{status:?}");
        };
        assert!(reason.contains("start refused"), "{reason}");
        assert!(is_alive(&app.lab.machine.pid().unwrap()));
        app.assert_untouched();
        assert_eq!(app.noted("alerts"), "");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_open_app_stays_open_and_the_user_is_told_when_no_daemon_starts() {
        let Some(mut app) = OpenApp::new().await else {
            return;
        };
        fs::write(app.lab.machine.manager("refuse-all"), "").unwrap();

        app.approve().await;
        app.running.until(ended).await;
        let alerts = app.until_noted("alerts").await;
        assert_eq!(alerts.lines().count(), 1, "{alerts}");
        assert!(
            alerts.contains("previous daemon did not start again"),
            "{alerts}"
        );
        app.assert_untouched();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_open_app_stays_open_when_nothing_could_be_installed() {
        let Some(mut app) = OpenApp::new().await else {
            return;
        };
        let before = app.lab.files();
        fs::write(app.lab.machine.manager("disabled"), "").unwrap();

        app.approve().await;
        let status = app.running.until(ended).await;
        let UpdateProgress::RolledBack { .. } = status.progress else {
            panic!("{status:?}");
        };
        assert_eq!(app.lab.files(), before);
        app.assert_untouched();
    }
}
