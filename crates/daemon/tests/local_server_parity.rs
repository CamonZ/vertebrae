//! Integration tests verifying parity RPCs added to `local-server`:
//! - Project & settings RPCs (scope, path, has_project_selected, check_project_name,
//!   save_shared_settings revision guard, get_project_numbering, set_project_key_prefix,
//!   initialize_project)
//! - Task RPCs (sync_dependencies, edit_section, swap_sections, add_criterion_ref,
//!   add_code_ref, remove_code_refs, replace_code_refs)
//! - Workflow & step RPCs (get_workflow_with_tasks, get_workflow_with_task_details,
//!   get_pipeline_summary, create_workflow_transition, delete_workflow_transition,
//!   create_step)
//! - Artifact RPCs (save_statechart_artifact, save_flow_artifact,
//!   list_artifact_presentations, find_artifact_presentation)
//! - Execution & run RPCs (get_execution_logs, get_task_subtree_execution_summary,
//!   get_task_run_history, get_run_log_page, get_run_tree_page,
//!   get_run_executions_page, get_step_evidence, get_artifact_revision, get_run_artifacts,
//!   get_run_artifact, get_human_input_draft,
//!   set_human_input_draft, submit_human_input_draft)
//! - Daemon-fleet RPCs (get_sacrum_connection_identity, list_daemon_fleet,
//!   get_daemon_enrollment_metadata, create_daemon, set_daemon_max_concurrency,
//!   clear_daemon_max_concurrency, unregister_daemon, rotate_daemon_credentials)
//! - Auth enforcement and concrete specta TypeScript binding export

use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

use tokio::sync::watch;
use vertebrae_chat_runtime::{LocalChatSessionManager, PathAuthorizer};
use vertebrae_core::run_history::Evidence;
use vertebrae_core::{
    ArtifactLinkMetadata, CodeRef, NotificationSeverity, Priority, SectionType, StepHarness,
    StepType, service::TaskLevel,
};
use vertebrae_daemon::host::{LocalHost, WorkflowHostState};
use vertebrae_daemon::local_server::{
    ArtifactAttachmentDto, CreateStepRequest, CreateTaskRequest, CreateWorkflowRequest,
    DaemonNameUpdateDto, LocalServer, LocalServerConfig, LocalServerRequest, LocalServerResponse,
    LocalServerResult, LocalServerState, ObservabilitySettingsDto, ProjectNameCheckDto,
    SettingsEditDto, TicketNumberingDto, UpdateStepRequest, UpdateTaskRequest,
    UpdateWorkflowRequest, export_typescript_bindings,
};
use vertebrae_sacrum_client::test_support::mock_services;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spawn_with_client(
    data_dir: &std::path::Path,
    workspace_dir: &std::path::Path,
    client: Option<Arc<GraphqlClient>>,
) -> (LocalServer, Arc<LocalServerState>) {
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
    let local_host = Arc::new(LocalHost::with_manager(manager));
    let (_wf_tx, wf_rx) = watch::channel(WorkflowHostState::Unenrolled);
    let config = LocalServerConfig::new().with_data_dir(data_dir);
    let authorizer = PathAuthorizer::with_roots(vec![workspace_dir.to_path_buf()]);
    let mut state = LocalServerState::new(config, local_host, wf_rx, authorizer);
    if let Some(c) = client {
        state = state.with_sacrum_client(c).await;
    }
    let state = Arc::new(state);
    let server = LocalServer::bind(Arc::clone(&state))
        .await
        .expect("bind local-server");
    (server, state)
}

async fn post_rpc(
    http: &reqwest::Client,
    server: &LocalServer,
    req: &LocalServerRequest,
) -> LocalServerResponse {
    let resp = http
        .post(format!("{}/api/v1/rpc", server.http_url()))
        .bearer_auth(server.bearer_token())
        .json(req)
        .send()
        .await
        .expect("POST /api/v1/rpc");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    resp.json().await.expect("decode LocalServerResponse")
}

#[tokio::test]
async fn parity_rpcs_reject_unauthenticated_requests() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), None).await;
    let http = reqwest::Client::new();

    for req in [
        LocalServerRequest::HasProjectSelected,
        LocalServerRequest::GetCurrentProjectScope,
        LocalServerRequest::GetCurrentProjectPath,
        LocalServerRequest::GetPipelineSummary,
        LocalServerRequest::ListArtifactPresentations,
        LocalServerRequest::GetSacrumConnectionIdentity,
        LocalServerRequest::ListDaemonFleet {
            connection_id: "conn-1".to_string(),
        },
        LocalServerRequest::GetTaskRunHistory {
            include_completed: false,
            search: None,
            after: None,
            limit: None,
        },
        LocalServerRequest::CheckProjectName {
            path: workspace.path().to_string_lossy().to_string(),
            name: "Alpha".to_string(),
        },
    ] {
        let resp = http
            .post(format!("{}/api/v1/rpc", server.http_url()))
            .json(&req)
            .send()
            .await
            .expect("unauth rpc");
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    }

    server.shutdown().await;
}

#[tokio::test]
async fn project_state_and_settings_rpcs_work() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, state) = spawn_with_client(data_dir.path(), workspace.path(), None).await;
    let http = reqwest::Client::new();

    // Without a selected project
    match post_rpc(&http, &server, &LocalServerRequest::HasProjectSelected).await {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::Bool(false)));
        }
        other => panic!("expected Bool(false), got {other:?}"),
    }
    match post_rpc(&http, &server, &LocalServerRequest::GetCurrentProjectScope).await {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::ProjectScope(None)));
        }
        other => panic!("expected ProjectScope(None), got {other:?}"),
    }
    match post_rpc(&http, &server, &LocalServerRequest::GetCurrentProjectPath).await {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::OptionalString(None)));
        }
        other => panic!("expected OptionalString(None), got {other:?}"),
    }

    // Check project name on an existing workspace directory
    let check_resp = post_rpc(
        &http,
        &server,
        &LocalServerRequest::CheckProjectName {
            path: workspace.path().to_string_lossy().to_string(),
            name: "My New Project!".to_string(),
        },
    )
    .await;
    match check_resp {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::ProjectNameCheck(
                ProjectNameCheckDto::Available { slug }
                | ProjectNameCheckDto::AlreadyAdded { slug },
            ) => assert!(!slug.is_empty()),
            other => panic!("unexpected project name check result: {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Stale revision on SaveSharedSettings returns an explicit error
    let save_resp = post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveSharedSettings {
            revision: "definitely-stale-revision".to_string(),
            edit: SettingsEditDto::Observability {
                settings: ObservabilitySettingsDto {
                    enabled: false,
                    endpoint: "http://127.0.0.1:4318".to_string(),
                    protocol: "http/protobuf".to_string(),
                    signals: vec![],
                    subsystems: vec![],
                    level: "info".to_string(),
                    capture_message_content: false,
                },
            },
        },
    )
    .await;
    assert!(matches!(save_resp, LocalServerResponse::Error { .. }));

    // GetSharedSettings -> SaveSharedSettings round-trip with revision
    let cfg_dir = tempfile::tempdir().expect("cfg dir");
    let cfg_path = cfg_dir.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        r#"[sacrum]
url = "http://127.0.0.1:4000"
token = "initial-token"
"#,
    )
    .expect("write config.toml");
    let prev_cfg = std::env::var_os("VTB_CONFIG_PATH");
    let prev_home = std::env::var_os("HOME");
    let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
    // SAFETY: single test mutates env vars for isolated config file round-trip.
    unsafe {
        std::env::set_var("VTB_CONFIG_PATH", &cfg_path);
        std::env::set_var("HOME", cfg_dir.path());
        std::env::set_var("XDG_CONFIG_HOME", cfg_dir.path().join(".config"));
    }
    let restore = |k: &str, v: Option<std::ffi::OsString>| {
        // SAFETY: restoring env vars saved above.
        unsafe {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    };

    let initial_settings =
        match post_rpc(&http, &server, &LocalServerRequest::GetSharedSettings).await {
            LocalServerResponse::Ok { data } => match *data {
                LocalServerResult::SharedSettingsDetail(s) => s,
                other => {
                    restore("VTB_CONFIG_PATH", prev_cfg);
                    restore("HOME", prev_home);
                    restore("XDG_CONFIG_HOME", prev_xdg);
                    panic!("expected SharedSettingsDetail, got {other:?}");
                }
            },
            other => {
                restore("VTB_CONFIG_PATH", prev_cfg);
                restore("HOME", prev_home);
                restore("XDG_CONFIG_HOME", prev_xdg);
                panic!("expected Ok, got {other:?}");
            }
        };
    assert!(
        !initial_settings.revision.is_empty(),
        "GetSharedSettings must return non-empty revision"
    );

    let updated_settings = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveSharedSettings {
            revision: initial_settings.revision.clone(),
            edit: SettingsEditDto::Observability {
                settings: ObservabilitySettingsDto {
                    enabled: true,
                    endpoint: "http://127.0.0.1:4318".to_string(),
                    protocol: "http/protobuf".to_string(),
                    signals: vec!["traces".to_string()],
                    subsystems: vec!["local_chat".to_string()],
                    level: "debug".to_string(),
                    capture_message_content: false,
                },
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::SharedSettingsDetail(s) => s,
            other => {
                restore("VTB_CONFIG_PATH", prev_cfg);
                restore("HOME", prev_home);
                restore("XDG_CONFIG_HOME", prev_xdg);
                panic!("expected SharedSettingsDetail, got {other:?}");
            }
        },
        other => {
            restore("VTB_CONFIG_PATH", prev_cfg);
            restore("HOME", prev_home);
            restore("XDG_CONFIG_HOME", prev_xdg);
            panic!("expected Ok for SaveSharedSettings, got {other:?}");
        }
    };
    restore("VTB_CONFIG_PATH", prev_cfg);
    restore("HOME", prev_home);
    restore("XDG_CONFIG_HOME", prev_xdg);

    assert!(updated_settings.observability.enabled);
    assert_eq!(updated_settings.observability.level, "debug");
    assert_ne!(updated_settings.revision, initial_settings.revision);

    // InitializeProject on non-directory fails cleanly with bad_request
    let init_resp = post_rpc(
        &http,
        &server,
        &LocalServerRequest::InitializeProject {
            path: workspace
                .path()
                .join("does-not-exist")
                .to_string_lossy()
                .to_string(),
            name: None,
            numbering: TicketNumberingDto::default(),
        },
    )
    .await;
    assert!(matches!(init_resp, LocalServerResponse::Error { .. }));

    // Now attach a Sacrum client and verify scope/path/selected state
    let client = Arc::new(mock_services());
    *state.active_project_id.write().await = Some(client.project_id().to_string());
    *state.active_project_path.write().await = Some(workspace.path().to_string_lossy().to_string());
    *state.sacrum_client.write().await = Some(client);

    match post_rpc(&http, &server, &LocalServerRequest::HasProjectSelected).await {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::Bool(true)));
        }
        other => panic!("expected Bool(true), got {other:?}"),
    }
    match post_rpc(&http, &server, &LocalServerRequest::GetCurrentProjectScope).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::ProjectScope(Some(scope)) => {
                assert!(!scope.project_id.is_empty());
                assert!(!scope.connection_id.is_empty());
            }
            other => panic!("expected ProjectScope(Some), got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    match post_rpc(&http, &server, &LocalServerRequest::GetCurrentProjectPath).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::OptionalString(Some(p)) => {
                assert_eq!(p, workspace.path().to_string_lossy());
            }
            other => panic!("expected OptionalString(Some), got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    server.shutdown().await;
}

#[tokio::test]
async fn task_workflow_step_and_artifact_parity_rpcs_work() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let client = Arc::new(mock_services());
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;
    let http = reqwest::Client::new();

    // Create two tasks (ticket level so statechart/flow artifacts can attach)
    let ticket_id = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateTask {
            request: CreateTaskRequest {
                title: "Parity ticket".to_string(),
                description: Some("Testing parity RPCs".to_string()),
                level: Some(TaskLevel::Ticket),
                priority: Some(Priority::Medium),
                tags: vec![],
                parent_id: None,
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::TaskId(id) => id,
            other => panic!("expected TaskId, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    };

    let dep_id = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateTask {
            request: CreateTaskRequest {
                title: "Dependency ticket".to_string(),
                description: None,
                level: Some(TaskLevel::Ticket),
                priority: Some(Priority::Low),
                tags: vec![],
                parent_id: None,
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::TaskId(id) => id,
            other => panic!("expected TaskId, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    };

    // SyncDependencies
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::SyncDependencies {
                task_id: ticket_id.clone(),
                depends_on_ids: vec![dep_id],
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    // UpdateTask: add_tags, remove_tags, worktree, clearable description & priority
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::UpdateTask {
                task_id: ticket_id.clone(),
                request: UpdateTaskRequest {
                    title: Some("Parity ticket updated".to_string()),
                    description: Some(None),
                    priority: Some(None),
                    add_tags: vec!["tag-a".to_string()],
                    remove_tags: vec!["old-tag".to_string()],
                    level: None,
                    archived: None,
                    worktree: Some(Some("/tmp/wt-parity".to_string())),
                },
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    // Sections: add two (returning Section), edit, toggle done (Section), swap, add criterion ref
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::AddTaskSection {
            task_id: ticket_id.clone(),
            section_type: SectionType::TestingCriterion,
            content: "First criterion".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Section(section) => assert_eq!(section.content, "First criterion"),
            other => panic!("expected Section, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::AddTaskSection {
                task_id: ticket_id.clone(),
                section_type: SectionType::TestingCriterion,
                content: "Second criterion".to_string(),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ToggleTaskSectionDone {
            task_id: ticket_id.clone(),
            section_type: SectionType::TestingCriterion,
            order: 0,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Section(section) => assert_eq!(section.done, Some(true)),
            other => panic!("expected Section, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::EditSection {
            task_id: ticket_id.clone(),
            section_type: SectionType::TestingCriterion,
            ordinal: 0,
            new_content: "Updated first criterion".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Section(section) => {
                assert_eq!(section.content, "Updated first criterion");
            }
            other => panic!("expected Section, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::SwapSections {
                task_id: ticket_id.clone(),
                section_type: SectionType::TestingCriterion,
                first_ordinal: 0,
                second_ordinal: 1,
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::AddCriterionRef {
                task_id: ticket_id.clone(),
                section_ordinal: 0,
                file_path: "crates/daemon/src/lib.rs".to_string(),
                line_number: Some(1),
                name: Some("daemon_lib".to_string()),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    // Code refs: add, replace, remove
    let code_ref = CodeRef {
        path: "crates/daemon/src/local_server/protocol.rs".to_string(),
        line_start: Some(1),
        line_end: Some(10),
        name: Some("protocol".to_string()),
        description: None,
    };
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::AddCodeRef {
                task_id: ticket_id.clone(),
                reference: code_ref.clone(),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::ReplaceCodeRefs {
                task_id: ticket_id.clone(),
                refs: vec![code_ref],
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::RemoveCodeRefs {
                task_id: ticket_id.clone(),
                indices: Some(vec![0]),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    // Workflows & transitions
    let wf_a = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateWorkflow {
            request: CreateWorkflowRequest {
                name: "Workflow A".to_string(),
                description: Some("First workflow".to_string()),
                order: 1,
                is_default: true,
                kanban_column: Some("doing".to_string()),
                factory_name: Some("default".to_string()),
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Workflow(wf) => wf.id.expect("workflow A id"),
            other => panic!("expected Workflow, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    };
    let wf_b = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateWorkflow {
            request: CreateWorkflowRequest {
                name: "Workflow B".to_string(),
                description: None,
                order: 2,
                is_default: false,
                kanban_column: None,
                factory_name: None,
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Workflow(wf) => wf.id.expect("workflow B id"),
            other => panic!("expected Workflow, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    };

    // UpdateWorkflow with clear flags & metadata fields
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::UpdateWorkflow {
            workflow_id: wf_a.to_string(),
            request: UpdateWorkflowRequest {
                name: Some("Workflow A+".to_string()),
                clear_kanban_column: true,
                clear_factory_name: true,
                order: Some(3),
                ..Default::default()
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Workflow(wf) => assert_eq!(wf.name, "Workflow A+"),
            other => panic!("expected Workflow, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // ListWorkflows returns full Vec<Workflow>
    match post_rpc(&http, &server, &LocalServerRequest::ListWorkflows).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Workflows(wfs) => assert!(wfs.len() >= 2),
            other => panic!("expected Workflows, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // CreateStep
    let created_step_id = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateStep {
            options: CreateStepRequest {
                workflow_id: wf_a,
                name: "Implement".to_string(),
                goal: Some("Write code".to_string()),
                order: 0,
                transitions_to: vec![],
                transition_sessions: BTreeMap::new(),
                step_type: StepType::LlmInference,
                harness: Some(StepHarness::Claude),
                config: None,
                persistence_options: None,
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::CreatedStep(step) => {
                assert_eq!(step.name, "Implement");
                step.id.expect("created step id")
            }
            other => panic!("expected CreatedStep, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    };

    // UpdateStep with full fields (order, harness, transitions_to, clear_persistence_options)
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::UpdateStep {
            step_id: created_step_id.to_string(),
            request: UpdateStepRequest {
                name: Some("Implement v2".to_string()),
                goal: Some("Updated goal".to_string()),
                harness: Some(StepHarness::Codex),
                order: Some(1),
                transitions_to: Some(vec![]),
                clear_persistence_options: true,
                ..Default::default()
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Step(Some(step)) => {
                assert_eq!(step.name, "Implement v2");
                assert_eq!(step.harness, Some(StepHarness::Codex));
            }
            other => panic!("expected Step(Some), got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // CreateWorkflowTransition, ListWorkflowTransitions (optional workflow_id + names) & DeleteWorkflowTransition
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::CreateWorkflowTransition {
                from_workflow_id: wf_a.to_string(),
                to_workflow_id: wf_b.to_string(),
                label: Some("promote".to_string()),
                target_step_id: None,
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ListWorkflowTransitions { workflow_id: None },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::WorkflowTransitions(_)));
        }
        other => panic!("expected Ok, got {other:?}"),
    }
    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::DeleteWorkflowTransition {
                from_workflow_id: wf_a.to_string(),
                to_workflow_id: wf_b.to_string(),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    // CreateArtifact with metadata + filename validation
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateArtifact {
            filename: "   ".to_string(),
            body: "empty name".to_string(),
            attachment: ArtifactAttachmentDto::Project,
            metadata: Some(ArtifactLinkMetadata::new("doc", "md", "user", "raw")),
            logical_name: None,
        },
    )
    .await
    {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "bad_request"),
        other => panic!("expected bad_request for blank filename, got {other:?}"),
    }
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CreateArtifact {
            filename: "notes.md".to_string(),
            body: "# Notes".to_string(),
            attachment: ArtifactAttachmentDto::Project,
            metadata: Some(ArtifactLinkMetadata::new("doc", "md", "user", "raw")),
            logical_name: Some("notes".to_string()),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Artifact(art) => assert_eq!(art.filename, "notes.md"),
            other => panic!("expected Artifact, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // ListNotifications (NotificationPage) & MarkNotificationsRead (Vec<Notification>)
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ListNotifications {
            after_inserted_at: None,
            after_id: None,
            limit: Some(10),
            unread_only: false,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::NotificationPage(page) => {
                assert!(page.notifications.is_empty());
                assert!(!page.has_more);
            }
            other => panic!("expected NotificationPage, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::MarkNotificationsRead { ids: vec![] },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Notifications(list) => assert!(list.is_empty()),
            other => panic!("expected Notifications, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    let _ = NotificationSeverity::Info;

    // GetWorkflowWithTasks & GetWorkflowWithTaskDetails
    for req in [
        LocalServerRequest::GetWorkflowWithTasks {
            workflow_id: wf_a.to_string(),
        },
        LocalServerRequest::GetWorkflowWithTaskDetails {
            workflow_id: wf_a.to_string(),
        },
    ] {
        match post_rpc(&http, &server, &req).await {
            LocalServerResponse::Ok { data } => {
                assert!(matches!(*data, LocalServerResult::WorkflowWithTasks(_)));
            }
            other => panic!("expected WorkflowWithTasks, got {other:?}"),
        }
    }

    // SaveStatechartArtifact & SaveFlowArtifact (using a real UUID project_id)
    let mock = MockServer::start().await;
    let project_uuid = "11111111-1111-4111-8111-111111111111";
    let ticket_uuid = "22222222-2222-4222-8222-222222222222";
    let artifact_uuid = "33333333-3333-4333-8333-333333333333";

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("GetTask"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "task": {
                    "id": ticket_uuid,
                    "title": "Parity ticket",
                    "level": "ticket",
                    "project_id": project_uuid,
                    "tags": [],
                    "sections": [],
                    "code_refs": [],
                    "dependencies": [],
                    "archived": false
                }
            }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("createArtifact"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "createArtifact": {
                    "id": artifact_uuid,
                    "project_id": project_uuid,
                    "filename": "diagram.statechart.json",
                    "body": "{}",
                    "created_at": "2026-12-26T10:00:00Z",
                    "updated_at": "2026-12-26T10:00:00Z"
                }
            }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("ArtifactPresentations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "project": {
                    "artifacts": [{
                        "id": artifact_uuid,
                        "filename": "diagram.statechart.json",
                        "body": "{}",
                        "created_at": "2026-12-26T10:00:00Z",
                        "updated_at": "2026-12-26T10:00:00Z"
                    }]
                },
                "tasks": []
            }
        })))
        .mount(&mock)
        .await;

    let art_client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        mock.uri(),
        "secret-token".to_string(),
        project_uuid.to_string(),
    )));
    let (art_server, _art_state) =
        spawn_with_client(data_dir.path(), workspace.path(), Some(art_client)).await;

    match post_rpc(
        &http,
        &art_server,
        &LocalServerRequest::SaveStatechartArtifact {
            body: r#"{"id":"m","initial":"idle","states":{"idle":{}}}"#.to_string(),
            ticket_id: ticket_uuid.to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Artifact(art) => {
                assert_eq!(art.filename, "diagram.statechart.json");
            }
            other => panic!("expected Artifact, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    match post_rpc(
        &http,
        &art_server,
        &LocalServerRequest::SaveFlowArtifact {
            body: "title: sample\n".to_string(),
            ticket_id: ticket_uuid.to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::Artifact(_)));
        }
        other => panic!("expected Ok, got {other:?}"),
    }

    // Artifact presentations (list & find)
    match post_rpc(
        &http,
        &art_server,
        &LocalServerRequest::ListArtifactPresentations,
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::Artifacts(arts) => assert_eq!(arts.len(), 1),
            other => panic!("expected Artifacts, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    match post_rpc(
        &http,
        &art_server,
        &LocalServerRequest::FindArtifactPresentation {
            artifact_id: artifact_uuid.to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(
                *data,
                LocalServerResult::OptionalArtifact(Some(_))
            ));
        }
        other => panic!("expected OptionalArtifact(Some), got {other:?}"),
    }

    let _ = ticket_id;
    art_server.shutdown().await;
    server.shutdown().await;
}

#[tokio::test]
async fn daemon_fleet_rpcs_enforce_connection_identity_and_round_trip() {
    let mock = MockServer::start().await;
    let daemon_json = serde_json::json!({
        "id": "44444444-4444-4444-8444-444444444444",
        "status": "active",
        "name": "worker-1",
        "display_name": "worker-1",
        "max_concurrency": 4,
        "enrolled_at": "2026-12-26T10:00:00Z",
        "removed_at": null,
        "inserted_at": "2026-12-26T09:00:00Z",
        "updated_at": "2026-12-26T10:00:00Z",
        "daemon_version": "0.1.0",
        "os": "macos",
        "architecture": "arm64",
        "host": "local",
        "started_at": "2026-12-26T10:00:00Z",
        "last_seen_at": "2026-12-26T10:05:00Z",
        "report_version": 1,
        "capabilities": null,
        "connection_status": "connected",
        "health": "healthy",
        "health_reason": null
    });

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("query ListDaemonFleet"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "daemons": [daemon_json] }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("query GetDaemon("))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "daemon": daemon_json }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("renameDaemon"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "renameDaemon": daemon_json }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("revokeDaemon"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "revokeDaemon": daemon_json }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("daemonEnrollmentMetadata"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "daemonEnrollmentMetadata": {
                    "daemon_id": "44444444-4444-4444-8444-444444444444",
                    "status": "active",
                    "enrolled_at": "2026-12-26T10:00:00Z",
                    "credentials": []
                }
            }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("createDaemon"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "createDaemon": {
                    "daemon": daemon_json,
                    "enrollment_token": "tok-once",
                    "expires_at": "2026-12-27T10:00:00Z"
                }
            }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("setDaemonMaxConcurrency"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "setDaemonMaxConcurrency": daemon_json }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("clearDaemonMaxConcurrency"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "clearDaemonMaxConcurrency": daemon_json }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("unregisterDaemon"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "unregisterDaemon": daemon_json }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("rotateDaemonCredentials"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "rotateDaemonCredentials": {
                    "daemon": daemon_json,
                    "enrollment_token": "tok-rotated",
                    "expires_at": "2026-12-27T10:00:00Z"
                }
            }
        })))
        .mount(&mock)
        .await;

    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        mock.uri(),
        "secret-token".to_string(),
        "proj-1".to_string(),
    )));
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;
    let http = reqwest::Client::new();

    let connection_id = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetSacrumConnectionIdentity,
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::OptionalString(Some(id)) => id,
            other => panic!("expected OptionalString(Some), got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    };

    // Wrong connection_id must fail with stale_connection
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ListDaemonFleet {
            connection_id: "stale-conn".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "stale_connection"),
        other => panic!("expected stale_connection error, got {other:?}"),
    }

    // Valid connection_id succeeds across fleet RPCs
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ListDaemonFleet {
            connection_id: connection_id.clone(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::DaemonFleet(snapshot) => {
                assert_eq!(snapshot.connection_id, connection_id);
                assert_eq!(snapshot.daemons.len(), 1);
            }
            other => panic!("expected DaemonFleet, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetDaemonEnrollmentMetadata {
            connection_id: connection_id.clone(),
            daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { .. } => {}
        other => panic!("expected Ok for GetDaemonEnrollmentMetadata, got {other:?}"),
    }

    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::CreateDaemon {
                connection_id: connection_id.clone(),
                name: Some("worker-1".to_string()),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::SetDaemonMaxConcurrency {
                connection_id: connection_id.clone(),
                daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
                max_concurrency: 4,
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::ClearDaemonMaxConcurrency {
                connection_id: connection_id.clone(),
                daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::UnregisterDaemon {
                connection_id: connection_id.clone(),
                daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    // GetDaemon, RenameDaemon (set + clear), and RevokeDaemon enforce connection_id & return full Daemon
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetDaemon {
            connection_id: "stale-conn".to_string(),
            daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "stale_connection"),
        other => panic!("expected stale_connection for GetDaemon, got {other:?}"),
    }
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetDaemon {
            connection_id: connection_id.clone(),
            daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::DaemonDetail(snapshot) => {
                assert_eq!(snapshot.connection_id, connection_id);
                assert!(snapshot.daemon.is_some());
            }
            other => panic!("expected DaemonDetail, got {other:?}"),
        },
        other => panic!("expected Ok for GetDaemon, got {other:?}"),
    }
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::RenameDaemon {
            connection_id: connection_id.clone(),
            daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
            name: DaemonNameUpdateDto::Set {
                value: "worker-renamed".to_string(),
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::DaemonMutation(_)));
        }
        other => panic!("expected Ok for RenameDaemon Set, got {other:?}"),
    }
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::RenameDaemon {
            connection_id: connection_id.clone(),
            daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
            name: DaemonNameUpdateDto::Clear,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::DaemonMutation(_)));
        }
        other => panic!("expected Ok for RenameDaemon Clear, got {other:?}"),
    }
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::RevokeDaemon {
            connection_id: connection_id.clone(),
            daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::DaemonMutation(_)));
        }
        other => panic!("expected Ok for RevokeDaemon, got {other:?}"),
    }

    // Invalid daemon ID preserves structured invalid_input error code
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetDaemonEnrollmentMetadata {
            connection_id: connection_id.clone(),
            daemon_id: "not-a-uuid".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "invalid_input"),
        other => panic!("expected invalid_input error code, got {other:?}"),
    }

    // Invalid max_concurrency preserves structured invalid_input error code
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::SetDaemonMaxConcurrency {
            connection_id: connection_id.clone(),
            daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
            max_concurrency: 0,
        },
    )
    .await
    {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "invalid_input"),
        other => panic!("expected invalid_input for max_concurrency=0, got {other:?}"),
    }

    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::RotateDaemonCredentials {
                connection_id,
                daemon_id: "44444444-4444-4444-8444-444444444444".to_string(),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    server.shutdown().await;
}

#[tokio::test]
async fn pipeline_numbering_and_execution_rpcs_round_trip() {
    let mock = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("pipeline_summary"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "pipeline_summary": [] }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "projects": [{
                    "id": "proj-1",
                    "name": "Alpha",
                    "slug": "alpha",
                    "description": null,
                    "keyPrefix": "ALP",
                    "keyPrefixLocked": true
                }]
            }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("tasks"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "tasks": [{"id": "t1"}, {"id": "t2"}, {"id": "t3"}]
            }
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("updateProject"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "updateProject": {
                    "id": "proj-1",
                    "name": "Alpha",
                    "slug": "alpha",
                    "description": null,
                    "keyPrefix": "ALP",
                    "keyPrefixLocked": true
                }
            }
        })))
        .mount(&mock)
        .await;

    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        mock.uri(),
        "secret-token".to_string(),
        "proj-1".to_string(),
    )));
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;
    let http = reqwest::Client::new();

    match post_rpc(&http, &server, &LocalServerRequest::GetPipelineSummary).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::PipelineSummary(summary) => assert!(summary.workflows.is_empty()),
            other => panic!("expected PipelineSummary, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetProjectNumbering {
            project_id: "proj-1".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::ProjectNumbering(n) => {
                assert_eq!(n.key_prefix.as_deref(), Some("ALP"));
                assert!(n.key_prefix_locked);
                assert_eq!(n.ticket_count, 3);
            }
            other => panic!("expected ProjectNumbering, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    assert!(matches!(
        post_rpc(
            &http,
            &server,
            &LocalServerRequest::SetProjectKeyPrefix {
                project_id: "proj-1".to_string(),
                key_prefix: Some("ALP".to_string()),
            },
        )
        .await,
        LocalServerResponse::Ok { .. }
    ));

    server.shutdown().await;
}

#[tokio::test]
async fn project_locations_are_listed_and_changed_on_the_expected_connection_only() {
    const PROJECT: &str = "11111111-1111-4111-8111-111111111111";
    const LOCATION: &str = "22222222-2222-4222-8222-222222222222";

    let sacrum = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("query ListProjectLocations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": {
            "daemons": [{
                "id": "44444444-4444-4444-8444-444444444444", "display_name": "studio",
                "status": "active", "location_id": LOCATION,
                "connection_status": "online", "last_seen_at": "2026-12-31T10:00:00Z",
            }],
            "projects": [{
                "id": PROJECT, "name": "Alpha", "slug": "alpha",
                "locations": [{
                    "location_id": LOCATION, "enabled": true, "ready": false,
                    "revision": null, "reported_at": "2026-12-31T10:00:00Z",
                }],
                "require_locations": true, "require_capabilities": false,
                "availability": [{
                    "location_id": LOCATION, "discovery": "PRESENT", "policy": "ALLOWED",
                    "readiness": "NOT_READY", "available": false, "discovered_at": "2026-12-31T09:59:00Z",
                }],
            }],
        }})))
        .mount(&sacrum)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("mutation SetProjectLocation"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "errors": [{ "message": "Project or location unavailable" }]
        })))
        .expect(1)
        .mount(&sacrum)
        .await;

    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        sacrum.uri(),
        "secret-token".to_string(),
        PROJECT.to_string(),
    )));
    let current = client.connection_identity().to_string();
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;
    let http = reqwest::Client::new();

    let list = |connection_id: &str| LocalServerRequest::ListProjectLocations {
        connection_id: connection_id.to_string(),
    };
    let disable = |connection_id: &str| LocalServerRequest::SetProjectLocation {
        connection_id: connection_id.to_string(),
        project_id: PROJECT.parse().unwrap(),
        location_id: LOCATION.parse().unwrap(),
        enabled: false,
    };

    let listed = post_rpc(&http, &server, &list(&current)).await;
    let LocalServerResponse::Ok { data } = listed else {
        panic!("expected Ok, got {listed:?}");
    };
    assert_eq!(
        serde_json::to_value(&data).unwrap()["value"]["project_locations"],
        json!({
            "locations": [{
                "id": LOCATION, "daemon_id": "44444444-4444-4444-8444-444444444444",
                "name": "studio", "online": true, "last_reported_at": "2026-12-31T10:00:00Z",
            }],
            "projects": [{
                "id": PROJECT, "name": "Alpha", "slug": "alpha",
                "locations": [{ "location_id": LOCATION, "state": "failed", "reported": null }],
                "requires_approval": true,
                "checkouts": [{
                    "location_id": LOCATION, "standing": "checkout_unusable", "policy": "allowed",
                    "discovered_at": "2026-12-31T09:59:00Z",
                    "reported_at": "2026-12-31T10:00:00Z",
                }],
            }],
        })
    );

    for (request, code) in [
        (list("another"), "stale_connection"),
        (disable("another"), "stale_connection"),
        (disable(&current), "unknown_refusal"),
    ] {
        match post_rpc(&http, &server, &request).await {
            LocalServerResponse::Error { error } => assert_eq!(error.code, code),
            other => panic!("expected {code}, got {other:?}"),
        }
    }
    server.shutdown().await;
}

#[tokio::test]
async fn tasks_are_placed_on_the_expected_connection_only() {
    const PROJECT: &str = "11111111-1111-4111-8111-111111111111";
    const LOCATION: &str = "22222222-2222-4222-8222-222222222222";
    const DAEMON: &str = "44444444-4444-4444-8444-444444444444";
    const TASK: &str = "55555555-5555-4555-8555-555555555555";
    const RUN: &str = "66666666-6666-4666-8666-666666666666";
    const BLOCKER: &str = "77777777-7777-4777-8777-777777777777";

    let sacrum = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("query TaskPlacements"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": {
            "daemons": [{
                "id": DAEMON, "display_name": "studio", "status": "active",
                "location_id": LOCATION, "connection_status": "offline", "last_seen_at": null,
                "os": null, "health": "offline", "capabilities": null,
            }],
            "task0": {
                "id": TASK, "key": "VTB-1", "title": "Build", "pinned_location_id": LOCATION,
                "placement_requirements": ["tool:xcode"],
                "workspace": { "daemon_id": DAEMON, "worktree_path": "/work/one" },
                "blockers": [{ "id": BLOCKER, "key": "VTB-2", "title": "Design" }],
                "run_controls": { "active_run": {
                    "id": RUN, "task_id": TASK, "project_id": PROJECT, "status": "queued",
                    "admission_diagnosis": {
                        "code": "dependency_unsatisfied", "category": "dependency",
                        "blocker_task_ids": [BLOCKER], "next_action": "Complete the blocking tasks",
                        "automatic_retry": true, "recorded_at": "2026-12-31T10:00:00Z",
                    },
                } },
                "current_step": null,
                "project": {
                    "require_locations": false, "require_capabilities": true,
                    "availability": [{
                        "location_id": LOCATION, "discovery": "PRESENT", "policy": "DENIED",
                        "readiness": "UNKNOWN", "available": false, "discovered_at": "2026-12-31T09:59:00Z",
                    }],
                },
            },
            "decisions0": [{ "daemon_id": DAEMON, "reason": "daemon_unavailable", "unmet": [] }],
        }})))
        .mount(&sacrum)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("mutation PlaceTask"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "errors": [{ "message": "workspace_locked" }]
        })))
        .expect(1)
        .mount(&sacrum)
        .await;

    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        sacrum.uri(),
        "secret-token".to_string(),
        PROJECT.to_string(),
    )));
    let current = client.connection_identity().to_string();
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;
    let http = reqwest::Client::new();

    let requests = |connection_id: &str| {
        let list = json!({
            "op": "list_task_placements",
            "params": { "connection_id": connection_id, "task_ids": [TASK] },
        });
        let place = json!({
            "op": "place_tasks",
            "params": {
                "connection_id": connection_id, "task_ids": [TASK],
                "change": {
                    "requested": { "kind": "automatic" }, "requirements": null,
                    "release_workspace": false,
                },
            },
        });
        [list, place].map(|wire| serde_json::from_value::<LocalServerRequest>(wire).unwrap())
    };

    let mut answers = Vec::new();
    for request in requests(&current) {
        let answer = post_rpc(&http, &server, &request).await;
        let LocalServerResponse::Ok { data } = answer else {
            panic!("expected Ok, got {answer:?}");
        };
        answers.push(serde_json::to_value(&data).unwrap()["value"].clone());
    }
    assert_eq!(
        answers,
        [
            json!({
                "connection_id": current,
                "placements": [{
                    "task_id": TASK, "key": "VTB-1", "title": "Build",
                    "requested": { "kind": "pinned", "location_id": LOCATION },
                    "resolved": {
                        "daemon_id": DAEMON, "location_id": LOCATION, "name": "studio",
                    },
                    "worktree_path": "/work/one",
                    "requirements": ["tool:xcode"], "requirements_enforced": true,
                    "has_active_run": true,
                    "active_run": {
                        "id": RUN, "status": "queued", "runs_at": null,
                        "wait": { "kind": "blocked", "blocker": {
                            "code": "dependency_unsatisfied", "category": "dependency",
                            "expected": null,
                            "tasks": [{ "id": BLOCKER, "key": "VTB-2", "title": "Design" }],
                            "next_action": "Complete the blocking tasks",
                            "automatic_retry": true, "since": "2026-12-31T10:00:00Z",
                        } },
                    },
                    "candidates": [{
                        "location_id": LOCATION, "name": "studio", "considered": true,
                        "last_reported_at": null,
                        "obstacles": [{ "kind": "offline" }, { "kind": "project_disabled" }],
                    }],
                }],
            }),
            json!({
                "connection_id": current,
                "results": [{
                    "task_id": TASK,
                    "outcome": { "kind": "refused", "reason": { "kind": "active_run" } },
                }],
            }),
        ]
    );

    for request in requests("another") {
        match post_rpc(&http, &server, &request).await {
            LocalServerResponse::Error { error } => assert_eq!(error.code, "stale_connection"),
            other => panic!("expected stale_connection, got {other:?}"),
        }
    }
    server.shutdown().await;
}

#[tokio::test]
async fn placement_policies_are_managed_on_the_expected_connection_only() {
    const PROJECT: &str = "11111111-1111-4111-8111-111111111111";
    const REPOSITORY: &str = "22222222-2222-4222-8222-222222222222";
    const DAEMON: &str = "44444444-4444-4444-8444-444444444444";
    const TASK: &str = "55555555-5555-4555-8555-555555555555";

    let stored = json!({
        "version": 1, "repository_ids": [REPOSITORY],
        "requirements": [{ "any_of": [
            { "kind": "SERVICE", "name": "podman", "minimum_version": "5", "below_version": null },
        ] }],
        "resources": [{ "name": "memory_mib", "amount": 8192 }],
    });
    let policy = json!({
        "repository_ids": [REPOSITORY],
        "requirements": [{ "any_of": [
            { "kind": "service", "name": "podman", "minimum_version": "5", "below_version": null },
        ] }],
        "resources": [{ "name": "memory_mib", "amount": 8192 }],
    });
    let sacrum = MockServer::start().await;
    for (operation, data) in [
        (
            "query ProjectPlacement",
            json!({ "project": {
                "id": PROJECT, "repositories": [], "placement_policy": stored,
                "require_locations": false, "require_capabilities": true,
            } }),
        ),
        (
            "mutation SetProjectPlacementPolicy",
            json!({ "set_project_placement_policy": { "placement_policy": null } }),
        ),
        (
            "query TaskPlacementPolicy",
            json!({ "task": {
                "placement_additions": null, "effective_placement_policy": stored,
            } }),
        ),
        (
            "mutation DeleteProjectRepository",
            json!({ "delete_project_repository": { "id": REPOSITORY } }),
        ),
        (
            "query CapabilityEvidence",
            json!({ "daemons": [
                { "id": DAEMON, "location_id": null, "capability_evidence": null },
            ] }),
        ),
    ] {
        Mock::given(method("POST"))
            .and(body_string_contains(operation))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": data })))
            .expect(1)
            .mount(&sacrum)
            .await;
    }
    Mock::given(method("POST"))
        .and(body_string_contains("mutation SetTaskPlacementAdditions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "errors": [{
            "message": "Cannot query field \"set_task_placement_additions\" on type \"RootMutationType\"."
        }] })))
        .expect(1)
        .mount(&sacrum)
        .await;

    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        sacrum.uri(),
        "secret-token".to_string(),
        PROJECT.to_string(),
    )));
    let current = client.connection_identity().to_string();
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;
    let http = reqwest::Client::new();

    let request = |connection_id: &str, op: &str, mut params: serde_json::Value| {
        params["connection_id"] = json!(connection_id);
        serde_json::from_value::<LocalServerRequest>(json!({ "op": op, "params": params }))
    };
    let answered = [
        (
            "get_project_placement",
            json!({ "project_id": PROJECT }),
            json!({ "placement": {
                "project_id": PROJECT, "repositories": [], "policy": policy,
                "enforcement": { "locations": false, "capabilities": true },
            } }),
        ),
        (
            "set_project_placement_policy",
            json!({ "project_id": PROJECT, "policy": null }),
            json!({ "policy": null }),
        ),
        (
            "get_task_placement_policy",
            json!({ "task_id": TASK }),
            json!({ "policy": { "additions": null, "effective": policy } }),
        ),
        (
            "change_project_repository",
            json!({ "change": { "kind": "remove", "id": REPOSITORY } }),
            json!({ "repository": null }),
        ),
        (
            "list_capability_evidence",
            json!({}),
            json!({ "daemons": [
                { "daemon_id": DAEMON, "location_id": null, "evidence": null },
            ] }),
        ),
    ];
    for (op, params, mut expected) in answered {
        let answer = post_rpc(
            &http,
            &server,
            &request(&current, op, params.clone()).unwrap(),
        )
        .await;
        let LocalServerResponse::Ok { data } = answer else {
            panic!("expected Ok for {op}, got {answer:?}");
        };
        expected["connection_id"] = json!(current);
        assert_eq!(serde_json::to_value(&data).unwrap()["value"], expected);

        let stale = request("another", op, params).unwrap();
        match post_rpc(&http, &server, &stale).await {
            LocalServerResponse::Error { error } => assert_eq!(error.code, "stale_connection"),
            other => panic!("expected stale_connection for {op}, got {other:?}"),
        }
    }

    let additions = json!({ "task_id": TASK, "additions": policy });
    let save = request(&current, "set_task_placement_additions", additions).unwrap();
    match post_rpc(&http, &server, &save).await {
        LocalServerResponse::Error { error } => {
            assert_eq!(error.code, "placement_policy_unsupported");
        }
        other => panic!("expected placement_policy_unsupported, got {other:?}"),
    }

    for (op, params) in [
        (
            "set_project_placement_policy",
            json!({ "project_id": PROJECT }),
        ),
        ("set_task_placement_additions", json!({ "task_id": TASK })),
    ] {
        assert!(
            request(&current, op, params).is_err(),
            "{op} clears a policy only when asked to"
        );
    }
    server.shutdown().await;
}

#[tokio::test]
async fn requirements_are_previewed_and_saved_on_the_expected_connection_only() {
    const PROJECT: &str = "11111111-1111-4111-8111-111111111111";
    const DAEMON: &str = "44444444-4444-4444-8444-444444444444";

    let sacrum = MockServer::start().await;
    for (operation, data) in [
        (
            "query PreviewRequirements",
            json!({
                "daemons": [{
                    "id": DAEMON, "display_name": "studio", "status": "active",
                    "location_id": null, "connection_status": "offline", "last_seen_at": null,
                    "os": null, "health": null, "capabilities": null,
                    "capability_evidence": null,
                }],
                "availability": {
                    "require_locations": false, "require_capabilities": false,
                    "availability": [],
                },
                "requirements": {
                    "id": PROJECT, "repositories": [], "placement_policy": null,
                    "require_locations": false, "require_capabilities": false,
                },
            }),
        ),
        (
            "query ProjectPlacement",
            json!({ "project": {
                "id": PROJECT, "repositories": [], "placement_policy": null,
                "require_locations": false, "require_capabilities": false,
            } }),
        ),
        (
            "mutation SetProjectEnforcement",
            json!({ "update_project": {
                "require_locations": true, "require_capabilities": false,
            } }),
        ),
    ] {
        Mock::given(method("POST"))
            .and(body_string_contains(operation))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": data })))
            .expect(1)
            .mount(&sacrum)
            .await;
    }

    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        sacrum.uri(),
        "secret-token".to_string(),
        PROJECT.to_string(),
    )));
    let current = client.connection_identity().to_string();
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;
    let http = reqwest::Client::new();

    let draft = json!({
        "kind": "project", "project_id": PROJECT,
        "enforcement": { "locations": true, "capabilities": false },
        "policy": { "repository_ids": [], "requirements": [], "resources": [] },
    });
    let request = |connection_id: &str, op: &str, draft: &serde_json::Value| {
        let params = json!({ "connection_id": connection_id, "draft": draft });
        serde_json::from_value::<LocalServerRequest>(json!({ "op": op, "params": params }))
    };
    let answered = [
        (
            "preview_requirements",
            json!({ "preview": {
                "enforcement_before": { "locations": false, "capabilities": false },
                "enforcement": { "locations": true, "capabilities": false },
                "added": [], "removed": [], "inherited": [],
                "machines": [{
                    "daemon_id": DAEMON, "name": "studio", "last_reported_at": null,
                    "eligible": false, "considered": false,
                    "obstacles": [{ "kind": "offline" }, { "kind": "checkout_missing" }],
                    "unmet": [], "unreported": [],
                }],
                "warnings": [{ "kind": "no_eligible_machine" }],
            } }),
        ),
        (
            "save_requirements",
            json!({ "saved": { "enforcement_error": null } }),
        ),
    ];
    for (op, mut expected) in answered {
        let stale = request("another", op, &draft).unwrap();
        match post_rpc(&http, &server, &stale).await {
            LocalServerResponse::Error { error } => assert_eq!(error.code, "stale_connection"),
            other => panic!("expected stale_connection for {op}, got {other:?}"),
        }

        let answer = post_rpc(&http, &server, &request(&current, op, &draft).unwrap()).await;
        let LocalServerResponse::Ok { data } = answer else {
            panic!("expected Ok for {op}, got {answer:?}");
        };
        expected["connection_id"] = json!(current);
        assert_eq!(serde_json::to_value(&data).unwrap()["value"], expected);

        let mut incomplete = draft.clone();
        incomplete.as_object_mut().unwrap().remove("policy");
        assert!(
            request(&current, op, &incomplete).is_err(),
            "{op} never takes a missing policy for an empty one"
        );
    }
    server.shutdown().await;
}

#[tokio::test]
async fn run_artifacts_are_read_from_sacrum() {
    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let mock = MockServer::start().await;
    let artifact = vertebrae_core::ArtifactId::fixture("report");
    for (query, data) in [
        (
            "RunArtifactLinks",
            serde_json::json!({"task_run": {"project_id": artifact, "artifact_links": [
                {
                    "artifact_id": artifact, "logical_name": null,
                    "subject_type": "task_run", "subject_id": artifact
                }
            ]}}),
        ),
        (
            "RunArtifactFiles",
            serde_json::json!({"a0": {"filename": "report.md"}}),
        ),
        (
            "GetArtifact",
            serde_json::json!({"artifact": {
                "id": artifact, "filename": "report.md", "body": "# Report",
                "inserted_at": "2026-11-15T06:00:00Z", "updated_at": "2026-11-15T06:00:00Z"
            }}),
        ),
    ] {
        Mock::given(method("POST"))
            .and(body_string_contains(query))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": data })),
            )
            .mount(&mock)
            .await;
    }

    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        mock.uri(),
        "secret-token".to_string(),
        "proj-1".to_string(),
    )));
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;

    let request = LocalServerRequest::GetRunArtifacts {
        run_id: vertebrae_core::TaskRunId::fixture("run").to_string(),
    };
    let response = post_rpc(&reqwest::Client::new(), &server, &request).await;

    let LocalServerResponse::Ok { data } = response else {
        panic!("expected Ok, got {response:?}");
    };
    let LocalServerResult::RunArtifacts(artifacts) = *data else {
        panic!("expected RunArtifacts, got {data:?}");
    };
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0].artifact_id, artifact);
    assert_eq!(artifacts[0].filename, "report.md");

    let request = LocalServerRequest::GetRunArtifact {
        run_id: vertebrae_core::TaskRunId::fixture("run").to_string(),
        artifact_id: artifact.to_string(),
    };
    let response = post_rpc(&reqwest::Client::new(), &server, &request).await;

    let LocalServerResponse::Ok { data } = response else {
        panic!("expected Ok, got {response:?}");
    };
    let LocalServerResult::OptionalArtifact(Some(opened)) = *data else {
        panic!("expected OptionalArtifact, got {data:?}");
    };
    assert_eq!(opened.body, "# Report");

    server.shutdown().await;
}

#[tokio::test]
async fn run_history_rpcs_read_another_project_of_the_account() {
    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let mock = MockServer::start().await;
    let id = |name: &str| vertebrae_core::TaskRunId::fixture(name).to_string();
    let at = "2027-01-01T06:00:00Z";

    let run = json!({
        "id": id("run"), "task_id": id("task"), "project_id": id("other-project"),
        "status": "stopped", "inserted_at": at, "updated_at": at,
    });
    let execution = json!({
        "id": id("execution"), "task_id": id("task"), "task_run_id": id("run"),
        "workflow_id": null, "step_id": null, "step_name": "finish", "step_type": "finish",
        "status": "completed", "attempt": 1, "retry_of_execution_id": null,
        "inserted_at": at, "updated_at": at,
    });
    let missing: Vec<_> = [
        "RENDERED_CONFIG",
        "SESSION",
        "NATIVE_SESSION_ID",
        "ROUTING",
        "SOURCE_REVISION",
        "ARTIFACTS",
    ]
    .map(|field| json!({ "field": field, "reason": "NOT_APPLICABLE" }))
    .into();
    for (query, data) in [
        (
            id("other-project"),
            json!({ "task_run_timeline": {
                "entries": [run], "has_more": true, "next_cursor": "older",
            }}),
        ),
        (
            "task_run_executions".into(),
            json!({ "task_run_executions": {
                "task_run": run, "entries": [execution], "has_more": false, "next_cursor": null,
            }}),
        ),
        (
            "step_execution_evidence".into(),
            json!({ "step_execution_evidence": {
                "step_execution": execution, "redacted": false, "unavailable": missing,
            }}),
        ),
        (
            "artifact_revision".into(),
            json!({ "artifact_revision": {
                "artifact_id": id("artifact"), "revision": 1, "filename": "report.md",
                "body": "# First", "written_at": at, "producing_execution_id": id("execution"),
            }}),
        ),
    ] {
        Mock::given(method("POST"))
            .and(body_string_contains(query))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": data })))
            .mount(&mock)
            .await;
    }

    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        mock.uri(),
        "secret-token".to_string(),
        "selected-project".to_string(),
    )));
    let (server, _state) = spawn_with_client(data_dir.path(), workspace.path(), Some(client)).await;
    let http = reqwest::Client::new();

    let tree = LocalServerRequest::GetRunTreePage {
        project_id: id("other-project"),
        root_run_id: id("run"),
        before: None,
    };
    let LocalServerResult::RunTreePage(page) = rpc_result(&http, &server, &tree).await else {
        panic!("expected RunTreePage");
    };
    assert_eq!(page.runs[0].id.to_string(), id("run"));
    assert_eq!(page.next_cursor.as_deref(), Some("older"));

    let executions = LocalServerRequest::GetRunExecutionsPage {
        run_id: id("run"),
        before: None,
    };
    let LocalServerResult::RunExecutionsPage(page) = rpc_result(&http, &server, &executions).await
    else {
        panic!("expected RunExecutionsPage");
    };
    assert_eq!(page.executions[0].step_name, "finish");

    let evidence = LocalServerRequest::GetStepEvidence {
        run_id: id("run"),
        execution_id: id("execution"),
    };
    let LocalServerResult::StepEvidence(read) = rpc_result(&http, &server, &evidence).await else {
        panic!("expected StepEvidence");
    };
    assert_eq!(read.config, Evidence::NotApplicable);
    assert_eq!(read.prompt, Evidence::NotApplicable);

    let revision = LocalServerRequest::GetArtifactRevision {
        artifact_id: id("artifact"),
        revision: 1,
    };
    let LocalServerResult::ArtifactRevision(read) = rpc_result(&http, &server, &revision).await
    else {
        panic!("expected ArtifactRevision");
    };
    assert_eq!(read.body, "# First");

    server.shutdown().await;
}

async fn rpc_result(
    http: &reqwest::Client,
    server: &LocalServer,
    request: &LocalServerRequest,
) -> LocalServerResult {
    match post_rpc(http, server, request).await {
        LocalServerResponse::Ok { data } => *data,
        response => panic!("expected Ok, got {response:?}"),
    }
}

#[test]
fn exports_concrete_typescript_bindings_for_all_parity_types() {
    let ts = export_typescript_bindings().expect("specta TypeScript export");
    for expected in [
        "export type SharedSettingsDto",
        "export type SettingsEditDto",
        "export type TicketNumberingDto",
        "export type InitializeProjectResultDto",
        "export type ProjectNameCheckDto",
        "export type ProjectNumberingDto",
        "export type ProjectScopeDto",
        "export type WorkflowWithTasksDto",
        "export type PipelineSummaryDto",
        "export type CreateStepRequest",
        "export type DaemonFleetSnapshotDto",
        "export type DaemonDetailSnapshotDto",
        "export type DaemonNameUpdateDto",
        "export type WorkflowTransitionDetailsDto",
        "export type ArtifactAttachmentDto",
        "export type NotificationPage",
        "export type DaemonEnrollmentSnapshotDto",
        "export type DaemonMutationResultDto",
        "export type DaemonBootstrapResultDto",
        "export type ProjectLocationsSnapshotDto",
        "export type ProjectLocationMutationResultDto",
        "export type Availability",
        "export type ProjectFreshness",
        "export type TargetObservation",
        "export type TaskPlacementsSnapshotDto",
        "export type TaskPlacementResultsDto",
        "export type ProjectPlacementSnapshotDto",
        "export type ProjectPolicyMutationResultDto",
        "export type TaskPlacementPolicySnapshotDto",
        "export type RequirementsPreviewSnapshotDto",
        "export type RequirementsMutationResultDto",
        "export type ProjectRepositoryMutationResultDto",
        "export type CapabilityEvidenceSnapshotDto",
        "export type AdmissionDiagnosis",
        "export type RemoteWorkspaceSnapshotDto",
        "export type PlacementChange",
        "export type Obstacle",
        "export type GateDraft",
        "export type RunLogPage",
        "export type RunTreePage",
        "export type RunExecutionsPage",
        "export type StepEvidence",
        "export type ArtifactRevision",
        "export type RunArtifact",
        "export type TaskRunHistoryPage",
        "export type TaskSubtreeExecutionSummary",
        "export type SessionLog",
    ] {
        assert!(
            ts.contains(expected),
            "exported TypeScript missing `{expected}`"
        );
    }
    assert!(
        ts.contains(
            "export type ProjectNumberingDto = { key_prefix: string | null; key_prefix_locked: boolean; ticket_count: number }"
        ),
        "exported TypeScript ProjectNumberingDto missing key_prefix_locked: boolean"
    );
}
