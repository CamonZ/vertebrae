//! Signed update manifest parsing, Ed25519 signature verification, SHA-256
//! artifact checks, preflight validation, and progress result types.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::daemon_probe::READINESS_PROBE_VERSION;
use crate::disk::{available_space, sha256_hex};
use crate::error::InstallerError;
use crate::paths::{data_bin_dir, data_dir, symlink_path};
use crate::release::{DaemonRelease, MAX_RELEASE_DOCUMENT_BYTES};

pub const UPDATE_CHANNEL_BASE: &str =
    "https://github.com/CamonZ/vertebrae/releases/download/channel-";

pub const COMPONENT_ORDER: [ComponentSpec; 4] = [
    ComponentSpec {
        manifest_key: "cli",
        binary_name: "vtb",
    },
    ComponentSpec {
        manifest_key: "daemon",
        binary_name: "vtb-daemon",
    },
    ComponentSpec {
        manifest_key: "gate",
        binary_name: "vtb-gate",
    },
    ComponentSpec {
        manifest_key: "scorer",
        binary_name: "vtb-scorer",
    },
];

pub const MANIFEST_SCHEMA: u32 = 2;
/// The Ed25519 keys that may sign a component manifest, in the encoding of the
/// `VTB_UPDATE_PUBLIC_KEY` release variable. The key a manifest carries only
/// selects one of these. `docs/update-recovery.md` says how to rotate them.
pub const TRUSTED_MANIFEST_KEYS: &[&str] = &["KKqJ+1xOHdrBxKHDeJwGCsRKHTXYL94sniRAkKdSwxo="];
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
pub const GUI_COMPONENT_KEY: &str = "gui";
/// Signed component holding the target daemon's [`DaemonRelease`] document.
/// Additive in schema 2: older updaters verify its entry and do not install it.
pub const DAEMON_RELEASE_KEY: &str = "daemon-release";
/// The GUI's progress entry follows every managed component's.
pub const GUI_PROGRESS: usize = COMPONENT_ORDER.len();
pub const DAEMON_PROGRESS: usize = 1;
pub const MIN_FREE_SPACE: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentSpec {
    pub manifest_key: &'static str,
    pub binary_name: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum UpdateComponentState {
    Pending,
    Downloaded,
    Verified,
    Staged,
    Activated,
    HealthChecked,
    PendingRelaunch,
    RolledBack,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UpdateComponentResult {
    pub component: String,
    pub state: UpdateComponentState,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum UpdateTransactionState {
    Preflight,
    Downloading,
    Verifying,
    Activating,
    HealthChecked,
    DeferredRelaunch,
    Success,
    PartialFailure,
    RetryableFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UpdateTransactionResult {
    pub transaction_id: Option<String>,
    pub state: UpdateTransactionState,
    pub channel: String,
    pub version: String,
    pub build: String,
    pub progress: Vec<UpdateComponentResult>,
    pub compatibility: String,
    pub signature: String,
    pub hash: String,
    pub disk: String,
    pub component_readiness: String,
    pub daemon_service: String,
    pub recovery_action: Option<String>,
    pub restart_forced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub schema: u32,
    pub channel: String,
    pub generated_at: String,
    pub components: BTreeMap<String, ArtifactManifest>,
    pub signature: String,
    pub public_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactManifest {
    pub version: String,
    pub build: String,
    pub target: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub signature: String,
    pub public_key: String,
}

/// The release a manifest must describe and the keys that may have signed it.
#[derive(Debug, Clone, Copy)]
pub struct ExpectedRelease<'a> {
    pub channel: &'a str,
    pub version: &'a str,
    pub build: Option<&'a str>,
    pub target_triple: &'a str,
    pub trusted_keys: &'a [&'a str],
}

impl<'a> ExpectedRelease<'a> {
    /// Expect a release signed by one of [`TRUSTED_MANIFEST_KEYS`].
    pub fn new(
        channel: &'a str,
        version: &'a str,
        build: Option<&'a str>,
        target_triple: &'a str,
    ) -> Self {
        Self {
            channel,
            version,
            build,
            target_triple,
            trusted_keys: TRUSTED_MANIFEST_KEYS,
        }
    }
}

pub fn manifest_url(channel: &str, target_triple: &str) -> Result<String, InstallerError> {
    if !matches!(channel, "master" | "release") {
        return Err(InstallerError::Update {
            reason: "Unsupported update channel".to_string(),
        });
    }
    Ok(format!(
        "{UPDATE_CHANNEL_BASE}{channel}/latest-v3-{target_triple}.json"
    ))
}

pub fn gui_manifest_url(channel: &str) -> Result<String, InstallerError> {
    if !matches!(channel, "master" | "release") {
        return Err(InstallerError::Update {
            reason: "Unsupported update channel".to_string(),
        });
    }
    Ok(format!("{UPDATE_CHANNEL_BASE}{channel}/gui-latest-v3.json"))
}

pub fn require_explicit_approval(approved: bool) -> Result<(), InstallerError> {
    if approved {
        Ok(())
    } else {
        Err(InstallerError::Update {
            reason: "Explicit GUI approval is required before applying an update.".to_string(),
        })
    }
}

pub fn empty_result(channel: &str, version: &str, build: Option<&str>) -> UpdateTransactionResult {
    UpdateTransactionResult {
        transaction_id: None,
        state: UpdateTransactionState::Preflight,
        channel: channel.to_string(),
        version: version.to_string(),
        build: build.unwrap_or_default().to_string(),
        progress: COMPONENT_ORDER
            .iter()
            .map(|spec| spec.manifest_key)
            .chain(std::iter::once(GUI_COMPONENT_KEY))
            .map(|component| UpdateComponentResult {
                component: component.to_string(),
                state: UpdateComponentState::Pending,
                message: "Waiting for preflight".to_string(),
            })
            .collect(),
        compatibility: "Pending".to_string(),
        signature: "Pending".to_string(),
        hash: "Pending".to_string(),
        disk: "Pending".to_string(),
        component_readiness: "Pending".to_string(),
        daemon_service: "Not checked".to_string(),
        recovery_action: None,
        restart_forced: false,
    }
}

pub fn failed_result(
    mut result: UpdateTransactionResult,
    error_message: &str,
    retryable: bool,
) -> UpdateTransactionResult {
    result.state = if retryable {
        UpdateTransactionState::RetryableFailure
    } else {
        UpdateTransactionState::PartialFailure
    };
    result.recovery_action = Some(if retryable {
        format!(
            "No components were activated; correct the release or network issue and retry: {error_message}"
        )
    } else {
        format!(
            "Previous active components were preserved or restored; retry the approved release: {error_message}"
        )
    });
    for component in &mut result.progress {
        if !retryable && component.component != GUI_COMPONENT_KEY {
            component.state = UpdateComponentState::RolledBack;
            component.message = "Previous active component preserved".to_string();
        } else if !matches!(
            component.state,
            UpdateComponentState::Activated
                | UpdateComponentState::HealthChecked
                | UpdateComponentState::RolledBack
        ) {
            component.state = UpdateComponentState::Failed;
            component.message = error_message.to_string();
        }
    }
    result
}

/// Result of an update that stopped with its new components still installed.
pub fn held_result(
    mut result: UpdateTransactionResult,
    error_message: &str,
) -> UpdateTransactionResult {
    result.state = UpdateTransactionState::PartialFailure;
    result.recovery_action = Some(format!(
        "The new daemon and tools stay installed. Update to {} again to finish. If it keeps failing, install the current Vertebrae app by hand; your chats are kept. {error_message}",
        result.version
    ));
    let gui = &mut result.progress[GUI_PROGRESS];
    gui.state = UpdateComponentState::Failed;
    gui.message = error_message.to_string();
    result
}

pub fn mark_components(
    result: &mut UpdateTransactionResult,
    state: UpdateComponentState,
    message: &str,
) {
    for index in 0..COMPONENT_ORDER.len() {
        result.progress[index].state = state.clone();
        result.progress[index].message = message.to_string();
    }
}

pub fn validate_preflight(
    expected: &ExpectedRelease<'_>,
    manifest: &ReleaseManifest,
) -> Result<(), InstallerError> {
    let required_space = validate_manifest(expected, manifest)?;
    for spec in COMPONENT_ORDER {
        if !is_managed_or_absent(spec.binary_name)? {
            return Err(InstallerError::Update {
                reason: format!("Component '{}' is not GUI-managed", spec.manifest_key),
            });
        }
    }
    let root = data_dir()?;
    fs::create_dir_all(&root).map_err(|error| InstallerError::CreateDir {
        path: root.clone(),
        reason: error.to_string(),
    })?;
    if available_space(&root).map_err(|error| InstallerError::Update {
        reason: error.to_string(),
    })? < required_space
    {
        return Err(InstallerError::Update {
            reason: "Not enough disk space for the verified release".to_string(),
        });
    }
    Ok(())
}

/// Authenticate a manifest against the trusted keys and check that it describes
/// the expected release. Returns the disk space the release needs.
pub fn validate_manifest(
    expected: &ExpectedRelease<'_>,
    manifest: &ReleaseManifest,
) -> Result<u64, InstallerError> {
    let ExpectedRelease {
        channel,
        version,
        build: expected_build,
        target_triple,
        trusted_keys,
    } = *expected;
    if manifest.schema != MANIFEST_SCHEMA {
        return Err(InstallerError::Update {
            reason: format!("Unsupported component manifest schema {}", manifest.schema),
        });
    }
    if !matches!(channel, "master" | "release") || manifest.channel != channel {
        return Err(InstallerError::Update {
            reason: "Selected update channel does not match the signed manifest".to_string(),
        });
    }
    verify_manifest_signature(manifest, trusted_keys)?;
    let names = COMPONENT_ORDER
        .iter()
        .map(|spec| spec.manifest_key)
        .chain([GUI_COMPONENT_KEY, DAEMON_RELEASE_KEY]);
    let mut required_space = MIN_FREE_SPACE;
    for name in names {
        let artifact = manifest
            .components
            .get(name)
            .ok_or_else(|| InstallerError::Update {
                reason: format!("Signed manifest is missing required component '{name}'"),
            })?;
        if version.is_empty() || artifact.version != version {
            return Err(InstallerError::Update {
                reason: "Selected release version does not match the signed artifacts".to_string(),
            });
        }
        if expected_build.is_some_and(|build| artifact.build != build) {
            return Err(InstallerError::Update {
                reason: "Selected release build does not match the signed artifacts".to_string(),
            });
        }
        validate_artifact_metadata(name, artifact, &manifest.public_key, target_triple)?;
        required_space =
            required_space
                .checked_add(artifact.size)
                .ok_or_else(|| InstallerError::Update {
                    reason: "Signed release size exceeds supported limits".to_string(),
                })?;
        if name == DAEMON_RELEASE_KEY && artifact.size > MAX_RELEASE_DOCUMENT_BYTES as u64 {
            return Err(InstallerError::Update {
                reason: "Signed daemon release metadata exceeds the size limit".to_string(),
            });
        }
    }
    Ok(required_space)
}

/// Authenticate the target daemon's release document against its entry in a
/// manifest that already passed [`validate_manifest`].
pub fn verify_daemon_release(
    manifest: &ReleaseManifest,
    bytes: &[u8],
) -> Result<DaemonRelease, InstallerError> {
    let artifact =
        manifest
            .components
            .get(DAEMON_RELEASE_KEY)
            .ok_or_else(|| InstallerError::Update {
                reason: "Signed manifest has no daemon release metadata".to_string(),
            })?;
    verify_artifact(DAEMON_RELEASE_KEY, artifact, bytes)?;
    let release = DaemonRelease::parse(bytes)?;
    if release.version != artifact.version || release.build != artifact.build {
        return Err(InstallerError::Update {
            reason: "Daemon release metadata describes a different release".to_string(),
        });
    }
    if release.readiness_probe < READINESS_PROBE_VERSION {
        return Err(InstallerError::Update {
            reason: "The target daemon does not answer this updater's readiness probe".to_string(),
        });
    }
    Ok(release)
}

pub fn validate_artifact_metadata(
    name: &str,
    artifact: &ArtifactManifest,
    public_key: &str,
    target_triple: &str,
) -> Result<(), InstallerError> {
    if artifact.target != target_triple {
        return Err(InstallerError::Update {
            reason: format!(
                "Component '{name}' targets {}, expected {target_triple}",
                artifact.target
            ),
        });
    }
    if artifact.url.parse::<Url>().is_err() || !artifact.url.starts_with("https://") {
        return Err(InstallerError::Update {
            reason: format!("Component '{name}' has an unsafe artifact URL"),
        });
    }
    if artifact.sha256.len() != 64 || !artifact.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(InstallerError::Update {
            reason: format!("Component '{name}' has an invalid SHA-256"),
        });
    }
    if artifact.public_key != public_key {
        return Err(InstallerError::Update {
            reason: format!("Component '{name}' has a different signing identity"),
        });
    }
    Ok(())
}

/// Verify that one of `trusted_keys` signed the manifest. A valid signature by
/// any other key, including the one the manifest carries, is rejected.
pub fn verify_manifest_signature(
    manifest: &ReleaseManifest,
    trusted_keys: &[&str],
) -> Result<(), InstallerError> {
    verify_trusted_signature(
        &manifest.public_key,
        &manifest_signature_payload(manifest),
        &manifest.signature,
        trusted_keys,
    )
}

/// Verify `signature` with `public_key`, which must be one of `trusted_keys`.
pub(crate) fn verify_trusted_signature(
    public_key: &str,
    payload: &str,
    signature: &str,
    trusted_keys: &[&str],
) -> Result<(), InstallerError> {
    let signer = decode_public_key(public_key)?;
    if !trusted_keys
        .iter()
        .any(|trusted| decode_public_key(trusted).is_ok_and(|trusted| trusted == signer))
    {
        return Err(InstallerError::Update {
            reason: "The component manifest is not signed by a trusted key".to_string(),
        });
    }
    verify_signature(public_key, payload, signature)
}

pub fn manifest_signature_payload(manifest: &ReleaseManifest) -> String {
    let entries: Vec<_> = manifest
        .components
        .iter()
        .map(|(name, artifact)| {
            (
                name,
                &artifact.version,
                &artifact.build,
                &artifact.target,
                &artifact.url,
                &artifact.sha256,
                artifact.size,
                &artifact.signature,
                &artifact.public_key,
            )
        })
        .collect();
    serde_json::json!([
        "vertebrae-manifest-v2",
        manifest.schema,
        manifest.channel,
        manifest.generated_at,
        manifest.public_key,
        entries,
    ])
    .to_string()
}

/// Verify downloaded bytes against their entry in a manifest that already
/// passed [`validate_manifest`], which is what makes the entry's key trusted.
pub fn verify_artifact(
    component: &str,
    artifact: &ArtifactManifest,
    bytes: &[u8],
) -> Result<(), InstallerError> {
    verify_artifact_digest(component, artifact, bytes.len() as u64, &sha256_hex(bytes))
}

/// [`verify_artifact`] for a download whose size and lowercase SHA-256 digest
/// are already known.
pub(crate) fn verify_artifact_digest(
    component: &str,
    artifact: &ArtifactManifest,
    size: u64,
    digest: &str,
) -> Result<(), InstallerError> {
    if size != artifact.size {
        return Err(InstallerError::Update {
            reason: format!("Artifact '{component}' size does not match the signed manifest"),
        });
    }
    if digest != artifact.sha256.to_ascii_lowercase() {
        return Err(InstallerError::Update {
            reason: format!("Artifact '{component}' SHA-256 verification failed"),
        });
    }
    verify_signature(
        &artifact.public_key,
        &signature_payload(component, artifact),
        &artifact.signature,
    )
}

pub fn signature_payload(component: &str, artifact: &ArtifactManifest) -> String {
    format!(
        "vertebrae-artifact-v1\ncomponent={component}\nversion={}\nbuild={}\ntarget={}\nurl={}\nsha256={}\nsize={}\n",
        artifact.version,
        artifact.build,
        artifact.target,
        artifact.url,
        artifact.sha256,
        artifact.size
    )
}

pub fn verify_signature(
    public_key: &str,
    payload: &str,
    encoded_signature: &str,
) -> Result<(), InstallerError> {
    let key_bytes = decode_public_key(public_key)?;
    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|error| InstallerError::Update {
        reason: format!("Invalid component signing key: {error}"),
    })?;
    let signature_bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded_signature)
        .map_err(|error| InstallerError::Update {
            reason: format!("Invalid component signature encoding: {error}"),
        })?;
    let signature =
        Signature::from_slice(&signature_bytes).map_err(|error| InstallerError::Update {
            reason: format!("Invalid component signature: {error}"),
        })?;
    key.verify(payload.as_bytes(), &signature)
        .map_err(|error| InstallerError::Update {
            reason: format!("Component signature verification failed: {error}"),
        })
}

pub fn decode_public_key(value: &str) -> Result<[u8; 32], InstallerError> {
    let trimmed = value.trim();
    let decoded = if trimmed.contains("BEGIN PUBLIC KEY") {
        let body = trimmed
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .collect::<String>();
        base64::engine::general_purpose::STANDARD.decode(body)
    } else {
        base64::engine::general_purpose::STANDARD.decode(trimmed)
    }
    .map_err(|error| InstallerError::Update {
        reason: format!("Invalid component public key encoding: {error}"),
    })?;

    let key = if decoded.len() == 32 {
        decoded.as_slice()
    } else if decoded.len() >= 32 {
        &decoded[decoded.len() - 32..]
    } else {
        return Err(InstallerError::Update {
            reason: "Component public key must contain 32 Ed25519 bytes".to_string(),
        });
    };
    key.try_into().map_err(|_| InstallerError::Update {
        reason: "Component public key must contain 32 Ed25519 bytes".to_string(),
    })
}

pub fn is_managed_or_absent(component: &str) -> Result<bool, InstallerError> {
    let link = symlink_path(component)?;
    let staged = data_bin_dir()?.join(component);
    match fs::symlink_metadata(&link) {
        Err(_) => Ok(true),
        Ok(meta) if meta.file_type().is_symlink() => Ok(fs::read_link(&link)
            .map(|target| {
                let target = if target.is_absolute() {
                    target
                } else {
                    link.parent().unwrap_or_else(|| Path::new(".")).join(target)
                };
                target == staged
            })
            .unwrap_or(false)),
        Ok(_) => Ok(false),
    }
}

pub fn verify_managed_component_links() -> Result<(), InstallerError> {
    for spec in COMPONENT_ORDER {
        if !is_managed_component_active(spec.binary_name)? {
            return Err(InstallerError::Update {
                reason: format!("Managed symlink check failed for {}", spec.manifest_key),
            });
        }
    }
    Ok(())
}

pub fn is_managed_component_active(component: &str) -> Result<bool, InstallerError> {
    let link = symlink_path(component)?;
    let staged = data_bin_dir()?.join(component);
    let metadata = match fs::symlink_metadata(&link) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(InstallerError::Update {
                reason: error.to_string(),
            });
        }
    };
    if !metadata.file_type().is_symlink() || !staged.is_file() {
        return Ok(false);
    }
    let target = fs::read_link(&link).map_err(|error| InstallerError::Update {
        reason: error.to_string(),
    })?;
    let target = if target.is_absolute() {
        target
    } else {
        link.parent().unwrap_or_else(|| Path::new(".")).join(target)
    };
    Ok(target == staged)
}

pub fn managed_daemon_artifact_changed(candidate: &Path) -> Result<bool, InstallerError> {
    let managed = data_bin_dir()?.join("vtb-daemon");
    let candidate_bytes = fs::read(candidate).map_err(|error| InstallerError::Update {
        reason: format!("Could not read staged daemon artifact before activation: {error}"),
    })?;
    let managed_bytes = match fs::read(&managed) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(InstallerError::Update {
                reason: format!(
                    "Could not read managed daemon artifact before activation: {error}"
                ),
            });
        }
    };
    Ok(artifact_bytes_changed(
        managed_bytes.as_deref(),
        &candidate_bytes,
    ))
}

pub fn artifact_bytes_changed(previous: Option<&[u8]>, candidate: &[u8]) -> bool {
    previous != Some(candidate)
}

pub fn make_staging_dir(version: &str, build: Option<&str>) -> Result<PathBuf, InstallerError> {
    let root = data_dir()?;
    let suffix = build.unwrap_or("unknown").replace(['/', '\\'], "_");
    let path = root.join(format!(
        ".update-staging-{version}-{suffix}-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&path).map_err(|error| InstallerError::CreateDir {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    Ok(path)
}

pub fn remove_staging_dir(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const TEST_TARGET: &str = "aarch64-apple-darwin";

    fn encoded_key(signing_key: &SigningKey) -> String {
        base64::engine::general_purpose::STANDARD.encode(signing_key.verifying_key().as_bytes())
    }

    fn fixture_release<'a>(trusted_keys: &'a [&'a str]) -> ExpectedRelease<'a> {
        ExpectedRelease {
            trusted_keys,
            ..ExpectedRelease::new("release", "1.2.3", Some("build-7"), TEST_TARGET)
        }
    }

    #[test]
    fn a_validly_self_signed_manifest_from_an_untrusted_key_is_rejected() {
        let attacker = SigningKey::from_bytes(&[7; 32]);
        let manifest = fixture_manifest(&attacker);
        let attacker_key = encoded_key(&attacker);
        validate_manifest(&fixture_release(&[&attacker_key]), &manifest)
            .expect("only the signer is wrong with this manifest");

        let pinned = ExpectedRelease::new("release", "1.2.3", Some("build-7"), TEST_TARGET);
        let error = validate_manifest(&pinned, &manifest)
            .unwrap_err()
            .to_string();
        assert!(error.contains("not signed by a trusted key"), "{error}");
        assert!(validate_preflight(&pinned, &manifest).is_err());

        // Naming the trusted key does not help without its signature.
        let mut impostor = manifest;
        impostor.public_key = TRUSTED_MANIFEST_KEYS[0].to_string();
        for artifact in impostor.components.values_mut() {
            artifact.public_key = TRUSTED_MANIFEST_KEYS[0].to_string();
        }
        sign_manifest(&mut impostor, &attacker);
        let error = validate_manifest(&pinned, &impostor)
            .unwrap_err()
            .to_string();
        assert!(error.contains("signature verification failed"), "{error}");
    }

    #[test]
    fn a_published_manifest_passes_with_the_pinned_keys() {
        let manifest: ReleaseManifest =
            serde_json::from_str(include_str!("../tests/fixtures/published-manifest.json"))
                .unwrap();
        let expected =
            ExpectedRelease::new("master", "0.1.0-build.577", Some("ab12f042"), TEST_TARGET);
        validate_manifest(&expected, &manifest).unwrap();
        for key in TRUSTED_MANIFEST_KEYS {
            VerifyingKey::from_bytes(&decode_public_key(key).unwrap()).unwrap();
        }
    }

    #[test]
    fn every_trusted_key_is_accepted_during_a_rotation() {
        let [old, new] = [7, 8].map(|seed| SigningKey::from_bytes(&[seed; 32]));
        let [old_key, new_key] = [&old, &new].map(encoded_key);
        let both = [old_key.as_str(), new_key.as_str()];
        for signer in [&old, &new] {
            validate_manifest(&fixture_release(&both), &fixture_manifest(signer)).unwrap();
        }
        let retired = fixture_release(&both[1..]);
        assert!(validate_manifest(&retired, &fixture_manifest(&old)).is_err());
        assert!(validate_manifest(&fixture_release(&[]), &fixture_manifest(&new)).is_err());
    }

    fn daemon_release_bytes(version: &str, build: &str) -> Vec<u8> {
        serde_json::to_vec(&DaemonRelease::current(crate::ReleaseIdentity {
            version: version.to_string(),
            build: build.to_string(),
        }))
        .unwrap()
    }

    fn sign_component(
        manifest: &mut ReleaseManifest,
        signing_key: &SigningKey,
        name: &str,
        bytes: &[u8],
    ) {
        let artifact = manifest.components.get_mut(name).unwrap();
        artifact.sha256 = sha256_hex(bytes);
        artifact.size = bytes.len() as u64;
        artifact.signature = base64::engine::general_purpose::STANDARD.encode(
            signing_key
                .sign(signature_payload(name, artifact).as_bytes())
                .to_bytes(),
        );
        sign_manifest(manifest, signing_key);
    }

    fn sign_manifest(manifest: &mut ReleaseManifest, signing_key: &SigningKey) {
        manifest.signature = base64::engine::general_purpose::STANDARD.encode(
            signing_key
                .sign(manifest_signature_payload(manifest).as_bytes())
                .to_bytes(),
        );
    }

    #[test]
    fn daemon_release_metadata_must_be_present_signed_and_for_this_release() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let manifest = fixture_manifest(&key);
        let trusted_key = encoded_key(&key);
        let validate = |manifest: &ReleaseManifest| {
            validate_manifest(&fixture_release(&[&trusted_key]), manifest)
        };
        let bytes = daemon_release_bytes("1.2.3", "build-7");
        validate(&manifest).unwrap();
        let release = verify_daemon_release(&manifest, &bytes).unwrap();
        assert_eq!(release.version, "1.2.3");

        let mut missing = manifest.clone();
        missing.components.remove(DAEMON_RELEASE_KEY);
        assert!(validate(&missing).is_err(), "removal breaks the signature");
        sign_manifest(&mut missing, &key);
        let error = validate(&missing).unwrap_err().to_string();
        assert!(error.contains(DAEMON_RELEASE_KEY), "{error}");
        assert!(verify_daemon_release(&missing, &bytes).is_err());

        let mut tampered = bytes.clone();
        *tampered.last_mut().unwrap() = b' ';
        assert!(verify_daemon_release(&manifest, &tampered).is_err());

        let mut foreign = manifest.clone();
        sign_component(
            &mut foreign,
            &SigningKey::from_bytes(&[8; 32]),
            DAEMON_RELEASE_KEY,
            &bytes,
        );
        assert!(validate(&foreign).is_err());
        assert!(verify_daemon_release(&foreign, &bytes).is_err());

        let mut old_probe: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        old_probe["readiness_probe"] = serde_json::json!(0);
        for bad in [
            daemon_release_bytes("1.2.2", "build-7"),
            daemon_release_bytes("1.2.3", "build-6"),
            old_probe.to_string().into_bytes(),
            b"{}".to_vec(),
        ] {
            let mut signed = manifest.clone();
            sign_component(&mut signed, &key, DAEMON_RELEASE_KEY, &bad);
            validate(&signed).unwrap();
            assert!(verify_daemon_release(&signed, &bad).is_err());
        }

        let mut oversized = manifest.clone();
        let padded = vec![b' '; MAX_RELEASE_DOCUMENT_BYTES + 1];
        sign_component(&mut oversized, &key, DAEMON_RELEASE_KEY, &padded);
        assert!(validate(&oversized).is_err());
    }

    fn fixture_manifest(signing_key: &SigningKey) -> ReleaseManifest {
        let public_key = encoded_key(signing_key);
        let mut components = BTreeMap::new();
        let daemon_release = daemon_release_bytes("1.2.3", "build-7");
        for spec in
            COMPONENT_ORDER
                .iter()
                .copied()
                .chain(
                    [GUI_COMPONENT_KEY, DAEMON_RELEASE_KEY].map(|key| ComponentSpec {
                        manifest_key: key,
                        binary_name: key,
                    }),
                )
        {
            let bytes = if spec.manifest_key == DAEMON_RELEASE_KEY {
                daemon_release.as_slice()
            } else {
                spec.manifest_key.as_bytes()
            };
            let mut artifact = ArtifactManifest {
                version: "1.2.3".to_string(),
                build: "build-7".to_string(),
                target: TEST_TARGET.to_string(),
                url: format!("https://example.test/{}", spec.manifest_key),
                sha256: sha256_hex(bytes),
                size: bytes.len() as u64,
                signature: String::new(),
                public_key: public_key.clone(),
            };
            artifact.signature = base64::engine::general_purpose::STANDARD.encode(
                signing_key
                    .sign(signature_payload(spec.manifest_key, &artifact).as_bytes())
                    .to_bytes(),
            );
            components.insert(spec.manifest_key.to_string(), artifact);
        }
        let mut manifest = ReleaseManifest {
            schema: MANIFEST_SCHEMA,
            channel: "release".to_string(),
            generated_at: "2026-08-10T00:00:00Z".to_string(),
            components,
            signature: String::new(),
            public_key,
        };
        manifest.signature = base64::engine::general_purpose::STANDARD.encode(
            signing_key
                .sign(manifest_signature_payload(&manifest).as_bytes())
                .to_bytes(),
        );
        manifest
    }

    #[test]
    fn signed_manifest_and_artifacts_verify_and_reject_tampering() {
        let signing_key = SigningKey::from_bytes(&[7; 32]);
        let manifest = fixture_manifest(&signing_key);
        let space = validate_manifest(&fixture_release(&[&encoded_key(&signing_key)]), &manifest)
            .expect("valid manifest");
        assert!(space > MIN_FREE_SPACE);
        verify_artifact("cli", &manifest.components["cli"], b"cli").expect("valid cli");
        assert!(verify_artifact("cli", &manifest.components["cli"], b"tampered").is_err());

        let mut bad_sig = manifest.clone();
        bad_sig.signature = base64::engine::general_purpose::STANDARD.encode([0; 64]);
        assert!(
            validate_manifest(&fixture_release(&[&encoded_key(&signing_key)]), &bad_sig).is_err()
        );
    }

    #[test]
    fn unknown_components_and_unsigned_fields_are_ignored_but_signed_urls_are_not() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let trusted_key = encoded_key(&key);
        let trusted_keys = [trusted_key.as_str()];
        let expected = fixture_release(&trusted_keys);

        let mut manifest = fixture_manifest(&key);
        let future = manifest.components["cli"].clone();
        manifest
            .components
            .insert("a-future-component".to_string(), future);
        sign_manifest(&mut manifest, &key);

        let mut json = serde_json::to_value(&manifest).unwrap();
        json["notes"] = serde_json::Value::Null;
        json["components"]["cli"]["description"] = serde_json::json!("Optional metadata");
        validate_manifest(&expected, &serde_json::from_value(json.clone()).unwrap()).unwrap();

        json["components"]["a-future-component"]["url"] =
            serde_json::json!("https://example.test/tampered");
        assert!(validate_manifest(&expected, &serde_json::from_value(json).unwrap()).is_err());
    }

    #[test]
    #[serial_test::serial]
    fn signed_fixture_validates_without_release_notes() {
        let signing_key = SigningKey::from_bytes(&[7; 32]);
        let manifest = fixture_manifest(&signing_key);
        assert!(
            validate_preflight(&fixture_release(&[&encoded_key(&signing_key)]), &manifest).is_ok()
        );
        for (component, bytes) in [
            ("cli", b"cli".as_slice()),
            ("daemon", b"daemon".as_slice()),
            ("gate", b"gate".as_slice()),
            ("scorer", b"scorer".as_slice()),
            ("gui", b"gui".as_slice()),
        ] {
            verify_artifact(component, &manifest.components[component], bytes).unwrap();
        }
    }

    #[test]
    #[serial_test::serial]
    fn wrong_target_and_hash_stop_before_activation() {
        let signing_key = SigningKey::from_bytes(&[8; 32]);
        let mut manifest = fixture_manifest(&signing_key);
        manifest.components.get_mut("daemon").unwrap().target = "wrong-target".to_string();
        assert!(
            validate_preflight(&fixture_release(&[&encoded_key(&signing_key)]), &manifest).is_err()
        );

        let mut manifest = fixture_manifest(&signing_key);
        manifest.components.get_mut("cli").unwrap().sha256 = "0".repeat(64);
        assert!(verify_artifact("cli", &manifest.components["cli"], b"cli").is_err());
    }

    #[test]
    fn declined_approval_is_gated_before_network_or_filesystem_work() {
        let error = require_explicit_approval(false).expect_err("declined update must be gated");
        assert_eq!(
            error.to_string(),
            "Explicit GUI approval is required before applying an update."
        );
        assert!(require_explicit_approval(true).is_ok());
        assert!(manifest_url("beta", TEST_TARGET).is_err());
        assert!(gui_manifest_url("beta").is_err());
    }

    #[test]
    #[serial_test::serial]
    fn invalid_manifest_signature_stops_preflight() {
        let signing_key = SigningKey::from_bytes(&[9; 32]);
        let mut manifest = fixture_manifest(&signing_key);
        manifest.signature = base64::engine::general_purpose::STANDARD.encode([0; 64]);

        assert!(
            validate_preflight(&fixture_release(&[&encoded_key(&signing_key)]), &manifest).is_err()
        );
    }

    #[test]
    fn component_order_maps_manifest_keys_to_managed_binary_names() {
        assert_eq!(
            COMPONENT_ORDER
                .iter()
                .map(|spec| (spec.manifest_key, spec.binary_name))
                .collect::<Vec<_>>(),
            vec![
                ("cli", "vtb"),
                ("daemon", "vtb-daemon"),
                ("gate", "vtb-gate"),
                ("scorer", "vtb-scorer"),
            ]
        );
    }

    #[test]
    fn daemon_change_detection_compares_actual_artifact_bytes() {
        assert!(!artifact_bytes_changed(Some(b"same"), b"same"));
        assert!(artifact_bytes_changed(Some(b"old"), b"new"));
        assert!(artifact_bytes_changed(None, b"first-managed-install"));
    }
}
