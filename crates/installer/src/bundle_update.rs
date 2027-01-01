//! Replaces a whole installation, including the daemon that asked for it, with
//! one verified release package.
//!
//! The running daemon stages the package and records the update as `Claimed`.
//! [`apply_pending_update`] then runs in a process of its own, because the
//! daemon it stops could not finish the job:
//!
//! ```text
//! Claimed -> Prepared (previous tools kept) -> Installed (all files new) -> Done
//!               \-> Undo -> Rolled (all files old) | Manual (all files new)
//! ```
//!
//! Every phase is durable and can be run again from its start, so an update
//! that was interrupted anywhere continues with the next
//! [`apply_pending_update`]. Whether the previous daemon may return is decided
//! in [`crate::rollback`].
//!
//! An app that closed for the update opens again at most once. The journal
//! remembers that it waits, and forgets it just before the app opens.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::bundle::{TOOLS, check_tool, inspect_service, service_callbacks};
use crate::bundle_files::{BundleFiles, run};
use crate::bundle_manifest::{BundleRelease, Distribution};
use crate::components::DAEMON_BIN;
use crate::daemon_control::{LocalServerProbe, ServiceReplacer};
use crate::disk::{available_space, sha256_file};
use crate::error::InstallerError;
use crate::manifest::{MIN_FREE_SPACE, is_managed_or_absent, verify_artifact_digest};
use crate::release::{BinaryRelease, DaemonRelease, inspect_daemon_binary};
use crate::rollback::{DaemonCallbacks, ReleasePlan, RollbackProof, TargetExposure};
use crate::update_machine::{
    DurableJournalRecord, UpdateJournalStore, UpdatePhase, default_update_journal_dir,
};

const APP_IDENTIFIER: &str = "com.vertebrae.app";
/// Holds the path of the installed app, which the app records when it starts.
const DESKTOP_APP_FILENAME: &str = "desktop-app";
/// Starts of a daemon before its failure counts.
const START_ATTEMPTS: u8 = 2;
/// Interrupted attempts to install the new files before going back.
const INSTALL_ATTEMPTS: u8 = 3;
/// Disk space for the unpacked package, the previous tools and the installed
/// copy, as a multiple of the compressed package.
const UNPACKED_FACTOR: u64 = 10;

/// What this machine has installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Installation {
    Headless,
    Desktop { app: PathBuf },
}

impl Installation {
    /// Desktop once its app has run here, and headless otherwise.
    pub fn detect() -> Result<Self, InstallerError> {
        let record = crate::data_dir()?.join(DESKTOP_APP_FILENAME);
        let app = match std::fs::read_to_string(&record) {
            Ok(app) => PathBuf::from(app),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::Headless);
            }
            Err(error) => return Err(failed("read where Vertebrae.app is", error)),
        };
        if !app.is_dir() {
            return Err(InstallerError::Update {
                reason: format!(
                    "Vertebrae.app is no longer at {}. Open it once, so it can be updated too",
                    app.display()
                ),
            });
        }
        Ok(Self::Desktop { app })
    }

    pub const fn distribution(&self) -> Distribution {
        match self {
            Self::Headless => Distribution::Headless,
            Self::Desktop { .. } => Distribution::Desktop,
        }
    }

    /// Whether a process runs from inside the app that would be replaced.
    pub fn is_open(&self) -> Result<bool, InstallerError> {
        let Self::Desktop { app } = self else {
            return Ok(false);
        };
        let processes = run(Command::new("/bin/ps").args(["-axww", "-o", "comm="]))?;
        let resolved = app.canonicalize().unwrap_or_else(|_| app.clone());
        Ok(processes
            .lines()
            .map(Path::new)
            .any(|program| program.starts_with(app) || program.starts_with(&resolved)))
    }
}

/// Remember the app that `executable` belongs to, so the daemon updates it
/// together with the tools. Copies that are not installed are ignored.
pub fn record_desktop_app(executable: &Path) -> Result<(), InstallerError> {
    let Some(app) = installed_app(executable) else {
        return Ok(());
    };
    let Some(path) = app.to_str() else {
        return Ok(());
    };

    let record = crate::data_dir()?.join(DESKTOP_APP_FILENAME);
    if std::fs::read_to_string(&record).is_ok_and(|recorded| recorded == path) {
        return Ok(());
    }
    std::fs::create_dir_all(crate::data_dir()?)
        .and_then(|()| std::fs::write(&record, path))
        .map_err(|error| failed("record where Vertebrae.app is", error))
}

/// `<app>/Contents/MacOS/<executable>`, unless the app runs from a disk image
/// or from where macOS isolates a download.
fn installed_app(executable: &Path) -> Option<&Path> {
    let app = executable.ancestors().nth(3)?;
    let installed = app.extension().is_some_and(|extension| extension == "app")
        && executable.starts_with(app.join("Contents/MacOS"))
        && !app.starts_with("/Volumes")
        && !app
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation");
    installed.then_some(app)
}

/// The part of the update journal that only a bundle update has. The journal's
/// `target` is the release being installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleUpdate {
    pub installation: Installation,
    pub previous: DaemonRelease,
    /// What the replaced app was built with. Without one, the previous tools
    /// only have to fit each other.
    app: DaemonRelease,
    /// Why the update did not end with the new release installed and healthy.
    pub failure: Option<String>,
    /// Whether the app closed for this update and has to be opened again.
    #[serde(default)]
    pub reopen_app: bool,
}

type OpenApp<'a> = dyn FnMut(&Path) -> Result<(), InstallerError> + 'a;

/// What an update shows to the user who waits for the app.
struct Desktop<'a> {
    open: Box<OpenApp<'a>>,
    /// Say why the app stays closed.
    report: Box<dyn FnMut(&str) + 'a>,
}

/// The daemon's latest update of this installation, finished or not.
pub fn latest_update() -> Result<Option<(UpdatePhase, DaemonRelease, BundleUpdate)>, InstallerError>
{
    let record = UpdateJournalStore::open(default_update_journal_dir()?)?.load()?;
    Ok(record.and_then(|record| Some((record.journal, record.target?, record.bundle?))))
}

/// Whether a process is carrying out an update now.
pub fn is_being_applied() -> Result<bool, InstallerError> {
    let lock = UpdateJournalStore::open(default_update_journal_dir()?)?.lock_path();
    crate::host_lock_is_free(&lock).map(|free| !free)
}

/// Note that the app closes now, so the waiting update can be installed, and
/// has to be opened again after that.
pub fn expect_app_to_close() -> Result<(), InstallerError> {
    let mut store = UpdateJournalStore::open(default_update_journal_dir()?)?;
    store.try_acquire_claim_lock()?;
    let mut record = store
        .load()?
        .filter(|record| record.journal == UpdatePhase::Claimed);
    let waiting = record.as_mut().and_then(|record| record.bundle.as_mut());
    let Some(
        bundle @ BundleUpdate {
            installation: Installation::Desktop { .. },
            ..
        },
    ) = waiting
    else {
        return Err(InstallerError::Update {
            reason: "No update waits for Vertebrae to close".to_string(),
        });
    };

    bundle.reopen_app = true;
    record.map_or(Ok(()), |record| store.persist(&record))
}

/// Open the app that closed for an update, unless that happened already. Only
/// for a daemon that serves the app, while no files are being replaced.
pub fn reopen_closed_app() -> Result<(), InstallerError> {
    reopen_closed_app_on(&mut Desktop::of_this_user())
}

fn reopen_closed_app_on(desktop: &mut Desktop<'_>) -> Result<(), InstallerError> {
    let mut store = UpdateJournalStore::open(default_update_journal_dir()?)?;
    store.try_acquire_claim_lock()?;
    let Some(mut record) = store.load()? else {
        return Ok(());
    };
    refuse_while_replacing(&record)?;

    match record.bundle.as_mut() {
        Some(bundle) if bundle.reopen_app => {
            bundle.reopen_app = false;
            let installation = bundle.installation.clone();
            store.persist(&record)?;
            desktop.open(&installation);
            Ok(())
        }
        Some(_) | None => Ok(()),
    }
}

impl Desktop<'_> {
    fn of_this_user() -> Self {
        Self {
            open: Box::new(|app| run(Command::new("open").arg(app)).map(drop)),
            report: Box::new(show_alert),
        }
    }

    fn open(&mut self, installation: &Installation) {
        if let Installation::Desktop { app } = installation
            && let Err(error) = (self.open)(app)
        {
            (self.report)(&format!("Vertebrae was not opened again: {error}"));
        }
    }
}

/// Tell the user without the app, and do not wait until they have read it.
fn show_alert(message: &str) {
    let shown = Command::new("osascript")
        .args(["-e", "on run argv"])
        .args([
            "-e",
            "display alert \"Vertebrae could not be updated\" message (item 1 of argv) as critical",
        ])
        .args(["-e", "end run", "--"])
        .arg(message)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Err(error) = shown {
        eprintln!("Could not show an alert: {error}");
    }
    eprintln!("{message}");
}

/// Refuse to start another update over one that is replacing files.
pub(crate) fn refuse_while_replacing(record: &DurableJournalRecord) -> Result<(), InstallerError> {
    match record.journal {
        UpdatePhase::Prepared | UpdatePhase::Installed | UpdatePhase::Undo
            if record.bundle.is_some() =>
        {
            Err(InstallerError::Update {
                reason: "vtb-daemon is still installing an update".to_string(),
            })
        }
        UpdatePhase::Idle
        | UpdatePhase::Claimed
        | UpdatePhase::Prepared
        | UpdatePhase::Installed
        | UpdatePhase::Undo
        | UpdatePhase::Reserved
        | UpdatePhase::Launched
        | UpdatePhase::Done
        | UpdatePhase::Manual
        | UpdatePhase::Deferred
        | UpdatePhase::Rolled => Ok(()),
    }
}

/// End an unfinished bundle update after a complete installation by hand.
pub(crate) fn replaced_by_installation(store: &UpdateJournalStore) -> Result<(), InstallerError> {
    // Without its app, this is no longer a Desktop installation.
    if Installation::detect().is_err() {
        let _ = std::fs::remove_file(crate::data_dir()?.join(DESKTOP_APP_FILENAME));
    }
    end_claimed_or_later(store, "another release was installed instead")
}

/// Remove the files of an update that was interrupted after it ended.
pub fn remove_leftovers() -> Result<(), InstallerError> {
    let mut store = UpdateJournalStore::open(default_update_journal_dir()?)?;
    store.try_acquire_claim_lock()?;
    let ended = store
        .load()?
        .filter(|record| record.journal.is_terminal())
        .and_then(|record| record.bundle);
    if let Some(bundle) = ended {
        BundleFiles::of(&bundle.installation)?.clean_up();
    }
    Ok(())
}

/// Drop an update that waits to be installed.
pub fn cancel_waiting_update(reason: &str) -> Result<(), InstallerError> {
    let mut store = UpdateJournalStore::open(default_update_journal_dir()?)?;
    store.try_acquire_claim_lock()?;
    let waits = store
        .load()?
        .is_some_and(|record| record.journal == UpdatePhase::Claimed);
    if waits {
        end_claimed_or_later(&store, reason)?;
    }
    Ok(())
}

fn end_claimed_or_later(store: &UpdateJournalStore, reason: &str) -> Result<(), InstallerError> {
    let Some(mut record) = store.load()? else {
        return Ok(());
    };
    let finished = record.journal.is_terminal();
    let Some(bundle) = record.bundle.as_mut().filter(|_| !finished) else {
        return Ok(());
    };

    bundle.failure = Some(reason.to_string());
    let files = BundleFiles::of(&bundle.installation)?;
    record.journal = UpdatePhase::Rolled;
    store.persist(&record)?;
    files.clean_up();
    Ok(())
}

/// Room for one verified package. Holds the update lock, so no other update
/// starts until the staging is finished or dropped, which removes its files.
pub struct BundleStaging {
    store: UpdateJournalStore,
    files: BundleFiles,
    installation: Installation,
    release: BundleRelease,
    previous: DaemonRelease,
    recorded: bool,
}

impl Drop for BundleStaging {
    fn drop(&mut self) {
        if !self.recorded {
            self.files.clean_up();
        }
    }
}

impl BundleStaging {
    /// Check that `installation` can be updated to `release`.
    pub fn begin(
        installation: Installation,
        release: BundleRelease,
    ) -> Result<Self, InstallerError> {
        let refused = |reason: String| InstallerError::Update { reason };
        if installation.distribution() != release.distribution {
            return Err(refused(format!(
                "A {} package cannot update this installation",
                release.distribution.name()
            )));
        }

        let mut store = UpdateJournalStore::open(default_update_journal_dir()?)?;
        store.try_acquire_claim_lock()?;
        if store.load()?.is_some_and(|record| {
            !record.journal.is_terminal() && record.journal != UpdatePhase::Idle
        }) {
            return Err(refused("Another update is not finished yet".to_string()));
        }

        for tool in TOOLS {
            if !is_managed_or_absent(tool)? {
                return Err(refused(format!("{tool} was not installed by Vertebrae")));
            }
        }
        let installed = inspect_daemon_binary(&crate::data_bin_dir()?.join(DAEMON_BIN))?;
        let BinaryRelease::Known(previous) = installed else {
            return Err(refused(
                "The installed daemon does not say what it is".to_string(),
            ));
        };

        let files = BundleFiles::of(&installation)?;
        files.start_over()?;
        files.require_space(release.artifact.size)?;
        Ok(Self {
            store,
            files,
            installation,
            release,
            previous,
            recorded: false,
        })
    }

    /// Where the package has to be downloaded to.
    pub fn package_path(&self) -> PathBuf {
        self.files.archive()
    }

    /// Verify and unpack the downloaded package, and record the update. Nothing
    /// installed has changed yet.
    pub fn finish(mut self) -> Result<(), InstallerError> {
        let archive = self.files.archive();
        let inspect = |error| failed("read the downloaded package", error);
        let size = std::fs::metadata(&archive).map_err(inspect)?.len();
        let digest = sha256_file(&archive).map_err(inspect)?;
        let name = self.release.distribution.name();
        verify_artifact_digest(name, &self.release.artifact, size, &digest)?;

        self.files.unpack()?;
        let target = &self.release.daemon;
        self.files.check(target)?;

        let app = match &self.installation {
            Installation::Headless => None,
            Installation::Desktop { app } => {
                inspect_daemon_binary(&app.join("Contents/MacOS").join(DAEMON_BIN))?.known()
            }
        };
        let mut record = DurableJournalRecord::new(uuid::Uuid::new_v4());
        record.journal = UpdatePhase::Claimed;
        record.expected_version = Some(target.version.clone());
        record.target = Some(target.clone());
        record.bundle = Some(BundleUpdate {
            installation: self.installation.clone(),
            previous: self.previous.clone(),
            app: app.unwrap_or_else(|| self.previous.clone()),
            failure: None,
            reopen_app: false,
        });
        persist_synced(&self.store, &record)?;
        self.recorded = true;
        Ok(())
    }
}

/// Install the recorded update, or finish one that was interrupted.
///
/// Must not run as a child the service manager ends together with the daemon.
/// A daemon counts as started only once it also passes `serves_clients`. An
/// error leaves the update unfinished, to be tried again.
pub fn apply_pending_update(serves_clients: LocalServerProbe) -> Result<(), InstallerError> {
    let mut store = UpdateJournalStore::open(default_update_journal_dir()?)?;
    store.try_acquire_claim_lock()?;
    let Some(record) = store.load()?.filter(|record| !record.journal.is_terminal()) else {
        return Ok(());
    };
    if record.bundle.is_none() {
        return Ok(());
    }

    let replacer = ServiceReplacer::new(inspect_service()?)?.with_client_probe(serves_clients);
    let daemon = service_callbacks(replacer)?;
    Replacement::new(store, record, daemon, Desktop::of_this_user())?.finish()
}

fn persist_synced(
    store: &UpdateJournalStore,
    record: &DurableJournalRecord,
) -> Result<(), InstallerError> {
    // The record promises that the files it describes survive a power loss,
    // which no test simulates.
    if !cfg!(test) {
        run(&mut Command::new("sync"))?;
    }
    store.persist(record)
}

/// Keeps the previous and the new release apart while files are replaced.
struct Replacement<'a> {
    store: UpdateJournalStore,
    record: DurableJournalRecord,
    plan: ReleasePlan,
    bundle: BundleUpdate,
    files: BundleFiles,
    daemon: DaemonCallbacks<'a>,
    desktop: Desktop<'a>,
    /// Whether the daemon this process last started serves clients. `None`
    /// while the daemon that asked for the update was left alone.
    daemon_serves: Option<bool>,
}

impl<'a> Replacement<'a> {
    fn new(
        store: UpdateJournalStore,
        record: DurableJournalRecord,
        daemon: DaemonCallbacks<'a>,
        desktop: Desktop<'a>,
    ) -> Result<Self, InstallerError> {
        let (Some(target), Some(bundle)) = (record.target.clone(), record.bundle.clone()) else {
            return Err(InstallerError::Update {
                reason: "The recorded update names no release".to_string(),
            });
        };
        Ok(Self {
            store,
            plan: ReleasePlan {
                target,
                previous: Some(bundle.previous.clone()),
                app: bundle.app.clone(),
            },
            files: BundleFiles::of(&bundle.installation)?,
            record,
            bundle,
            daemon,
            desktop,
            daemon_serves: None,
        })
    }

    fn finish(mut self) -> Result<(), InstallerError> {
        let finished = self.replace();
        // A daemon that was left alone brings the app back itself.
        let stuck = finished.is_err() && self.record.journal != UpdatePhase::Claimed;
        if self.bundle.reopen_app && (stuck || self.daemon_serves.is_some()) {
            self.bring_back_app(&finished);
        }
        finished
    }

    /// Open the app once a daemon serves it. Otherwise it could only report
    /// that none does, so say here why it stays closed.
    fn bring_back_app(&mut self, finished: &Result<(), InstallerError>) {
        self.bundle.reopen_app = false;
        self.record.bundle = Some(self.bundle.clone());
        let failure = match finished.as_ref().err().map(ToString::to_string) {
            Some(error) => Some(error),
            None if self.daemon_serves != Some(true) => Some(self.failure()),
            None => persist_synced(&self.store, &self.record)
                .err()
                .map(|error| error.to_string()),
        };

        match failure {
            None => self.desktop.open(&self.bundle.installation),
            Some(reason) => {
                let _ = self.store.persist(&self.record);
                (self.desktop.report)(&format!(
                    "{reason}. Vertebrae stays closed. Its log is update.log, beside the daemon's logs."
                ));
            }
        }
    }

    fn replace(&mut self) -> Result<(), InstallerError> {
        if self.bundle.installation.is_open()? {
            return Err(InstallerError::Update {
                reason: "Vertebrae.app is open".to_string(),
            });
        }

        if self.record.journal == UpdatePhase::Claimed {
            if let Err(error) = self.files.keep_previous() {
                return self.end(UpdatePhase::Rolled, Some(error.to_string()));
            }
            self.enter(UpdatePhase::Prepared)?;
        }

        if self.record.journal != UpdatePhase::Undo {
            match self.install() {
                Ok(()) => return self.end(UpdatePhase::Done, None),
                Err(error) => self.bundle.failure = Some(error.to_string()),
            }
            self.enter(UpdatePhase::Undo)?;
        }
        self.undo()
    }

    fn enter(&mut self, phase: UpdatePhase) -> Result<(), InstallerError> {
        self.record.journal = phase;
        self.record.bundle = Some(self.bundle.clone());
        persist_synced(&self.store, &self.record)?;
        reached();
        Ok(())
    }

    fn end(&mut self, phase: UpdatePhase, failure: Option<String>) -> Result<(), InstallerError> {
        self.bundle.failure = failure;
        self.enter(phase)?;
        self.files.clean_up();
        Ok(())
    }

    fn install(&mut self) -> Result<(), InstallerError> {
        if self.record.tries == INSTALL_ATTEMPTS {
            return Err(InstallerError::Update {
                reason: format!("It was interrupted {INSTALL_ATTEMPTS} times"),
            });
        }
        self.record.tries += 1;
        self.store.persist(&self.record)?;

        self.files.install()?;
        self.enter(UpdatePhase::Installed)?;
        let target = self.plan.target.clone();
        self.start(&target)
    }

    fn start(&mut self, release: &DaemonRelease) -> Result<(), InstallerError> {
        self.daemon_serves = Some(false);
        let mut attempt = 1;
        loop {
            match self.daemon.start_registered(release) {
                Ok(_) => {
                    self.daemon_serves = Some(true);
                    reached();
                    return Ok(());
                }
                Err(error) if attempt == START_ATTEMPTS => return Err(error),
                Err(_) => attempt += 1,
            }
        }
    }

    /// Go back to the previous release, or keep the new one when its daemon
    /// may have changed the chats beyond what the previous one can read.
    fn undo(&mut self) -> Result<(), InstallerError> {
        let exposure = TargetExposure::MayHaveRun;
        let proof = match RollbackProof::establish(&self.plan, exposure, &mut self.daemon) {
            Ok(proof) => proof,
            Err(blocked) => return self.keep_new(&blocked.reason),
        };
        reached();

        let previous = match proof.restore_with(|| self.files.restore()) {
            Ok(previous) => previous,
            Err(error) => return self.keep_new(&error.to_string()),
        };
        let mut failure = self.failure();
        if let Some(previous) = previous
            && let Err(error) = self.start(&previous)
        {
            failure = format!("{failure}. The previous daemon did not start again: {error}");
        }
        self.end(UpdatePhase::Rolled, Some(failure))
    }

    fn keep_new(&mut self, reason: &str) -> Result<(), InstallerError> {
        let mut failure = format!(
            "{}. The previous version was not restored: {reason}",
            self.failure()
        );
        let installed = self.files.install();
        let target = self.plan.target.clone();
        if let Err(error) = self.start(&target) {
            failure = format!("{failure}. The new daemon is not running: {error}");
        }

        // With files of both releases, the update must not count as finished.
        installed?;
        self.end(UpdatePhase::Manual, Some(failure))
    }

    fn failure(&self) -> String {
        self.bundle
            .failure
            .clone()
            .unwrap_or_else(|| "The update was interrupted".to_string())
    }
}

impl BundleFiles {
    /// Check that every staged tool runs here and belongs to `release`.
    fn check(&self, release: &DaemonRelease) -> Result<(), InstallerError> {
        let refused = |reason: String| InstallerError::Update {
            reason: format!("The downloaded package cannot be used: {reason}"),
        };
        for tool in TOOLS {
            check_tool(tool, &self.staged(tool), &release.version).map_err(refused)?;
        }
        let daemon = inspect_daemon_binary(&self.staged(DAEMON_BIN))?;
        if daemon != BinaryRelease::Known(release.clone()) {
            return Err(refused(format!("its daemon is not {release}")));
        }

        let Some(app) = self.staged_app() else {
            return Ok(());
        };
        for (key, expected) in [
            ("CFBundleIdentifier", APP_IDENTIFIER),
            ("CFBundleShortVersionString", &release.version),
        ] {
            let plist = app.join("Contents/Info.plist");
            let value = run(Command::new("/usr/bin/plutil")
                .args(["-extract", key, "raw", "-o", "-"])
                .arg(plist))?;
            if value.trim() != expected {
                return Err(refused(format!("its app has {key} '{}'", value.trim())));
            }
        }
        Ok(())
    }

    fn require_space(&self, package: u64) -> Result<(), InstallerError> {
        let needed = package
            .saturating_mul(UNPACKED_FACTOR)
            .saturating_add(MIN_FREE_SPACE);
        for directory in self.directories() {
            let free = available_space(directory).map_err(|e| failed("read the free space", e))?;
            if free < needed {
                return Err(InstallerError::Update {
                    reason: format!(
                        "The update needs {} MB of free disk space, and {} MB are left",
                        needed >> 20,
                        free >> 20
                    ),
                });
            }
        }
        Ok(())
    }
}

pub(crate) fn failed(action: &str, error: impl std::fmt::Display) -> InstallerError {
    InstallerError::Update {
        reason: format!("Could not {action}: {error}"),
    }
}

/// A point after which a test can end the process.
pub(crate) fn reached() {
    #[cfg(test)]
    tests::reached();
}

#[cfg(test)]
mod tests;
