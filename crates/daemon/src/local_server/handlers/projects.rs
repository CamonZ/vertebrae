//! Project listing, active project selection, and redacted settings handlers.

use std::path::{Path, PathBuf};

use vertebrae_chat_runtime::{
    ChatRuntimeClient, ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery, LocalChatHarnessKind,
};
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::{
    CreateProjectRequest, GlobalSacrumSection, GraphqlClient, ProjectResponse, SacrumConfig,
    VertebraeConfigFile, config_path, load_config_file, register_project, save_config_file,
    unregister_project,
};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::handlers::settings::validate_sacrum_token;
use crate::local_server::protocol::{
    ApiError, BackendProjectSummary, InitializeProjectResultDto, LocalProjectSummary,
    LocalServerResult, ProjectNameCheckDto, ProjectNumberingDto, ProjectScopeDto,
    SacrumConfigSummary, TicketNumberingDto,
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

async fn sync_active_project_with_config(
    state: &LocalServerState,
) -> Result<Option<LocalProjectSummary>, ApiError> {
    let active_id = state.active_project_id.read().await.clone();
    let Some(active_id) = active_id else {
        return Ok(None);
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
    if found.is_none() {
        let active_path = state.active_project_path.read().await.clone();
        let path_removed = active_path
            .as_deref()
            .is_some_and(|p| !Path::new(p).exists());
        if path_removed {
            clear_active_project(state).await;
            return Ok(None);
        }
        // Preserve in-memory test-injected clients that aren't backed by config.toml.
        return Ok(Some(LocalProjectSummary {
            slug: active_id.clone(),
            project_id: active_id,
            path: active_path.unwrap_or_default(),
            is_active: true,
        }));
    }
    Ok(found)
}

async fn clear_active_project(state: &LocalServerState) {
    *state.active_project_id.write().await = None;
    *state.active_project_path.write().await = None;
    *state.sacrum_client.write().await = None;
}

pub(super) async fn get_current_project(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    Ok(LocalServerResult::CurrentProject(
        sync_active_project_with_config(state).await?,
    ))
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

pub(super) async fn remove_project(
    state: &LocalServerState,
    slug: &str,
) -> Result<LocalServerResult, ApiError> {
    let trimmed = slug.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("slug must not be empty"));
    }
    let config = load_config_file().unwrap_or_default();
    let removed_id = config.projects.get(trimmed).map(|s| s.id.clone());
    unregister_project(trimmed).map_err(|e| ApiError::internal(e.to_string()))?;
    if removed_id.is_some() && *state.active_project_id.read().await == removed_id {
        clear_active_project(state).await;
    }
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
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ApiError::bad_request(
            "Sacrum URL must not contain embedded credentials",
        ));
    }

    let mut config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
    let existing_token = config
        .sacrum
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());

    let provided_token = token.map(str::trim).filter(|t| !t.is_empty());
    if let Some(new_token) = provided_token
        && new_token.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(ApiError::bad_request(
            "Backend API token must not contain control characters",
        ));
    }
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

fn canonical_project_root(path: &str) -> Result<PathBuf, ApiError> {
    let project_root = PathBuf::from(path);
    if !project_root.is_dir() {
        return Err(ApiError::bad_request(format!(
            "Project path is not a directory: {path}"
        )));
    }
    Ok(project_root.canonicalize().unwrap_or(project_root))
}

fn is_same_directory(configured_path: &str, project_root: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    canonical(Path::new(configured_path)) == canonical(project_root)
}

fn evaluate_project_name(
    config: &VertebraeConfigFile,
    name: &str,
    project_root: &Path,
) -> ProjectNameCheckDto {
    let project_slug = slug::slugify(name);
    let registered = config.projects.get(&project_slug);

    if registered.is_some_and(|project| is_same_directory(&project.path, project_root)) {
        return ProjectNameCheckDto::AlreadyAdded { slug: project_slug };
    }

    if let Some((existing_slug, _)) = config
        .projects
        .iter()
        .find(|(_, project)| is_same_directory(&project.path, project_root))
    {
        return ProjectNameCheckDto::AlreadyAdded {
            slug: existing_slug.clone(),
        };
    }

    match registered {
        _ if project_slug.is_empty() => ProjectNameCheckDto::Unusable,
        Some(project) => ProjectNameCheckDto::Taken {
            slug: project_slug,
            path: project.path.clone(),
        },
        None => ProjectNameCheckDto::Available { slug: project_slug },
    }
}

fn setup_client(config: &VertebraeConfigFile) -> Result<GraphqlClient, ApiError> {
    let token = config
        .sacrum
        .token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| {
            ApiError::bad_request(
                "No API token found. Save backend settings before initializing a project.",
            )
        })?;
    validate_sacrum_token(token)?;
    let url = {
        let trimmed = config.sacrum.url.trim();
        if trimmed.is_empty() {
            GlobalSacrumSection::default().url
        } else {
            trimmed.to_string()
        }
    };
    Ok(GraphqlClient::new(SacrumConfig::new(
        url,
        token.to_string(),
        "temp".to_string(),
    )))
}

pub(super) fn check_project_name(path: &str, name: &str) -> Result<LocalServerResult, ApiError> {
    let project_root = canonical_project_root(path)?;
    let config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(LocalServerResult::ProjectNameCheck(evaluate_project_name(
        &config,
        name,
        &project_root,
    )))
}

fn numbering_prefix(numbering: &TicketNumberingDto) -> Option<&str> {
    numbering
        .key_prefix
        .as_deref()
        .map(str::trim)
        .filter(|prefix| !prefix.is_empty())
}

async fn number_existing_project(
    client: &GraphqlClient,
    project: ProjectResponse,
    numbering: &TicketNumberingDto,
) -> Result<ProjectResponse, ApiError> {
    let Some(prefix) = numbering_prefix(numbering)
        .filter(|_| numbering.number_existing && project.key_prefix.is_none())
    else {
        return Ok(project);
    };
    client
        .set_project_key_prefix(&project.id, Some(prefix))
        .await
        .map_err(|e| ApiError::sacrum(format!("Failed to set the ticket prefix: {e}")))
}

async fn installed_harness_capabilities(state: &LocalServerState) -> (bool, bool) {
    let Ok(ChatRuntimeSnapshot::Catalog(catalog)) = state
        .local_host
        .client()
        .query_snapshot(ChatRuntimeSnapshotQuery::Catalog)
        .await
    else {
        return (false, false);
    };
    let mut codex = false;
    let mut claude = false;
    for harness in &catalog.harnesses {
        match harness.harness {
            LocalChatHarnessKind::Codex => codex = harness.available,
            LocalChatHarnessKind::Claude => claude = harness.available,
            LocalChatHarnessKind::Acp => {}
        }
    }
    (codex, claude)
}

async fn get_or_create_project(
    client: &GraphqlClient,
    project_name: &str,
    project_slug: &str,
    numbering: &TicketNumberingDto,
    capabilities: (bool, bool),
) -> Result<(ProjectResponse, bool), ApiError> {
    let existing = client
        .project_by_slug(project_slug)
        .await
        .map_err(|e| ApiError::sacrum(format!("Failed to list projects from backend: {e}")))?;
    if let Some(existing) = existing {
        let numbered = number_existing_project(client, existing, numbering).await?;
        return Ok((numbered, false));
    }
    let request = CreateProjectRequest {
        name: project_name.to_owned(),
        slug: project_slug.to_owned(),
        key_prefix: numbering_prefix(numbering).map(str::to_owned),
        codex_installed: capabilities.0,
        claude_installed: capabilities.1,
    };
    let created = client.create_project(request).await.map_err(|e| {
        ApiError::sacrum(format!(
            "Failed to create project in backend: {}",
            ServiceError::from(e)
        ))
    })?;
    Ok((created, true))
}

pub(super) async fn initialize_project(
    state: &LocalServerState,
    path: &str,
    name: Option<String>,
    numbering: TicketNumberingDto,
) -> Result<LocalServerResult, ApiError> {
    let capabilities = installed_harness_capabilities(state).await;
    let project_root = canonical_project_root(path)?;
    let folder_name = project_root
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ApiError::bad_request("Failed to extract folder name from path"))?;
    let project_name = name
        .as_deref()
        .map(str::trim)
        .filter(|candidate| !candidate.is_empty())
        .unwrap_or(folder_name)
        .to_string();

    let config_file = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
    let project_slug = match evaluate_project_name(&config_file, &project_name, &project_root) {
        ProjectNameCheckDto::Available { slug } | ProjectNameCheckDto::AlreadyAdded { slug } => {
            slug
        }
        ProjectNameCheckDto::Taken { slug, path } => {
            return Err(ApiError::bad_request(format!(
                "Project '{slug}' already exists at {path}. Choose another name."
            )));
        }
        ProjectNameCheckDto::Unusable => {
            return Err(ApiError::bad_request(format!(
                "Could not create valid slug from: {project_name}"
            )));
        }
    };

    let client = setup_client(&config_file)?;
    let (project, project_created) = get_or_create_project(
        &client,
        &project_name,
        &project_slug,
        &numbering,
        capabilities,
    )
    .await?;

    let project_path = project_root.to_string_lossy().to_string();
    register_project(&project_slug, &project.id, &project_path)
        .map_err(|e| ApiError::internal(format!("Failed to save config file: {e}")))?;

    Ok(LocalServerResult::InitializeProject(
        InitializeProjectResultDto {
            slug: project_slug,
            project_id: project.id,
            project_name: project.name,
            path: project_path,
            project_created,
        },
    ))
}

pub(super) async fn get_project_numbering(
    state: &LocalServerState,
    project_id: &str,
) -> Result<LocalServerResult, ApiError> {
    let client = match state.sacrum_client.read().await.clone() {
        Some(c) => c,
        None => {
            let config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
            std::sync::Arc::new(setup_client(&config)?)
        }
    };
    let project = client
        .list_projects()
        .await
        .map_err(|e| ApiError::sacrum(format!("Failed to list projects from backend: {e}")))?
        .into_iter()
        .find(|p| p.id == project_id)
        .ok_or_else(|| ApiError::not_found("Your backend no longer has this project."))?;
    let ticket_count = client
        .count_project_tasks(&project.id)
        .await
        .map_err(|e| ApiError::sacrum(format!("Failed to count the project's tickets: {e}")))?;
    Ok(LocalServerResult::ProjectNumbering(ProjectNumberingDto {
        key_prefix: project.key_prefix,
        key_prefix_locked: project.key_prefix_locked,
        ticket_count: u32::try_from(ticket_count).unwrap_or(u32::MAX),
    }))
}

pub(super) async fn set_project_key_prefix(
    state: &LocalServerState,
    project_id: &str,
    key_prefix: Option<&str>,
) -> Result<LocalServerResult, ApiError> {
    let client = match state.sacrum_client.read().await.clone() {
        Some(c) => c,
        None => {
            let config = load_config_file().map_err(|e| ApiError::internal(e.to_string()))?;
            std::sync::Arc::new(setup_client(&config)?)
        }
    };
    let prefix = key_prefix.map(str::trim).filter(|p| !p.is_empty());
    client
        .set_project_key_prefix(project_id, prefix)
        .await
        .map_err(|e| ApiError::sacrum(format!("Failed to set the ticket prefix: {e}")))?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn get_current_project_scope(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    if sync_active_project_with_config(state).await?.is_none() {
        return Ok(LocalServerResult::ProjectScope(None));
    }
    let scope = state
        .sacrum_client
        .read()
        .await
        .as_deref()
        .filter(|client| !client.project_id().trim().is_empty())
        .map(|client| ProjectScopeDto {
            project_id: client.project_id().to_string(),
            connection_id: client.connection_identity().to_string(),
        });
    Ok(LocalServerResult::ProjectScope(scope))
}

pub(super) async fn get_current_project_path(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let path = sync_active_project_with_config(state)
        .await?
        .map(|project| project.path);
    Ok(LocalServerResult::OptionalString(path))
}

pub(super) async fn has_project_selected(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let selected = sync_active_project_with_config(state).await?.is_some()
        && state.sacrum_client.read().await.is_some();
    Ok(LocalServerResult::Bool(selected))
}
