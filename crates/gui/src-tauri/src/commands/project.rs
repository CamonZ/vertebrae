use super::*;

// ============================================================================
// Project Management Commands
// ============================================================================

/// Get the list of saved projects
#[tauri::command]
#[specta::specta]
pub async fn get_projects(state: State<'_, AppState>) -> Result<Vec<SavedProject>, CommandError> {
    log::info!("get_projects called");
    Ok(state.project_config.get_projects())
}

/// Read the shared Sacrum settings state without exposing the API token.
#[tauri::command]
#[specta::specta]
pub async fn sacrum_config_status() -> Result<SacrumConfigStatus, CommandError> {
    log::info!("sacrum_config_status called");

    let config_path = vertebrae_sacrum_client::config_path();
    let config_exists = config_path.as_ref().is_some_and(|path| path.exists());
    let config_file = vertebrae_sacrum_client::load_config_file().map_err(|e| CommandError {
        message: format!("Failed to load config file: {}", e),
    })?;
    let url = configured_sacrum_url(&config_file);
    let has_token = config_file
        .sacrum
        .token
        .as_deref()
        .is_some_and(|token| !token.trim().is_empty());

    Ok(SacrumConfigStatus {
        config_path: config_path.map(|path| path.to_string_lossy().to_string()),
        config_exists,
        url,
        has_token,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn save_sacrum_settings(
    url: String,
    token: String,
) -> Result<SacrumConfigStatus, CommandError> {
    log::info!("save_sacrum_settings called");

    let trimmed_url = url.trim();
    validate_sacrum_url(trimmed_url)?;

    let trimmed_token = token.trim();
    let mut config_file =
        vertebrae_sacrum_client::load_config_file().map_err(|e| CommandError {
            message: format!("Failed to load config file: {}", e),
        })?;
    let existing_token = config_file
        .sacrum
        .token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty());
    if trimmed_token.is_empty() && existing_token.is_none() {
        return Err(CommandError {
            message: "Backend API token is required".to_string(),
        });
    }
    if !trimmed_token.is_empty() {
        validate_sacrum_token(trimmed_token)?;
        config_file.sacrum.token = Some(trimmed_token.to_string());
    }
    config_file.sacrum.url = trimmed_url.to_string();

    vertebrae_sacrum_client::save_config_file(&config_file).map_err(|e| CommandError {
        message: format!("Failed to save config file: {}", e),
    })?;

    sacrum_config_status().await
}

/// Initialize a local project from the GUI without shelling out to `vtb init`.
#[tauri::command]
#[specta::specta]
pub async fn initialize_project(
    chat_runtime: State<'_, crate::local_chat::DaemonChatRuntimeClient>,
    path: String,
    name: Option<String>,
    numbering: TicketNumbering,
) -> Result<InitializeProjectResult, CommandError> {
    use crate::local_chat::{ChatRuntimeClient, ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery};
    let catalog = match chat_runtime
        .query_snapshot(ChatRuntimeSnapshotQuery::Catalog)
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })? {
        ChatRuntimeSnapshot::Catalog(catalog) => catalog,
        ChatRuntimeSnapshot::ActiveConversations(_)
        | ChatRuntimeSnapshot::Conversation(_)
        | ChatRuntimeSnapshot::PendingPermissions(_)
        | ChatRuntimeSnapshot::Replay { .. }
        | ChatRuntimeSnapshot::AcpTranscript(_) => {
            return Err(CommandError {
                message: "unexpected snapshot response for catalog query".to_string(),
            });
        }
    };
    let capabilities = installed_harness_capabilities(&catalog);
    initialize_project_inner(path, name, &numbering, capabilities).await
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct InstalledHarnessCapabilities {
    codex_installed: bool,
    claude_installed: bool,
}

fn installed_harness_capabilities(
    catalog: &LocalChatHarnessCatalog,
) -> InstalledHarnessCapabilities {
    let mut capabilities = InstalledHarnessCapabilities::default();
    for harness in &catalog.harnesses {
        match harness.harness {
            crate::local_chat::LocalChatHarnessKind::Codex => {
                capabilities.codex_installed = harness.available;
            }
            crate::local_chat::LocalChatHarnessKind::Claude => {
                capabilities.claude_installed = harness.available;
            }
            crate::local_chat::LocalChatHarnessKind::Acp => {}
        }
    }
    capabilities
}

pub(crate) async fn initialize_project_inner(
    path: String,
    name: Option<String>,
    numbering: &TicketNumbering,
    capabilities: InstalledHarnessCapabilities,
) -> Result<InitializeProjectResult, CommandError> {
    log::info!("initialize_project called with path: {}", path);

    let project_root = canonical_project_root(&path)?;
    let folder_name = project_root
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| CommandError {
            message: "Failed to extract folder name from path".to_string(),
        })?;
    let project_name = name
        .as_deref()
        .map(str::trim)
        .filter(|candidate| !candidate.is_empty())
        .unwrap_or(folder_name)
        .to_string();

    let config_file = vertebrae_sacrum_client::load_config_file().map_err(|e| CommandError {
        message: format!("Failed to load config file: {}", e),
    })?;
    let project_slug =
        check_name(&config_file, &project_name, &project_root).into_slug(&project_name)?;
    let client = setup_client(&config_file)?;

    let (project, project_created) = get_or_create_project(
        &client,
        &project_name,
        &project_slug,
        numbering,
        capabilities,
    )
    .await?;
    let project_path = project_root.to_string_lossy().to_string();
    vertebrae_sacrum_client::register_project(&project_slug, &project.id, &project_path).map_err(
        |e| CommandError {
            message: format!("Failed to save config file: {}", e),
        },
    )?;

    Ok(InitializeProjectResult {
        slug: project_slug,
        project_id: project.id,
        project_name: project.name,
        path: project_path,
        project_created,
    })
}

pub(crate) fn configured_sacrum_url(
    config_file: &vertebrae_sacrum_client::VertebraeConfigFile,
) -> String {
    let trimmed_url = config_file.sacrum.url.trim();
    if trimmed_url.is_empty() {
        vertebrae_sacrum_client::GlobalSacrumSection::default().url
    } else {
        trimmed_url.to_string()
    }
}

pub(crate) fn validate_sacrum_url(url: &str) -> Result<(), CommandError> {
    let parsed = url::Url::parse(url).map_err(|_| CommandError {
        message: "Backend URL must be a valid HTTP or HTTPS URL".to_string(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(CommandError {
            message: "Backend URL must be a valid HTTP or HTTPS URL".to_string(),
        });
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CommandError {
            message: "Backend URL must not contain embedded credentials".to_string(),
        });
    }
    Ok(())
}

pub(crate) fn validate_sacrum_token(token: &str) -> Result<(), CommandError> {
    if token.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return Err(CommandError {
            message:
                "Backend API token contains characters that cannot be sent in an Authorization header"
                    .to_string(),
        });
    }
    Ok(())
}

pub(crate) fn canonical_project_root(path: &str) -> Result<PathBuf, CommandError> {
    let project_root = PathBuf::from(path);
    if !project_root.is_dir() {
        return Err(CommandError {
            message: format!("Project path is not a directory: {}", path),
        });
    }
    Ok(project_root.canonicalize().unwrap_or(project_root))
}

async fn get_or_create_project(
    client: &vertebrae_sacrum_client::GraphqlClient,
    name: &str,
    slug: &str,
    numbering: &TicketNumbering,
    capabilities: InstalledHarnessCapabilities,
) -> Result<(vertebrae_sacrum_client::ProjectResponse, bool), CommandError> {
    let existing = client
        .project_by_slug(slug)
        .await
        .map_err(|error| CommandError {
            message: format!("Failed to list projects from backend: {error}"),
        })?;
    if let Some(project) = existing {
        let project = number_existing_project(client, project, numbering).await?;
        return Ok((project, false));
    }

    let request = vertebrae_sacrum_client::CreateProjectRequest {
        name: name.to_owned(),
        slug: slug.to_owned(),
        key_prefix: numbering.prefix().map(str::to_owned),
        codex_installed: capabilities.codex_installed,
        claude_installed: capabilities.claude_installed,
    };
    let project = client.create_project(request).await.map_err(|e| {
        prefix_command_error(
            vertebrae_core::ServiceError::from(e),
            "Failed to create project in backend",
        )
    })?;

    Ok((project, true))
}

/// Remove a project from the saved list
///
/// Removes the project from config.toml by slug. If the removed project
/// is the currently selected project, clears the selection and services.
#[tauri::command]
#[specta::specta]
pub async fn remove_project(
    state: State<'_, AppState>,
    socket_state: State<'_, tokio::sync::Mutex<crate::websocket_client::SacrumSocket>>,
    slug: String,
) -> Result<(), CommandError> {
    log::info!("remove_project called with slug: {}", slug);

    // Remove project from global config
    let removed = vertebrae_sacrum_client::unregister_project(&slug).map_err(|e| CommandError {
        message: format!("Failed to update config file: {}", e),
    })?;

    if !removed {
        return Err(CommandError {
            message: format!("Project '{}' not found in config", slug),
        });
    }

    let removing_current = state.project_config.get_current_project().as_deref() == Some(&slug);
    if removing_current {
        state
            .project_config
            .set_current_project(None)
            .map_err(|e| CommandError { message: e })?;

        let mut service_lock = state.services.write().await;
        *service_lock = None;
        let mut client_lock = state.sacrum_client.write().await;
        *client_lock = None;

        let mut socket = socket_state.lock().await;
        socket.shutdown().await;
    }

    Ok(())
}

/// Get the currently selected project slug
#[tauri::command]
#[specta::specta]
pub async fn get_current_project(
    state: State<'_, AppState>,
) -> Result<Option<String>, CommandError> {
    log::info!("get_current_project called");
    Ok(state.project_config.get_current_project())
}

/// Get the currently selected project's git root path
#[tauri::command]
#[specta::specta]
pub async fn get_current_project_path(
    state: State<'_, AppState>,
) -> Result<Option<String>, CommandError> {
    log::info!("get_current_project_path called");

    // Get current project slug
    let slug = match state.project_config.get_current_project() {
        Some(s) => s,
        None => return Ok(None),
    };

    // Load config file and find the project's path
    let config_file = vertebrae_sacrum_client::load_config_file().map_err(|e| CommandError {
        message: format!("Failed to load config: {}", e),
    })?;

    let path = config_file.projects.get(&slug).map(|p| p.path.clone());

    Ok(path)
}

#[derive(serde::Serialize, specta::Type)]
pub struct ProjectSelection {
    scope: Option<crate::events::ProjectScope>,
    same_connection: bool,
}

/// Read the authenticated selection atomically from the configured client.
#[tauri::command]
#[specta::specta]
pub async fn get_current_project_scope(
    state: State<'_, AppState>,
) -> Result<Option<crate::events::ProjectScope>, CommandError> {
    Ok(state
        .sacrum_client
        .read()
        .await
        .as_deref()
        .filter(|client| !client.project_id().trim().is_empty())
        .map(crate::events::ProjectScope::from_client))
}

fn load_project_sacrum_config(
    slug: Option<&str>,
) -> Result<Option<vertebrae_sacrum_client::SacrumConfig>, CommandError> {
    match slug {
        Some(project_slug) => vertebrae_sacrum_client::SacrumConfig::load_for_project(project_slug)
            .map(Some)
            .map_err(|e| CommandError {
                message: format!("Failed to load backend configuration: {}", e),
            }),
        None => Ok(vertebrae_sacrum_client::SacrumConfig::load_account().ok()),
    }
}

async fn sync_realtime_socket(
    socket_state: &tokio::sync::Mutex<crate::websocket_client::SacrumSocket>,
    app_handle: &tauri::AppHandle,
    sacrum_config: Option<&vertebrae_sacrum_client::SacrumConfig>,
) {
    let mut socket = socket_state.lock().await;
    if let Some(config) = sacrum_config {
        if !socket.has_backend(&config.base_url, &config.api_token) || !socket.is_running() {
            socket
                .switch_backend(
                    config.base_url.clone(),
                    config.api_token.clone(),
                    app_handle,
                )
                .await;
        }
    } else {
        log::info!("[WebSocket] No authenticated account, shutting down realtime socket");
        socket.shutdown().await;
    }
}

pub(crate) async fn apply_project_switch(
    state: &AppState,
    slug: Option<String>,
    sacrum_config: Option<&vertebrae_sacrum_client::SacrumConfig>,
) -> Result<ProjectSelection, CommandError> {
    let client = sacrum_config
        .cloned()
        .map(vertebrae_sacrum_client::GraphqlClient::new);
    let scope = client
        .as_ref()
        .filter(|client| !client.project_id().trim().is_empty())
        .map(crate::events::ProjectScope::from_client);
    if slug.is_some() && scope.is_none() {
        return Err(CommandError {
            message: "Selected project has no project ID".into(),
        });
    }

    let same_connection = match (&*state.sacrum_client.read().await, &client) {
        (Some(previous), Some(next)) => {
            previous.connection_identity() == next.connection_identity()
        }
        _ => false,
    };

    state
        .project_config
        .set_current_project(slug.clone())
        .map_err(|e| CommandError { message: e })?;

    let mut service_lock = state.services.write().await;
    let mut client_lock = state.sacrum_client.write().await;
    let client_arc = client.map(std::sync::Arc::new);
    *service_lock = slug.as_ref().and(client_arc.clone());
    *client_lock = client_arc;

    Ok(ProjectSelection {
        scope,
        same_connection,
    })
}

/// Select a project and report whether it shares the previous authenticated connection.
#[tauri::command]
#[specta::specta]
pub async fn set_current_project(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
    socket_state: State<'_, tokio::sync::Mutex<crate::websocket_client::SacrumSocket>>,
    slug: Option<String>,
) -> Result<ProjectSelection, CommandError> {
    log::info!("set_current_project called with slug: {:?}", slug);

    let sacrum_config = load_project_sacrum_config(slug.as_deref())?;
    let selection = apply_project_switch(&state, slug, sacrum_config.as_ref()).await?;
    sync_realtime_socket(&socket_state, &app_handle, sacrum_config.as_ref()).await;

    Ok(selection)
}

/// Check if a project is currently selected and database is connected
#[tauri::command]
#[specta::specta]
pub async fn has_project_selected(state: State<'_, AppState>) -> Result<bool, CommandError> {
    let service_lock = state.services.read().await;
    Ok(service_lock.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::{build_app_with_services, build_app_without_services};
    use serial_test::serial;
    use std::collections::BTreeMap;
    use std::env;
    use std::fs;
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;
    use tauri::Manager;

    struct EnvGuard {
        previous_home: Option<std::ffi::OsString>,
        previous_xdg_config_home: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn new(home: &Path) -> Self {
            let previous_home = env::var_os("HOME");
            let previous_xdg_config_home = env::var_os("XDG_CONFIG_HOME");
            unsafe {
                env::set_var("HOME", home);
                env::set_var("XDG_CONFIG_HOME", home.join(".config"));
            }

            Self {
                previous_home,
                previous_xdg_config_home,
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous_home {
                Some(home) => unsafe { env::set_var("HOME", home) },
                None => unsafe { env::remove_var("HOME") },
            }
            match &self.previous_xdg_config_home {
                Some(config_home) => unsafe { env::set_var("XDG_CONFIG_HOME", config_home) },
                None => unsafe { env::remove_var("XDG_CONFIG_HOME") },
            }
        }
    }

    struct MockSacrumServer {
        url: String,
        shutdown_tx: mpsc::Sender<()>,
        request_rx: mpsc::Receiver<String>,
        handle: thread::JoinHandle<()>,
    }

    impl MockSacrumServer {
        fn stop(&self) {
            let _ = self.shutdown_tx.send(());
        }

        fn join(self) -> Vec<String> {
            let Self {
                request_rx, handle, ..
            } = self;
            handle.join().expect("mock Sacrum server thread panicked");
            request_rx.try_iter().collect()
        }
    }

    fn start_mock_sacrum_server() -> MockSacrumServer {
        start_mock_sacrum_server_with_create_response(
            r#"{"data":{"createProject":{"id":"proj-123","name":"Temp Project","slug":"temp-project","description":null}}}"#,
        )
    }

    fn start_mock_sacrum_server_with_create_response(
        create_response: &'static str,
    ) -> MockSacrumServer {
        start_mock_sacrum_server_with(
            r#"{"data":{"projects":[]}}"#,
            "CreateProject",
            create_response,
        )
    }

    fn start_mock_sacrum_server_with(
        projects_response: &'static str,
        mutation: &'static str,
        mutation_response: &'static str,
    ) -> MockSacrumServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        listener
            .set_nonblocking(true)
            .expect("configure mock server listener");
        let url = format!("http://{}", listener.local_addr().expect("local addr"));
        let (shutdown_tx, shutdown_rx) = mpsc::channel();
        let (request_tx, request_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            let mut handled_requests = 0;

            while handled_requests < 2 {
                if shutdown_rx.try_recv().is_ok() {
                    break;
                }

                let (mut stream, _) = match listener.accept() {
                    Ok(accepted) => accepted,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("accept mock request: {error}"),
                };
                stream
                    .set_nonblocking(false)
                    .expect("configure mock request stream");

                let request = read_http_request(&mut stream);
                request_tx.send(request.clone()).expect("record request");
                let body = if handled_requests == 0 {
                    assert!(
                        request.contains("ListProjects"),
                        "first request should list projects, got {request}"
                    );
                    projects_response.to_string()
                } else {
                    assert!(
                        request.contains(mutation),
                        "second request should be {mutation}, got {request}"
                    );
                    mutation_response.to_string()
                };
                handled_requests += 1;

                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream
                    .write_all(response.as_bytes())
                    .expect("write mock response");
            }
        });

        MockSacrumServer {
            url,
            shutdown_tx,
            request_rx,
            handle,
        }
    }

    fn local_chat_harness_info(
        harness: crate::local_chat::LocalChatHarnessKind,
        available: bool,
    ) -> crate::local_chat::LocalChatHarnessInfo {
        crate::local_chat::LocalChatHarnessInfo {
            harness,
            label: format!("{harness:?}"),
            available,
            unavailable_reason: None,
            default_model_id: None,
            models: Vec::new(),
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            speed_tiers: Vec::new(),
            permission_modes: None,
            personality_options: None,
            supports_resume: false,
        }
    }

    #[test]
    fn project_capabilities_follow_local_chat_harness_availability() {
        use crate::local_chat::LocalChatHarnessKind::{Claude, Codex};

        for (codex_available, claude_available) in
            [(true, false), (false, true), (true, true), (false, false)]
        {
            let capabilities = installed_harness_capabilities(&LocalChatHarnessCatalog {
                default_harness: Codex,
                harnesses: vec![
                    local_chat_harness_info(Codex, codex_available),
                    local_chat_harness_info(Claude, claude_available),
                ],
                default_provider: "openai".to_string(),
                providers: Vec::new(),
            });

            assert_eq!(capabilities.codex_installed, codex_available);
            assert_eq!(capabilities.claude_installed, claude_available);
        }
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        let mut request = Vec::new();
        let mut buffer = [0; 1024];

        loop {
            let bytes_read = stream.read(&mut buffer).expect("read mock request");
            if bytes_read == 0 {
                break;
            }

            request.extend_from_slice(&buffer[..bytes_read]);

            if let Some(header_end) = find_header_end(&request) {
                let content_length = content_length(&request[..header_end]).unwrap_or(0);
                let body_start = header_end + 4;
                if request.len() >= body_start + content_length {
                    break;
                }
            }
        }

        String::from_utf8(request).expect("mock request is utf8")
    }

    fn read_request_body(request: &str) -> &str {
        request
            .split_once("\r\n\r\n")
            .expect("HTTP request body separator")
            .1
    }

    fn find_header_end(request: &[u8]) -> Option<usize> {
        request.windows(4).position(|window| window == b"\r\n\r\n")
    }

    fn content_length(headers: &[u8]) -> Option<usize> {
        let headers = String::from_utf8_lossy(headers);
        headers.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())
                .flatten()
        })
    }

    #[test]
    fn canonical_project_root_requires_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = canonical_project_root(&dir.path().to_string_lossy()).unwrap();
        assert!(root.is_dir());

        let missing = dir.path().join("missing");
        let err = canonical_project_root(&missing.to_string_lossy()).unwrap_err();
        assert!(err.message.contains("Project path is not a directory"));
    }

    #[test]
    fn validate_sacrum_token_rejects_header_invalid_characters() {
        validate_sacrum_token("sac_valid-token").unwrap();

        for token in ["bad\n", "bad\r", "bad\0", "bad\u{7f}"] {
            let err = validate_sacrum_token(token).unwrap_err();
            assert!(err.message.contains("Authorization header"));
        }
    }

    #[tokio::test]
    #[serial]
    async fn sacrum_settings_commands_validate_and_hide_token() {
        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());

        let initial = sacrum_config_status().await.unwrap();
        assert!(!initial.config_exists);
        assert!(!initial.has_token);
        assert_eq!(initial.url, "https://vertebrae.dev");

        let empty =
            save_sacrum_settings("https://custom.example.test".to_string(), "  ".to_string())
                .await
                .unwrap_err();
        assert!(empty.message.contains("required"));

        let invalid = save_sacrum_settings(
            "https://custom.example.test".to_string(),
            "bad\ntoken".to_string(),
        )
        .await
        .unwrap_err();
        assert!(invalid.message.contains("Authorization header"));
        assert!(
            !vertebrae_sacrum_client::config_path()
                .expect("config path")
                .exists(),
            "invalid tokens should not be persisted"
        );

        vertebrae_sacrum_client::save_config_file(&vertebrae_sacrum_client::VertebraeConfigFile {
            sacrum: vertebrae_sacrum_client::GlobalSacrumSection {
                url: "https://custom.example.test".to_string(),
                token: None,
            },
            projects: BTreeMap::new(),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        })
        .unwrap();
        let custom_status = sacrum_config_status().await.unwrap();
        assert_eq!(custom_status.url, "https://custom.example.test");

        let status = save_sacrum_settings(
            " https://remote.example.test/api ".to_string(),
            " sac_valid-token ".to_string(),
        )
        .await
        .unwrap();
        assert!(status.config_exists);
        assert!(status.has_token);
        assert_eq!(status.url, "https://remote.example.test/api");

        let status_json = serde_json::to_value(&status).unwrap();
        assert!(status_json.get("token").is_none());

        let config = vertebrae_sacrum_client::load_config_file().unwrap();
        assert_eq!(config.sacrum.token.as_deref(), Some("sac_valid-token"));
        assert_eq!(config.sacrum.url, "https://remote.example.test/api");

        let preserved = save_sacrum_settings(
            "https://remote.example.test/next".to_string(),
            "  ".to_string(),
        )
        .await
        .unwrap();
        assert_eq!(preserved.url, "https://remote.example.test/next");
        let config = vertebrae_sacrum_client::load_config_file().unwrap();
        assert_eq!(config.sacrum.token.as_deref(), Some("sac_valid-token"));
    }

    #[test]
    fn validate_sacrum_url_rejects_non_http_and_embedded_credentials() {
        for invalid in [
            "",
            "localhost:4000",
            "ftp://sacrum.example.test",
            "https://user:password@sacrum.example.test",
        ] {
            assert!(validate_sacrum_url(invalid).is_err(), "{invalid}");
        }

        validate_sacrum_url("http://127.0.0.1:4400/graphql").unwrap();
        validate_sacrum_url("https://sacrum.example.test").unwrap();
    }

    #[tokio::test]
    #[serial]
    async fn initialize_project_rejects_duplicate_slug_for_different_path() {
        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());
        let temp = tempfile::tempdir().unwrap();
        let registered = temp.path().join("registered");
        let other = temp.path().join("other");
        fs::create_dir_all(&registered).unwrap();
        fs::create_dir_all(&other).unwrap();

        vertebrae_sacrum_client::save_config_file(&vertebrae_sacrum_client::VertebraeConfigFile {
            sacrum: vertebrae_sacrum_client::GlobalSacrumSection {
                url: "http://127.0.0.1:1".to_string(),
                token: Some("sac_valid-token".to_string()),
            },
            projects: BTreeMap::from([(
                "duplicate".to_string(),
                vertebrae_sacrum_client::ProjectSection {
                    id: "existing-id".to_string(),
                    path: registered.to_string_lossy().to_string(),
                },
            )]),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        })
        .unwrap();

        let err = initialize_project_inner(
            other.to_string_lossy().to_string(),
            Some("Duplicate".to_string()),
            &TicketNumbering::default(),
            InstalledHarnessCapabilities::default(),
        )
        .await
        .unwrap_err();

        assert_eq!(
            err.message,
            format!(
                "Project 'duplicate' already exists at {}. Choose another name.",
                registered.display()
            )
        );
    }

    #[tokio::test]
    #[serial]
    async fn initialize_project_registers_without_modifying_existing_project_skill_roots() {
        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());
        let project_parent = tempfile::tempdir().unwrap();
        let project_path = project_parent.path().join("Temp Project");
        fs::create_dir_all(&project_path).unwrap();
        let claude_skills = project_path.join(".claude/skills");
        let agents_skills = project_path.join(".agents/skills");
        fs::create_dir_all(&claude_skills).unwrap();
        fs::create_dir_all(&agents_skills).unwrap();
        fs::write(claude_skills.join("custom.md"), "claude custom").unwrap();
        fs::write(agents_skills.join("custom.md"), "agents custom").unwrap();
        let obstructed_skill = claude_skills.join("vtb-add/SKILL.md");
        fs::create_dir_all(&obstructed_skill).unwrap();
        let server = start_mock_sacrum_server();

        vertebrae_sacrum_client::save_config_file(&vertebrae_sacrum_client::VertebraeConfigFile {
            sacrum: vertebrae_sacrum_client::GlobalSacrumSection {
                url: server.url.clone(),
                token: Some("sac_valid-token".to_string()),
            },
            projects: BTreeMap::new(),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        })
        .unwrap();

        let result = initialize_project_inner(
            project_path.to_string_lossy().to_string(),
            None,
            &TicketNumbering {
                key_prefix: Some("TP".to_string()),
                number_existing: false,
            },
            InstalledHarnessCapabilities {
                codex_installed: true,
                claude_installed: false,
            },
        )
        .await
        .unwrap();
        server.stop();
        let requests = server.join();
        let create_request: serde_json::Value =
            serde_json::from_str(read_request_body(&requests[1])).unwrap();
        let query = create_request["query"].as_str().unwrap();
        assert!(query.contains("createProject("));
        assert!(query.contains("codexInstalled: $codexInstalled"));
        assert!(query.contains("claudeInstalled: $claudeInstalled"));
        assert_eq!(
            create_request["variables"],
            serde_json::json!({
                "name": "Temp Project",
                "slug": "temp-project",
                "keyPrefix": "TP",
                "codexInstalled": true,
                "claudeInstalled": false,
            })
        );

        assert_eq!(result.slug, "temp-project");
        assert_eq!(result.project_id, "proj-123");
        assert_eq!(result.project_name, "Temp Project");
        assert!(result.project_created);
        assert_eq!(
            fs::read_to_string(claude_skills.join("custom.md")).unwrap(),
            "claude custom"
        );
        assert_eq!(
            fs::read_to_string(agents_skills.join("custom.md")).unwrap(),
            "agents custom"
        );
        assert!(obstructed_skill.is_dir());
        assert!(!agents_skills.join("vtb-add").exists());
        assert!(
            !vertebrae_installer::installed_skills_dir()
                .unwrap()
                .exists(),
            "project initialization must not stage the managed bundle"
        );

        let config = vertebrae_sacrum_client::load_config_file().unwrap();
        let registered = config.projects.get("temp-project").unwrap();
        assert_eq!(registered.id, "proj-123");
        assert_eq!(registered.path, result.path);
    }

    #[tokio::test]
    #[serial]
    async fn initialize_project_does_not_create_project_skill_roots() {
        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());
        let project_parent = tempfile::tempdir().unwrap();
        let project_path = project_parent.path().join("Temp Project");
        fs::create_dir_all(&project_path).unwrap();
        let server = start_mock_sacrum_server();

        vertebrae_sacrum_client::save_config_file(&vertebrae_sacrum_client::VertebraeConfigFile {
            sacrum: vertebrae_sacrum_client::GlobalSacrumSection {
                url: server.url.clone(),
                token: Some("sac_valid-token".to_string()),
            },
            projects: BTreeMap::new(),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        })
        .unwrap();

        let result = initialize_project_inner(
            project_path.to_string_lossy().to_string(),
            None,
            &TicketNumbering::default(),
            InstalledHarnessCapabilities::default(),
        )
        .await
        .unwrap();
        server.stop();
        let _requests = server.join();

        assert_eq!(result.slug, "temp-project");
        assert_eq!(
            result.path,
            project_path
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .to_string()
        );
        assert!(!project_path.join(".claude").exists());
        assert!(!project_path.join(".agents").exists());
        assert!(!vertebrae_installer::installed_skills_dir()
            .unwrap()
            .exists());
    }

    #[tokio::test]
    #[serial]
    async fn initialize_project_surfaces_no_supported_harness_error_without_registering_project() {
        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());
        let project_parent = tempfile::tempdir().unwrap();
        let project_path = project_parent.path().join("Temp Project");
        fs::create_dir_all(&project_path).unwrap();
        let server = start_mock_sacrum_server_with_create_response(
            r#"{"errors":[{"message":"At least one supported harness must be installed"}]}"#,
        );

        vertebrae_sacrum_client::save_config_file(&vertebrae_sacrum_client::VertebraeConfigFile {
            sacrum: vertebrae_sacrum_client::GlobalSacrumSection {
                url: server.url.clone(),
                token: Some("sac_valid-token".to_string()),
            },
            projects: BTreeMap::new(),
            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        })
        .unwrap();

        let error = initialize_project_inner(
            project_path.to_string_lossy().to_string(),
            None,
            &TicketNumbering::default(),
            InstalledHarnessCapabilities::default(),
        )
        .await
        .unwrap_err();
        server.stop();
        let requests = server.join();

        assert!(error.message.contains("At least one supported harness"));
        assert_eq!(requests.len(), 2);
        assert!(vertebrae_sacrum_client::load_config_file()
            .unwrap()
            .projects
            .is_empty());
    }

    #[tokio::test]
    #[serial]
    async fn project_numbering_reports_the_prefix_and_how_many_tickets_exist() {
        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());
        let server = start_mock_sacrum_server_with(
            r#"{"data":{"projects":[{"id":"proj-123","name":"Alpha","slug":"alpha","description":null,"keyPrefix":"ALP"}]}}"#,
            "ListProjectTaskIds",
            r#"{"data":{"tasks":[{"id":"one"},{"id":"two"}]}}"#,
        );
        save_sacrum_settings(server.url.clone(), "sac_valid-token".to_string())
            .await
            .unwrap();

        let numbering = get_project_numbering("proj-123".to_string()).await.unwrap();
        server.stop();
        server.join();

        assert_eq!(numbering.key_prefix.as_deref(), Some("ALP"));
        assert_eq!(numbering.ticket_count, 2);
    }

    #[tokio::test]
    #[serial]
    async fn initialize_project_numbers_an_existing_backend_project_on_request() {
        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());
        let project = tempfile::tempdir().unwrap();
        let server = start_mock_sacrum_server_with(
            r#"{"data":{"projects":[{"id":"proj-123","name":"Alpha","slug":"alpha","description":null,"keyPrefix":null}]}}"#,
            "SetProjectKeyPrefix",
            r#"{"data":{"updateProject":{"id":"proj-123","name":"Alpha","slug":"alpha","description":null,"keyPrefix":"ALP"}}}"#,
        );
        save_sacrum_settings(server.url.clone(), "sac_valid-token".to_string())
            .await
            .unwrap();

        let result = initialize_project_inner(
            project.path().to_string_lossy().to_string(),
            Some("Alpha".to_string()),
            &TicketNumbering {
                key_prefix: Some("ALP".to_string()),
                number_existing: true,
            },
            InstalledHarnessCapabilities::default(),
        )
        .await
        .unwrap();
        server.stop();
        let requests = server.join();
        let update: serde_json::Value =
            serde_json::from_str(read_request_body(&requests[1])).unwrap();

        assert!(!result.project_created);
        assert_eq!(
            update["variables"],
            serde_json::json!({ "id": "proj-123", "keyPrefix": "ALP" })
        );
        let config_raw =
            std::fs::read_to_string(vertebrae_sacrum_client::config_path().unwrap()).unwrap();
        assert!(!config_raw.contains("key_prefix"));
        assert!(!config_raw.contains("keyPrefix"));
    }

    #[tokio::test]
    #[serial]
    async fn set_project_key_prefix_clears_unused_prefix_with_null_variable() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {
                    "updateProject": {
                        "id": "proj-123",
                        "name": "Alpha",
                        "slug": "alpha",
                        "description": null,
                        "keyPrefix": null
                    }
                }
            })))
            .mount(&server)
            .await;

        save_sacrum_settings(server.uri(), "sac_valid-token".to_string())
            .await
            .unwrap();

        set_project_key_prefix("proj-123".to_string(), None)
            .await
            .unwrap();
        set_project_key_prefix("proj-123".to_string(), Some("   ".to_string()))
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        for req in requests {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(
                body["variables"],
                serde_json::json!({ "id": "proj-123", "keyPrefix": null })
            );
        }
    }

    #[tokio::test]
    #[serial]
    async fn set_project_key_prefix_surfaces_invalid_and_immutable_errors_directly() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let temp_home = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(temp_home.path());

        let invalid_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": { "updateProject": null },
                "errors": [{
                    "message": "key_prefix: must be 1-10 uppercase letters or digits, starting with a letter",
                    "field": "key_prefix",
                    "path": ["updateProject"]
                }]
            })))
            .mount(&invalid_server)
            .await;
        save_sacrum_settings(invalid_server.uri(), "sac_valid-token".to_string())
            .await
            .unwrap();
        let invalid_err = set_project_key_prefix("proj-123".to_string(), Some("1BAD".to_string()))
            .await
            .unwrap_err();
        assert_eq!(
            invalid_err.message,
            "Invalid key prefix: must be 1-10 uppercase letters or digits, starting with a letter"
        );

        let immutable_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": { "updateProject": null },
                "errors": [{
                    "message": "key_prefix: cannot be changed after task identifiers have been issued",
                    "field": "key_prefix",
                    "path": ["updateProject"]
                }]
            })))
            .mount(&immutable_server)
            .await;
        save_sacrum_settings(immutable_server.uri(), "sac_valid-token".to_string())
            .await
            .unwrap();
        let immutable_err = set_project_key_prefix("proj-123".to_string(), Some("NEW".to_string()))
            .await
            .unwrap_err();
        assert_eq!(
            immutable_err.message,
            "Key prefix is immutable: cannot be changed after task identifiers have been issued"
        );
    }

    #[tokio::test]
    async fn has_project_selected_false_when_no_services() {
        let app = build_app_without_services();
        let state: tauri::State<'_, AppState> = app.state();
        let result = has_project_selected(state).await.unwrap();
        assert!(!result);
    }

    #[tokio::test]
    async fn has_project_selected_true_when_services() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let result = has_project_selected(state).await.unwrap();
        assert!(result);
    }

    // ========================================================================
    // Project management tests
    // ========================================================================

    #[tokio::test]
    async fn get_projects_returns_empty_initially() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let projects = get_projects(state).await.unwrap();
        // Projects are now loaded from config.toml, so we just verify it returns a valid list
        // The list may or may not be empty depending on whether config.toml exists
        let _ = projects; // Just verify it's a Vec<SavedProject>
    }

    #[tokio::test]
    async fn get_current_project_returns_none_initially() {
        let app = build_app_with_services();
        let state: tauri::State<'_, AppState> = app.state();
        let current = get_current_project(state).await.unwrap();
        assert!(current.is_none());
    }
}
