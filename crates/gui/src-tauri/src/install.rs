//! Thin Tauri command adapter for the first-run installer and startup sidecar
//! refresh flow. All Tauri-free inspection, staging, and refresh logic lives in
//! [`vertebrae_installer`].

use std::path::{Path, PathBuf};

use vertebrae_installer::{
    component_status_from_paths, daemon_control, data_bin_dir, finish_startup_refresh,
    guard_installed_components, inspect_startup_daemon_registration,
    install_added_upgrade_components_with, install_binary, install_service, is_on_path,
    record_upgrade_component_handled, resolve_sidecar_path_for, stale_components_for_refresh,
    symlink_path, symlink_points_to_staged, upgrade_component_marker, BinaryTransaction,
    InstallerError, RefreshScope, ReleasePlan, CLI_BIN, DAEMON_BIN, GATE_BIN,
};

pub(crate) use vertebrae_installer::SCORER_BIN;
pub use vertebrae_installer::{
    ComponentStatus, InstallSelection, InstallationStatus, ServiceState,
};

use crate::commands::CommandError;

/// Target triple baked in at build time by `tauri-build`.
const TARGET_TRIPLE: &str = env!("TAURI_ENV_TARGET_TRIPLE");

/// Probe the current install state without making any changes.
#[tauri::command]
#[specta::specta]
pub async fn installation_status() -> Result<InstallationStatus, CommandError> {
    compute_status()
}

/// Install the selected components from the bundled sidecars.
#[tauri::command]
#[specta::specta]
pub async fn install_components(
    selection: InstallSelection,
) -> Result<InstallationStatus, CommandError> {
    let InstallSelection {
        cli,
        daemon,
        gate,
        scorer,
    } = selection;

    if !scorer {
        record_upgrade_component_handled(
            &upgrade_component_marker(SCORER_BIN).map_err(installer_error)?,
        )
        .map_err(installer_error)?;
    }

    if crate::local_daemon::worktree_directory().is_none() && (cli || daemon || gate || scorer) {
        guard_installed_components(&crate::local_daemon::app_release()).map_err(installer_error)?;
    }

    let mut daemon_service = None;
    for (selected, name) in [
        (cli, CLI_BIN),
        (
            daemon && crate::local_daemon::worktree_directory().is_none(),
            DAEMON_BIN,
        ),
        (gate, GATE_BIN),
        (scorer, SCORER_BIN),
    ] {
        if !selected {
            continue;
        }

        let source = resolve_sidecar_path(name)?;
        let staged = install_binary(name, &source).map_err(installer_error)?;
        if name == DAEMON_BIN {
            daemon_service = Some(staged);
        }
    }

    if let Some(Err(error)) = daemon_service.map(|staged| install_service(&staged)) {
        log::warn!("[INSTALL] Could not set vtb-daemon to start at login: {error}");
    }

    compute_status()
}

/// Tell the daemon which app to update together with the installed tools.
pub(crate) fn record_this_app() {
    if crate::local_daemon::worktree_directory().is_some() {
        return;
    }
    let recorded = std::env::current_exe()
        .map_err(|error| error.to_string())
        .and_then(|executable| {
            vertebrae_installer::bundle_update::record_desktop_app(&executable)
                .map_err(|error| error.to_string())
        });
    if let Err(error) = recorded {
        log::warn!("[STARTUP] vtb-daemon cannot update this app: {error}");
    }
}

pub(crate) fn install_added_upgrade_components() -> Result<(), CommandError> {
    install_added_upgrade_components_with(|name| resolve_sidecar_path_for(name, TARGET_TRIPLE))
        .map_err(installer_error)
}

pub(crate) fn refresh_stale_managed_components() -> Result<bool, CommandError> {
    let status = compute_status()?;
    let worktree_mode = crate::local_daemon::worktree_directory().is_some();
    let app = crate::local_daemon::app_release();
    let mut stale = stale_components_for_refresh(&status, worktree_mode);
    // An interrupted refresh can leave the old daemon running beside the
    // binary that replaced it.
    if !worktree_mode
        && !stale.contains(&DAEMON_BIN)
        && symlink_points_to_staged(
            &symlink_path(DAEMON_BIN).map_err(installer_error)?,
            &data_bin_dir().map_err(installer_error)?.join(DAEMON_BIN),
        )
        && daemon_control::runs_another_release(&app)
    {
        stale.push(DAEMON_BIN);
    }

    if stale.is_empty() {
        return Ok(false);
    }

    let _guard = crate::local_daemon::lock_service_change();
    let previous = if worktree_mode {
        None
    } else {
        guard_installed_components(&app)
            .map_err(installer_error)?
            .known()
    };

    let mut daemon_refreshed = false;
    let mut sources: Vec<(&str, PathBuf)> = Vec::with_capacity(stale.len());
    for name in &stale {
        if let Ok(source) = resolve_sidecar_path(name) {
            if *name == DAEMON_BIN {
                daemon_refreshed = true;
            }
            sources.push((*name, source));
        }
    }
    if sources.is_empty() {
        return Ok(false);
    }

    // The daemon goes last, so an earlier failure never exposes a new one.
    sources.sort_by_key(|(name, _)| *name == DAEMON_BIN);
    let pairs: Vec<(&str, &Path)> = sources
        .iter()
        .map(|(name, path)| (*name, path.as_path()))
        .collect();
    let registration =
        inspect_startup_daemon_registration(daemon_refreshed).map_err(installer_error)?;
    let mut daemon =
        crate::local_daemon::replacement_callbacks(registration).map_err(installer_error)?;
    let transaction = BinaryTransaction::prepare(&pairs).map_err(installer_error)?;
    let plan = ReleasePlan {
        target: app.clone(),
        previous,
        app,
    };
    let scope = RefreshScope {
        replaces_daemon: daemon_refreshed,
        registration,
    };
    finish_startup_refresh(transaction, scope, &plan, &mut daemon).map_err(installer_error)?;

    Ok(true)
}

fn compute_status() -> Result<InstallationStatus, CommandError> {
    let cli = component_status(CLI_BIN)?;
    let daemon = component_status(DAEMON_BIN)?;
    let gate = component_status(GATE_BIN)?;
    let scorer = component_status(SCORER_BIN)?;
    let service = crate::local_daemon::service_state()?;
    Ok(InstallationStatus {
        cli,
        daemon,
        gate,
        scorer,
        service,
    })
}

fn component_status(name: &str) -> Result<ComponentStatus, CommandError> {
    let link = symlink_path(name).map_err(installer_error)?;
    if name == DAEMON_BIN && crate::local_daemon::worktree_directory().is_some() {
        let binary = resolve_sidecar_path(name)?;
        return Ok(component_status_from_paths(&link, &binary, None, true));
    }

    let staged = data_bin_dir().map_err(installer_error)?.join(name);
    let bundled_source = resolve_sidecar_path(name).ok();

    Ok(component_status_from_paths(
        &link,
        &staged,
        bundled_source.as_deref(),
        is_on_path(name),
    ))
}

pub(crate) fn resolve_sidecar_path(name: &str) -> Result<PathBuf, CommandError> {
    resolve_sidecar_path_for(name, TARGET_TRIPLE).map_err(installer_error)
}

fn installer_error(err: InstallerError) -> CommandError {
    CommandError {
        message: err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_triple_constant_is_populated() {
        assert!(
            !TARGET_TRIPLE.is_empty(),
            "TAURI_ENV_TARGET_TRIPLE should be populated by tauri-build, was empty"
        );
    }

    #[test]
    fn resolve_sidecar_path_returns_command_error_when_missing() {
        let err = resolve_sidecar_path("definitely-not-a-real-sidecar-xyzzy")
            .expect_err("missing sidecar must produce an error, not a panic");
        assert!(err.message.contains("definitely-not-a-real-sidecar-xyzzy"));
        assert!(err.message.contains("tauri:prepare-sidecars"));
    }
}
