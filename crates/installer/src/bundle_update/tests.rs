use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};
use std::rc::Rc;
use std::sync::OnceLock;

use serial_test::serial;

use super::*;
use crate::bundle_manifest::{BUNDLE_TARGET, Channel, select_bundle, signing::TestSigner};
use crate::daemon_control::StoppedDaemon;
use crate::rollback::fake::release;
use crate::service::ServiceRelaunch;

const OLD: &str = "1.0.0";
const NEW: &str = "2.0.0";

/// Called at each point where an update can be interrupted.
type Interrupt = Box<dyn FnMut()>;

thread_local! {
    static INTERRUPT: RefCell<Option<Interrupt>> = const { RefCell::new(None) };
}

pub(super) fn reached() {
    let interrupt = INTERRUPT.take();
    if let Some(mut interrupt) = interrupt {
        interrupt();
        INTERRUPT.set(Some(interrupt));
    }
}

/// What the end of the updating process looks like to a test.
struct Interrupted;

/// How the daemon of a release behaves when it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Health {
    Ready,
    /// Fails its first start, then works.
    ReadyOnSecondStart,
    /// Exits before it opens the chats.
    Exits,
    /// Migrates the chats and never becomes ready.
    Hangs,
    /// Exits, and so does the previous daemon when it is started again.
    BreaksBoth,
}

/// The chats, and the one service that can open them.
struct Service {
    health: Health,
    stored_schema: u32,
    starts: u32,
    running: Option<String>,
}

/// A home with release 1.0.0 installed and 2.0.0 available.
struct Computer {
    home: tempfile::TempDir,
    real_home: Option<std::ffi::OsString>,
    installation: Installation,
    new: DaemonRelease,
    service: Rc<RefCell<Service>>,
    app: RefCell<App>,
}

/// The app as the user sees it.
#[derive(Default)]
struct App {
    /// The release that is open.
    open: Option<String>,
    seen: Vec<Seen>,
}

#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Opened,
    Alert(String),
}

impl Computer {
    /// Callers must be `serial_test::serial`.
    fn new(desktop: bool, new_schema: u32, health: Health) -> Self {
        let home = tempfile::tempdir().unwrap();
        let real_home = std::env::var_os("HOME");
        // SAFETY: callers are serialized.
        unsafe { std::env::set_var("HOME", home.path()) };

        let old = package(&release(OLD, 3, 14));
        let new = release(NEW, 3, new_schema);
        copy(&package(&new), &home.path().join("new"));

        let installed = crate::data_bin_dir().unwrap();
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::create_dir_all(crate::bin_dir().unwrap()).unwrap();
        copy(&old, &installed);
        for tool in TOOLS {
            let link = crate::symlink_path(tool).unwrap();
            std::os::unix::fs::symlink(installed.join(tool), link).unwrap();
        }
        fs::write(crate::data_dir().unwrap().join("drafts"), "mine").unwrap();

        let installation = if desktop {
            let app = home.path().join("Applications/Vertebrae.app");
            fs::create_dir_all(app.parent().unwrap()).unwrap();
            write_app(&app, &old, OLD);
            record_desktop_app(&app.join("Contents/MacOS/Vertebrae")).unwrap();
            Installation::detect().unwrap()
        } else {
            Installation::Headless
        };

        Self {
            home,
            real_home,
            installation,
            new,
            service: Rc::new(RefCell::new(Service {
                health,
                stored_schema: 14,
                starts: 0,
                running: Some(OLD.to_string()),
            })),
            app: RefCell::new(App {
                open: desktop.then(|| OLD.to_string()),
                seen: Vec::new(),
            }),
        }
    }

    /// The signed release 2.0.0 and its package.
    fn published(&self) -> (BundleRelease, Vec<u8>) {
        let package = self.home.path().join("package");
        if self.installation == Installation::Headless {
            run(Command::new("tar")
                .arg("-czf")
                .arg(&package)
                .arg("-C")
                .arg(self.home.path())
                .arg("new"))
            .unwrap();
        } else {
            let image = self.home.path().join("image");
            fs::create_dir(&image).unwrap();
            let app = image.join("Vertebrae.app");
            write_app(&app, &self.home.path().join("new"), NEW);
            run(Command::new("/usr/bin/hdiutil")
                .args(["create", "-quiet", "-format", "UDZO", "-srcfolder"])
                .arg(&image)
                .arg(package.with_extension("dmg")))
            .unwrap();
            fs::rename(package.with_extension("dmg"), &package).unwrap();
        }

        let bytes = fs::read(package).unwrap();
        let (signer, distribution) = (TestSigner::new(1), self.installation.distribution());
        let target = BUNDLE_TARGET.unwrap_or("none");
        let url = "https://example.test/package";
        let manifest = signer.manifest(
            "release",
            &self.new,
            &[(distribution.name(), target, url, &bytes)],
        );
        let release = select_bundle(
            manifest.to_string().as_bytes(),
            Channel::Release,
            distribution,
            target,
            &[&signer.public_key()],
        );
        (release.unwrap(), bytes)
    }

    fn stage(&self, release: BundleRelease, package: &[u8]) -> Result<(), InstallerError> {
        let staging = BundleStaging::begin(self.installation.clone(), release)?;
        fs::write(staging.package_path(), package).unwrap();
        staging.finish()
    }

    /// Record a staged update without packing and unpacking it.
    fn claim(&self) {
        let files = BundleFiles::of(&self.installation).unwrap();
        files.start_over().unwrap();
        fs::remove_dir(files.staged(DAEMON_BIN).parent().unwrap()).unwrap();
        let new = self.home.path().join("new");
        copy(&new, files.staged(DAEMON_BIN).parent().unwrap());
        if let Some(app) = files.staged_app() {
            write_app(app, &new, NEW);
        }

        let mut record = DurableJournalRecord::new("update");
        record.journal = UpdatePhase::Claimed;
        record.target = Some(self.new.clone());
        record.bundle = Some(BundleUpdate {
            installation: self.installation.clone(),
            previous: release(OLD, 3, 14),
            app: release(OLD, 3, 14),
            failure: None,
            reopen_app: false,
        });
        self.journal().persist(&record).unwrap();
    }

    fn journal(&self) -> UpdateJournalStore {
        UpdateJournalStore::open(default_update_journal_dir().unwrap()).unwrap()
    }

    /// [`apply_pending_update`] with this computer's service.
    fn apply(&self) -> Result<(), InstallerError> {
        let mut store = self.journal();
        store.try_acquire_claim_lock()?;
        let record = store.load()?.unwrap();
        if record.journal.is_terminal() {
            return Ok(());
        }
        Replacement::new(store, record, self.callbacks(), self.desktop())?.finish()
    }

    /// The app opens only when the daemon that fits it serves clients.
    fn desktop(&self) -> Desktop<'_> {
        Desktop {
            is_open: Box::new(|installation| {
                let open = self.app.borrow().open.is_some();
                assert!(!open || *installation != Installation::Headless);
                Ok(open)
            }),
            open: Box::new(|_| {
                let installed = self.installed_version();
                assert_eq!(self.service.borrow().running.as_ref(), Some(&installed));
                let mut app = self.app.borrow_mut();
                assert_eq!(app.open.replace(installed), None, "two apps are open");
                app.seen.push(Seen::Opened);
                Ok(())
            }),
            report: Box::new(|reason| {
                let alert = Seen::Alert(reason.to_string());
                self.app.borrow_mut().seen.push(alert);
            }),
        }
    }

    fn app_has_to_restart(&self) -> bool {
        latest_update().unwrap().unwrap().2.reopen_app
    }

    /// What a daemon that finds an ended update does until nothing is left,
    /// and what the open app does when that daemon says so.
    fn finish_in_daemon(&self) {
        remove_leftovers().unwrap();
        if self.service.borrow().running.is_none() {
            return;
        }
        while !reopen_closed_app_on(&mut self.desktop()).unwrap() {
            assert!(self.app_has_to_restart());
            assert!(self.app.borrow_mut().open.take().is_some());
        }
    }

    /// Apply the update, ending the process at the given point. Returns
    /// whether that point was reached.
    fn apply_until(&self, point: usize) -> bool {
        let mut left = point;
        INTERRUPT.set(Some(Box::new(move || {
            left -= 1;
            if left == 0 {
                panic_any(Interrupted);
            }
        })));
        let end = catch_unwind(AssertUnwindSafe(|| self.apply()));
        INTERRUPT.set(None);
        match end {
            Ok(result) => {
                result.unwrap();
                false
            }
            Err(end) if end.is::<Interrupted>() => true,
            Err(failure) => std::panic::resume_unwind(failure),
        }
    }

    /// The service manager starts whatever daemon is installed.
    fn restart(&self) {
        self.service.borrow_mut().running = None;
        let installed = self.installed_release();
        let _ = self.service.borrow_mut().start(&installed);
    }

    fn installed_release(&self) -> DaemonRelease {
        let daemon = crate::data_bin_dir().unwrap().join(DAEMON_BIN);
        let script = fs::read_to_string(daemon).unwrap();
        if script.contains(NEW) {
            self.new.clone()
        } else {
            release(OLD, 3, 14)
        }
    }

    fn callbacks(&self) -> DaemonCallbacks<'_> {
        let lock = self.home.path().join("host.lock");
        DaemonCallbacks {
            drain_detached: Box::new(|| Ok(())),
            start: Box::new({
                let lock = lock.clone();
                move |release| {
                    assert!(crate::host_lock_is_free(&lock).unwrap());
                    self.service.borrow_mut().start(&self.installed_release())?;
                    assert_eq!(*release, self.installed_release());
                    Ok(ServiceRelaunch::Restarted { pid: 1 })
                }
            }),
            stop: Box::new(move || {
                self.service.borrow_mut().running = None;
                StoppedDaemon::hold(&lock)
            }),
            stored_schema: Box::new(|| Ok(Some(self.service.borrow().stored_schema))),
        }
    }

    /// The version that every installed file belongs to.
    fn installed_version(&self) -> String {
        let mut files: Vec<PathBuf> = TOOLS
            .iter()
            .map(|tool| crate::symlink_path(tool).unwrap())
            .collect();
        if let Installation::Desktop { app } = &self.installation {
            files.push(app.join("Contents/Info.plist"));
            files.extend(TOOLS.map(|tool| app.join("Contents/MacOS").join(tool)));
        }

        let versions: BTreeMap<&str, &PathBuf> = files
            .iter()
            .map(|file| {
                let new = fs::read_to_string(file).unwrap().contains(NEW);
                (if new { NEW } else { OLD }, file)
            })
            .collect();
        assert_eq!(versions.len(), 1, "mixed releases: {versions:?}");
        (*versions.keys().next().unwrap()).to_string()
    }

    fn outcome(&self) -> (UpdatePhase, Option<String>) {
        let (phase, _, bundle) = latest_update().unwrap().unwrap();
        (phase, bundle.failure)
    }

    /// Check what has to be true of every finished update.
    fn assert_whole(&self) -> UpdatePhase {
        let (phase, failure) = self.outcome();
        let expected = match phase {
            UpdatePhase::Done | UpdatePhase::Manual => NEW,
            UpdatePhase::Rolled => OLD,
            other => panic!("not finished: {other:?}"),
        };
        assert_eq!(self.installed_version(), expected);
        assert_eq!(failure.is_none(), phase == UpdatePhase::Done);
        if phase != UpdatePhase::Manual {
            assert_eq!(self.service.borrow().running.as_deref(), Some(expected));
        }

        let data = crate::data_dir().unwrap();
        assert_eq!(fs::read_to_string(data.join("drafts")).unwrap(), "mine");
        assert!(!data.join("update-staging").exists());
        if let Installation::Desktop { app } = &self.installation {
            assert_eq!(fs::read_dir(app.parent().unwrap()).unwrap().count(), 1);
        }
        phase
    }

    /// An app that was `open` runs the installed release, and restarted once if
    /// that is the new one. Without a daemon that serves it, it was left alone
    /// and the user was told why, unless the process that would have told them
    /// was `interrupted`.
    fn assert_app_is_current(&self, open: bool, interrupted: bool) {
        let serves = self.service.borrow().running.is_some();
        let installed = self.installed_version();
        {
            let app = self.app.borrow();
            let runs = if serves { installed.as_str() } else { OLD };
            assert_eq!(app.open.as_deref(), open.then_some(runs));
            match app.seen.as_slice() {
                [] => assert!(!open || installed == OLD || (interrupted && !serves)),
                [Seen::Opened] => assert!(open && serves && installed == NEW),
                [Seen::Alert(reason)] => {
                    assert!(open && !serves);
                    let failure = self.outcome().1.unwrap();
                    assert!(reason.contains(&failure), "{reason}");
                }
                more => panic!("the user saw {more:?}"),
            }
        }

        // Neither another start of the daemon nor another look restarts it.
        let seen = self.app.borrow().seen.len();
        self.apply().unwrap();
        self.finish_in_daemon();
        assert_eq!(self.app.borrow().seen.len(), seen);
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        // SAFETY: callers are serialized.
        match &self.real_home {
            Some(home) => unsafe { std::env::set_var("HOME", home) },
            None => unsafe { std::env::remove_var("HOME") },
        }
    }
}

impl Service {
    fn start(&mut self, release: &DaemonRelease) -> Result<(), InstallerError> {
        assert!(
            release.opens_store(Some(self.stored_schema)),
            "{release} started on schema {}",
            self.stored_schema
        );
        self.running = None;
        self.starts += 1;
        let fails = match self.health {
            Health::BreaksBoth => return Err(failed("start", "it exited")),
            _ if release.version == OLD => false,
            Health::Ready => false,
            Health::ReadyOnSecondStart => self.starts == 1,
            Health::Exits => return Err(failed("start", "it exited")),
            Health::Hangs => true,
        };
        self.stored_schema = release.storage_schema;
        if fails {
            return Err(failed("start", "it is not ready"));
        }
        self.running = Some(release.version.clone());
        Ok(())
    }
}

fn write_package(directory: &Path, release: &DaemonRelease) {
    fs::create_dir(directory).unwrap();
    let document = serde_json::to_string(release).unwrap();
    for tool in TOOLS {
        let script = format!(
            "#!/bin/sh\ncase $1 in --version) echo '{tool} {}';; release-info) echo '{document}';; esac\n",
            release.version
        );
        write_executable(&directory.join(tool), &script);
    }
}

fn write_app(app: &Path, tools: &Path, version: &str) {
    fs::create_dir_all(app.join("Contents")).unwrap();
    copy(tools, &app.join("Contents/MacOS"));
    let plist = format!(
        "<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{APP_IDENTIFIER}</string>\
         <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
    );
    fs::write(app.join("Contents/Info.plist"), plist).unwrap();
}

/// Write in another process, so no test inherits an executable that is open
/// for writing, which would fail its launch with ETXTBSY. Updates copy these
/// files, which `fake_executable` does not support.
fn write_executable(path: &Path, script: &str) {
    run(Command::new("/bin/sh")
        .args(["-c", "printf %s \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .arg(script))
    .unwrap();
}

/// Link the files of a directory. Updates replace files and never write into
/// them, so the links stay intact.
fn copy(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for file in fs::read_dir(from).unwrap() {
        let file = file.unwrap();
        fs::hard_link(file.path(), to.join(file.file_name())).unwrap();
    }
}

/// The tools of `release`, written once because that is slow.
fn package(release: &DaemonRelease) -> PathBuf {
    static PACKAGES: OnceLock<tempfile::TempDir> = OnceLock::new();
    let packages = PACKAGES.get_or_init(|| tempfile::tempdir().unwrap());
    let package = packages
        .path()
        .join(format!("{}-{}", release.version, release.storage_schema));
    if !package.exists() {
        write_package(&package, release);
    }
    package
}

/// Headless everywhere, and Desktop where its app exists.
fn installations() -> impl Iterator<Item = bool> {
    [false, true]
        .into_iter()
        .filter(|desktop| !desktop || cfg!(target_os = "macos"))
}

#[test]
#[serial]
fn a_verified_package_replaces_the_whole_installation() {
    for desktop in installations() {
        let computer = Computer::new(desktop, 15, Health::Ready);
        let (release, package) = computer.published();

        computer.stage(release, &package).unwrap();
        assert_eq!(computer.installed_version(), OLD);
        computer.apply().unwrap();

        assert_eq!(computer.assert_whole(), UpdatePhase::Done);
        let app = computer.home.path().join("Applications/Vertebrae.app");
        assert!(!desktop || app.join("Contents/MacOS/vtb").is_file());
    }
}

#[test]
#[serial]
fn a_package_that_is_not_the_signed_release_changes_nothing() {
    let computer = Computer::new(false, 15, Health::Ready);
    let (release, package) = computer.published();
    let refused = |release: BundleRelease, package: &[u8], reason: &str| {
        let error = computer.stage(release, package).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
        assert!(latest_update().unwrap().is_none());
        assert_eq!(computer.installed_version(), OLD);
        assert!(!crate::data_dir().unwrap().join("update-staging").exists());
    };

    let mut changed = package.clone();
    *changed.last_mut().unwrap() ^= 1;
    refused(release.clone(), &changed, "SHA-256 verification failed");
    let short = &package[..package.len() - 1];
    refused(release.clone(), short, "size does not match");

    let mut other = release.clone();
    other.daemon.storage_schema += 1;
    refused(other, &package, "its daemon is not 2.0.0");
    let mut other = release.clone();
    other.daemon.version = "3.0.0".to_string();
    refused(other, &package, "instead of 'vtb 3.0.0'");

    let mut desktop = release;
    desktop.distribution = Distribution::Desktop;
    let error = computer.stage(desktop, &package).unwrap_err().to_string();
    assert!(error.contains("A desktop package cannot update"), "{error}");
}

#[test]
#[serial]
fn a_failed_copy_restores_the_previous_release() {
    for desktop in installations() {
        let computer = Computer::new(desktop, 15, Health::Ready);
        computer.claim();
        let files = BundleFiles::of(&computer.installation).unwrap();
        INTERRUPT.set(Some(Box::new(move || {
            let _ = fs::remove_file(files.staged("vtb-scorer"));
        })));
        let applied = computer.apply();
        INTERRUPT.set(None);

        applied.unwrap();
        assert_eq!(computer.assert_whole(), UpdatePhase::Rolled);
    }
}

/// Interrupts the real update after every step that changes something, and
/// again after every step of its first recovery.
#[test]
#[serial]
fn an_update_interrupted_anywhere_ends_with_one_whole_release() {
    // Interruptions are not failures to report.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        if !panic.payload().is::<Interrupted>() {
            report(panic);
        }
    }));

    for (health, schema, expected) in [
        (Health::Ready, 15, UpdatePhase::Done),
        (Health::ReadyOnSecondStart, 15, UpdatePhase::Done),
        (Health::Exits, 15, UpdatePhase::Rolled),
        (Health::Hangs, 14, UpdatePhase::Rolled),
        (Health::Hangs, 15, UpdatePhase::Manual),
    ] {
        for desktop in installations() {
            let mut point = 0;
            let mut interrupted = true;
            while interrupted {
                point += 1;
                let computer = Computer::new(desktop, schema, health);
                computer.claim();
                interrupted = computer.apply_until(point);

                if interrupted {
                    computer.restart();
                    // A different second step for each first one.
                    if computer.apply_until(1 + point * 7 % 11) {
                        computer.restart();
                    }
                    computer.apply().unwrap();
                }
                assert!(!computer.app.borrow().seen.contains(&Seen::Opened));
                computer.finish_in_daemon();
                assert_eq!(computer.assert_whole(), expected, "{health:?} at {point}");
                computer.assert_app_is_current(desktop, interrupted);
            }
            assert!(point > 10, "{health:?} had only {point} steps");
        }
    }
    drop(std::panic::take_hook());
}

#[test]
#[serial]
fn an_update_that_keeps_being_interrupted_goes_back() {
    let computer = Computer::new(false, 14, Health::Ready);
    computer.claim();
    for _ in 0..INSTALL_ATTEMPTS {
        assert!(computer.apply_until(6));
    }
    computer.apply().unwrap();
    assert_eq!(computer.assert_whole(), UpdatePhase::Rolled);
    assert!(
        computer
            .outcome()
            .1
            .unwrap()
            .contains("interrupted 3 times")
    );
}

#[test]
#[serial]
fn an_unfinished_update_excludes_others_until_it_ends() {
    let computer = Computer::new(false, 15, Health::Ready);
    let (release, package) = computer.published();
    computer.stage(release.clone(), &package).unwrap();
    assert!(computer.stage(release.clone(), &package).is_err());

    assert!(reconcile_in_app().is_none(), "the app must leave it alone");

    cancel_waiting_update("a newer release is installed").unwrap();
    assert_eq!(computer.assert_whole(), UpdatePhase::Rolled);
    computer.stage(release, &package).unwrap();

    let mut replacing = computer.journal().load().unwrap().unwrap();
    refuse_while_replacing(&replacing).unwrap();
    replacing.journal = UpdatePhase::Installed;
    assert!(refuse_while_replacing(&replacing).is_err());
}

/// What the new app does with the journal when it starts.
fn reconcile_in_app() -> Option<crate::UpdateRecoveryNotice> {
    let app = crate::RestartedApp {
        version: NEW.to_string(),
        release: release(NEW, 3, 15),
        workspace_restored: true,
        ipc_connected: true,
    };
    let journal = default_update_journal_dir().unwrap();
    crate::reconcile_post_restart_journal(&journal, &app, None, |_| Ok(())).unwrap()
}

#[test]
#[serial]
fn only_an_installed_app_makes_this_a_desktop_installation() {
    let computer = Computer::new(false, 15, Health::Ready);
    for elsewhere in [
        "/Volumes/Vertebrae/Vertebrae.app/Contents/MacOS/Vertebrae",
        "/private/var/folders/x/AppTranslocation/1/d/Vertebrae.app/Contents/MacOS/Vertebrae",
        "/checkout/target/debug/vertebrae-gui",
    ] {
        record_desktop_app(Path::new(elsewhere)).unwrap();
        assert_eq!(Installation::detect().unwrap(), Installation::Headless);
    }

    let app = computer.home.path().join("My Apps/Vertebrae.app");
    record_desktop_app(&app.join("Contents/MacOS/Vertebrae")).unwrap();
    assert!(Installation::detect().is_err(), "the app is missing");
    fs::create_dir_all(&app).unwrap();
    assert_eq!(
        Installation::detect().unwrap(),
        Installation::Desktop { app }
    );
}

#[cfg(target_os = "macos")]
#[test]
#[serial]
fn an_open_app_stays_known_after_it_was_replaced() {
    let computer = Computer::new(true, 15, Health::Ready);
    computer.claim();
    let Installation::Desktop { app } = &computer.installation else {
        panic!("not a Desktop installation");
    };
    let program = app.join("Contents/MacOS/Vertebrae");
    fs::hard_link(std::env::current_exe().unwrap(), &program)
        .or_else(|_| fs::copy(std::env::current_exe().unwrap(), &program).map(drop))
        .unwrap();
    let mut open = Command::new(&program)
        .args(["--ignored", "--exact", "bundle_update::tests::stays_open"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // macOS scans a new program before it appears under its name.
    while !computer.installation.is_open().unwrap() {
        assert!(open.try_wait().unwrap().is_none());
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    computer.apply().unwrap();
    assert_eq!(computer.assert_whole(), UpdatePhase::Done);
    assert!(open.try_wait().unwrap().is_none(), "the app was ended");
    assert!(computer.installation.is_open().unwrap());

    open.kill().unwrap();
    open.wait().unwrap();
    assert!(!computer.installation.is_open().unwrap());
}

/// Run by [`an_open_app_stays_known_after_it_was_replaced`] as the open app.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "only another test runs it"]
fn stays_open() {
    std::thread::sleep(std::time::Duration::from_secs(60));
}

#[cfg(target_os = "macos")]
#[test]
#[serial]
fn an_app_without_a_daemon_is_left_alone_and_the_user_is_told() {
    let computer = Computer::new(true, 15, Health::BreaksBoth);
    computer.claim();
    computer.apply().unwrap();

    let (phase, failure) = computer.outcome();
    assert_eq!(phase, UpdatePhase::Rolled);
    assert_eq!(computer.installed_version(), OLD);
    let failure = failure.unwrap();
    assert!(failure.contains("previous daemon did not start again"));
    assert!(!computer.app_has_to_restart());
    computer.assert_app_is_current(true, false);
}

#[cfg(target_os = "macos")]
#[test]
#[serial]
fn a_closed_app_is_not_opened_by_its_update() {
    let computer = Computer::new(true, 15, Health::Ready);
    computer.app.borrow_mut().open = None;
    computer.claim();
    computer.apply().unwrap();
    computer.finish_in_daemon();

    assert_eq!(computer.assert_whole(), UpdatePhase::Done);
    computer.assert_app_is_current(false, false);
}

/// An app of an earlier release closed before its update was installed.
#[cfg(target_os = "macos")]
#[test]
#[serial]
fn an_app_that_closed_for_its_update_opens_after_it_and_not_before() {
    for health in [Health::Ready, Health::Exits] {
        let computer = Computer::new(true, 15, health);
        computer.app.borrow_mut().open = None;
        computer.claim();
        let mut replacing = computer.journal().load().unwrap().unwrap();
        replacing.bundle.as_mut().unwrap().reopen_app = true;
        replacing.journal = UpdatePhase::Prepared;
        computer.journal().persist(&replacing).unwrap();
        assert!(reopen_closed_app_on(&mut computer.desktop()).is_err());

        replacing.journal = UpdatePhase::Claimed;
        computer.journal().persist(&replacing).unwrap();
        computer.apply().unwrap();
        computer.finish_in_daemon();
        assert_eq!(computer.app.borrow().seen, [Seen::Opened]);
    }
}
