//! Thin Tauri adapter for signed, GUI-approved component updates.
//!
//! Manifest verification, HTTP downloads, channel comparison, durable
//! transaction state, daemon handover, and rollback live in
//! [`vertebrae_installer`]. This module retains only Tauri command bindings,
//! `tauri-plugin-updater` download/install glue, progress emission, and native
//! app restart.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;
use url::Url;
use vertebrae_installer::update_channels::{self, http as update_http, GUI_UPDATE_CHANNELS};
use vertebrae_installer::{
    consume_restart_reservation, daemon_control, data_bin_dir, default_update_journal_dir,
    empty_result, execute_approved_update_transaction, failed_result, held_result,
    inspect_daemon_binary, inspect_startup_daemon_registration, make_staging_dir,
    managed_daemon_artifact_changed, reconcile_post_restart_journal, remove_staging_dir,
    require_explicit_approval, service_status, validate_preflight, verify_artifact,
    verify_managed_component_links, ApprovedUpdateCallbacks, ApprovedUpdateContext,
    BinaryTransaction, DaemonRelease, ExpectedRelease, InstallerError, ReleaseManifest,
    ReleasePlan, RestartedApp, StartupDaemonRegistration, UpdateRecoveryNotice, COMPONENT_ORDER,
    DAEMON_BIN, GUI_COMPONENT_KEY, GUI_PROGRESS,
};

pub use vertebrae_installer::update_channels::{GuiUpdateChannelRelease, GuiUpdateChannelStatus};
pub use vertebrae_installer::{
    UpdateComponentResult, UpdateComponentState, UpdateTransactionResult, UpdateTransactionState,
};

use crate::commands::CommandError;

const TARGET_TRIPLE: &str = env!("TAURI_ENV_TARGET_TRIPLE");
static UPDATE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct UpdateInFlightGuard;

impl UpdateInFlightGuard {
    fn try_acquire() -> Option<Self> {
        UPDATE_IN_FLIGHT
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for UpdateInFlightGuard {
    fn drop(&mut self) {
        UPDATE_IN_FLIGHT.store(false, Ordering::Release);
    }
}

struct StagedUpdate {
    gui_update: tauri_plugin_updater::Update,
    gui_bytes: Vec<u8>,
    staging_dir: PathBuf,
    sources: Vec<PathBuf>,
    target: DaemonRelease,
}

/// Why activating a staged update failed, and what is installed now.
enum ActivationFailure {
    /// Nothing changed yet.
    Untouched(CommandError),
    /// The previous components are active, or recovery has to be manual.
    Undone(CommandError),
    /// The new daemon and tools stay installed.
    Held(CommandError),
}

/// The approval gate runs before any network or filesystem work.
#[tauri::command]
#[specta::specta]
pub async fn apply_approved_component_update(
    app_handle: AppHandle,
    approved: bool,
    channel: String,
    version: String,
    build: Option<String>,
) -> Result<UpdateTransactionResult, CommandError> {
    require_explicit_approval(approved).map_err(installer_error)?;
    if crate::local_daemon::worktree_directory().is_some() {
        return Err(update_error(
            "Rebuild this worktree with scripts/gui-macos.sh to update it.",
        ));
    }
    let Some(_in_flight) = UpdateInFlightGuard::try_acquire() else {
        return Err(update_error(
            "Another update is already in progress. Wait for it to finish before starting a new one.",
        ));
    };

    let expected_build = build.filter(|value| !value.trim().is_empty());
    let mut result = empty_result(&channel, &version, expected_build.as_deref());

    let staged = match prepare_and_stage_update(
        &app_handle,
        &channel,
        &version,
        expected_build.as_deref(),
        &mut result,
    )
    .await
    {
        Ok(staged) => staged,
        Err(error) => return Ok(failed_result(result, &error.message, true)),
    };

    let staging_dir = staged.staging_dir.clone();
    let outcome = activate_and_reconcile_update(&app_handle, staged, &mut result);
    remove_staging_dir(&staging_dir);
    Ok(match outcome {
        Ok(()) => result,
        Err(ActivationFailure::Untouched(error)) => failed_result(result, &error.message, true),
        Err(ActivationFailure::Undone(error)) => failed_result(result, &error.message, false),
        Err(ActivationFailure::Held(error)) => held_result(result, &error.message),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn relaunch_application(app_handle: AppHandle) -> Result<(), CommandError> {
    app_handle.restart();
}

/// Atomically consume the durable restart reservation for `transaction_id` and
/// relaunch the GUI at most once per update attempt.
#[tauri::command]
#[specta::specta]
pub async fn relaunch_for_update(
    app_handle: AppHandle,
    transaction_id: String,
) -> Result<(), CommandError> {
    let journal_root = default_update_journal_dir().map_err(installer_error)?;
    let authorized = consume_restart_reservation(&journal_root, Some(&transaction_id))
        .map_err(installer_error)?;
    if !authorized {
        return Err(update_error(
            "Automatic restart for this update has already been attempted or is no longer reserved. Restart Vertebrae manually to finish applying the update.",
        ));
    }
    app_handle.restart();
}

/// Reconcile the durable update journal on startup without triggering any
/// automatic relaunch.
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

pub(crate) fn gui_manifest_url(channel: &str) -> Result<String, CommandError> {
    vertebrae_installer::gui_manifest_url(channel).map_err(installer_error)
}

async fn prepare_and_stage_update(
    app_handle: &AppHandle,
    channel: &str,
    version: &str,
    expected_build: Option<&str>,
    result: &mut UpdateTransactionResult,
) -> Result<StagedUpdate, CommandError> {
    let manifest = update_http::load_component_manifest(channel, TARGET_TRIPLE)
        .await
        .map_err(update_error)?;
    let expected = ExpectedRelease::new(channel, version, expected_build, TARGET_TRIPLE);
    validate_preflight(&expected, &manifest).map_err(installer_error)?;

    let target = update_http::load_daemon_release(&manifest)
        .await
        .map_err(update_error)?;

    update_channels::populate_preflight_result(&manifest, TARGET_TRIPLE, version, result);
    emit_progress(app_handle, result);

    let gui_update =
        load_gui_update(app_handle, channel, version, expected_build, &manifest).await?;
    result.progress[GUI_PROGRESS].state = UpdateComponentState::Verified;
    result.progress[GUI_PROGRESS].message = "Signed GUI updater metadata verified".to_string();
    emit_progress(app_handle, result);

    let gui_bytes = download_gui_artifact(&gui_update, &manifest).await?;

    result.state = UpdateTransactionState::Downloading;
    let staging_dir = make_staging_dir(version, expected_build).map_err(installer_error)?;
    let mut sources = Vec::with_capacity(COMPONENT_ORDER.len());
    if let Err(error) = update_http::download_and_verify_components(
        &manifest,
        &staging_dir,
        result,
        &mut sources,
        |progress| emit_progress(app_handle, progress),
    )
    .await
    {
        remove_staging_dir(&staging_dir);
        return Err(update_error(error));
    }

    result.progress[GUI_PROGRESS].state = UpdateComponentState::Downloaded;
    result.progress[GUI_PROGRESS].message =
        "GUI artifact downloaded and Tauri signature verified".to_string();
    emit_progress(app_handle, result);

    Ok(StagedUpdate {
        gui_update,
        gui_bytes,
        staging_dir,
        sources,
        target,
    })
}

fn activate_and_reconcile_update(
    app_handle: &AppHandle,
    staged: StagedUpdate,
    result: &mut UpdateTransactionResult,
) -> Result<(), ActivationFailure> {
    let StagedUpdate {
        gui_update,
        gui_bytes,
        staging_dir: _,
        sources,
        target,
    } = staged;
    let untouched = |error| ActivationFailure::Untouched(installer_error(error));

    result.state = UpdateTransactionState::Activating;
    let mut activation_sources: Vec<(&str, &std::path::Path)> = COMPONENT_ORDER
        .iter()
        .zip(sources.iter())
        .map(|(spec, path)| (spec.binary_name, path.as_path()))
        .collect();
    let _guard = crate::local_daemon::lock_service_change();
    // An update that stopped halfway may have installed the target daemon
    // without restarting it.
    let daemon_changed = managed_daemon_artifact_changed(&sources[1]).map_err(untouched)?
        || daemon_control::verify_running_daemon(&target).is_err();
    let registration = inspect_startup_daemon_registration(daemon_changed).map_err(untouched)?;
    let daemon_was_registered = !matches!(registration, StartupDaemonRegistration::NotRegistered);
    let installed_daemon = data_bin_dir().map_err(untouched)?.join(DAEMON_BIN);
    let releases = ReleasePlan {
        target,
        previous: inspect_daemon_binary(&installed_daemon)
            .map_err(untouched)?
            .known(),
        app: crate::local_daemon::app_release(),
    };
    let ctx =
        ApprovedUpdateContext::for_production(daemon_changed, daemon_was_registered, releases)
            .map_err(untouched)?;

    // The daemon goes last, so an earlier failure never exposes a new one.
    activation_sources.sort_by_key(|(name, _)| *name == DAEMON_BIN);
    let mut gui_payload = Some((gui_update, gui_bytes));
    let mut callbacks = ApprovedUpdateCallbacks {
        prepare_binaries: Box::new(|| BinaryTransaction::prepare(&activation_sources)),
        verify_links: Box::new(verify_managed_component_links),
        daemon: crate::local_daemon::replacement_callbacks(registration).map_err(untouched)?,
        query_service_status: Box::new(service_status),
        install_gui: Box::new(move || {
            let (gui_update, gui_bytes) =
                gui_payload.take().ok_or_else(|| InstallerError::Update {
                    reason: "GUI update payload was already consumed".to_string(),
                })?;
            gui_update
                .install(gui_bytes)
                .map_err(|error| InstallerError::Update {
                    reason: error.to_string(),
                })
        }),
        on_progress: Box::new(|progress| emit_progress(app_handle, progress)),
    };

    execute_approved_update_transaction(&ctx, result, &mut callbacks)
        .map(|_| ())
        .map_err(|error| {
            if matches!(error, InstallerError::UpdateHeld { .. }) {
                ActivationFailure::Held(installer_error(error))
            } else {
                ActivationFailure::Undone(installer_error(error))
            }
        })
}

async fn load_gui_update(
    app_handle: &AppHandle,
    channel: &str,
    version: &str,
    expected_build: Option<&str>,
    manifest: &ReleaseManifest,
) -> Result<tauri_plugin_updater::Update, CommandError> {
    let endpoint = Url::parse(&gui_manifest_url(channel)?)
        .map_err(|error| update_error(format!("Invalid GUI updater endpoint: {error}")))?;
    let requested_version = version.to_string();
    let updater = app_handle
        .updater_builder()
        .endpoints(vec![endpoint])
        .map_err(|error| update_error(format!("Could not configure GUI updater: {error}")))?
        .version_comparator(move |_current, release| {
            release.version.to_string() == requested_version
        })
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| update_error(format!("Could not build GUI updater: {error}")))?;
    let update = updater
        .check()
        .await
        .map_err(|error| update_error(format!("Signed GUI update check failed: {error}")))?
        .ok_or_else(|| update_error("The selected signed GUI release is unavailable"))?;

    update_channels::verify_gui_update_identity(update_channels::GuiUpdateIdentityCheck {
        update_version: &update.version,
        update_raw_json: &update.raw_json,
        update_download_url: update.download_url.as_str(),
        requested_version: version,
        expected_build,
        target_triple: TARGET_TRIPLE,
        manifest,
    })
    .map_err(update_error)?;
    Ok(update)
}

async fn download_gui_artifact(
    update: &tauri_plugin_updater::Update,
    manifest: &ReleaseManifest,
) -> Result<Vec<u8>, CommandError> {
    let bytes = update
        .download(&mut |_chunk, _total| {}, || {})
        .await
        .map_err(|error| update_error(format!("Signed GUI artifact download failed: {error}")))?;
    let artifact = manifest
        .components
        .get(GUI_COMPONENT_KEY)
        .ok_or_else(|| update_error("Signed component manifest is missing the GUI artifact"))?;
    verify_artifact(GUI_COMPONENT_KEY, artifact, &bytes).map_err(installer_error)?;
    Ok(bytes)
}

fn emit_progress(app_handle: &AppHandle, result: &UpdateTransactionResult) {
    let _ = app_handle.emit("component-update-progress", result);
}

fn installer_error(error: InstallerError) -> CommandError {
    CommandError {
        message: error.to_string(),
    }
}

fn update_error(message: impl Into<String>) -> CommandError {
    CommandError {
        message: message.into(),
    }
}

/// Check the signed GUI release metadata for every supported channel.
#[tauri::command]
#[specta::specta]
pub async fn check_gui_update_channels(
    app_handle: tauri::AppHandle,
) -> Vec<GuiUpdateChannelStatus> {
    let mut statuses = Vec::with_capacity(GUI_UPDATE_CHANNELS.len());
    for channel in GUI_UPDATE_CHANNELS {
        let status = match gui_manifest_url(channel) {
            Ok(endpoint) => check_gui_update_channel(&app_handle, channel, &endpoint).await,
            Err(error) => update_channels::unavailable_channel_status(channel, "", error.message),
        };
        statuses.push(status);
    }
    statuses
}

async fn run_gui_updater_check(
    app_handle: &tauri::AppHandle,
    channel: &str,
    endpoint: &str,
) -> Result<(Option<tauri_plugin_updater::Update>, bool), tauri_plugin_updater::Error> {
    let is_update = Arc::new(AtomicBool::new(false));
    let comparator_state = Arc::clone(&is_update);
    let is_master = channel == "master";
    let endpoint_url = Url::parse(endpoint)?;
    let updater = app_handle
        .updater_builder()
        .endpoints(vec![endpoint_url])?
        .version_comparator(move |current, release| {
            let is_newer = if is_master {
                update_channels::is_newer_master_version(&current, &release.version)
            } else {
                release.version > current
            };
            comparator_state.store(is_newer, Ordering::Relaxed);
            true
        })
        .timeout(Duration::from_secs(10))
        .build()?;
    let update = updater.check().await?;
    Ok((update, is_update.load(Ordering::Relaxed)))
}

async fn check_gui_update_channel(
    app_handle: &tauri::AppHandle,
    channel: &str,
    endpoint: &str,
) -> GuiUpdateChannelStatus {
    if let Ok(client) = update_http::diagnostic_client() {
        if let Err(error) = update_http::preflight_gui_update_channel(&client, endpoint).await {
            log::warn!(
                "[GUI updater] channel unavailable; channel={channel} endpoint={endpoint} {error}"
            );
            return update_channels::unavailable_channel_status(channel, endpoint, error);
        }
    }
    match run_gui_updater_check(app_handle, channel, endpoint).await {
        Ok((Some(update), is_update)) => update_channels::success_channel_status(
            channel,
            endpoint,
            GuiUpdateChannelRelease {
                current_version: update.current_version,
                version: update.version,
                date: update.date.map(|date| date.to_string()),
                body: update.body,
                raw_json: update.raw_json,
                is_update,
            },
        ),
        Ok((None, _)) => update_channels::unavailable_channel_status(
            channel,
            endpoint,
            "The signed channel returned no release metadata.",
        ),
        Err(error) => {
            log::warn!("[GUI updater] channel check failed; channel={channel} endpoint={endpoint} error={error}");
            if let Ok(client) = update_http::diagnostic_client() {
                let diag = update_http::probe_endpoint_diagnostic(&client, endpoint).await;
                log::error!("[GUI updater] channel endpoint diagnostic; channel={channel} {diag}");
            }
            update_channels::unavailable_channel_status(channel, endpoint, error.to_string())
        }
    }
}

/// Record native diagnostics after the updater plugin reports a failed check.
#[tauri::command]
#[specta::specta]
pub async fn diagnose_gui_update_check(
    app_handle: tauri::AppHandle,
    reason: String,
) -> Result<(), CommandError> {
    log::error!(
        "[GUI updater] update check failed; error={:?}",
        update_channels::compact_log_value(&reason)
    );
    let endpoints = update_channels::extract_updater_endpoints(&app_handle.config().plugins.0);
    let Ok(client) = update_http::diagnostic_client() else {
        return Ok(());
    };
    for endpoint in endpoints {
        let diag = update_http::probe_endpoint_diagnostic(&client, &endpoint).await;
        log::error!("[GUI updater] endpoint diagnostic; {diag}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use ed25519_dalek::SigningKey;
    use std::fs;
    use vertebrae_installer::{validate_manifest, verify_daemon_release, MIN_FREE_SPACE};

    #[test]
    fn publisher_manifest_accepts_future_components_and_ignores_optional_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let signing_key = SigningKey::from_bytes(&[7; 32]);
        let public_key = base64::engine::general_purpose::STANDARD
            .encode(signing_key.verifying_key().as_bytes());
        let mut private_der = vec![
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ];
        private_der.extend(signing_key.to_bytes());
        let private_key = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            base64::engine::general_purpose::STANDARD.encode(private_der)
        );

        for name in ["gui", "cli", "daemon", "gate", "scorer", "extra"] {
            fs::write(directory.path().join(name), name).unwrap();
        }
        let daemon_release = DaemonRelease::current(vertebrae_installer::ReleaseIdentity {
            version: "1.2.3".to_string(),
            build: "build-7".to_string(),
        });
        let daemon_release_bytes = serde_json::to_vec(&daemon_release).unwrap();
        fs::write(
            directory.path().join("daemon-release.json"),
            &daemon_release_bytes,
        )
        .unwrap();
        let output = std::process::Command::new("bun")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../scripts/create-release-manifest.mjs"
            ))
            .current_dir(directory.path())
            .env("VTB_UPDATE_PRIVATE_KEY", private_key)
            .env("VTB_UPDATE_PUBLIC_KEY", &public_key)
            .args([
                "--channel",
                "master",
                "--version",
                "1.2.3",
                "--build",
                "build-7",
                "--target",
                TARGET_TRIPLE,
                "--base-url",
                "https://example.test/updates",
                "--gui",
                "gui",
                "--cli",
                "cli",
                "--daemon",
                "daemon",
                "--gate",
                "gate",
                "--scorer",
                "scorer",
                "--daemon-release",
                "daemon-release.json",
                "--component",
                "an-extra-component=extra",
                "--output",
                "manifest.json",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        let bytes = fs::read(directory.path().join("manifest.json")).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        json["notes"] = serde_json::Value::Null;
        json["components"]["cli"]["description"] = serde_json::json!("Optional metadata");
        let manifest: ReleaseManifest = serde_json::from_value(json.clone()).unwrap();
        let trusted_keys = [public_key.as_str()];
        let expected = ExpectedRelease {
            trusted_keys: &trusted_keys,
            ..ExpectedRelease::new("master", "1.2.3", Some("build-7"), TARGET_TRIPLE)
        };
        let space = validate_manifest(&expected, &manifest).unwrap();
        assert_eq!(
            space,
            MIN_FREE_SPACE + 22 + daemon_release_bytes.len() as u64
        );
        assert_eq!(
            verify_daemon_release(&manifest, &daemon_release_bytes).unwrap(),
            daemon_release
        );
        verify_artifact("cli", &manifest.components["cli"], b"cli").unwrap();
        assert!(verify_artifact("cli", &manifest.components["cli"], b"bad").is_err());

        json["components"]["an-extra-component"]["url"] =
            serde_json::json!("https://example.test/tampered");
        let tampered: ReleaseManifest = serde_json::from_value(json).unwrap();
        assert!(validate_manifest(&expected, &tampered).is_err());
    }
}
