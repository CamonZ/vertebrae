//! Finishes updates that the app itself installed in earlier releases. Now the
//! daemon finds, downloads and installs them, see `docs/update-recovery.md`.

use tauri::AppHandle;
use vertebrae_installer::{
    daemon_control, default_update_journal_dir, reconcile_post_restart_journal, InstallerError,
    RestartedApp, UpdateRecoveryNotice,
};

use crate::commands::CommandError;

/// Finish what an updater from before daemon-managed updates left behind,
/// without relaunching the app.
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
        reconcile_post_restart_journal(
            &journal_root,
            &app,
            expected_version.as_deref(),
            daemon_control::wait_for_running_daemon,
        )
        .map_err(installer_error)
    })
    .await
}

fn installer_error(error: InstallerError) -> CommandError {
    CommandError {
        message: error.to_string(),
    }
}
