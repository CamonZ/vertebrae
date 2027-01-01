//! Decides whether an update may go back to the previous daemon.
//!
//! A daemon migrates the chat store when it starts and an older one cannot
//! open the result, so going back needs a [`RollbackProof`]. Without one the
//! new components stay installed and the update is finished later.

use std::path::Path;

use crate::binary::BinaryTransaction;
use crate::daemon_control::StoppedDaemon;
use crate::error::InstallerError;
use crate::release::{BinaryRelease, DaemonRelease, inspect_daemon_binary};
use crate::service::ServiceRelaunch;
use crate::update_machine::{StartupDaemonRegistration, UpdateJournalStore, UpdatePhase};

/// The daemon releases involved in replacing the installed components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePlan {
    /// The daemon being installed.
    pub target: DaemonRelease,
    /// The daemon being replaced, when its binary can say what it is.
    pub previous: Option<DaemonRelease>,
    /// What the app that stays installed after a rollback was built with.
    pub app: DaemonRelease,
}

impl ReleasePlan {
    /// Why the previous daemon must not come back, given the committed schema
    /// of the chat store.
    fn check(&self, stored: Result<Option<u32>, InstallerError>) -> Result<&DaemonRelease, String> {
        let previous = self
            .previous
            .as_ref()
            .ok_or("no previous daemon says which storage schemas it supports".to_string())?;
        // An earlier attempt already replaced the daemon that fits this app.
        if previous.is_same_build(&self.target) && !previous.is_same_build(&self.app) {
            return Err("only the new daemon is installed".to_string());
        }
        let stored = stored.map_err(|error| error.to_string())?;
        if !previous.opens_store(stored) {
            return Err(format!(
                "the chat store is at schema {}, and the previous daemon supports up to {}",
                stored.unwrap_or_default(),
                previous.storage_schema
            ));
        }
        if previous.chat_protocol != self.app.chat_protocol
            || previous.storage_schema != self.app.storage_schema
        {
            return Err("the previous daemon cannot serve this app's chats".to_string());
        }
        Ok(previous)
    }
}

type StartDaemon<'a> = dyn FnMut(&DaemonRelease) -> Result<ServiceRelaunch, InstallerError> + 'a;

/// How a caller controls the daemon while its binary is replaced.
pub struct DaemonCallbacks<'a> {
    /// Stop an identified daemon that the service manager does not own.
    pub drain_detached: Box<dyn FnMut() -> Result<(), InstallerError> + 'a>,
    /// Restart the service, succeeding only once its own process proves to be
    /// the given release.
    pub start: Box<StartDaemon<'a>>,
    /// Stop the service and keep every daemon away from the store.
    pub stop: Box<dyn FnMut() -> Result<StoppedDaemon, InstallerError> + 'a>,
    /// Committed schema of the chat store, `None` without a store.
    pub stored_schema: Box<dyn FnMut() -> Result<Option<u32>, InstallerError> + 'a>,
}

impl DaemonCallbacks<'_> {
    pub(crate) fn start_registered(
        &mut self,
        release: &DaemonRelease,
    ) -> Result<u32, InstallerError> {
        match (self.start)(release)? {
            ServiceRelaunch::Restarted { pid } => Ok(pid),
            ServiceRelaunch::NotRegistered => Err(InstallerError::Update {
                reason: "Daemon service registration disappeared before relaunch; no unregistered service was started".to_string(),
            }),
        }
    }
}

/// Which daemon could have opened the store since activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetExposure {
    /// No daemon started because of this: its binary did not change, the old
    /// one still holds the lock, or nothing starts it.
    NeverStarted,
    /// The service manager may have started the new daemon.
    MayHaveRun,
}

/// Evidence that the previous daemon can run again.
///
/// After the new daemon may have run, it also keeps every daemon stopped, so
/// no migration can commit between the check and the restore.
#[derive(Debug)]
pub struct RollbackProof {
    previous: DaemonRelease,
    stopped: Option<StoppedDaemon>,
}

/// Why there is no [`RollbackProof`].
#[derive(Debug)]
pub struct RollbackBlocked {
    pub reason: String,
    /// The new daemon was stopped to find out and has to be started again.
    pub stopped: bool,
}

impl RollbackProof {
    pub fn establish(
        plan: &ReleasePlan,
        exposure: TargetExposure,
        daemon: &mut DaemonCallbacks<'_>,
    ) -> Result<Self, RollbackBlocked> {
        let blocked = |stopped| move |reason| RollbackBlocked { reason, stopped };
        // The schema only grows, so a store that is already too new settles it
        // without disturbing a healthy daemon.
        let previous = plan
            .check((daemon.stored_schema)())
            .map_err(blocked(false))?;
        if exposure == TargetExposure::NeverStarted {
            return Ok(Self {
                previous: previous.clone(),
                stopped: None,
            });
        }
        let stopped = (daemon.stop)().map_err(|error| RollbackBlocked {
            reason: format!("the new daemon could not be stopped: {error}"),
            stopped: true,
        })?;
        let previous = plan
            .check((daemon.stored_schema)())
            .map_err(blocked(true))?;
        Ok(Self {
            previous: previous.clone(),
            stopped: Some(stopped),
        })
    }

    /// Put the previous binaries back, then let daemons start again.
    ///
    /// Returns the release to start when the service was stopped for this.
    pub fn restore(
        self,
        transaction: &BinaryTransaction,
    ) -> Result<Option<DaemonRelease>, InstallerError> {
        self.restore_with(|| transaction.rollback())
    }

    /// [`Self::restore`] for binaries that `put_back` keeps.
    pub(crate) fn restore_with(
        self,
        put_back: impl FnOnce() -> Result<(), InstallerError>,
    ) -> Result<Option<DaemonRelease>, InstallerError> {
        put_back()?;
        let restart = self.stopped.is_some();
        drop(self.stopped);
        Ok(restart.then_some(self.previous))
    }
}

/// Refuse to replace the installed components with the ones bundled in `app`
/// when that could strand a newer daemon or an unfinished update.
pub fn guard_bundled_components(
    journal_root: &Path,
    app: &DaemonRelease,
    staged: &BinaryRelease,
    stored: Result<Option<u32>, InstallerError>,
) -> Result<(), InstallerError> {
    let held = |reason: String| InstallerError::UpdateHeld { reason };
    let stored = stored?;
    if !app.opens_store(stored) {
        return Err(held(format!(
            "Your chats are at storage schema {}, and this app supports up to {}. Install the current Vertebrae release.",
            stored.unwrap_or_default(),
            app.storage_schema
        )));
    }
    let BinaryRelease::Known(staged) = staged else {
        return Ok(());
    };
    if staged.storage_schema > app.storage_schema {
        return Err(held(format!(
            "The installed daemon {} is newer than this app. Install that update again.",
            staged.version
        )));
    }
    let pending = UpdateJournalStore::open(journal_root)?
        .load()?
        .filter(|record| !record.journal.is_terminal() && record.journal != UpdatePhase::Undo)
        .and_then(|record| record.target);
    match pending {
        Some(target) if target.is_same_build(staged) && !target.is_same_build(app) => {
            Err(held(format!(
                "The update to {} is not finished. Install it again from Settings > Updates.",
                target.version
            )))
        }
        _ => Ok(()),
    }
}

/// [`guard_bundled_components`] for this user's installation.
pub fn guard_installed_components(app: &DaemonRelease) -> Result<BinaryRelease, InstallerError> {
    let staged = inspect_daemon_binary(&crate::data_bin_dir()?.join(crate::DAEMON_BIN))?;
    guard_bundled_components(
        &crate::default_update_journal_dir()?,
        app,
        &staged,
        crate::chat_store::stored_schema(&crate::data_dir()?),
    )?;
    Ok(staged)
}

/// What a startup refresh replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshScope {
    /// Whether the bundled daemon is among the replaced binaries.
    pub replaces_daemon: bool,
    pub registration: StartupDaemonRegistration,
}

/// Install the components bundled with the running app and restart the
/// registered daemon on them, going back only when that is proven safe.
pub fn finish_startup_refresh(
    transaction: BinaryTransaction,
    scope: RefreshScope,
    plan: &ReleasePlan,
    daemon: &mut DaemonCallbacks<'_>,
) -> Result<(), InstallerError> {
    let registration = scope.registration;
    let registered =
        scope.replaces_daemon && registration != StartupDaemonRegistration::NotRegistered;
    let exposure = if registered {
        TargetExposure::MayHaveRun
    } else {
        TargetExposure::NeverStarted
    };
    if let Err(error) = transaction.apply() {
        return Err(undo_refresh(&transaction, error, exposure, plan, daemon));
    }
    if registered
        && registration == StartupDaemonRegistration::InstalledUnloaded
        && let Err(error) = (daemon.drain_detached)()
    {
        let exposure = TargetExposure::NeverStarted;
        return Err(undo_refresh(&transaction, error, exposure, plan, daemon));
    }
    if registered && let Err(error) = daemon.start_registered(&plan.target) {
        return Err(undo_refresh(&transaction, error, exposure, plan, daemon));
    }
    transaction.commit();
    Ok(())
}

fn undo_refresh(
    transaction: &BinaryTransaction,
    failure: InstallerError,
    exposure: TargetExposure,
    plan: &ReleasePlan,
    daemon: &mut DaemonCallbacks<'_>,
) -> InstallerError {
    let proof = match RollbackProof::establish(plan, exposure, daemon) {
        Ok(proof) => proof,
        Err(blocked) => {
            return InstallerError::UpdateHeld {
                reason: held_reason(&failure, &blocked, plan, daemon),
            };
        }
    };
    let restored = match proof.restore(transaction) {
        Ok(restored) => restored,
        Err(error) => {
            return InstallerError::Update {
                reason: format!("{failure}; managed component rollback also failed: {error}"),
            };
        }
    };
    if let Some(previous) = restored
        && let Err(error) = daemon.start_registered(&previous)
    {
        return InstallerError::Update {
            reason: format!(
                "{failure}; previous binaries were restored, but the daemon service could not be restored: {error}"
            ),
        };
    }
    failure
}

/// Explain why the new components stay, after starting their daemon again if
/// the check stopped it.
pub(crate) fn held_reason(
    failure: &InstallerError,
    blocked: &RollbackBlocked,
    plan: &ReleasePlan,
    daemon: &mut DaemonCallbacks<'_>,
) -> String {
    let mut reason = format!(
        "{failure}. The previous version was not restored: {}.",
        blocked.reason
    );
    if blocked.stopped
        && let Err(error) = daemon.start_registered(&plan.target)
    {
        reason.push_str(&format!(" The new daemon is not running: {error}"));
    }
    reason
}

/// A daemon service that lives in memory, for update tests.
#[cfg(test)]
pub(crate) mod fake {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    pub(crate) fn release(version: &str, chat_protocol: u32, storage_schema: u32) -> DaemonRelease {
        DaemonRelease {
            document: crate::release::RELEASE_DOCUMENT_VERSION,
            version: version.to_string(),
            build: "build".to_string(),
            readiness_probe: 1,
            chat_protocol,
            storage_schema,
        }
    }

    /// Old and new releases at the given chat protocols and storage schemas.
    pub(crate) fn plan(old: (u32, u32), new: (u32, u32)) -> ReleasePlan {
        ReleasePlan {
            target: release("2.0.0", new.0, new.1),
            previous: Some(release("1.0.0", old.0, old.1)),
            app: release("1.0.0", old.0, old.1),
        }
    }

    #[derive(Default)]
    pub(crate) struct Service {
        pub stored: Option<u32>,
        pub running: Option<String>,
        pub events: Vec<String>,
        /// Versions whose start fails after they migrated the store.
        pub broken: Vec<&'static str>,
        /// Versions that exit before they open the store.
        pub rejected: Vec<&'static str>,
        pub drain_error: Option<&'static str>,
        pub stop_error: bool,
        /// Schema committed by a migration while the service is stopping.
        pub migrates_until_stopped: Option<u32>,
        pub unreadable_store: bool,
    }

    pub(crate) struct Fake {
        pub service: Rc<RefCell<Service>>,
        dir: tempfile::TempDir,
    }

    fn failure(reason: &str) -> InstallerError {
        InstallerError::ServiceHealth {
            reason: reason.to_string(),
        }
    }

    impl Fake {
        pub(crate) fn new(service: Service) -> Self {
            Self {
                service: Rc::new(RefCell::new(service)),
                dir: tempfile::tempdir().unwrap(),
            }
        }

        pub(crate) fn lock_path(&self) -> std::path::PathBuf {
            self.dir.path().join(crate::DAEMON_HOST_LOCK_FILENAME)
        }

        pub(crate) fn callbacks(&self) -> DaemonCallbacks<'static> {
            let [drained, started, stopped, read] =
                std::array::from_fn(|_| Rc::clone(&self.service));
            let lock = self.lock_path();
            let start_lock = lock.clone();
            DaemonCallbacks {
                drain_detached: Box::new(move || {
                    let mut service = drained.borrow_mut();
                    service.events.push("drain".to_string());
                    service
                        .drain_error
                        .map_or(Ok(()), |error| Err(failure(error)))
                }),
                start: Box::new(move |release| {
                    assert!(
                        crate::host_lock_is_free(&start_lock).unwrap(),
                        "a daemon cannot start while the update holds its lock"
                    );
                    let mut service = started.borrow_mut();
                    service.events.push(format!("start {}", release.version));
                    if service.rejected.contains(&release.version.as_str()) {
                        return Err(failure("launch constraint violation"));
                    }
                    assert!(
                        release.opens_store(service.stored),
                        "started {release} on schema {:?}",
                        service.stored
                    );
                    service.stored = Some(release.storage_schema);
                    if service.broken.contains(&release.version.as_str()) {
                        return Err(failure("not ready"));
                    }
                    service.running = Some(release.version.clone());
                    Ok(ServiceRelaunch::Restarted { pid: 73 })
                }),
                stop: Box::new(move || {
                    let mut service = stopped.borrow_mut();
                    service.events.push("stop".to_string());
                    if service.stop_error {
                        return Err(failure("still running"));
                    }
                    if let Some(schema) = service.migrates_until_stopped.take() {
                        service.stored = Some(schema);
                    }
                    service.running = None;
                    StoppedDaemon::hold(&lock)
                }),
                stored_schema: Box::new(move || {
                    let service = read.borrow();
                    if service.unreadable_store {
                        return Err(failure("chat store is unreadable"));
                    }
                    Ok(service.stored)
                }),
            }
        }
    }

    /// Points `HOME` at a temporary directory with `vtb-daemon` installed.
    pub(crate) struct Installation {
        home: tempfile::TempDir,
        previous: Option<std::ffi::OsString>,
        pub staged: std::path::PathBuf,
        source: std::path::PathBuf,
    }

    impl Installation {
        /// Callers must be `serial_test::serial`.
        pub(crate) fn new() -> Self {
            let home = tempfile::tempdir().unwrap();
            let previous = std::env::var_os("HOME");
            // SAFETY: callers are serialized.
            unsafe { std::env::set_var("HOME", home.path()) };
            let old = home.path().join("old-daemon");
            std::fs::write(&old, b"old").unwrap();
            let source = home.path().join("new-daemon");
            std::fs::write(&source, b"new").unwrap();
            Self {
                staged: crate::install_binary(crate::DAEMON_BIN, &old).unwrap(),
                home,
                previous,
                source,
            }
        }

        pub(crate) fn path(&self) -> &Path {
            self.home.path()
        }

        pub(crate) fn prepare(&self) -> Result<BinaryTransaction, InstallerError> {
            BinaryTransaction::prepare(&[(crate::DAEMON_BIN, &self.source)])
        }

        pub(crate) fn installed(&self) -> String {
            std::fs::read_to_string(&self.staged).unwrap()
        }
    }

    impl Drop for Installation {
        fn drop(&mut self) {
            // SAFETY: callers are serialized.
            match &self.previous {
                Some(home) => unsafe { std::env::set_var("HOME", home) },
                None => unsafe { std::env::remove_var("HOME") },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Fake, Installation, Service, plan, release};
    use super::*;
    use crate::update_machine::DurableJournalRecord;

    fn at_schema(schema: u32) -> Service {
        Service {
            stored: Some(schema),
            ..Service::default()
        }
    }

    fn establish(plan: &ReleasePlan, exposure: TargetExposure, fake: &Fake) -> Result<(), String> {
        RollbackProof::establish(plan, exposure, &mut fake.callbacks())
            .map(drop)
            .map_err(|blocked| blocked.reason)
    }

    #[test]
    fn going_back_requires_a_previous_daemon_that_can_serve_the_store_and_the_app() {
        let same = plan((3, 11), (4, 11));
        let fake = Fake::new(at_schema(11));
        establish(&same, TargetExposure::MayHaveRun, &fake).unwrap();
        assert_eq!(fake.service.borrow().events, ["stop"]);

        let unknown = ReleasePlan {
            previous: None,
            ..same.clone()
        };
        let mismatched = ReleasePlan {
            app: release("1.0.0", 2, 11),
            ..same.clone()
        };
        for (plan, expected) in [
            (&unknown, "no previous daemon says which storage schemas"),
            (&mismatched, "cannot serve this app's chats"),
        ] {
            for exposure in [TargetExposure::NeverStarted, TargetExposure::MayHaveRun] {
                let fake = Fake::new(at_schema(11));
                let reason = establish(plan, exposure, &fake).unwrap_err();
                assert!(reason.contains(expected), "{reason}");
                assert!(fake.service.borrow().events.is_empty());
            }
        }

        let unreadable = Fake::new(Service {
            unreadable_store: true,
            ..Service::default()
        });
        let reason = establish(&same, TargetExposure::MayHaveRun, &unreadable).unwrap_err();
        assert!(reason.contains("unreadable"), "{reason}");
    }

    #[test]
    fn an_advanced_store_blocks_going_back_without_stopping_the_new_daemon() {
        // The legacy 9 -> 11 incident, including every intermediate commit.
        for stored in [10, 11] {
            let fake = Fake::new(at_schema(stored));
            let reason =
                establish(&plan((2, 9), (3, 11)), TargetExposure::MayHaveRun, &fake).unwrap_err();
            assert!(reason.contains(&format!("schema {stored}")), "{reason}");
            assert!(fake.service.borrow().events.is_empty());
        }
    }

    #[test]
    fn a_migration_committed_while_stopping_blocks_going_back() {
        let fake = Fake::new(Service {
            migrates_until_stopped: Some(10),
            ..at_schema(9)
        });
        let blocked = RollbackProof::establish(
            &plan((3, 9), (3, 11)),
            TargetExposure::MayHaveRun,
            &mut fake.callbacks(),
        )
        .unwrap_err();
        assert!(blocked.stopped);
        assert!(blocked.reason.contains("schema 10"), "{}", blocked.reason);
        assert!(crate::host_lock_is_free(&fake.lock_path()).unwrap());
    }

    #[test]
    fn a_proof_keeps_every_daemon_out_until_the_binaries_are_restored() {
        let fake = Fake::new(at_schema(11));
        let proof = RollbackProof::establish(
            &plan((3, 11), (4, 11)),
            TargetExposure::MayHaveRun,
            &mut fake.callbacks(),
        )
        .unwrap();
        assert!(!crate::host_lock_is_free(&fake.lock_path()).unwrap());
        let restart = proof
            .restore(&BinaryTransaction::activate(&[]).unwrap())
            .unwrap();
        assert_eq!(restart.unwrap().version, "1.0.0");
        assert!(crate::host_lock_is_free(&fake.lock_path()).unwrap());
    }

    #[test]
    fn a_daemon_that_cannot_be_stopped_is_not_replaced() {
        let fake = Fake::new(Service {
            stop_error: true,
            ..at_schema(11)
        });
        let blocked = RollbackProof::establish(
            &plan((3, 11), (4, 11)),
            TargetExposure::MayHaveRun,
            &mut fake.callbacks(),
        )
        .unwrap_err();
        assert!(blocked.stopped);
        assert!(blocked.reason.contains("could not be stopped"));
    }

    fn refresh(
        installation: &Installation,
        fake: &Fake,
        registration: StartupDaemonRegistration,
        plan: &ReleasePlan,
    ) -> Result<(), InstallerError> {
        finish_startup_refresh(
            installation.prepare().unwrap(),
            RefreshScope {
                replaces_daemon: true,
                registration,
            },
            plan,
            &mut fake.callbacks(),
        )
    }

    #[test]
    #[serial_test::serial]
    fn startup_refresh_restarts_only_a_registered_daemon_and_drains_a_detached_one() {
        use StartupDaemonRegistration::{InstalledUnloaded, Loaded, NotRegistered};
        let expected: [(_, &[&str]); 3] = [
            (NotRegistered, &[]),
            (Loaded, &["start 2.0.0"]),
            (InstalledUnloaded, &["drain", "start 2.0.0"]),
        ];
        for (registration, events) in expected {
            let installation = Installation::new();
            let fake = Fake::new(at_schema(11));
            refresh(&installation, &fake, registration, &plan((3, 11), (3, 11))).unwrap();
            assert_eq!(installation.installed(), "new");
            assert_eq!(fake.service.borrow().events, events);
        }
    }

    #[test]
    #[serial_test::serial]
    fn a_failed_startup_refresh_goes_back_when_the_previous_daemon_still_fits() {
        for restored_starts in [true, false] {
            let installation = Installation::new();
            let fake = Fake::new(Service {
                rejected: if restored_starts {
                    vec!["2.0.0"]
                } else {
                    vec!["2.0.0", "1.0.0"]
                },
                ..at_schema(9)
            });
            let error = refresh(
                &installation,
                &fake,
                StartupDaemonRegistration::Loaded,
                &plan((3, 9), (3, 11)),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("launch constraint violation"), "{error}");
            assert_eq!(
                error.contains("could not be restored"),
                !restored_starts,
                "{error}"
            );
            assert_eq!(installation.installed(), "old");
            assert_eq!(
                fake.service.borrow().events,
                ["start 2.0.0", "stop", "start 1.0.0"]
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn a_startup_refresh_that_migrated_keeps_the_new_daemon() {
        let installation = Installation::new();
        let fake = Fake::new(Service {
            broken: vec!["2.0.0"],
            ..at_schema(9)
        });
        let error = refresh(
            &installation,
            &fake,
            StartupDaemonRegistration::Loaded,
            &plan((3, 9), (3, 11)),
        )
        .unwrap_err();
        assert!(matches!(error, InstallerError::UpdateHeld { .. }));
        assert_eq!(installation.installed(), "new");
        assert_eq!(fake.service.borrow().events, ["start 2.0.0"]);
    }

    #[test]
    #[serial_test::serial]
    fn an_unidentified_lock_holder_is_never_replaced_or_followed_by_a_start() {
        let installation = Installation::new();
        let fake = Fake::new(Service {
            drain_error: Some("Refusing to stop unidentified process"),
            ..at_schema(11)
        });
        let error = refresh(
            &installation,
            &fake,
            StartupDaemonRegistration::InstalledUnloaded,
            &plan((3, 11), (3, 11)),
        )
        .unwrap_err();
        assert!(error.to_string().contains("unidentified process"));
        assert_eq!(installation.installed(), "old");
        assert_eq!(fake.service.borrow().events, ["drain"]);
    }

    #[test]
    fn a_failed_check_restarts_the_daemon_it_stopped() {
        let fake = Fake::new(Service {
            migrates_until_stopped: Some(10),
            ..at_schema(9)
        });
        let plan = plan((3, 9), (3, 11));
        let mut daemon = fake.callbacks();
        let blocked =
            RollbackProof::establish(&plan, TargetExposure::MayHaveRun, &mut daemon).unwrap_err();
        let failure = InstallerError::Update {
            reason: "app not replaced".to_string(),
        };
        let reason = held_reason(&failure, &blocked, &plan, &mut daemon);
        assert!(reason.contains("app not replaced"), "{reason}");
        assert!(!reason.contains("not running"), "{reason}");
        assert_eq!(fake.service.borrow().events, ["stop", "start 2.0.0"]);
        assert_eq!(fake.service.borrow().running.as_deref(), Some("2.0.0"));
    }

    fn guard(
        app: &DaemonRelease,
        staged: &BinaryRelease,
        stored: Option<u32>,
        journal: Option<(UpdatePhase, Option<DaemonRelease>)>,
    ) -> Result<(), String> {
        let dir = tempfile::tempdir().unwrap();
        if let Some((phase, target)) = journal {
            let mut record = DurableJournalRecord::new("tx");
            record.journal = phase;
            record.target = target;
            UpdateJournalStore::open(dir.path())
                .unwrap()
                .persist(&record)
                .unwrap();
        }
        guard_bundled_components(dir.path(), app, staged, Ok(stored))
            .map_err(|error| error.to_string())
    }

    #[test]
    fn an_old_app_does_not_put_its_components_over_a_newer_daemon_or_store() {
        let app = release("1.0.0", 2, 9);
        let target = release("2.0.0", 3, 11);
        let staged = BinaryRelease::Known(target.clone());

        for staged in [
            BinaryRelease::Legacy,
            BinaryRelease::Unrunnable("missing".to_string()),
            staged.clone(),
        ] {
            let error = guard(&app, &staged, Some(10), None).unwrap_err();
            assert!(error.contains("schema 10"), "{error}");
        }
        // The new daemon is installed but has not migrated yet.
        let error = guard(&app, &staged, Some(9), None).unwrap_err();
        assert!(error.contains("newer than this app"), "{error}");
        // The app that belongs to it may refresh.
        guard(&target, &staged, Some(11), None).unwrap();
        // An unreadable store is unknown, not empty.
        let dir = tempfile::tempdir().unwrap();
        let unreadable = Err(InstallerError::Update {
            reason: "unreadable".to_string(),
        });
        assert!(guard_bundled_components(dir.path(), &app, &staged, unreadable).is_err());
    }

    #[test]
    fn an_unfinished_protocol_only_update_is_not_replaced_by_the_old_app() {
        let app = release("1.0.0", 2, 11);
        let target = release("2.0.0", 3, 11);
        let staged = BinaryRelease::Known(target.clone());
        let old = BinaryRelease::Known(app.clone());
        let journal = |phase| Some((phase, Some(target.clone())));

        for phase in [
            UpdatePhase::Prepared,
            UpdatePhase::Installed,
            UpdatePhase::Reserved,
            UpdatePhase::Launched,
        ] {
            let error = guard(&app, &staged, Some(11), journal(phase)).unwrap_err();
            assert!(error.contains("not finished"), "{phase:?}: {error}");
            guard(&target, &staged, Some(11), journal(phase)).unwrap();
            guard(&app, &old, Some(11), journal(phase)).unwrap();
        }
        // A rollback that was already proven safe may be finished.
        for phase in [UpdatePhase::Undo, UpdatePhase::Rolled, UpdatePhase::Done] {
            guard(&app, &staged, Some(11), journal(phase)).unwrap();
        }
        // Journals of older updaters name no target.
        guard(
            &app,
            &staged,
            Some(11),
            Some((UpdatePhase::Installed, None)),
        )
        .unwrap();
    }
}
