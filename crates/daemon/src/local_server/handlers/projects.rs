//! Project listing, active project selection, and redacted settings handlers.

use vertebrae_sacrum_client::{
    config_path, load_config_file, save_config_file, unregister_project,
};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{
    ApiError, BackendProjectSummary, LocalProjectSummary, LocalServerResult,
    RedactedSharedSettings, SacrumConfigSummary,
};

pub(super) async fn list_projects(state: &LocalServerState) -> Result<LocalServerResult, ApiError> {
    let config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
    let active_id = state.active_project_id.read().await.clone();
    let projects = config
        .projects
        .iter()
        .map(|(slug, section)| LocalProjectSummary {
            slug: slug.clone(),
            project_id: section.id.clone(),
            path: section.path.clone(),
            is_active: active_id.as_deref() == Some(section.id.as_str()),
        })
        .collect();
    Ok(LocalServerResult::Projects(projects))
}

pub(super) async fn get_current_project(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let active_id = state.active_project_id.read().await.clone();
    let Some(active_id) = active_id else {
        return Ok(LocalServerResult::CurrentProject(None));
    };
    let config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
    let found = config
        .projects
        .iter()
        .find(|(_, section)| section.id == active_id)
        .map(|(slug, section)| LocalProjectSummary {
            slug: slug.clone(),
            project_id: section.id.clone(),
            path: section.path.clone(),
            is_active: true,
        });
    Ok(LocalServerResult::CurrentProject(found))
}

pub(super) async fn set_current_project(
    state: &LocalServerState,
    project_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("project_id must not be empty"));
    }

    let config = load_config_file().unwrap_or_default();
    let matched = config
        .projects
        .iter()
        .find(|(_, section)| section.id == trimmed)
        .map(|(slug, section)| (slug.clone(), section.path.clone()));

    *state.active_project_id.write().await = Some(trimmed.to_string());
    *state.active_project_path.write().await = matched.as_ref().map(|(_, path)| path.clone());

    let mut client_guard = state.sacrum_client.write().await;
    if let Some(existing) = client_guard.as_ref() {
        *client_guard = Some(std::sync::Arc::new(
            existing.for_project(trimmed.to_string()),
        ));
        drop(client_guard);
    } else {
        drop(client_guard);
        let _ = state.reload_sacrum_client(Some(trimmed)).await;
    }

    let summary = matched.map(|(slug, path)| LocalProjectSummary {
        slug,
        project_id: trimmed.to_string(),
        path,
        is_active: true,
    });
    Ok(LocalServerResult::CurrentProject(summary))
}

pub(super) fn remove_project(slug: &str) -> Result<LocalServerResult, ApiError> {
    let trimmed = slug.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("slug must not be empty"));
    }
    unregister_project(trimmed).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::Unit)
}

pub(super) fn sacrum_config_status() -> Result<LocalServerResult, ApiError> {
    let path = config_path();
    let config_exists = path.as_ref().is_some_and(|p| p.exists());
    let config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
    let has_token = config
        .sacrum
        .token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty());
    Ok(LocalServerResult::SacrumConfigStatus(SacrumConfigSummary {
        config_path: path.map(|p| p.to_string_lossy().to_string()),
        config_exists,
        url: config.sacrum.url,
        has_token,
    }))
}

pub(super) async fn save_sacrum_settings(
    state: &LocalServerState,
    url: &str,
    token: Option<&str>,
) -> Result<LocalServerResult, ApiError> {
    let trimmed_url = url.trim();
    if trimmed_url.is_empty() {
        return Err(ApiError::bad_request("Sacrum URL must not be empty"));
    }
    let parsed = url::Url::parse(trimmed_url)
        .map_err(|e| ApiError::bad_request(format!("Invalid URL: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::bad_request("Sacrum URL must use http or https"));
    }

    let mut config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
    let existing_token = config
        .sacrum
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());

    let provided_token = token.map(str::trim).filter(|t| !t.is_empty());
    if provided_token.is_none() && existing_token.is_none() {
        return Err(ApiError::bad_request("Backend API token is required"));
    }
    if let Some(new_token) = provided_token {
        config.sacrum.token = Some(new_token.to_string());
    }
    config.sacrum.url = trimmed_url.to_string();
    save_config_file(&config).map_err(|e| ApiError::internal(e.to_string()))?;
    let _ = state.reload_sacrum_client(None).await;
    sacrum_config_status()
}

pub(super) fn shared_settings() -> Result<LocalServerResult, ApiError> {
    let path = config_path();
    let config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
    let has_sacrum_token = config
        .sacrum
        .token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty());
    let has_typesafe_api_key = config
        .typesafe
        .api_key
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty())
        || config.typesafe.api_key_secret.is_some();
    let provider_ids = config.providers.keys().map(ToString::to_string).collect();
    Ok(LocalServerResult::SharedSettings(RedactedSharedSettings {
        config_path: path.map(|p| p.to_string_lossy().to_string()),
        sacrum_url: config.sacrum.url,
        has_sacrum_token,
        has_typesafe_api_key,
        typesafe_url: config.typesafe.url,
        provider_ids,
        project_count: config.projects.len() as u32,
    }))
}

pub(super) async fn list_backend_projects(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let client = state.require_sacrum().await?;
    let response = client
        .list_projects()
        .await
        .map_err(|e| ApiError::sacrum(e.to_string()))?;
    let projects = response
        .into_iter()
        .map(|p| BackendProjectSummary {
            id: p.id,
            name: p.name,
            slug: Some(p.slug),
            key_prefix: p.key_prefix,
        })
        .collect();
    Ok(LocalServerResult::BackendProjects(projects))
}
