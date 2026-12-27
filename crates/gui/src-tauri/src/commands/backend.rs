use super::*;

use tauri::{AppHandle, Emitter};
use vertebrae_local_backend::service::{self, ApprovedBackendUpdateRequest};
use vertebrae_local_backend::state::{LocalBackendError, ProvisioningStage, RuntimeKind};

/// Stage emitted during local backend setup or adoption.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalBackendProgressStage {
    Pulling,
    Migrating,
    Health,
    Seeding,
}

/// Progress event emitted by `setup_local_backend` and `adopt_local_backend`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct LocalBackendProgressEvent {
    pub stage: LocalBackendProgressStage,
    pub message: String,
}

pub use vertebrae_local_backend::service::{
    LocalBackendAdoptionResult, LocalBackendAdoptionStatus, LocalBackendRuntimeOption,
    LocalBackendRuntimes, LocalBackendSetupResult, LocalBackendSetupStatus,
    LocalBackendUpdateDiagnostic, LocalBackendUpdateRelease, LocalBackendUpdateResult,
    LocalBackendUpdateStatus,
};

#[tauri::command]
#[specta::specta]
pub async fn check_local_backend_update() -> Result<LocalBackendUpdateStatus, CommandError> {
    service::check_local_backend_update()
        .await
        .map_err(local_backend_error)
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
    service::apply_approved_local_backend_update(ApprovedBackendUpdateRequest {
        approved,
        channel,
        version,
        build,
        image_ref,
    })
    .await
    .map_err(local_backend_error)
}

/// Adopt an existing legacy development backend without selecting or
/// initializing a project.
#[tauri::command]
#[specta::specta]
pub async fn adopt_local_backend(
    app_handle: AppHandle,
    confirmed: bool,
) -> Result<LocalBackendAdoptionResult, CommandError> {
    service::adopt_local_backend(confirmed, |stage| emit_progress(&app_handle, stage))
        .await
        .map_err(local_backend_error)
}

/// Provision or adopt the local Sacrum backend and persist its generated
/// connection settings before project initialization begins.
#[tauri::command]
#[specta::specta]
pub async fn setup_local_backend(
    app_handle: AppHandle,
    adopt_legacy: bool,
    runtime: Option<RuntimeKind>,
) -> Result<LocalBackendSetupResult, CommandError> {
    service::setup_local_backend(adopt_legacy, runtime, |stage| {
        emit_progress(&app_handle, stage)
    })
    .await
    .map_err(local_backend_error)
}

#[tauri::command]
#[specta::specta]
pub async fn local_backend_runtimes() -> Result<LocalBackendRuntimes, CommandError> {
    service::discover_local_backend_runtimes().map_err(local_backend_error)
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
