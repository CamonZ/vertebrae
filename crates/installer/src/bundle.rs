//! Installs the tools of an unpacked release package together and runs its
//! daemon as a service.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crate::binary::BinaryTransaction;
use crate::components::{CLI_BIN, DAEMON_BIN, GATE_BIN, SCORER_BIN};
use crate::daemon_control::{ServiceReplacer, worktree_directory};
use crate::error::InstallerError;
use crate::release::{DaemonRelease, spawn_query, wait_for_answer};
use crate::rollback::{
    DaemonCallbacks, RefreshScope, ReleasePlan, finish_startup_refresh, guard_installed_components,
};
use crate::service::{ServiceStatus, keep_running_after_logout, register_service, service_status};
use crate::update_machine::{
    DAEMON_HOST_LOCK_FILENAME, StartupDaemonRegistration, UpdateJournalStore,
    default_update_journal_dir, host_lock_is_free,
};

/// The tools of every release package. The daemon goes last, so an earlier
/// failure never exposes a new one.
pub(crate) const TOOLS: [&str; 4] = [CLI_BIN, GATE_BIN, SCORER_BIN, DAEMON_BIN];

/// Long enough for the first start of a downloaded tool, which macOS scans.
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);

/// A complete installation whose daemon answered as the installed release.
#[derive(Debug)]
pub struct InstalledBundle {
    pub bin_dir: PathBuf,
    pub log_dir: PathBuf,
    /// Why the daemon stops when the user logs out.
    pub stops_at_logout: Option<String>,
}

/// Install all tools in `package`, which were released as `release`, and start
/// their daemon as a service of the current user.
///
/// Installing again replaces the tools and restarts the one service. Nothing
/// changes unless every tool runs on this computer and the service manager can
/// be used. A later failure goes back to the previous tools if their daemon can
/// still open the chat store, and otherwise reports
/// [`InstallerError::UpdateHeld`].
pub fn install_bundle(
    package: &Path,
    release: &DaemonRelease,
) -> Result<InstalledBundle, InstallerError> {
    if worktree_directory().is_some() {
        return Err(refused(
            "this vtb-daemon belongs to a checkout. Use an unpacked release package",
        ));
    }

    let tools = TOOLS.map(|name| (name, package.join(name)));
    for (name, path) in &tools {
        check_tool(name, path, &release.version).map_err(refused)?;
    }
    let registration = inspect_service()?;

    let mut journal = UpdateJournalStore::open(default_update_journal_dir()?)?;
    journal.try_acquire_claim_lock()?;

    let previous = guard_installed_components(release)?.known();
    let sources = tools.each_ref().map(|(name, path)| (*name, path.as_path()));
    let transaction = BinaryTransaction::prepare(&sources)?;

    let scope = RefreshScope {
        replaces_daemon: true,
        registration,
    };
    let plan = ReleasePlan {
        target: release.clone(),
        // No app depends on these tools, so the previous ones only have to fit
        // each other.
        app: previous.clone().unwrap_or_else(|| release.clone()),
        previous,
    };
    finish_startup_refresh(
        transaction,
        scope,
        &plan,
        &mut service_callbacks(registration)?,
    )?;
    crate::bundle_update::replaced_by_installation(&journal)?;

    Ok(InstalledBundle {
        bin_dir: crate::bin_dir()?,
        log_dir: crate::log_dir()?,
        stops_at_logout: keep_running_after_logout().err(),
    })
}

fn refused(reason: impl std::fmt::Display) -> InstallerError {
    InstallerError::Update {
        reason: format!("Nothing was installed: {reason}."),
    }
}

/// Check that the tool runs here, which a package for another platform or an
/// unsupported system fails, and that it belongs to the release.
pub(crate) fn check_tool(name: &str, path: &Path, version: &str) -> Result<(), String> {
    let unusable = |reason: String| {
        format!(
            "{} does not run on this computer ({} {}): {reason}",
            path.display(),
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    };

    // The system's own explanation, such as a missing library, goes to stderr.
    let child = spawn_query(path, "--version", Stdio::inherit())
        .map_err(|error| unusable(error.to_string()))?;
    let (status, answer) = wait_for_answer(child, VERSION_TIMEOUT).map_err(unusable)?;
    if !status.success() {
        return Err(unusable(status.to_string()));
    }

    let expected = format!("{name} {version}");
    let reported = String::from_utf8_lossy(&answer);
    if reported.trim() != expected {
        return Err(format!(
            "{} reports '{}' instead of '{expected}'",
            path.display(),
            reported.trim()
        ));
    }
    Ok(())
}

/// Whether the service is registered, refusing when it could not be started.
pub(crate) fn inspect_service() -> Result<StartupDaemonRegistration, InstallerError> {
    #[cfg(target_os = "macos")]
    if crate::macos::service_disabled().map_err(refused)? {
        return Err(refused(format!(
            "the daemon service is disabled. Run 'launchctl enable gui/$(id -u)/{}' first",
            crate::LAUNCHD_LABEL
        )));
    }

    let status = service_status().map_err(refused)?;
    let lock = crate::data_dir()?.join(DAEMON_HOST_LOCK_FILENAME);
    if !matches!(status, ServiceStatus::Running { .. }) && !host_lock_is_free(&lock)? {
        return Err(refused(
            "a vtb-daemon runs outside the service. Stop it first",
        ));
    }

    Ok(match status {
        ServiceStatus::NotLoaded => StartupDaemonRegistration::InstalledUnloaded,
        ServiceStatus::Running { .. } | ServiceStatus::Loaded { .. } => {
            StartupDaemonRegistration::Loaded
        }
    })
}

pub(crate) fn service_callbacks(
    registration: StartupDaemonRegistration,
) -> Result<DaemonCallbacks<'static>, InstallerError> {
    let binary = crate::data_bin_dir()?.join(DAEMON_BIN);
    let start = std::rc::Rc::new(std::cell::RefCell::new(ServiceReplacer::new(registration)?));
    let stop = std::rc::Rc::clone(&start);

    Ok(DaemonCallbacks {
        // `inspect_service` refuses while such a daemon runs.
        drain_detached: Box::new(|| Ok(())),
        start: Box::new(move |release| {
            register_service(&binary)?;
            start.borrow_mut().start(release)
        }),
        stop: Box::new(move || stop.borrow_mut().stop()),
        stored_schema: Box::new(|| crate::chat_store::stored_schema(&crate::data_dir()?)),
    })
}
