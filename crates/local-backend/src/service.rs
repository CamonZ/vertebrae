//! High-level Tauri-free local backend operations shared by GUI, CLI, and daemon.

use serde::{Deserialize, Serialize};

use crate::command::{discover_container_tool, discover_docker_cli};
use crate::compose::{DockerCompose, LegacyStackDetection};
use crate::lifecycle::{
    global_coordinator, ActiveOp, LifecycleCoordinator, LifecycleEffect, LifecycleEvent,
};
use crate::manifest::BackendManifestClient;
use crate::provisioning::{self, ProvisioningResult};
use crate::selection::{self, SystemBackend};
use crate::state::{
    select_host_port, ApiToken, BackendImageChannel, LocalBackendError, ManagedStackPaths,
    ManagedStackState, ProvisioningStage, ProvisioningState, RuntimeKind, SeedAccount, StackKind,
};

pub const LEGACY_ADOPTION_MESSAGE: &str = "A compatible vertebrae-dev backend was found. Confirm adoption to preserve its PostgreSQL 17 volume and existing account.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalBackendSetupResult {
    pub status: LocalBackendSetupStatus,
    pub backend_url: Option<String>,
    pub adoption_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalBackendAdoptionResult {
    pub status: LocalBackendAdoptionStatus,
    pub backend_url: Option<String>,
    pub adoption_message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum LocalBackendAdoptionStatus {
    Ready,
    AdoptionRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum LocalBackendSetupStatus {
    Ready,
    AdoptionRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalBackendUpdateRelease {
    pub channel: String,
    pub version: String,
    pub build: String,
    pub image_ref: String,
    pub generated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalBackendUpdateDiagnostic {
    pub code: String,
    pub retryable: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalBackendUpdateResult {
    pub channel: String,
    pub version: String,
    pub build: String,
    pub image_ref: String,
    pub generated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalBackendRuntimeOption {
    pub runtime: RuntimeKind,
    pub installed: bool,
    pub diagnostic: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalBackendRuntimes {
    pub saved_runtime: Option<RuntimeKind>,
    pub options: Vec<LocalBackendRuntimeOption>,
}

/// Request an approved local backend update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedBackendUpdateRequest {
    pub approved: bool,
    pub channel: String,
    pub version: String,
    pub build: String,
    pub image_ref: String,
}

/// Guard that reserves an exclusive start operation in [`LifecycleCoordinator`]
/// and transitions to `Degraded` on drop if not explicitly completed.
pub(crate) struct StartOpGuard<'a> {
    coordinator: &'a LifecycleCoordinator,
    op_generation: u64,
    phase: StartGuardPhase,
    completed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartGuardPhase {
    StartingVm,
    MigratingLegacy,
    ComposeUp,
    HealthProbing,
}

impl<'a> StartOpGuard<'a> {
    pub(crate) fn begin(
        coordinator: &'a LifecycleCoordinator,
        event: LifecycleEvent,
    ) -> Result<Option<Self>, LocalBackendError> {
        let (next, effects) = coordinator.apply(event);
        for effect in effects {
            if let LifecycleEffect::RejectConcurrentOperation { active, .. } = effect {
                return Err(concurrent_operation_error(active));
            }
        }
        if next.active_op != ActiveOp::Start {
            return Ok(None);
        }
        Ok(Some(Self {
            coordinator,
            op_generation: next.op_generation,
            phase: StartGuardPhase::StartingVm,
            completed: false,
        }))
    }

    pub(crate) fn vm_ready(&mut self, needs_legacy: bool) {
        self.coordinator.apply(LifecycleEvent::VmReady {
            op_generation: self.op_generation,
        });
        self.phase = if needs_legacy {
            StartGuardPhase::MigratingLegacy
        } else {
            StartGuardPhase::ComposeUp
        };
    }

    pub(crate) fn legacy_migrated(&mut self) {
        self.coordinator.apply(LifecycleEvent::LegacyMigrated {
            op_generation: self.op_generation,
        });
        self.phase = StartGuardPhase::ComposeUp;
    }

    pub(crate) fn compose_started(&mut self) {
        self.coordinator.apply(LifecycleEvent::ComposeStarted {
            op_generation: self.op_generation,
        });
        self.phase = StartGuardPhase::HealthProbing;
    }

    pub(crate) fn health_passed(mut self) {
        self.coordinator.apply(LifecycleEvent::HealthPassed {
            op_generation: self.op_generation,
        });
        self.completed = true;
    }

    pub(crate) fn fail(mut self, reason: String) {
        let event = match self.phase {
            StartGuardPhase::StartingVm => LifecycleEvent::VmFailed {
                op_generation: self.op_generation,
                reason,
            },
            StartGuardPhase::MigratingLegacy => LifecycleEvent::LegacyMigrationFailed {
                op_generation: self.op_generation,
                reason,
            },
            StartGuardPhase::ComposeUp => LifecycleEvent::ComposeFailed {
                op_generation: self.op_generation,
                reason,
            },
            StartGuardPhase::HealthProbing => LifecycleEvent::HealthFailed {
                op_generation: self.op_generation,
                reason,
            },
        };
        self.coordinator.apply(event);
        self.completed = true;
    }
}

impl Drop for StartOpGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.coordinator.apply(LifecycleEvent::Crash);
        }
    }
}

fn concurrent_operation_error(active: ActiveOp) -> LocalBackendError {
    LocalBackendError::InvalidState(format!(
        "another local backend operation ({}) is already in progress; wait for it to finish",
        active.tla_name()
    ))
}

pub async fn check_local_backend_update() -> Result<LocalBackendUpdateStatus, LocalBackendError> {
    let Some(configured_url) = configured_backend_url()? else {
        return Ok(empty_backend_update_status("not_configured", false));
    };
    if backend_management_for_url(&configured_url) == "external" {
        return Ok(empty_backend_update_status("external", true));
    }

    let paths = ManagedStackPaths::new()?;
    let Some(state) = paths.load_state()? else {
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
        .await?;
    let available = manifest.requires_image_update(&state);
    let (current_version, current_build, current_generated_at) = current_backend_release_metadata(
        (
            state.sacrum_version,
            state.sacrum_build,
            state.sacrum_image_created_at,
        ),
        (
            &manifest.version,
            &manifest.build,
            manifest.generated_at.as_deref(),
        ),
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

pub async fn apply_approved_local_backend_update(
    request: ApprovedBackendUpdateRequest,
) -> Result<LocalBackendUpdateResult, LocalBackendError> {
    if !request.approved {
        return Err(LocalBackendError::InvalidState(
            "Explicit GUI approval is required before applying a local backend update.".to_string(),
        ));
    }

    let paths = ManagedStackPaths::new()?;
    let state = paths.load_state()?.ok_or_else(|| {
        LocalBackendError::InvalidState(
            "a configured local backend is required before applying an update".to_string(),
        )
    })?;
    if state.provisioning_state != ProvisioningState::Ready {
        return Err(LocalBackendError::InvalidState(
            "the local backend must be ready before applying an update".to_string(),
        ));
    }

    let manifest = BackendManifestClient::default()
        .fetch(state.image_channel)
        .await?;
    if manifest.channel != request.channel
        || manifest.version != request.version
        || manifest.build != request.build
        || manifest.image_ref != request.image_ref
    {
        return Err(LocalBackendError::InvalidState(
            "the approved local backend release is no longer current; check for updates again"
                .to_string(),
        ));
    }
    if !manifest.requires_image_update(&state) {
        return Err(LocalBackendError::InvalidState(
            "the configured local backend is already up to date".to_string(),
        ));
    }

    let compose = SystemBackend::for_state(&state)?;
    compose
        .update_sacrum_image(
            &paths,
            &state,
            &manifest.image_ref,
            Some(&manifest.version),
            Some(&manifest.build),
            manifest.generated_at.as_deref(),
        )
        .await?;

    Ok(LocalBackendUpdateResult {
        channel: manifest.channel,
        version: manifest.version,
        build: manifest.build,
        image_ref: manifest.image_ref,
        generated_at: manifest.generated_at,
    })
}

/// Adopt an existing legacy development backend without selecting or initializing a project.
pub async fn adopt_local_backend<F>(
    confirmed: bool,
    progress: F,
) -> Result<LocalBackendAdoptionResult, LocalBackendError>
where
    F: Fn(ProvisioningStage) + Send + Sync,
{
    if !confirmed {
        return Ok(adoption_required_result());
    }

    let mut guard = StartOpGuard::begin(
        global_coordinator(),
        LifecycleEvent::ManualStart {
            needs_legacy_migration: true,
        },
    )?;

    let result = adopt_local_backend_inner(guard.as_mut(), &progress).await;
    match result {
        Ok(adoption) => {
            if let Some(active) = guard {
                active.health_passed();
            }
            Ok(adoption)
        }
        Err(error) => {
            if let Some(active) = guard {
                active.fail(error.to_string());
            }
            Err(error)
        }
    }
}

async fn adopt_local_backend_inner<F>(
    mut guard: Option<&mut StartOpGuard<'_>>,
    progress: &F,
) -> Result<LocalBackendAdoptionResult, LocalBackendError>
where
    F: Fn(ProvisioningStage) + Send + Sync,
{
    let paths = ManagedStackPaths::new()?;
    let compose = DockerCompose::system().await?;
    if let Some(active) = guard.as_deref_mut() {
        active.vm_ready(true);
    }

    let detection = compose.detect_legacy_stack().await?;
    validate_legacy_detection(&detection)?;
    let api_token = configured_api_token()?;
    let mut state = compose
        .adopt_legacy_stack(&paths, &detection, BackendImageChannel::BackendMaster, true)
        .await?;
    if let Some(active) = guard.as_deref_mut() {
        active.legacy_migrated();
    }

    if state.provisioning_state == ProvisioningState::Ready {
        if let Some(active) = guard.as_deref_mut() {
            active.compose_started();
        }
        progress(ProvisioningStage::Health);
        compose.wait_until_healthy(&paths, &state).await?;
        compose.status(&paths, &state).await?;
        compose.authenticate_backend(&state, &api_token).await?;
        provisioning::persist_local_client_config(&state.backend_url(), &api_token)?;
        return Ok(adoption_ready_result(state.backend_url()));
    }

    let provisioned = compose
        .provision_adopted(&paths, &mut state, api_token, progress)
        .await?;
    if let Some(active) = guard {
        active.compose_started();
    }
    Ok(adoption_ready_result_from_provisioning(provisioned))
}

fn validate_legacy_detection(detection: &LegacyStackDetection) -> Result<(), LocalBackendError> {
    match detection {
        LegacyStackDetection::Compatible(_) => Ok(()),
        LegacyStackDetection::HostPortRequired => {
            let _configured_port = configured_backend_port()?;
            Err(LocalBackendError::LegacyHostPortRequired)
        }
        LegacyStackDetection::Unsafe(reason) => {
            Err(LocalBackendError::UnsafeLegacyStack(reason.clone()))
        }
        LegacyStackDetection::Absent => Err(LocalBackendError::UnsafeLegacyStack(
            "the vertebrae-dev stack and volume were not detected".to_string(),
        )),
    }
}

/// Provision or adopt the local Sacrum backend and persist its generated
/// connection settings before project initialization begins.
pub async fn setup_local_backend<F>(
    adopt_legacy: bool,
    runtime: Option<RuntimeKind>,
    progress: F,
) -> Result<LocalBackendSetupResult, LocalBackendError>
where
    F: Fn(ProvisioningStage) + Send + Sync,
{
    let mut guard = StartOpGuard::begin(
        global_coordinator(),
        LifecycleEvent::ManualStart {
            needs_legacy_migration: adopt_legacy,
        },
    )?;

    let result = setup_local_backend_inner(adopt_legacy, runtime, guard.as_mut(), &progress).await;
    match result {
        Ok(setup) => {
            if let Some(active) = guard {
                if setup.status == LocalBackendSetupStatus::Ready {
                    active.health_passed();
                } else {
                    active.fail("legacy adoption confirmation required".to_string());
                }
            }
            Ok(setup)
        }
        Err(error) => {
            if let Some(active) = guard {
                active.fail(error.to_string());
            }
            Err(error)
        }
    }
}

async fn setup_local_backend_inner<F>(
    adopt_legacy: bool,
    runtime: Option<RuntimeKind>,
    mut guard: Option<&mut StartOpGuard<'_>>,
    progress: &F,
) -> Result<LocalBackendSetupResult, LocalBackendError>
where
    F: Fn(ProvisioningStage) + Send + Sync,
{
    let paths = ManagedStackPaths::new()?;
    let saved = paths.load_state()?;
    let selected = selection::select_runtime(saved.as_ref(), runtime)?;
    let compose = match &saved {
        Some(state) => SystemBackend::for_state(state)?,
        None => SystemBackend::system(selected).await?,
    };
    if let Some(active) = guard.as_deref_mut() {
        active.vm_ready(adopt_legacy);
    }

    let detection = compose.detect_legacy_stack().await?;
    let Some(state) = resolve_setup_state(&compose, &paths, &detection, adopt_legacy).await? else {
        return Ok(LocalBackendSetupResult {
            status: LocalBackendSetupStatus::AdoptionRequired,
            backend_url: None,
            adoption_message: Some(
                "An existing vertebrae-dev backend was found. Confirm adoption to preserve its database and continue setup.".to_string(),
            ),
        });
    };
    if adopt_legacy {
        if let Some(active) = guard.as_deref_mut() {
            active.legacy_migrated();
        }
    }

    provision_or_reconcile_setup(&compose, &paths, state, guard, progress).await
}

async fn provision_or_reconcile_setup<F>(
    compose: &SystemBackend,
    paths: &ManagedStackPaths,
    mut state: ManagedStackState,
    guard: Option<&mut StartOpGuard<'_>>,
    progress: &F,
) -> Result<LocalBackendSetupResult, LocalBackendError>
where
    F: Fn(ProvisioningStage) + Send + Sync,
{
    if state.provisioning_state == ProvisioningState::Ready {
        compose.up_detached(paths, &mut state).await?;
        if let Some(active) = guard {
            active.compose_started();
        }
        progress(ProvisioningStage::Health);
        compose.wait_until_healthy(paths, &state).await?;
        let _services = compose.status(paths, &state).await?;
        let api_token = provisioning::ensure_api_token(paths)?;
        compose.authenticate_backend(&state, &api_token).await?;
        provisioning::persist_local_client_config(&state.backend_url(), &api_token)?;
        return Ok(ready_result(state.backend_url()));
    }

    let result = if state.kind == StackKind::AdoptedLegacy {
        let api_token = configured_api_token()?;
        compose
            .provision_adopted(paths, &mut state, api_token, progress)
            .await?
    } else {
        let account = SeedAccount::generated_for_installation(state.installation_id)?;
        compose
            .provision_fresh_with_progress(paths, &mut state, account, progress)
            .await?
    };
    if let Some(active) = guard {
        active.compose_started();
    }

    Ok(ready_result_from_provisioning(result))
}

/// Discover installed local backend runtimes and any saved runtime selection.
pub fn discover_local_backend_runtimes() -> Result<LocalBackendRuntimes, LocalBackendError> {
    let paths = ManagedStackPaths::new()?;
    let saved = paths.load_state()?;
    let saved_runtime = saved.as_ref().map(|s| s.runtime);
    let docker = discover_docker_cli().map(|_| ());
    let podman = discover_podman_runtime(saved.as_ref());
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

fn discover_podman_runtime(saved: Option<&ManagedStackState>) -> Result<(), LocalBackendError> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err(LocalBackendError::Podman(
            "GUI-managed Podman supports Linux and macOS only".into(),
        ));
    }
    discover_container_tool("podman").and_then(|_| {
        if let Some(target) = saved.and_then(|s| s.podman_target.as_ref()) {
            if target.provider.is_file() {
                Ok(target.provider.clone())
            } else {
                Err(LocalBackendError::Podman(
                    "The saved standalone Compose provider is missing; restore it at its original path.".into(),
                ))
            }
        } else {
            crate::podman::discover_provider(discover_container_tool).map(|(_, path)| path)
        }
    })?;
    Ok(())
}

async fn resolve_setup_state(
    compose: &SystemBackend,
    paths: &ManagedStackPaths,
    detection: &LegacyStackDetection,
    adopt_legacy: bool,
) -> Result<Option<ManagedStackState>, LocalBackendError> {
    match detection {
        LegacyStackDetection::Compatible(_) if !adopt_legacy => Ok(None),
        LegacyStackDetection::HostPortRequired => Err(LocalBackendError::LegacyHostPortRequired),
        LegacyStackDetection::Unsafe(reason) => {
            Err(LocalBackendError::UnsafeLegacyStack(reason.clone()))
        }
        LegacyStackDetection::Compatible(_) => compose
            .adopt_legacy_stack(paths, detection, BackendImageChannel::BackendMaster, true)
            .await
            .map(Some),
        LegacyStackDetection::Absent => match paths.load_state()? {
            Some(existing) if existing.kind == StackKind::AdoptedLegacy => {
                Err(LocalBackendError::UnsafeLegacyStack(
                    "saved adoption state exists but vertebrae-dev was not detected".to_string(),
                ))
            }
            Some(existing) => Ok(Some(existing)),
            None => {
                let channel = BackendImageChannel::BackendMaster;
                let manifest = BackendManifestClient::default().fetch(channel).await?;
                let port = select_host_port(0)?;
                let mut state = compose.fresh_state(&manifest.image_ref, port, channel)?;
                state.sacrum_version = Some(manifest.version);
                state.sacrum_build = Some(manifest.build);
                state.sacrum_image_created_at = manifest.generated_at;
                Ok(Some(state))
            }
        },
    }
}

fn configured_backend_url() -> Result<Option<String>, LocalBackendError> {
    if let Some(url) = std::env::var_os("VTB_URL").filter(|url| !url.is_empty()) {
        return Ok(Some(url.to_string_lossy().into_owned()));
    }

    let config_path = vertebrae_sacrum_client::config_path();
    if !config_path.as_ref().is_some_and(|path| path.exists()) {
        return Ok(None);
    }

    let config = vertebrae_sacrum_client::load_config_file().map_err(|error| {
        LocalBackendError::InvalidState(format!("Failed to load config file: {error}"))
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

pub fn legacy_backend_update_status(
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

pub fn backend_management_for_url(url: &str) -> &'static str {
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

pub fn current_backend_release_metadata(
    stored: (Option<String>, Option<String>, Option<String>),
    manifest: (&str, &str, Option<&str>),
    update_available: bool,
) -> (Option<String>, Option<String>, Option<String>) {
    let (stored_version, stored_build, stored_generated_at) = stored;
    let (manifest_version, manifest_build, manifest_generated_at) = manifest;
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

pub fn adoption_required_result() -> LocalBackendAdoptionResult {
    LocalBackendAdoptionResult {
        status: LocalBackendAdoptionStatus::AdoptionRequired,
        backend_url: None,
        adoption_message: Some(LEGACY_ADOPTION_MESSAGE.to_string()),
    }
}

pub fn loopback_backend_port(url: &str) -> Result<Option<u16>, LocalBackendError> {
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

pub fn configured_api_token_from_sources(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::{LegacyStackCandidate, LegacyStackDetection};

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
            Some(LEGACY_ADOPTION_MESSAGE)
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
            configured_api_token_from_sources(Some("config-token"), Some("sac_env-override"))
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
                (None, None, None),
                ("0.4.0", "abcdef12", Some("2026-08-21T00:00:00Z")),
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
                (None, None, None),
                ("0.5.0", "12345678", Some("2026-08-22T00:00:00Z")),
                true,
            ),
            (None, None, None)
        );
    }
}
