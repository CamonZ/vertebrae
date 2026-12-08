use super::*;

use crate::events::{LocalBackendProgressEvent, LocalBackendProgressStage};
use crate::local_backend::compose::{DockerCompose, LegacyStackDetection};
use crate::local_backend::manifest::BackendManifestClient;
use crate::local_backend::provisioning::{self, ProvisioningResult};
use crate::local_backend::selection::SystemBackend;
use crate::local_backend::state::RuntimeKind;
use crate::local_backend::state::{
    ApiToken, BackendImageChannel, LocalBackendError, ManagedStackPaths, ProvisioningStage,
    ProvisioningState, SeedAccount, StackKind,
};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LocalBackendSetupResult {
    pub status: LocalBackendSetupStatus,
    pub backend_url: Option<String>,
    pub adoption_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LocalBackendAdoptionResult {
    pub status: LocalBackendAdoptionStatus,
    pub backend_url: Option<String>,
    pub adoption_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalBackendAdoptionStatus {
    Ready,
    AdoptionRequired,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalBackendSetupStatus {
    Ready,
    AdoptionRequired,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LocalBackendUpdateRelease {
    pub channel: String,
    pub version: String,
    pub build: String,
    pub image_ref: String,
    pub generated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LocalBackendUpdateDiagnostic {
    pub code: String,
    pub retryable: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LocalBackendUpdateStatus {
    pub management: String,
    pub configured: bool,
    pub channel: Option<String>,
    pub current_version: Option<String>,
    pub current_build: Option<String>,
    pub current_image_ref: Option<String>,
    pub current_generated_at: Option<String>,
    pub latest: Option<LocalBackendUpdateRelease>,
    pub available: bool,
    pub adoption_message: Option<String>,
    pub diagnostic: Option<LocalBackendUpdateDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LocalBackendUpdateResult {
    pub channel: String,
    pub version: String,
    pub build: String,
    pub image_ref: String,
    pub generated_at: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub async fn check_local_backend_update() -> Result<LocalBackendUpdateStatus, CommandError> {
    let Some(configured_url) = configured_backend_url()? else {
        return Ok(empty_backend_update_status("not_configured", false));
    };
    if backend_management_for_url(&configured_url) == "external" {
        return Ok(empty_backend_update_status("external", true));
    }

    let paths = ManagedStackPaths::new().map_err(local_backend_error)?;
    let Some(state) = paths.load_state().map_err(local_backend_error)? else {
        let compose = match DockerCompose::system().await {
            Ok(compose) => compose,
            Err(error) => return Ok(diagnostic_backend_update_status(error)),
        };
        return Ok(match compose.detect_legacy_stack().await {
            Ok(detection) => {
                legacy_backend_update_status(detection, configured_api_token().is_ok())
            }
            Err(error) => diagnostic_backend_update_status(error),
        });
    };

    let manifest = BackendManifestClient::default()
        .fetch(state.image_channel)
        .await
        .map_err(local_backend_error)?;
    let available = manifest.requires_image_update(&state);
    let (current_version, current_build, current_generated_at) = current_backend_release_metadata(
        state.sacrum_version,
        state.sacrum_build,
        state.sacrum_image_created_at,
        &manifest.version,
        &manifest.build,
        manifest.generated_at.as_deref(),
        available,
    );

    Ok(LocalBackendUpdateStatus {
        management: "managed_local".to_string(),
        configured: true,
        channel: Some(state.image_channel.manifest_channel().to_string()),
        current_version,
        current_build,
        current_image_ref: Some(state.sacrum_image_ref),
        current_generated_at,
        latest: Some(LocalBackendUpdateRelease {
            channel: manifest.channel,
            version: manifest.version,
            build: manifest.build,
            image_ref: manifest.image_ref,
            generated_at: manifest.generated_at,
        }),
        available,
        adoption_message: None,
        diagnostic: None,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn apply_approved_local_backend_update(
    approved: bool,
    channel: String,
    version: String,
    build: String,
    image_ref: String,
) -> Result<LocalBackendUpdateResult, CommandError> {
    if !approved {
        return Err(CommandError {
            message: "Explicit GUI approval is required before applying a local backend update."
                .to_string(),
        });
    }

    let paths = ManagedStackPaths::new().map_err(local_backend_error)?;
    let state = paths
        .load_state()
        .map_err(local_backend_error)?
        .ok_or_else(|| {
            local_backend_error(LocalBackendError::InvalidState(
                "a configured local backend is required before applying an update".to_string(),
            ))
        })?;
    if state.provisioning_state != ProvisioningState::Ready {
        return Err(local_backend_error(LocalBackendError::InvalidState(
            "the local backend must be ready before applying an update".to_string(),
        )));
    }

    let manifest = BackendManifestClient::default()
        .fetch(state.image_channel)
        .await
        .map_err(local_backend_error)?;
    if manifest.channel != channel
        || manifest.version != version
        || manifest.build != build
        || manifest.image_ref != image_ref
    {
        return Err(local_backend_error(LocalBackendError::InvalidState(
            "the approved local backend release is no longer current; check for updates again"
                .to_string(),
        )));
    }
    if !manifest.requires_image_update(&state) {
        return Err(local_backend_error(LocalBackendError::InvalidState(
            "the configured local backend is already up to date".to_string(),
        )));
    }

    let compose = SystemBackend::for_state(&state).map_err(local_backend_error)?;
    compose
        .update_sacrum_image(
            &paths,
            &state,
            &manifest.image_ref,
            Some(&manifest.version),
            Some(&manifest.build),
            manifest.generated_at.as_deref(),
        )
        .await
        .map_err(local_backend_error)?;

    Ok(LocalBackendUpdateResult {
        channel: manifest.channel,
        version: manifest.version,
        build: manifest.build,
        image_ref: manifest.image_ref,
        generated_at: manifest.generated_at,
    })
}

fn configured_backend_url() -> Result<Option<String>, CommandError> {
    if let Some(url) = std::env::var_os("VTB_URL").filter(|url| !url.is_empty()) {
        return Ok(Some(url.to_string_lossy().into_owned()));
    }

    let config_path = vertebrae_sacrum_client::config_path();
    if !config_path.as_ref().is_some_and(|path| path.exists()) {
        return Ok(None);
    }

    let config = vertebrae_sacrum_client::load_config_file().map_err(|error| CommandError {
        message: format!("Failed to load config file: {error}"),
    })?;
    Ok(Some(config.sacrum.url))
}

fn empty_backend_update_status(management: &str, configured: bool) -> LocalBackendUpdateStatus {
    LocalBackendUpdateStatus {
        management: management.to_string(),
        configured,
        channel: None,
        current_version: None,
        current_build: None,
        current_image_ref: None,
        current_generated_at: None,
        latest: None,
        available: false,
        adoption_message: None,
        diagnostic: None,
    }
}

fn legacy_backend_update_status(
    detection: LegacyStackDetection,
    has_configured_api_token: bool,
) -> LocalBackendUpdateStatus {
    match detection {
        LegacyStackDetection::Compatible(_) if !has_configured_api_token => {
            diagnostic_backend_update_status(LocalBackendError::BackendTokenMissing)
        }
        LegacyStackDetection::Compatible(_) => LocalBackendUpdateStatus {
            management: "adoptable_legacy".to_string(),
            configured: true,
            adoption_message: Some(LEGACY_ADOPTION_MESSAGE.to_string()),
            ..empty_backend_update_status("adoptable_legacy", true)
        },
        LegacyStackDetection::HostPortRequired => {
            diagnostic_backend_update_status(LocalBackendError::LegacyHostPortRequired)
        }
        LegacyStackDetection::Unsafe(reason) => {
            diagnostic_backend_update_status(LocalBackendError::UnsafeLegacyStack(reason))
        }
        LegacyStackDetection::Absent => empty_backend_update_status("not_configured", false),
    }
}

fn diagnostic_backend_update_status(error: LocalBackendError) -> LocalBackendUpdateStatus {
    let diagnostic = error.diagnostic();
    LocalBackendUpdateStatus {
        management: "adoption_recovery_required".to_string(),
        configured: true,
        channel: None,
        current_version: None,
        current_build: None,
        current_image_ref: None,
        current_generated_at: None,
        latest: None,
        available: false,
        adoption_message: None,
        diagnostic: Some(LocalBackendUpdateDiagnostic {
            code: diagnostic.code,
            retryable: diagnostic.retryable,
            message: diagnostic.message,
        }),
    }
}

fn backend_management_for_url(url: &str) -> &'static str {
    let parsed = url::Url::parse(url).ok();
    let host = parsed.as_ref().and_then(url::Url::host_str);
    if host.is_some_and(is_loopback_host) {
        "not_configured"
    } else if host.is_some() {
        "external"
    } else {
        "not_configured"
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn current_backend_release_metadata(
    stored_version: Option<String>,
    stored_build: Option<String>,
    stored_generated_at: Option<String>,
    manifest_version: &str,
    manifest_build: &str,
    manifest_generated_at: Option<&str>,
    update_available: bool,
) -> (Option<String>, Option<String>, Option<String>) {
    (
        stored_version.or_else(|| (!update_available).then(|| manifest_version.to_string())),
        stored_build.or_else(|| (!update_available).then(|| manifest_build.to_string())),
        stored_generated_at.or_else(|| {
            (!update_available)
                .then(|| manifest_generated_at.map(str::to_string))
                .flatten()
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        adoption_required_result, backend_management_for_url, configured_api_token_from_sources,
        current_backend_release_metadata, legacy_backend_update_status, loopback_backend_port,
        LocalBackendAdoptionStatus,
    };
    use crate::local_backend::compose::{LegacyStackCandidate, LegacyStackDetection};

    #[test]
    fn unconfirmed_adoption_returns_confirmation_without_a_backend_url() {
        let result = adoption_required_result();

        assert!(matches!(
            result.status,
            LocalBackendAdoptionStatus::AdoptionRequired
        ));
        assert_eq!(result.backend_url, None);
        assert_eq!(
            result.adoption_message.as_deref(),
            Some(
                "A compatible vertebrae-dev backend was found. Confirm adoption to preserve its PostgreSQL 17 volume and existing account."
            )
        );
    }

    #[test]
    fn configured_loopback_port_is_available_for_volume_only_recovery() {
        assert_eq!(
            loopback_backend_port("http://localhost:4400").expect("loopback URL should parse"),
            Some(4400)
        );
        assert_eq!(
            loopback_backend_port("http://localhost").expect("loopback URL should parse"),
            None
        );
    }

    #[test]
    fn remote_backend_cannot_supply_an_adoption_port() {
        assert!(loopback_backend_port("https://backend.example.test:4400").is_err());
    }

    #[test]
    fn adoption_requires_and_reuses_the_configured_api_token() {
        assert_eq!(
            configured_api_token_from_sources(Some("sac_dev-local-token"), None)
                .expect("configured token should be accepted")
                .as_str(),
            "sac_dev-local-token"
        );

        assert_eq!(
            configured_api_token_from_sources(Some("config-token"), Some("sac_env-override"),)
                .expect("environment token should override config")
                .as_str(),
            "sac_env-override"
        );

        let error = configured_api_token_from_sources(None, None)
            .expect_err("adoption must not generate a replacement token");
        assert!(error.to_string().contains("requires an API token"));
    }

    #[test]
    fn legacy_detection_statuses_are_safe_and_actionable() {
        let adoptable = legacy_backend_update_status(
            LegacyStackDetection::Compatible(LegacyStackCandidate::for_test(4400)),
            true,
        );
        assert_eq!(adoptable.management, "adoptable_legacy");
        assert!(adoptable.configured);
        assert!(adoptable.adoption_message.is_some());
        assert!(adoptable.diagnostic.is_none());

        let recovery = legacy_backend_update_status(LegacyStackDetection::HostPortRequired, true);
        assert_eq!(recovery.management, "adoption_recovery_required");
        assert_eq!(
            recovery
                .diagnostic
                .as_ref()
                .map(|diagnostic| diagnostic.code.as_str()),
            Some("legacy_host_port_required")
        );

        let unsafe_stack = legacy_backend_update_status(
            LegacyStackDetection::Unsafe("postgres must keep postgres:17-alpine".to_string()),
            true,
        );
        assert_eq!(unsafe_stack.management, "adoption_recovery_required");
        assert_eq!(
            unsafe_stack
                .diagnostic
                .as_ref()
                .map(|diagnostic| diagnostic.code.as_str()),
            Some("legacy_stack_unsafe")
        );

        let absent = legacy_backend_update_status(LegacyStackDetection::Absent, true);
        assert_eq!(absent.management, "not_configured");
        assert!(!absent.configured);
        assert!(absent.diagnostic.is_none());

        let missing_token = legacy_backend_update_status(
            LegacyStackDetection::Compatible(LegacyStackCandidate::for_test(4400)),
            false,
        );
        assert_eq!(missing_token.management, "adoption_recovery_required");
        assert_eq!(
            missing_token
                .diagnostic
                .as_ref()
                .map(|diagnostic| diagnostic.code.as_str()),
            Some("backend_token_missing")
        );
    }

    #[test]
    fn classifies_backend_urls_by_management() {
        assert_eq!(
            backend_management_for_url("https://backend.example.test/api"),
            "external"
        );
        assert_eq!(
            backend_management_for_url("http://localhost:4400"),
            "not_configured"
        );
        assert_eq!(
            backend_management_for_url("http://127.0.0.1:4400"),
            "not_configured"
        );
        assert_eq!(backend_management_for_url("not-a-url"), "not_configured");
    }

    #[test]
    fn uses_manifest_metadata_when_the_current_image_is_up_to_date() {
        assert_eq!(
            current_backend_release_metadata(
                None,
                None,
                None,
                "0.4.0",
                "abcdef12",
                Some("2026-08-21T00:00:00Z"),
                false,
            ),
            (
                Some("0.4.0".to_string()),
                Some("abcdef12".to_string()),
                Some("2026-08-21T00:00:00Z".to_string())
            )
        );
    }

    #[test]
    fn does_not_use_latest_manifest_metadata_for_an_older_image() {
        assert_eq!(
            current_backend_release_metadata(
                None,
                None,
                None,
                "0.5.0",
                "12345678",
                Some("2026-08-22T00:00:00Z"),
                true,
            ),
            (None, None, None)
        );
    }
}

const LEGACY_ADOPTION_MESSAGE: &str = "A compatible vertebrae-dev backend was found. Confirm adoption to preserve its PostgreSQL 17 volume and existing account.";

fn adoption_required_result() -> LocalBackendAdoptionResult {
    LocalBackendAdoptionResult {
        status: LocalBackendAdoptionStatus::AdoptionRequired,
        backend_url: None,
        adoption_message: Some(LEGACY_ADOPTION_MESSAGE.to_string()),
    }
}

fn loopback_backend_port(url: &str) -> Result<Option<u16>, LocalBackendError> {
    let parsed = url::Url::parse(url).map_err(|_| {
        LocalBackendError::InvalidState(
            "local backend adoption requires a valid configured backend URL".to_string(),
        )
    })?;
    let host = parsed.host_str().ok_or_else(|| {
        LocalBackendError::InvalidState(
            "local backend adoption requires a configured loopback backend URL".to_string(),
        )
    })?;
    if !is_loopback_host(host) {
        return Err(LocalBackendError::InvalidState(
            "local backend adoption is available only for a configured loopback backend"
                .to_string(),
        ));
    }
    Ok(parsed.port())
}

fn configured_backend_port() -> Result<Option<u16>, LocalBackendError> {
    let url = match std::env::var_os("VTB_URL")
        .filter(|url| !url.is_empty())
        .map(|url| url.to_string_lossy().into_owned())
    {
        Some(url) => url,
        None => {
            vertebrae_sacrum_client::load_config_file()
                .map_err(|error| {
                    LocalBackendError::InvalidState(format!(
                        "could not load the configured backend URL: {error}"
                    ))
                })?
                .sacrum
                .url
        }
    };
    loopback_backend_port(&url)
}

/// Adopt an existing legacy development backend without selecting or
/// initializing a project.
#[tauri::command]
#[specta::specta]
pub async fn adopt_local_backend(
    app_handle: AppHandle,
    confirmed: bool,
) -> Result<LocalBackendAdoptionResult, CommandError> {
    if !confirmed {
        return Ok(adoption_required_result());
    }

    let paths = ManagedStackPaths::new().map_err(local_backend_error)?;
    let compose = DockerCompose::system().await.map_err(local_backend_error)?;
    let detection = compose
        .detect_legacy_stack()
        .await
        .map_err(local_backend_error)?;

    match &detection {
        LegacyStackDetection::Compatible(_) => {}
        LegacyStackDetection::HostPortRequired => {
            let _configured_port = configured_backend_port().map_err(local_backend_error)?;
            return Err(local_backend_error(
                LocalBackendError::LegacyHostPortRequired,
            ));
        }
        LegacyStackDetection::Unsafe(reason) => {
            return Err(local_backend_error(LocalBackendError::UnsafeLegacyStack(
                reason.clone(),
            )));
        }
        LegacyStackDetection::Absent => {
            return Err(local_backend_error(LocalBackendError::UnsafeLegacyStack(
                "the vertebrae-dev stack and volume were not detected".to_string(),
            )));
        }
    };
    let api_token = configured_api_token().map_err(local_backend_error)?;
    let mut state = compose
        .adopt_legacy_stack(&paths, &detection, BackendImageChannel::BackendMaster, true)
        .await
        .map_err(local_backend_error)?;

    let progress = |stage| emit_progress(&app_handle, stage);
    if state.provisioning_state == ProvisioningState::Ready {
        progress(ProvisioningStage::Health);
        compose
            .wait_until_healthy(&paths, &state)
            .await
            .map_err(local_backend_error)?;
        compose
            .status(&paths, &state)
            .await
            .map_err(local_backend_error)?;
        compose
            .authenticate_backend(&state, &api_token)
            .await
            .map_err(local_backend_error)?;
        provisioning::persist_local_client_config(&state.backend_url(), &api_token)
            .map_err(local_backend_error)?;
        return Ok(adoption_ready_result(state.backend_url()));
    }

    compose
        .provision_adopted(&paths, &mut state, api_token, progress)
        .await
        .map(adoption_ready_result_from_provisioning)
        .map_err(local_backend_error)
}

fn adoption_ready_result_from_provisioning(
    result: ProvisioningResult,
) -> LocalBackendAdoptionResult {
    adoption_ready_result(result.backend_url)
}

fn adoption_ready_result(backend_url: String) -> LocalBackendAdoptionResult {
    LocalBackendAdoptionResult {
        status: LocalBackendAdoptionStatus::Ready,
        backend_url: Some(backend_url),
        adoption_message: None,
    }
}

/// Provision or adopt the local Sacrum backend and persist its generated
/// connection settings before project initialization begins.
#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn setup_local_backend(
    app_handle: AppHandle,
    adopt_legacy: bool,
    runtime: Option<RuntimeKind>,
) -> Result<LocalBackendSetupResult, CommandError> {
    let paths = ManagedStackPaths::new().map_err(local_backend_error)?;
    let saved = paths.load_state().map_err(local_backend_error)?;
    let selected = crate::local_backend::selection::select_runtime(saved.as_ref(), runtime)
        .map_err(local_backend_error)?;
    let compose = if let Some(state) = &saved {
        SystemBackend::for_state(state)
    } else {
        SystemBackend::system(selected).await
    }
    .map_err(local_backend_error)?;
    let detection = compose
        .detect_legacy_stack()
        .await
        .map_err(local_backend_error)?;

    let mut state = match &detection {
        LegacyStackDetection::Compatible(_candidate) if !adopt_legacy => {
            return Ok(LocalBackendSetupResult {
                status: LocalBackendSetupStatus::AdoptionRequired,
                backend_url: None,
                adoption_message: Some(
                    "An existing vertebrae-dev backend was found. Confirm adoption to preserve its database and continue setup.".to_string(),
                ),
            });
        }
        LegacyStackDetection::HostPortRequired => {
            return Err(local_backend_error(
                LocalBackendError::LegacyHostPortRequired,
            ));
        }
        LegacyStackDetection::Unsafe(reason) => {
            return Err(local_backend_error(LocalBackendError::UnsafeLegacyStack(
                reason.clone(),
            )));
        }
        LegacyStackDetection::Compatible(_candidate) => compose
            .adopt_legacy_stack(&paths, &detection, BackendImageChannel::BackendMaster, true)
            .await
            .map_err(local_backend_error)?,
        LegacyStackDetection::Absent => match paths.load_state().map_err(local_backend_error)? {
            Some(existing) if existing.kind == StackKind::AdoptedLegacy => {
                return Err(local_backend_error(LocalBackendError::UnsafeLegacyStack(
                    "saved adoption state exists but vertebrae-dev was not detected".to_string(),
                )));
            }
            Some(existing) => existing,
            None => {
                let channel = BackendImageChannel::BackendMaster;
                let manifest = BackendManifestClient::default()
                    .fetch(channel)
                    .await
                    .map_err(local_backend_error)?;
                let mut state = compose
                    .fresh_state(
                        &manifest.image_ref,
                        crate::local_backend::state::select_host_port(0)
                            .map_err(local_backend_error)?,
                        channel,
                    )
                    .map_err(local_backend_error)?;
                state.sacrum_version = Some(manifest.version);
                state.sacrum_build = Some(manifest.build);
                state.sacrum_image_created_at = manifest.generated_at;
                state
            }
        },
    };

    let progress = |stage| emit_progress(&app_handle, stage);
    if state.provisioning_state == ProvisioningState::Ready {
        compose
            .up_detached(&paths, &mut state)
            .await
            .map_err(local_backend_error)?;
        progress(ProvisioningStage::Health);
        compose
            .wait_until_healthy(&paths, &state)
            .await
            .map_err(local_backend_error)?;
        let _services = compose
            .status(&paths, &state)
            .await
            .map_err(local_backend_error)?;
        let api_token = provisioning::ensure_api_token(&paths).map_err(local_backend_error)?;
        compose
            .authenticate_backend(&state, &api_token)
            .await
            .map_err(local_backend_error)?;
        provisioning::persist_local_client_config(&state.backend_url(), &api_token)
            .map_err(local_backend_error)?;
        return Ok(ready_result(state.backend_url()));
    }

    let result = if state.kind == StackKind::AdoptedLegacy {
        let api_token = configured_api_token().map_err(local_backend_error)?;
        compose
            .provision_adopted(&paths, &mut state, api_token, progress)
            .await
    } else {
        let account = SeedAccount::generated_for_installation(state.installation_id)
            .map_err(local_backend_error)?;
        compose
            .provision_fresh_with_progress(&paths, &mut state, account, progress)
            .await
    };

    result
        .map(ready_result_from_provisioning)
        .map_err(local_backend_error)
}

fn configured_api_token() -> Result<ApiToken, LocalBackendError> {
    let env_token = std::env::var_os("VTB_TOKEN")
        .filter(|token| !token.is_empty())
        .map(|token| token.to_string_lossy().into_owned());
    if let Some(token) = env_token.as_deref() {
        return configured_api_token_from_sources(None, Some(token));
    }
    let config = vertebrae_sacrum_client::load_config_file().map_err(|error| {
        LocalBackendError::InvalidState(format!(
            "could not load the configured backend token for adoption: {error}"
        ))
    })?;
    configured_api_token_from_sources(config.sacrum.token.as_deref(), None)
}

fn configured_api_token_from_sources(
    configured_token: Option<&str>,
    environment_token: Option<&str>,
) -> Result<ApiToken, LocalBackendError> {
    let token = environment_token
        .or(configured_token)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| {
            LocalBackendError::InvalidState(
                "adopting an existing local backend requires an API token in config.toml"
                    .to_string(),
            )
        })?;
    ApiToken::new(token.to_string())
}

fn ready_result_from_provisioning(result: ProvisioningResult) -> LocalBackendSetupResult {
    ready_result(result.backend_url)
}

fn ready_result(backend_url: String) -> LocalBackendSetupResult {
    LocalBackendSetupResult {
        status: LocalBackendSetupStatus::Ready,
        backend_url: Some(backend_url),
        adoption_message: None,
    }
}

fn emit_progress(app_handle: &AppHandle, stage: ProvisioningStage) {
    let (stage, message) = match stage {
        ProvisioningStage::Pulling => (
            LocalBackendProgressStage::Pulling,
            "Pulling the local backend and PostgreSQL images...",
        ),
        ProvisioningStage::Migrating => (
            LocalBackendProgressStage::Migrating,
            "Applying backend database migrations...",
        ),
        ProvisioningStage::Health => (
            LocalBackendProgressStage::Health,
            "Waiting for backend health checks...",
        ),
        ProvisioningStage::Seeding => (
            LocalBackendProgressStage::Seeding,
            "Creating the local backend account...",
        ),
    };
    let _ = app_handle.emit(
        "local-backend-progress-event",
        LocalBackendProgressEvent {
            stage,
            message: message.to_string(),
        },
    );
}

fn local_backend_error(error: LocalBackendError) -> CommandError {
    let diagnostic = error.diagnostic();
    log::warn!(
        "local backend setup failed [{}]: {}",
        diagnostic.code,
        diagnostic.message
    );
    CommandError {
        message: diagnostic.message,
    }
}

#[derive(serde::Serialize, specta::Type)]
pub struct LocalBackendRuntimeOption {
    pub runtime: RuntimeKind,
    pub installed: bool,
    pub diagnostic: Option<String>,
}

#[derive(serde::Serialize, specta::Type)]
pub struct LocalBackendRuntimes {
    pub saved_runtime: Option<RuntimeKind>,
    pub options: Vec<LocalBackendRuntimeOption>,
}

#[tauri::command]
#[specta::specta]
pub async fn local_backend_runtimes() -> Result<LocalBackendRuntimes, CommandError> {
    use crate::local_backend::command::{discover_container_tool, discover_docker_cli};
    let paths = ManagedStackPaths::new().map_err(local_backend_error)?;
    let saved = paths.load_state().map_err(local_backend_error)?;
    let saved_runtime = saved.as_ref().map(|s| s.runtime);
    let docker = discover_docker_cli().map(|_| ());
    let podman = if cfg!(any(target_os = "linux", target_os = "macos")) {
        discover_container_tool("podman").and_then(|_| {
            if let Some(target) = saved.as_ref().and_then(|s| s.podman_target.as_ref()) {
                if target.provider.is_file() { Ok(target.provider.clone()) }
                else { Err(LocalBackendError::Podman("The saved standalone Compose provider is missing; restore it at its original path.".into())) }
            } else { crate::local_backend::podman::discover_provider(discover_container_tool).map(|(_, path)| path) }
        }).map(|_| ())
    } else {
        Err(LocalBackendError::Podman(
            "GUI-managed Podman supports Linux and macOS only".into(),
        ))
    };
    let options = [(RuntimeKind::Docker, docker), (RuntimeKind::Podman, podman)]
        .into_iter()
        .map(|(runtime, result)| LocalBackendRuntimeOption {
            runtime,
            installed: result.is_ok(),
            diagnostic: result.err().map(|e| e.diagnostic().message),
        })
        .collect();
    Ok(LocalBackendRuntimes {
        saved_runtime,
        options,
    })
}
