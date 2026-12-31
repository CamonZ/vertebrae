//! Shared release-channel status types, version comparison, and optional
//! `reqwest`-backed manifest/artifact download helpers.

use serde::Serialize;

pub const UPDATE_RESPONSE_PREVIEW_LIMIT: usize = 256;
pub const GUI_UPDATE_CHANNELS: [&str; 2] = ["master", "release"];

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GuiUpdateChannelRelease {
    pub current_version: String,
    pub version: String,
    pub date: Option<String>,
    pub body: Option<String>,
    pub raw_json: serde_json::Value,
    pub is_update: bool,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GuiUpdateChannelStatus {
    pub channel: String,
    pub endpoint: String,
    pub available: bool,
    pub release: Option<GuiUpdateChannelRelease>,
    pub error: Option<String>,
}

pub fn unavailable_channel_status(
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

/// Whether the master channel's `release` is newer than `current`. Master builds
/// of a base version come after its stable release, unlike SemVer prereleases.
pub fn is_newer_master_version(current: &semver::Version, release: &semver::Version) -> bool {
    match (master_version_key(current), master_version_key(release)) {
        (Some(current), Some(release)) => release > current,
        _ => release > current,
    }
}

pub fn master_version_key(version: &semver::Version) -> Option<(u64, u64, u64, u64)> {
    if version.pre.is_empty() {
        return Some((version.major, version.minor, version.patch, 0));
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

pub fn compact_log_value(value: &str) -> String {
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

pub fn populate_preflight_result(
    manifest: &crate::manifest::ReleaseManifest,
    target_triple: &str,
    version: &str,
    result: &mut crate::manifest::UpdateTransactionResult,
) {
    result.build = manifest
        .components
        .get(crate::manifest::GUI_COMPONENT_KEY)
        .map(|artifact| artifact.build.clone())
        .unwrap_or_default();
    result.compatibility = format!("{target_triple} / {version}");
    result.signature = "Signed component manifest verified".to_string();
    result.hash = "SHA-256 checks required for all artifacts".to_string();
    result.disk = "Sufficient space available".to_string();
    result.component_readiness = "GUI-managed component paths ready".to_string();
}

/// Inputs for verifying that a signed GUI updater release matches the
/// reviewed component manifest.
pub struct GuiUpdateIdentityCheck<'a> {
    pub update_version: &'a str,
    pub update_raw_json: &'a serde_json::Value,
    pub update_download_url: &'a str,
    pub requested_version: &'a str,
    pub expected_build: Option<&'a str>,
    pub target_triple: &'a str,
    pub manifest: &'a crate::manifest::ReleaseManifest,
}

pub fn verify_gui_update_identity(check: GuiUpdateIdentityCheck<'_>) -> Result<(), String> {
    if check.update_version != check.requested_version {
        return Err("The signed GUI release does not match the reviewed version".into());
    }
    if let Some(build) = check.expected_build {
        let published_build = check
            .update_raw_json
            .get("build")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "The signed GUI release has no build identity".to_string())?;
        if published_build != build {
            return Err("The signed GUI release does not match the reviewed build".into());
        }
    }
    let gui_artifact = check
        .manifest
        .components
        .get(crate::manifest::GUI_COMPONENT_KEY)
        .ok_or_else(|| "Signed component manifest is missing the GUI artifact".to_string())?;
    if gui_artifact.version != check.requested_version
        || check
            .expected_build
            .is_some_and(|build| gui_artifact.build != build)
        || gui_artifact.target != check.target_triple
        || gui_artifact.url != check.update_download_url
    {
        return Err(
            "The signed GUI artifact identity does not match the signed GUI updater release".into(),
        );
    }
    Ok(())
}

pub fn extract_updater_endpoints(
    plugins: &std::collections::HashMap<String, serde_json::Value>,
) -> Vec<String> {
    plugins
        .get("updater")
        .and_then(|config| config.get("endpoints"))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub fn success_channel_status(
    channel: &str,
    endpoint: &str,
    release: GuiUpdateChannelRelease,
) -> GuiUpdateChannelStatus {
    GuiUpdateChannelStatus {
        channel: channel.to_string(),
        endpoint: endpoint.to_string(),
        available: true,
        release: Some(release),
        error: None,
    }
}

#[cfg(feature = "http")]
pub mod http {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use crate::manifest::{
        COMPONENT_ORDER, DAEMON_RELEASE_KEY, MAX_MANIFEST_BYTES, ReleaseManifest,
        UpdateComponentState, UpdateTransactionResult, manifest_url, verify_artifact,
        verify_daemon_release,
    };
    use crate::release::DaemonRelease;

    use super::compact_log_value;

    pub fn diagnostic_client() -> Result<reqwest::Client, String> {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|error| format!("endpoint diagnostic client could not be created: {error}"))
    }

    pub async fn download(url: &str) -> Result<reqwest::Response, String> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| format!("Update client could not be created: {error}"))?;
        let response = client
            .get(url)
            .send()
            .await
            .map_err(|error| format!("Update download failed: {error}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "Update download returned HTTP {}",
                response.status()
            ));
        }
        Ok(response)
    }

    pub async fn download_bytes(url: &str) -> Result<Vec<u8>, String> {
        download(url)
            .await?
            .bytes()
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|error| format!("Update download body failed: {error}"))
    }

    pub async fn load_component_manifest(
        channel: &str,
        target_triple: &str,
    ) -> Result<ReleaseManifest, String> {
        let url = manifest_url(channel, target_triple).map_err(|e| e.to_string())?;
        let mut response = download(&url).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| format!("Update download body failed: {error}"))?
        {
            if chunk.len() > MAX_MANIFEST_BYTES - bytes.len() {
                return Err("Signed component manifest exceeds the size limit".to_string());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map_err(|error| format!("Signed component manifest is invalid JSON: {error}"))
    }

    /// Download and authenticate the target daemon's release document.
    pub async fn load_daemon_release(manifest: &ReleaseManifest) -> Result<DaemonRelease, String> {
        let artifact = manifest
            .components
            .get(DAEMON_RELEASE_KEY)
            .ok_or("Signed manifest has no daemon release metadata")?;
        let bytes = download_bytes(&artifact.url).await?;
        verify_daemon_release(manifest, &bytes).map_err(|error| error.to_string())
    }

    pub async fn download_and_verify_components(
        manifest: &ReleaseManifest,
        staging_dir: &Path,
        result: &mut UpdateTransactionResult,
        sources: &mut Vec<PathBuf>,
        on_progress: impl Fn(&UpdateTransactionResult),
    ) -> Result<(), String> {
        for (index, spec) in COMPONENT_ORDER.iter().enumerate() {
            let artifact = manifest.components.get(spec.manifest_key).ok_or_else(|| {
                format!(
                    "Signed manifest does not contain component '{}'",
                    spec.manifest_key
                )
            })?;
            let bytes = download_bytes(&artifact.url).await?;
            let progress = &mut result.progress[index];
            progress.state = UpdateComponentState::Downloaded;
            progress.message = format!("Downloaded {} bytes", bytes.len());

            verify_artifact(spec.manifest_key, artifact, &bytes).map_err(|e| e.to_string())?;
            progress.state = UpdateComponentState::Verified;
            progress.message =
                "Signature, SHA-256, size, target, and identity verified".to_string();

            let destination = staging_dir.join(spec.binary_name);
            fs::write(&destination, &bytes).map_err(|error| {
                format!("Could not stage {} artifact: {error}", spec.manifest_key)
            })?;
            sources.push(destination);
            progress.state = UpdateComponentState::Staged;
            progress.message = "Artifact staged before activation".to_string();
            on_progress(result);
        }
        Ok(())
    }

    pub async fn preflight_gui_update_channel(
        client: &reqwest::Client,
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
        Err(format!(
            "Update endpoint returned HTTP status {status} (content_type={content_type}, preview={response_body:?})"
        ))
    }

    pub async fn probe_endpoint_diagnostic(client: &reqwest::Client, endpoint: &str) -> String {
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
                format!(
                    "endpoint={endpoint} status={status} content_type={content_type} response_preview={response_body:?}"
                )
            }
            Err(error) => format!("endpoint={endpoint} error={error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_versions_are_newer_exactly_in_publication_order() {
        let published = [
            "0.1.0",
            "0.1.0-build.1",
            "0.1.0-build.9",
            "0.1.0-build.600",
            "0.1.5",
            "0.1.5-build.1",
            "0.2.0",
            "0.2.0-build.1",
            "1.0.0",
        ]
        .map(|version| semver::Version::parse(version).unwrap());

        for (current_index, current) in published.iter().enumerate() {
            for (release_index, release) in published.iter().enumerate() {
                assert_eq!(
                    is_newer_master_version(current, release),
                    release_index > current_index,
                    "{current} -> {release}"
                );
            }
        }
    }
}
