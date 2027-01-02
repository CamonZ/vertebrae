//! Runs app and daemon updates across chat protocols and storage schemas and
//! records what really happened, for `everystate conform` against
//! `verification/updater/Upgrade.tla`.
//!
//! Real here: the updater, its journal, binary replacement, the rollback proof,
//! the startup guard, the readiness probe over a Unix socket, the daemon host
//! lock, and the SQLite migrations. Simulated: the service manager, the app
//! bundle, and the two releases, whose daemons run inside this process.
#![cfg(unix)]

use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use vertebrae_chat_runtime::store::schema::migrate_to;
use vertebrae_chat_runtime::uds::{UdsChatRuntimeServer, UdsServerConfig};
use vertebrae_chat_runtime::{InProcessChatRuntimeClient, LocalChatSessionManager};
use vertebrae_installer::chat_store::{CHAT_STORE_FILENAME, stored_schema};
use vertebrae_installer::daemon_control::StoppedDaemon;
use vertebrae_installer::daemon_probe::{probe_readiness, resolve_socket_path};
use vertebrae_installer::update_machine::JournalObserver;
use vertebrae_installer::{
    ApprovedUpdateCallbacks, ApprovedUpdateContext, BinaryRelease, BinaryTransaction, DAEMON_BIN,
    DAEMON_HOST_LOCK_FILENAME, DaemonCallbacks, DaemonRelease, DurableJournalRecord,
    InstallerError, RefreshScope, ReleasePlan, RestartedApp, ServiceRelaunch, ServiceStatus,
    StartupDaemonRegistration, UpdateJournalStore, UpdatePhase, consume_restart_reservation,
    default_update_journal_dir, empty_result, execute_approved_update_transaction,
    guard_installed_components, host_lock_is_free, inspect_daemon_binary,
    reconcile_post_restart_journal, replace_installed_tools,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// A process that never serves the socket.
const OTHER_PID: u32 = 1;

/// Unwinds the updater, as if its process died there.
struct Crashed;

/// A daemon release that runs in this process.
struct Running {
    name: &'static str,
    server: Option<UdsChatRuntimeServer>,
    ready: Arc<AtomicBool>,
    _lock: File,
}

/// What goes wrong, named as in the model.
#[derive(Clone, Copy, Default)]
struct Plan {
    case: &'static str,
    fault: &'static str,
    /// Starts of the new daemon that time out before it migrates.
    slow_starts: usize,
    /// Whether such a daemon commits one migration while it is being stopped.
    migrates_while_stopping: bool,
    /// Crash at this instrumented point, counted from zero.
    crash_at: Option<usize>,
}

struct World {
    plan: Plan,
    data_dir: PathBuf,
    bundle: PathBuf,
    runtime: tokio::runtime::Runtime,
    trace: RefCell<File>,
    app: Cell<&'static str>,
    gui: Cell<&'static str>,
    daemon: RefCell<Option<Running>>,
    /// Whether only the tools of the running app are installed.
    tools_only: Cell<bool>,
    applied: Cell<bool>,
    stop_attempted: Cell<bool>,
    slow_starts: Cell<usize>,
    gui_failed: Cell<bool>,
    points: Cell<usize>,
    crash_at: Cell<Option<usize>>,
    /// Journal phase, hold and binary of the last recorded state.
    last: RefCell<(String, bool, &'static str)>,
}

fn failure(reason: &str) -> InstallerError {
    InstallerError::ServiceHealth {
        reason: reason.to_string(),
    }
}

impl World {
    fn new(home: &Path, trace: &Path, plan: Plan) -> Rc<Self> {
        let data_dir = vertebrae_installer::data_dir().unwrap();
        assert!(data_dir.starts_with(home));
        fs::create_dir_all(&data_dir).unwrap();
        let world = Self {
            plan,
            data_dir,
            bundle: home.join("bundle"),
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
            trace: RefCell::new(File::create(trace).unwrap()),
            app: Cell::new("old"),
            gui: Cell::new("old"),
            daemon: RefCell::new(None),
            tools_only: Cell::new(false),
            applied: Cell::new(false),
            stop_attempted: Cell::new(false),
            slow_starts: Cell::new(plan.slow_starts),
            gui_failed: Cell::new(false),
            points: Cell::new(0),
            crash_at: Cell::new(None),
            last: RefCell::new(("none".to_string(), false, "old")),
        };
        fs::create_dir_all(&world.bundle).unwrap();
        for name in ["old", "new"] {
            let script = if world.is_legacy(name) {
                format!("#!/bin/sh\n# release {name}\nexit 2\n")
            } else {
                let document = serde_json::to_string(&world.release(name)).unwrap();
                format!(
                    "#!/bin/sh\n# release {name}\n[ \"$1\" = release-info ] && echo '{document}'\n"
                )
            };
            let path = world.bundle.join(name);
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        BinaryTransaction::activate(&[(DAEMON_BIN, &world.bundle.join("old"))]).unwrap();
        world.boot();
        world.migrate(false);
        world.serve();
        world.record(None);
        world.points.set(0);
        world.crash_at.set(plan.crash_at);
        Rc::new(world)
    }

    fn is_legacy(&self, name: &str) -> bool {
        self.plan.case == "unknown" && name == "old"
    }

    fn release(&self, name: &str) -> DaemonRelease {
        let (chat_protocol, storage_schema) = match (self.plan.case, name) {
            ("protocol", "new") => (4, 11),
            (_, "new") | ("same" | "protocol", _) => (3, 11),
            ("schema", _) => (3, 9),
            _ => (2, 9),
        };
        DaemonRelease {
            document: 1,
            version: if name == "old" { "1.0.0" } else { "2.0.0" }.to_string(),
            build: name.to_string(),
            readiness_probe: 1,
            chat_protocol,
            storage_schema,
        }
    }

    fn journal(&self) -> Option<DurableJournalRecord> {
        UpdateJournalStore::open(default_update_journal_dir().unwrap())
            .unwrap()
            .load()
            .unwrap()
    }

    fn phase(&self) -> (String, bool) {
        match self.journal() {
            // The model claims and prepares in one step.
            Some(record) if record.journal == UpdatePhase::Claimed => {
                ("prepared".to_string(), record.held.is_some())
            }
            Some(record) => (
                record.journal.as_tla_str().to_string(),
                record.held.is_some(),
            ),
            None => ("none".to_string(), false),
        }
    }

    fn staged(&self) -> &'static str {
        let binary = vertebrae_installer::data_bin_dir()
            .unwrap()
            .join(DAEMON_BIN);
        if fs::read_to_string(binary)
            .unwrap()
            .contains("# release new")
        {
            "new"
        } else {
            "old"
        }
    }

    fn lock_path(&self) -> PathBuf {
        self.data_dir.join(DAEMON_HOST_LOCK_FILENAME)
    }

    fn store(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.data_dir.join(CHAT_STORE_FILENAME)).unwrap()
    }

    /// Record the observed state after `action`, and check it directly.
    fn record(&self, action: Option<&str>) {
        let (journal, held) = self.phase();
        let staged = self.staged();
        let db = stored_schema(&self.data_dir).unwrap().unwrap();
        let running = self.daemon.borrow().as_ref().map(|daemon| daemon.name);
        let lock = running.is_none() && !host_lock_is_free(&self.lock_path()).unwrap();
        for name in running.into_iter().chain([staged]) {
            assert!(
                self.release(name).opens_store(Some(db)),
                "{action:?}: daemon {name} beside a store at schema {db}"
            );
        }
        let mut line = json!({
            "state": {
                "case": self.plan.case,
                "fault": self.plan.fault,
                "s": {
                    "db": db,
                    "staged": staged,
                    "procs": running.into_iter().collect::<Vec<_>>(),
                    "app": self.app.get(),
                    "gui": self.gui.get(),
                    "journal": journal,
                    "held": held,
                    "lock": lock,
                    "...": 0,
                },
            },
        });
        if let Some(action) = action {
            line["action"] = Value::from(action);
        }
        writeln!(self.trace.borrow_mut(), "{line}").unwrap();
        *self.last.borrow_mut() = (journal, held, staged);
    }

    /// An instrumented point at which the updater may crash.
    fn point(&self) {
        let point = self.points.replace(self.points.get() + 1);
        if self.crash_at.get() == Some(point) {
            resume_unwind(Box::new(Crashed));
        }
    }

    // ---- The simulated service manager and its daemons ----

    /// Start the installed binary. It exits when another daemon has the lock.
    fn boot(&self) {
        if self.daemon.borrow().is_some() {
            return;
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.lock_path())
            .unwrap();
        fs2::FileExt::try_lock_exclusive(&lock).unwrap();
        *self.daemon.borrow_mut() = Some(Running {
            name: self.staged(),
            server: None,
            ready: Arc::new(AtomicBool::new(false)),
            _lock: lock,
        });
    }

    /// Run the daemon's migrations, optionally only the next one.
    fn migrate(&self, only_next: bool) {
        let name = self.daemon.borrow().as_ref().unwrap().name;
        let mut connection = self.store();
        let stored: u32 = connection
            .query_row("PRAGMA user_version;", [], |row| row.get(0))
            .unwrap();
        let mut newest = self.release(name).storage_schema;
        if only_next {
            newest = newest.min(stored + 1);
        }
        migrate_to(&mut connection, newest, |_| {
            if stored > 0 {
                self.record(Some("Migrate"));
                self.point();
            }
            Ok(())
        })
        .unwrap();
    }

    /// Serve the socket and answer the readiness probe.
    fn serve(&self) {
        let mut daemon = self.daemon.borrow_mut();
        let daemon = daemon.as_mut().unwrap();
        let ready = Arc::clone(&daemon.ready);
        let (release, data_dir) = (self.release(daemon.name), self.data_dir.clone());
        let source = Arc::new(move || {
            if !ready.load(Ordering::SeqCst) {
                return Err("starting".to_string());
            }
            let storage_schema = stored_schema(&data_dir)
                .map_err(|error| error.to_string())?
                .unwrap();
            Ok(DaemonRelease {
                storage_schema,
                ..release.clone()
            })
        });
        let _runtime = self.runtime.enter();
        let client = InProcessChatRuntimeClient::new(Arc::new(
            LocalChatSessionManager::with_harnesses(Vec::new()),
        ));
        let config =
            UdsServerConfig::new(resolve_socket_path(&self.data_dir)).with_readiness(source);
        daemon.server = Some(UdsChatRuntimeServer::bind(client, config).unwrap());
        daemon.ready.store(true, Ordering::SeqCst);
    }

    /// Let a started daemon become ready.
    fn come_up(&self) {
        self.migrate(false);
        self.serve();
        self.record(Some("Ready"));
    }

    fn kill_daemon(&self) {
        if let Some(mut daemon) = self.daemon.borrow_mut().take()
            && let Some(server) = daemon.server.take()
        {
            self.runtime.block_on(server.shutdown());
        }
    }

    fn probe(&self, release: &DaemonRelease) -> Result<(), String> {
        let pid = if self.plan.fault == "stale" {
            OTHER_PID
        } else {
            std::process::id()
        };
        probe_readiness(
            &resolve_socket_path(&self.data_dir),
            pid,
            release,
            PROBE_TIMEOUT,
        )
        .map_err(|error| error.to_string())
    }

    // ---- What the updater calls ----

    fn start(&self, release: &DaemonRelease) -> Result<ServiceRelaunch, InstallerError> {
        let going_back = !self.tools_only.get() && self.phase().0 == "undo";
        if self.tools_only.get() && !self.applied.replace(true) {
            self.record(Some("Apply"));
        }
        let stale = self.plan.fault == "stale";
        if self.stop_attempted.get() && !going_back {
            // The rollback check tried to stop it, so the service starts again.
            if self.daemon.borrow().is_none() {
                self.boot();
                self.record(Some("ServiceStart"));
                self.come_up();
            }
            return self
                .probe(release)
                .map(|()| ServiceRelaunch::Restarted { pid: 1 })
                .map_err(|error| failure(&error));
        }
        if going_back {
            self.boot();
            self.record(Some("StartOld"));
        } else {
            if !stale {
                self.kill_daemon();
            }
            self.record(Some("Unload"));
            self.point();
            self.boot();
            self.record(Some("Boot"));
            self.point();
        }
        let slow = self.slow_starts.get();
        if stale || (!going_back && slow > 0) {
            self.slow_starts.set(slow.saturating_sub(1));
        } else {
            self.come_up();
        }
        let probed = self.probe(release);
        if !going_back {
            self.record(Some(if probed.is_ok() { "Probe" } else { "Timeout" }));
            self.point();
        }
        probed
            .map(|()| ServiceRelaunch::Restarted { pid: 1 })
            .map_err(|error| failure(&error))
    }

    fn stop(&self) -> Result<StoppedDaemon, InstallerError> {
        self.record(Some("Check"));
        self.stop_attempted.set(true);
        if self.plan.fault == "stale" {
            // The real lock refuses: another process still has it.
            assert!(!host_lock_is_free(&self.lock_path()).unwrap());
            return Err(failure("another vtb-daemon still holds the lock"));
        }
        if self.plan.migrates_while_stopping {
            self.migrate(true);
        }
        self.kill_daemon();
        let stopped = StoppedDaemon::hold(&self.lock_path())?;
        self.record(Some("Stop"));
        self.point();
        Ok(stopped)
    }

    fn callbacks(self: &Rc<Self>) -> DaemonCallbacks<'static> {
        let [start, stop, read] = std::array::from_fn(|_| Rc::clone(self));
        DaemonCallbacks {
            drain_detached: Box::new(|| Ok(())),
            start: Box::new(move |release| start.start(release)),
            stop: Box::new(move || stop.stop()),
            stored_schema: Box::new(move || stored_schema(&read.data_dir)),
        }
    }

    /// Name the model step behind a finished journal write.
    fn journal_written(&self) {
        let (journal, held) = self.phase();
        let (last, was_held, staged) = self.last.borrow().clone();
        let action = match journal.as_str() {
            "prepared" if last != "prepared" => "Approve",
            "installed" if last != "installed" => "JournalInstalled",
            "installed" if held && !was_held => match self.stop_attempted.get() {
                false => "Check",
                true if self.plan.fault == "stale" => "Stop",
                true => "Recheck",
            },
            "undo" if last != "undo" => "Recheck",
            "undo" if self.staged() != staged => "Restore",
            "rolled" => "JournalRolled",
            "reserved" => "JournalReserved",
            _ => return,
        };
        self.record(Some(action));
    }

    /// Install the update from the app that is running.
    fn approve(self: &Rc<Self>) {
        let target = self.release("new");
        let installed = vertebrae_installer::data_bin_dir()
            .unwrap()
            .join(DAEMON_BIN);
        let previous = inspect_daemon_binary(&installed).unwrap().known();
        assert_eq!(previous.is_none(), self.is_legacy(self.staged()));
        self.tools_only.set(false);
        self.stop_attempted.set(false);
        // A second approval over an unfinished one changes no phase.
        if self.phase().0 == "prepared" {
            self.last.borrow_mut().0 = String::new();
        }
        let observed = Rc::clone(self);
        let context = ApprovedUpdateContext {
            journal_root: default_update_journal_dir().unwrap(),
            trace_path: None,
            trace_scenario: String::new(),
            daemon_changed: self.staged() != "new" || self.probe(&target).is_err(),
            daemon_was_registered: true,
            releases: ReleasePlan {
                target,
                previous,
                app: self.release(self.gui.get()),
            },
            #[allow(clippy::arc_with_non_send_sync)]
            journal_observer: Some(JournalObserver(Arc::new(move |written, _| {
                if written {
                    observed.journal_written();
                }
                observed.point();
                Ok(())
            }))),
        };
        let source = self.bundle.join("new");
        let mut result = empty_result("release", "2.0.0", Some("new"));
        let mut callbacks = ApprovedUpdateCallbacks {
            prepare_binaries: Box::new(|| BinaryTransaction::prepare(&[(DAEMON_BIN, &source)])),
            verify_links: Box::new(|| {
                self.record(Some("Apply"));
                self.point();
                Ok(())
            }),
            daemon: self.callbacks(),
            query_service_status: Box::new(|| Ok(ServiceStatus::Running { pid: 1 })),
            install_gui: Box::new(|| {
                if self.plan.fault == "gui"
                    || (self.plan.fault == "guiOnce" && !self.gui_failed.replace(true))
                {
                    self.record(Some("GuiFails"));
                    self.point();
                    return Err(failure("the app could not be replaced"));
                }
                self.app.set("new");
                self.record(Some("InstallGui"));
                self.point();
                Ok(())
            }),
            on_progress: Box::new(|_| {}),
        };
        let outcome = execute_approved_update_transaction(&context, &mut result, &mut callbacks)
            // Dropping the machine releases the claim, as the app does.
            .map(drop);
        drop(callbacks);
        let (phase, held) = self.phase();
        match outcome {
            Ok(()) => {
                let transaction = result.transaction_id.as_deref();
                assert!(consume_restart_reservation(&context.journal_root, transaction).unwrap());
                self.record(Some("JournalLaunched"));
                self.restart();
            }
            Err(InstallerError::UpdateHeld { .. }) => {
                assert_eq!((phase.as_str(), held), ("installed", true));
                assert_eq!(self.staged(), "new", "a held update keeps its target");
                assert_eq!(self.journal().unwrap().target, Some(self.release("new")));
            }
            Err(error) => assert_eq!(phase, "rolled", "{error}"),
        }
    }

    /// Open the app: the startup refresh, the service manager, and the check of
    /// an unfinished update all run, as in the GUI. The user then installs the
    /// tools of this app where a running daemon kept them from being replaced.
    fn restart(self: &Rc<Self>) {
        self.gui.set(self.app.get());
        self.record(Some("GuiStart"));
        self.open_app();
    }

    fn open_app(self: &Rc<Self>) {
        let app = self.release(self.gui.get());
        self.refresh(&app);
        if self.daemon.borrow().is_none() {
            self.boot();
            self.record(Some("ServiceStart"));
            self.come_up();
        } else if self.daemon.borrow().as_ref().unwrap().server.is_none() {
            self.come_up();
        }
        let running = self.daemon.borrow().as_ref().unwrap().name;
        if self.staged() != self.gui.get() || running != self.gui.get() {
            self.install_tools(&app);
        }
        let before = self.phase().0;
        let restarted = RestartedApp {
            version: app.version.clone(),
            release: app,
            workspace_restored: true,
            ipc_connected: true,
        };
        let notice = reconcile_post_restart_journal(
            &default_update_journal_dir().unwrap(),
            &restarted,
            None,
            |target| self.probe(target),
        )
        .unwrap();
        let after = self.phase().0;
        match (before.as_str(), after.as_str()) {
            (before, "done") if before != "done" => self.record(Some("Finish")),
            ("reserved", "manual") => self.record(Some("Ambiguous")),
            ("prepared" | "installed", _) => {
                let notice = notice.expect("an unfinished update says how to go on");
                assert!(notice.recovery_steps[0].contains("Install the update again"));
            }
            _ => {}
        }
    }

    /// The previous daemon, unless this app may not replace it.
    fn replaceable(&self, app: &DaemonRelease) -> Option<BinaryRelease> {
        match guard_installed_components(app) {
            Ok(previous) => Some(previous),
            Err(InstallerError::UpdateHeld { .. }) => {
                assert_eq!(self.gui.get(), "old");
                None
            }
            Err(error) => panic!("{error}"),
        }
    }

    /// `refresh_managed_components`, which also asks the service manager whether
    /// a daemon runs.
    fn refresh(&self, app: &DaemonRelease) {
        let runs = !host_lock_is_free(&self.lock_path()).unwrap();
        assert_eq!(runs, self.daemon.borrow().is_some());
        if runs || self.staged() == self.gui.get() || self.replaceable(app).is_none() {
            return;
        }

        let stopped = StoppedDaemon::hold(&self.lock_path()).unwrap();
        let source = self.bundle.join(self.gui.get());
        BinaryTransaction::activate(&[(DAEMON_BIN, &source)])
            .unwrap()
            .commit();
        drop(stopped);
        self.record(Some("Refresh"));
    }

    fn install_tools(self: &Rc<Self>, app: &DaemonRelease) {
        let Some(previous) = self.replaceable(app) else {
            return;
        };
        let previous = previous.known();
        self.tools_only.set(true);
        self.applied.set(false);
        self.stop_attempted.set(false);
        let source = self.bundle.join(self.gui.get());
        let transaction = BinaryTransaction::prepare(&[(DAEMON_BIN, &source)]).unwrap();
        self.record(Some("InstallTools"));
        let plan = ReleasePlan {
            target: app.clone(),
            previous,
            app: app.clone(),
        };
        let scope = RefreshScope {
            replaces_daemon: true,
            registration: StartupDaemonRegistration::Loaded,
        };
        let outcome = replace_installed_tools(transaction, scope, &plan, &mut self.callbacks());
        if outcome.is_err() {
            self.record(Some("Check"));
        }
    }

    /// Run `step`, returning whether the planned crash interrupted it.
    fn interrupted(&self, step: impl FnOnce()) -> bool {
        let schema = || stored_schema(&self.data_dir).unwrap().unwrap();
        let schema_before = schema();
        let Err(payload) = catch_unwind(AssertUnwindSafe(step)) else {
            return false;
        };
        if payload.downcast_ref::<Crashed>().is_none() {
            resume_unwind(payload);
        }
        self.crash_at.set(None);
        // Restoring frees the lock and is journaled only afterwards.
        if self.phase().0 == "undo" && self.staged() != self.last.borrow().2 {
            self.record(Some("Restore"));
        }
        let starting = self
            .daemon
            .borrow()
            .as_ref()
            .is_some_and(|daemon| daemon.server.is_none());
        if starting && schema() != schema_before {
            // The whole machine stopped between two migrations.
            self.kill_daemon();
            self.record(Some("DaemonCrash"));
        }
        self.record(Some("Crash"));
        true
    }

    fn completed(&self) -> bool {
        self.gui.get() == "new"
            && self.staged() == "new"
            && self.probe(&self.release("new")).is_ok()
            && matches!(self.phase().0.as_str(), "done" | "manual")
    }

    /// Approve and reopen until the update is complete, as a user would.
    fn finish(self: &Rc<Self>) -> bool {
        for _ in 0..4 {
            if self.completed() {
                return true;
            }
            if self.interrupted(|| self.approve()) {
                self.restart();
            }
        }
        self.completed()
    }
}

static HOME: Mutex<()> = Mutex::new(());

/// Run `scenario` in its own home directory and record it as `name`.
fn run<T>(name: &str, plan: Plan, scenario: impl FnOnce(&Rc<World>) -> T) -> T {
    let _serial = HOME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let home = tempfile::tempdir().unwrap();
    let previous = std::env::var_os("HOME");
    // SAFETY: every test of this binary holds `HOME` while it runs.
    unsafe { std::env::set_var("HOME", home.path()) };
    let traces = std::env::var_os("VTB_UPDATER_TRACES")
        .map_or_else(|| home.path().join("traces"), PathBuf::from)
        .join("upgrade");
    fs::create_dir_all(&traces).unwrap();
    let world = World::new(home.path(), &traces.join(format!("{name}.jsonl")), plan);
    let outcome = scenario(&world);
    world.kill_daemon();
    match previous {
        // SAFETY: as above.
        Some(previous) => unsafe { std::env::set_var("HOME", previous) },
        None => unsafe { std::env::remove_var("HOME") },
    }
    outcome
}

fn plan(case: &'static str, fault: &'static str) -> Plan {
    Plan {
        case,
        fault,
        ..Plan::default()
    }
}

#[test]
fn an_old_app_installs_a_daemon_of_another_protocol_schema_or_both() {
    for case in ["same", "protocol", "schema", "both", "unknown"] {
        run(&format!("completes-{case}"), plan(case, "none"), |world| {
            world.approve();
            assert!(world.completed(), "{case}");
            assert_eq!(world.journal().unwrap().journal, UpdatePhase::Done);
        });
    }
}

#[test]
fn a_failed_app_install_goes_back_only_when_the_store_did_not_move() {
    for (case, goes_back) in [
        ("same", true),
        ("protocol", true),
        ("schema", false),
        ("both", false),
        ("unknown", false),
    ] {
        run(&format!("app-{case}"), plan(case, "guiOnce"), |world| {
            world.approve();
            let expected = if goes_back { "old" } else { "new" };
            assert_eq!(world.staged(), expected, "{case}");
            assert_eq!(world.daemon.borrow().as_ref().unwrap().name, expected);
            // Quitting and opening the old app does not put its daemon back.
            assert!(world.interrupted(|| resume_unwind(Box::new(Crashed))));
            world.restart();
            assert_eq!(world.staged(), expected, "{case}");
            assert!(world.finish(), "{case}");
        });
    }
}

const CRASH_SWEEP_ENV: &str = "VTB_TEST_CRASH_SWEEP";

/// Crash at every instrumented point: both sides of each journal write, each
/// migration commit, and each service step.
///
/// Every sweep needs its own `HOME`, so each runs in its own process.
#[test]
fn every_crash_point_recovers_without_an_incompatible_daemon() {
    let sweeps: Vec<_> = ["same", "protocol", "schema", "both", "unknown"]
        .into_iter()
        .flat_map(|case| ["none", "guiOnce"].map(|fault| format!("{case} {fault}")))
        .map(|sweep| {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "one_crash_sweep"])
                .env(CRASH_SWEEP_ENV, &sweep)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            (sweep, child)
        })
        .collect();
    for (sweep, child) in sweeps {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{sweep}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

/// Does nothing unless the test above started it.
#[test]
fn one_crash_sweep() {
    let Ok(sweep) = std::env::var(CRASH_SWEEP_ENV) else {
        return;
    };
    let named = |names: &[&'static str]| {
        *names
            .iter()
            .find(|name| sweep.split(' ').any(|part| part == **name))
            .unwrap()
    };
    let case = named(&["same", "protocol", "schema", "both", "unknown"]);
    let fault = named(&["none", "guiOnce"]);
    let mut crashes = 0;
    loop {
        assert!(crashes < 200, "{sweep} never runs out of points");
        let plan = Plan {
            crash_at: Some(crashes),
            ..plan(case, fault)
        };
        let name = format!("crash-{case}-{fault}-{crashes}");
        let crashed = run(&name, plan, |world| {
            assert!(world.finish(), "{name}");
            world.crash_at.get().is_none()
        });
        if !crashed {
            break;
        }
        crashes += 1;
    }
    assert!(crashes > 15, "{sweep}: only {crashes} points");
}

#[test]
fn a_daemon_that_never_becomes_ready_in_time_is_replaced_by_the_previous_one() {
    for case in ["same", "schema"] {
        let plan = Plan {
            slow_starts: 2,
            ..plan(case, "none")
        };
        run(&format!("slow-{case}"), plan, |world| {
            world.approve();
            assert_eq!(world.phase().0, "rolled");
            assert_eq!(world.staged(), "old");
            assert!(world.finish(), "{case}");
        });
    }
}

#[test]
fn a_migration_that_commits_during_the_rollback_check_keeps_the_new_daemon() {
    let plan = Plan {
        slow_starts: 2,
        migrates_while_stopping: true,
        ..plan("schema", "none")
    };
    run("migration-race", plan, |world| {
        world.approve();
        assert_eq!(world.phase(), ("installed".to_string(), true));
        assert_eq!(world.staged(), "new");
        assert!(world.finish());
    });
}

#[test]
fn another_process_answering_the_probe_is_never_accepted_or_replaced() {
    for case in ["same", "both"] {
        run(&format!("wrong-pid-{case}"), plan(case, "stale"), |world| {
            for _ in 0..2 {
                world.approve();
                assert_eq!(world.phase(), ("installed".to_string(), true));
                assert_eq!(world.app.get(), "old");
                assert_eq!(world.daemon.borrow().as_ref().unwrap().name, "old");
            }
        });
    }
}

#[test]
fn installing_the_app_by_hand_finishes_what_no_update_can() {
    for case in ["protocol", "both"] {
        run(&format!("by-hand-{case}"), plan(case, "gui"), |world| {
            world.approve();
            world.app.set("new");
            world.gui.set("new");
            world.record(Some("ManualInstall"));
            world.open_app();
            assert_eq!(world.gui.get(), "new");
            assert!(world.probe(&world.release("new")).is_ok(), "{case}");
        });
    }
}

#[test]
fn a_skipped_release_is_bootstrapped_by_the_app_installed_by_hand() {
    run("bootstrap", plan("unknown", "none"), |world| {
        world.app.set("new");
        world.gui.set("new");
        world.record(Some("ManualInstall"));
        world.open_app();
        assert!(world.probe(&world.release("new")).is_ok());
        assert_eq!(stored_schema(&world.data_dir).unwrap(), Some(11));
    });
}

#[test]
fn the_starting_app_replaces_only_a_stopped_daemon() {
    for case in ["same", "both", "unknown"] {
        run(&format!("startup-{case}"), plan(case, "none"), |world| {
            world.app.set("new");
            world.gui.set("new");
            world.record(Some("ManualInstall"));

            let app = world.release("new");
            world.refresh(&app);
            assert_eq!(world.staged(), "old", "{case}");
            assert_eq!(world.daemon.borrow().as_ref().unwrap().name, "old");

            world.kill_daemon();
            world.record(Some("DaemonCrash"));
            world.open_app();
            assert_eq!(world.staged(), "new", "{case}");
            assert!(world.probe(&app).is_ok(), "{case}");
        });
    }
}
