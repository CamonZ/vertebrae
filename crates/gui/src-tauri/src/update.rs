//! Finishes updates that the app itself installed in earlier releases, and
//! reports a daemon of another release. Now the daemon finds, downloads and
//! installs updates, see `docs/update-recovery.md`.

use tauri::AppHandle;
use vertebrae_installer::{
    bundle_update::is_being_applied, daemon_control, default_update_journal_dir,
    reconcile_post_restart_journal, DaemonRelease, InstallerError, RestartedApp,
    UpdateRecoveryNotice,
};

use crate::commands::CommandError;

/// Finish what an updater from before daemon-managed updates left behind, or
/// else say that the running daemon belongs to another release. Restarts
/// neither the app nor the daemon.
#[tauri::command]
#[specta::specta]
pub async fn reconcile_update_after_restart(
    app_handle: AppHandle,
    expected_version: Option<String>,
    workspace_restored: bool,
    ipc_connected: bool,
) -> Result<Option<UpdateRecoveryNotice>, CommandError> {
    let journal_root = default_update_journal_dir().map_err(installer_error)?;
    let app = RestartedApp {
        version: app_handle.package_info().version.to_string(),
        release: crate::local_daemon::app_release(),
        workspace_restored,
        ipc_connected,
    };
    // Waits for a daemon that is still starting or migrating.
    crate::local_daemon::run_blocking(move || {
        let unfinished = reconcile_post_restart_journal(
            &journal_root,
            &app,
            expected_version.as_deref(),
            daemon_control::wait_for_running_daemon,
        )
        .map_err(installer_error)?;
        Ok(unfinished.or_else(|| other_daemon_notice(&app.release)))
    })
    .await
}

/// A running daemon is never replaced when the app starts, so the user has to
/// know that it does not fit.
fn other_daemon_notice(app: &DaemonRelease) -> Option<UpdateRecoveryNotice> {
    // A checkout's daemon keeps its build until it is stopped.
    if daemon_control::worktree_directory().is_some() {
        return None;
    }
    let running = daemon_control::other_running_release(app)?;
    // An update replaces the daemon, and restarts this app last.
    if is_being_applied().unwrap_or(false) {
        return None;
    }

    let install = std::env::current_exe()
        .ok()?
        .with_file_name(vertebrae_installer::DAEMON_BIN);
    Some(UpdateRecoveryNotice {
        transaction_id: format!("daemon-{running}"),
        phase: "other_daemon".to_string(),
        message: format!(
            "The running daemon is {running}, and this app is {} ({}). The daemon was left alone, so its work goes on.",
            app.version, app.build
        ),
        recovery_steps: vec![
            "Install the update in Settings > Updates to bring them together.".to_string(),
            format!(
                "If none is offered, run \"{}\" install in a terminal once no chat or workflow step is running.",
                install.display()
            ),
        ],
    })
}

fn installer_error(error: InstallerError) -> CommandError {
    CommandError {
        message: error.to_string(),
    }
}
