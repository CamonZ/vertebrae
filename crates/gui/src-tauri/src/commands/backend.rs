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

/// Minimal Sacrum settings status returned during pre-daemon first-run setup.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct BootstrapSacrumConfigStatus {
    pub config_path: Option<String>,
    pub config_exists: bool,
    pub url: String,
    pub has_token: bool,
}

/// Pre-daemon fallback for first-run machine setup before `local-server` starts.
#[tauri::command]
#[specta::specta]
pub async fn sacrum_config_status() -> Result<BootstrapSacrumConfigStatus, CommandError> {
    let config_path = vertebrae_sacrum_client::config_path();
    let config_exists = config_path.as_ref().is_some_and(|path| path.exists());
    let config = vertebrae_sacrum_client::load_config_file().map_err(|e| CommandError {
        message: format!("Failed to load config file: {e}"),
    })?;
    let has_token = config
        .sacrum
        .token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty());
    Ok(BootstrapSacrumConfigStatus {
        config_path: config_path.map(|p| p.to_string_lossy().to_string()),
        config_exists,
        url: config.sacrum.url,
        has_token,
    })
}

fn validate_sacrum_settings(
    url: &str,
    token: &str,
    existing_token: Option<&str>,
) -> Result<(String, Option<String>), CommandError> {
    let trimmed_url = url.trim();
    if trimmed_url.is_empty() {
        return Err(CommandError {
            message: "Sacrum URL must not be empty".to_string(),
        });
    }
    let parsed = url::Url::parse(trimmed_url).map_err(|e| CommandError {
        message: format!("Invalid URL: {e}"),
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(CommandError {
            message: "Sacrum URL must use http or https".to_string(),
        });
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CommandError {
            message: "Sacrum URL must not contain embedded credentials".to_string(),
        });
    }

    let provided_token = Some(token.trim()).filter(|t| !t.is_empty());
    if let Some(new_token) = provided_token {
        if new_token.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(CommandError {
                message: "Backend API token must not contain control characters".to_string(),
            });
        }
    }
    let has_existing = existing_token.map(str::trim).is_some_and(|t| !t.is_empty());
    if provided_token.is_none() && !has_existing {
        return Err(CommandError {
            message: "Backend API token is required".to_string(),
        });
    }

    Ok((trimmed_url.to_string(), provided_token.map(str::to_string)))
}

/// Pre-daemon fallback for saving Sacrum settings during first-run setup.
#[tauri::command]
#[specta::specta]
pub async fn save_sacrum_settings(
    url: String,
    token: String,
) -> Result<BootstrapSacrumConfigStatus, CommandError> {
    let mut config = vertebrae_sacrum_client::load_config_file().map_err(|e| CommandError {
        message: format!("Failed to load config file: {e}"),
    })?;
    let (validated_url, new_token) =
        validate_sacrum_settings(&url, &token, config.sacrum.token.as_deref())?;
    config.sacrum.url = validated_url;
    if let Some(new_token) = new_token {
        config.sacrum.token = Some(new_token);
    }
    vertebrae_sacrum_client::save_config_file(&config).map_err(|e| CommandError {
        message: format!("Failed to save config file: {e}"),
    })?;
    sacrum_config_status().await
}

/// Non-persistent runtime kept for pre-daemon harness catalog discovery.
#[derive(Clone)]
pub struct StructuredRunRuntime {
    manager: std::sync::Arc<vertebrae_chat_runtime::LocalChatSessionManager>,
}

impl StructuredRunRuntime {
    pub fn new(manager: std::sync::Arc<vertebrae_chat_runtime::LocalChatSessionManager>) -> Self {
        Self { manager }
    }

    pub fn manager(&self) -> &std::sync::Arc<vertebrae_chat_runtime::LocalChatSessionManager> {
        &self.manager
    }
}

/// Pre-daemon fallback for discovering supported chat harnesses on first-run setup.
#[tauri::command]
#[specta::specta]
pub async fn get_supported_local_chat_harnesses(
    chat_runtime: tauri::State<'_, crate::commands::StructuredRunRuntime>,
) -> Result<vertebrae_chat_runtime::LocalChatHarnessCatalog, CommandError> {
    chat_runtime
        .manager()
        .catalog()
        .await
        .map_err(|e| CommandError {
            message: e.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_sacrum_settings_rejects_invalid_urls_and_tokens() {
        assert!(validate_sacrum_settings("", "tok", None).is_err());
        assert!(validate_sacrum_settings("ftp://evil.example", "tok", None).is_err());
        assert!(validate_sacrum_settings("https://user:pass@evil.example", "tok", None).is_err());
        assert!(validate_sacrum_settings("https://example.com", "", None).is_err());
        assert!(validate_sacrum_settings("https://example.com", "bad\ntok", None).is_err());
        assert!(validate_sacrum_settings("https://example.com", "bad\x7ftok", None).is_err());

        let (url, token) =
            validate_sacrum_settings("https://example.com", "good-tok", None).unwrap();
        assert_eq!(url, "https://example.com");
        assert_eq!(token.as_deref(), Some("good-tok"));

        let (url, token) =
            validate_sacrum_settings("https://example.com", "", Some("existing-tok")).unwrap();
        assert_eq!(url, "https://example.com");
        assert_eq!(token, None);
    }
}
