//! Thin Tauri adapter for signed, GUI-approved component updates.
//!
//! Manifest verification, durable transaction state, daemon handover, and
//! rollback live in [`vertebrae_installer`]. This module retains only Tauri
//! command bindings, `tauri-plugin-updater` download/install glue, progress
//! event emission, and native app restart.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;
use url::Url;
use vertebrae_installer::{
    empty_result, execute_approved_update_transaction, failed_result, inspect_daemon_registration,
    make_staging_dir, managed_daemon_artifact_changed, manifest_url, remove_staging_dir,
    require_explicit_approval, service_status, validate_preflight, verify_artifact,
    verify_managed_component_links, ApprovedUpdateCallbacks, ApprovedUpdateContext,
    BinaryTransaction, InstallerError, ReleaseManifest, COMPONENT_ORDER, GUI_COMPONENT_KEY,
    GUI_PROGRESS, MAX_MANIFEST_BYTES,
};

pub use vertebrae_installer::{
    UpdateComponentResult, UpdateComponentState, UpdateTransactionResult, UpdateTransactionState,
};

use crate::commands::CommandError;

const TARGET_TRIPLE: &str = env!("TAURI_ENV_TARGET_TRIPLE");

struct StagedUpdate {
    gui_update: tauri_plugin_updater::Update,
    gui_bytes: Vec<u8>,
    staging_dir: PathBuf,
    sources: Vec<PathBuf>,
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

    if let Err((error, retryable)) =
        activate_and_reconcile_update(&app_handle, staged, &mut result).await
    {
        return Ok(failed_result(result, &error.message, retryable));
    }

    Ok(result)
}

#[tauri::command]
#[specta::specta]
pub async fn relaunch_application(app_handle: AppHandle) -> Result<(), CommandError> {
    app_handle.restart();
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
    let manifest = load_component_manifest(channel).await?;
    validate_preflight(channel, version, expected_build, TARGET_TRIPLE, &manifest)
        .map_err(installer_error)?;

    result.build = manifest
        .components
        .get(GUI_COMPONENT_KEY)
        .map(|artifact| artifact.build.clone())
        .unwrap_or_default();
    result.compatibility = format!("{} / {}", TARGET_TRIPLE, version);
    result.signature = "Signed component manifest verified".to_string();
    result.hash = "SHA-256 checks required for all artifacts".to_string();
    result.disk = "Sufficient space available".to_string();
    result.component_readiness = "GUI-managed component paths ready".to_string();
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
    if let Err(error) =
        download_and_verify_components(&manifest, &staging_dir, result, &mut sources, app_handle)
            .await
    {
        remove_staging_dir(&staging_dir);
        return Err(error);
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
    })
}

async fn activate_and_reconcile_update(
    app_handle: &AppHandle,
    staged: StagedUpdate,
    result: &mut UpdateTransactionResult,
) -> Result<(), (CommandError, bool)> {
    let StagedUpdate {
        gui_update,
        gui_bytes,
        staging_dir,
        sources,
    } = staged;

    result.state = UpdateTransactionState::Activating;
    let activation_sources: Vec<(&str, &Path)> = COMPONENT_ORDER
        .iter()
        .zip(sources.iter())
        .map(|(spec, path)| (spec.binary_name, path.as_path()))
        .collect();
    let _guard = crate::local_daemon::lock_service_change();
    let daemon_changed = managed_daemon_artifact_changed(&sources[1]).map_err(|error| {
        remove_staging_dir(&staging_dir);
        (installer_error(error), true)
    })?;
    let daemon_was_registered = inspect_daemon_registration(daemon_changed).map_err(|error| {
        remove_staging_dir(&staging_dir);
        (installer_error(error), true)
    })?;

    let ctx = ApprovedUpdateContext::for_production(daemon_changed, daemon_was_registered)
        .map_err(|error| {
            remove_staging_dir(&staging_dir);
            (installer_error(error), true)
        })?;

    let mut gui_payload = Some((gui_update, gui_bytes));
    let reload = crate::local_daemon::replacement_reloader();
    let mut callbacks = ApprovedUpdateCallbacks {
        activate_binaries: Box::new(|| BinaryTransaction::activate(&activation_sources)),
        verify_links: Box::new(verify_managed_component_links),
        drain_detached_daemon: Box::new(|| Ok(())),
        reload_daemon: Box::new(reload),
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

    let outcome = execute_approved_update_transaction(&ctx, result, &mut callbacks)
        .map(|_machine| ())
        .map_err(|error| (installer_error(error), false));
    remove_staging_dir(&staging_dir);
    outcome
}

async fn download_and_verify_components(
    manifest: &ReleaseManifest,
    staging_dir: &Path,
    result: &mut UpdateTransactionResult,
    sources: &mut Vec<PathBuf>,
    app_handle: &AppHandle,
) -> Result<(), CommandError> {
    for (index, spec) in COMPONENT_ORDER.iter().enumerate() {
        let artifact = manifest.components.get(spec.manifest_key).ok_or_else(|| {
            update_error(format!(
                "Signed manifest does not contain component '{}'",
                spec.manifest_key
            ))
        })?;
        let bytes = download_bytes(&artifact.url).await?;
        let progress = &mut result.progress[index];
        progress.state = UpdateComponentState::Downloaded;
        progress.message = format!("Downloaded {} bytes", bytes.len());

        verify_artifact(spec.manifest_key, artifact, &bytes).map_err(installer_error)?;
        progress.state = UpdateComponentState::Verified;
        progress.message = "Signature, SHA-256, size, target, and identity verified".to_string();

        let destination = staging_dir.join(spec.binary_name);
        fs::write(&destination, &bytes).map_err(|error| {
            update_error(format!(
                "Could not stage {} artifact: {error}",
                spec.manifest_key
            ))
        })?;
        sources.push(destination);
        progress.state = UpdateComponentState::Staged;
        progress.message = "Artifact staged before activation".to_string();
        emit_progress(app_handle, result);
    }
    Ok(())
}

async fn load_component_manifest(channel: &str) -> Result<ReleaseManifest, CommandError> {
    let url = manifest_url(channel, TARGET_TRIPLE).map_err(installer_error)?;
    let mut response = download(&url).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| update_error(format!("Update download body failed: {error}")))?
    {
        if chunk.len() > MAX_MANIFEST_BYTES - bytes.len() {
            return Err(update_error(
                "Signed component manifest exceeds the size limit",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        update_error(format!(
            "Signed component manifest is invalid JSON: {error}"
        ))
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

    if update.version != version {
        return Err(update_error(
            "The signed GUI release does not match the reviewed version",
        ));
    }
    if let Some(build) = expected_build {
        let published_build = update
            .raw_json
            .get("build")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| update_error("The signed GUI release has no build identity"))?;
        if published_build != build {
            return Err(update_error(
                "The signed GUI release does not match the reviewed build",
            ));
        }
    }

    let gui_artifact = manifest
        .components
        .get(GUI_COMPONENT_KEY)
        .ok_or_else(|| update_error("Signed component manifest is missing the GUI artifact"))?;
    if gui_artifact.version != version
        || expected_build.is_some_and(|build| gui_artifact.build != build)
        || gui_artifact.target != TARGET_TRIPLE
        || gui_artifact.url != update.download_url.as_str()
    {
        return Err(update_error(
            "The signed GUI artifact identity does not match the signed GUI updater release",
        ));
    }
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

async fn download_bytes(url: &str) -> Result<Vec<u8>, CommandError> {
    download(url)
        .await?
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|error| update_error(format!("Update download body failed: {error}")))
}

async fn download(url: &str) -> Result<reqwest::Response, CommandError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| update_error(format!("Update client could not be created: {error}")))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| update_error(format!("Update download failed: {error}")))?;
    if !response.status().is_success() {
        return Err(update_error(format!(
            "Update download returned HTTP {}",
            response.status()
        )));
    }
    Ok(response)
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

const UPDATE_RESPONSE_PREVIEW_LIMIT: usize = 256;
const GUI_UPDATE_CHANNELS: [&str; 2] = ["master", "release"];

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GuiUpdateChannelRelease {
    pub current_version: String,
    pub version: String,
    pub date: Option<String>,
    pub body: Option<String>,
    pub raw_json: serde_json::Value,
    pub is_update: bool,
}

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GuiUpdateChannelStatus {
    pub channel: String,
    pub endpoint: String,
    pub available: bool,
    pub release: Option<GuiUpdateChannelRelease>,
    pub error: Option<String>,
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
            Err(error) => unavailable_channel_status(channel, "", error.message),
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
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use tauri_plugin_updater::UpdaterExt;

    let is_update = Arc::new(AtomicBool::new(false));
    let comparator_state = Arc::clone(&is_update);
    let is_master = channel == "master";
    let endpoint_url = url::Url::parse(endpoint)?;
    let updater = app_handle
        .updater_builder()
        .endpoints(vec![endpoint_url])?
        .version_comparator(move |current, release| {
            let is_newer = if is_master {
                is_newer_master_version(&current, &release.version)
            } else {
                release.version > current
            };
            comparator_state.store(is_newer, Ordering::Relaxed);
            true
        })
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let update = updater.check().await?;
    Ok((update, is_update.load(Ordering::Relaxed)))
}

async fn check_gui_update_channel(
    app_handle: &tauri::AppHandle,
    channel: &str,
    endpoint: &str,
) -> GuiUpdateChannelStatus {
    if let Some(client) = diagnostic_client() {
        if let Err(error) = preflight_gui_update_channel(&client, channel, endpoint).await {
            return unavailable_channel_status(channel, endpoint, error);
        }
    }
    match run_gui_updater_check(app_handle, channel, endpoint).await {
        Ok((Some(update), is_update)) => GuiUpdateChannelStatus {
            channel: channel.to_string(),
            endpoint: endpoint.to_string(),
            available: true,
            release: Some(GuiUpdateChannelRelease {
                current_version: update.current_version,
                version: update.version,
                date: update.date.map(|date| date.to_string()),
                body: update.body,
                raw_json: update.raw_json,
                is_update,
            }),
            error: None,
        },
        Ok((None, _)) => unavailable_channel_status(
            channel,
            endpoint,
            "The signed channel returned no release metadata.",
        ),
        Err(error) => {
            log::warn!(
                "[GUI updater] channel check failed; channel={channel} endpoint={endpoint} error={error}"
            );
            if let Some(client) = diagnostic_client() {
                log_endpoint_diagnostic(
                    &client,
                    endpoint,
                    &format!("channel endpoint diagnostic; channel={channel}"),
                )
                .await;
            }
            unavailable_channel_status(channel, endpoint, error.to_string())
        }
    }
}

fn is_newer_master_version(current: &semver::Version, release: &semver::Version) -> bool {
    match (master_version_key(current), master_version_key(release)) {
        (Some(current), Some(release)) => release > current,
        _ => release > current,
    }
}

fn master_version_key(version: &semver::Version) -> Option<(u64, u64, u64, u64)> {
    if version.pre.is_empty() {
        return Some((version.major, version.minor, 0, version.patch));
    }
    let mut identifiers = version.pre.as_str().split('.');
    if identifiers.next()? != "build" {
        return None;
    }
    let build = identifiers.next()?.parse().ok()?;
    if identifiers.next().is_some() {
        return None;
    }
    Some((version.major, version.minor, version.patch, build))
}

async fn preflight_gui_update_channel(
    client: &reqwest::Client,
    channel: &str,
    endpoint: &str,
) -> Result<(), String> {
    let response = client
        .get(endpoint)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if response.status().is_success() {
        return Ok(());
    }
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("unknown")
        .to_owned();
    let response_body = match response.text().await {
        Ok(body) => compact_log_value(&body),
        Err(error) => format!("<failed to read response body: {error}>"),
    };
    log::warn!(
        "[GUI updater] channel unavailable; channel={channel} endpoint={endpoint} status={status} content_type={content_type} response_preview={response_body:?}"
    );
    Err(format!("Update endpoint returned HTTP status {status}"))
}

fn unavailable_channel_status(
    channel: &str,
    endpoint: &str,
    error: impl Into<String>,
) -> GuiUpdateChannelStatus {
    GuiUpdateChannelStatus {
        channel: channel.to_string(),
        endpoint: endpoint.to_string(),
        available: false,
        release: None,
        error: Some(error.into()),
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
        compact_log_value(&reason)
    );
    let endpoints = configured_updater_endpoints(&app_handle);
    if endpoints.is_empty() {
        log::error!(
            "[GUI updater] endpoint diagnostic skipped; no updater endpoints are configured"
        );
        return Ok(());
    }
    let Some(client) = diagnostic_client() else {
        return Ok(());
    };
    for endpoint in endpoints {
        log_endpoint_diagnostic(&client, &endpoint, "endpoint diagnostic").await;
    }
    Ok(())
}

fn diagnostic_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|error| {
            log::error!(
                "[GUI updater] endpoint diagnostic client could not be created; error={error}"
            );
        })
        .ok()
}

async fn log_endpoint_diagnostic(client: &reqwest::Client, endpoint: &str, context: &str) {
    match client
        .get(endpoint)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("unknown")
                .to_owned();
            let response_body = match response.text().await {
                Ok(body) => compact_log_value(&body),
                Err(error) => format!("<failed to read response body: {error}>"),
            };
            log::error!(
                "[GUI updater] {context}; endpoint={endpoint} status={status} content_type={content_type} response_preview={response_body:?}"
            );
        }
        Err(error) => {
            log::error!("[GUI updater] {context} failed; endpoint={endpoint} error={error}");
        }
    }
}

fn configured_updater_endpoints(app_handle: &tauri::AppHandle) -> Vec<String> {
    app_handle
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|config| config.get("endpoints"))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn compact_log_value(value: &str) -> String {
    let compacted = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compacted.chars();
    let preview: String = chars.by_ref().take(UPDATE_RESPONSE_PREVIEW_LIMIT).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else if preview.is_empty() {
        "<empty>".to_string()
    } else {
        preview
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use ed25519_dalek::SigningKey;
    use vertebrae_installer::{validate_manifest, MIN_FREE_SPACE};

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
        let output = std::process::Command::new("bun")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../scripts/create-release-manifest.mjs"
            ))
            .current_dir(directory.path())
            .env("VTB_UPDATE_PRIVATE_KEY", private_key)
            .env("VTB_UPDATE_PUBLIC_KEY", public_key)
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
        let space = validate_manifest("master", "1.2.3", Some("build-7"), TARGET_TRIPLE, &manifest)
            .unwrap();
        assert_eq!(space, MIN_FREE_SPACE + 22);
        verify_artifact("cli", &manifest.components["cli"], b"cli").unwrap();
        assert!(verify_artifact("cli", &manifest.components["cli"], b"bad").is_err());

        json["components"]["an-extra-component"]["url"] =
            serde_json::json!("https://example.test/tampered");
        let tampered: ReleaseManifest = serde_json::from_value(json).unwrap();
        assert!(
            validate_manifest("master", "1.2.3", Some("build-7"), TARGET_TRIPLE, &tampered)
                .is_err()
        );
    }
}
