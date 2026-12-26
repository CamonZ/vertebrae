//! Integration tests for `Command::resolve_ids` short-ID resolution.
//!
//! Verifies that List and Workflow::Unassign commands correctly resolve
//! 8-character hex prefixes to full UUIDs before execution.

use super::mock::{mock_services, mock_services_with_seeder};
use crate::mock::id as tid;
use vertebrae_cli::commands::Command;
use vertebrae_cli::commands::list::ListCommand;
use vertebrae_cli::commands::workflow::{WorkflowCommand, WorkflowUnassignCommand};
use vertebrae_core::{CreateTaskOptions, Step};

const TASK_FULL: &str = "abcd1234-0000-4000-8000-000000000001";
const TASK_PREFIX: &str = "abcd1234";

const WF_FULL: &str = "deadbeef-0000-4000-8000-000000000002";
const WF_PREFIX: &str = "deadbeef";

const STEP_FULL: &str = "cafef00d-0000-4000-8000-000000000003";
const STEP_PREFIX: &str = "cafef00d";

async fn seed_task(services: &vertebrae_sacrum_client::GraphqlClient, id: &str, title: &str) {
    services
        .create_task(CreateTaskOptions {
            id: Some(tid(id)),
            title: title.to_string(),
            description: None,
            level: None,
            priority: None,
            tags: vec![],
            parent_id: None,
            workflow_id: None,
            worktree: None,
            depends_on: vec![],
        })
        .await
        .unwrap();
}

async fn seed_step(services: &vertebrae_sacrum_client::GraphqlClient, id: &str, workflow_id: &str) {
    let step = Step::new("step", tid(workflow_id));
    services.create_step_with_id(tid(id), &step).await.unwrap();
}

#[tokio::test]
async fn test_resolve_ids_list_resolves_parent_workflow_step_short_ids() {
    let (services, seeder) = mock_services_with_seeder();

    seed_task(&services, TASK_FULL, "parent task").await;
    seeder.insert_workflow(WF_FULL, "wf");
    seed_step(&services, STEP_FULL, WF_FULL).await;

    let mut command = Command::List(ListCommand {
        levels: vec![],
        statuses: vec![],
        priorities: vec![],
        tags: vec![],
        workflow: Some(WF_PREFIX.to_string()),
        step: Some(STEP_PREFIX.to_string()),
        root: false,
        parent: Some(TASK_PREFIX.to_string()),
        include_archived: false,
        search: None,
        flat: false,
    });

    command
        .resolve_ids(&services)
        .await
        .expect("resolve_ids should succeed for valid short IDs");

    match command {
        Command::List(cmd) => {
            assert_eq!(cmd.parent.as_deref(), Some(TASK_FULL));
            assert_eq!(cmd.workflow.as_deref(), Some(WF_FULL));
            assert_eq!(cmd.step.as_deref(), Some(STEP_FULL));
        }
        _ => panic!("expected Command::List"),
    }
}

#[tokio::test]
async fn test_resolve_ids_list_passes_full_uuid_through_unchanged() {
    let services = mock_services();
    seed_task(&services, TASK_FULL, "parent").await;

    let mut command = Command::List(ListCommand {
        levels: vec![],
        statuses: vec![],
        priorities: vec![],
        tags: vec![],
        workflow: None,
        step: None,
        root: false,
        parent: Some(TASK_FULL.to_string()),
        include_archived: false,
        search: None,
        flat: false,
    });

    command.resolve_ids(&services).await.unwrap();

    match command {
        Command::List(cmd) => assert_eq!(cmd.parent.as_deref(), Some(TASK_FULL)),
        _ => panic!("expected Command::List"),
    }
}

#[tokio::test]
async fn test_resolve_ids_list_unknown_short_id_returns_error() {
    let services = mock_services();
    // No tasks seeded with this prefix.

    let mut command = Command::List(ListCommand {
        levels: vec![],
        statuses: vec![],
        priorities: vec![],
        tags: vec![],
        workflow: None,
        step: None,
        root: false,
        parent: Some("ffffffff".to_string()),
        include_archived: false,
        search: None,
        flat: false,
    });

    let err = command
        .resolve_ids(&services)
        .await
        .expect_err("expected error for unknown short ID");
    let msg = err.to_string();
    assert!(
        msg.contains("ffffffff") || msg.contains("not found"),
        "error should reference the prefix or 'not found', got: {msg}"
    );
}

#[tokio::test]
async fn test_resolve_ids_workflow_unassign_resolves_task_short_id() {
    let services = mock_services();
    seed_task(&services, TASK_FULL, "task").await;

    let mut command = Command::Workflow(WorkflowCommand::Unassign(WorkflowUnassignCommand {
        task_id: TASK_PREFIX.to_string(),
    }));

    command.resolve_ids(&services).await.unwrap();

    match command {
        Command::Workflow(WorkflowCommand::Unassign(c)) => {
            assert_eq!(c.task_id, TASK_FULL);
        }
        _ => panic!("expected Workflow::Unassign"),
    }
}

#[tokio::test]
async fn test_resolve_ids_show_key_case_insensitive_short_id_and_uuid_resolve_same_task() {
    let (services, seeder) = mock_services_with_seeder();
    seed_task(&services, TASK_FULL, "Readable key task").await;
    seeder.set_task_key(tid(TASK_FULL), "VTB-12");

    for raw_ref in ["VTB-12", "vtb-12", TASK_PREFIX, TASK_FULL] {
        let mut command = Command::Show(vertebrae_cli::commands::show::ShowCommand {
            id: raw_ref.to_string(),
        });
        command
            .resolve_ids(&services)
            .await
            .unwrap_or_else(|err| panic!("failed to resolve {raw_ref}: {err}"));

        let Command::Show(show) = command else {
            panic!("expected Command::Show");
        };
        assert_eq!(show.id, TASK_FULL, "canonical UUID for {raw_ref}");
        let detail = show.execute(&services).await.unwrap();
        assert_eq!(detail.id, TASK_FULL);
        assert_eq!(detail.key.as_deref(), Some("VTB-12"));
        assert_eq!(detail.number, Some(12));
    }
}

#[tokio::test]
async fn test_resolve_ids_resolves_keys_across_add_update_relations_list_run_and_artifacts() {
    use vertebrae_cli::commands::add::AddCommand;
    use vertebrae_cli::commands::archive::{ArchiveCommand, UnarchiveCommand};
    use vertebrae_cli::commands::artifact::{
        ArtifactAddCommand, ArtifactCommand, ArtifactListCommand, ArtifactLookupCommand,
        ArtifactUpdateCommand,
    };
    use vertebrae_cli::commands::depend::DependCommand;
    use vertebrae_cli::commands::path::PathCommand;
    use vertebrae_cli::commands::run_workflow::RunWorkflowCommand;
    use vertebrae_cli::commands::stop::StopCommand;
    use vertebrae_cli::commands::undepend::UndependCommand;
    use vertebrae_cli::commands::update::UpdateCommand;
    use vertebrae_cli::commands::workflow::WorkflowAssignCommand;

    const TASK_2: &str = "abcd1234-0000-4000-8000-000000000002";
    const TASK_3: &str = "abcd1234-0000-4000-8000-000000000003";
    const ARTIFACT_ID: &str = "11111111-0000-4000-8000-000000000001";

    let (services, seeder) = mock_services_with_seeder();
    seed_task(&services, TASK_FULL, "Epic").await;
    seed_task(&services, TASK_2, "Blocker 1").await;
    seed_task(&services, TASK_3, "Blocker 2").await;
    seeder.set_task_key(tid(TASK_FULL), "VTB-1");
    seeder.set_task_key(tid(TASK_2), "VTB-2");
    seeder.set_task_key(tid(TASK_3), "VTB-3");
    seeder.insert_workflow(WF_FULL, "wf");

    // add --parent and --depends-on
    let mut add = Command::Add(AddCommand {
        title: "Child".into(),
        parent: Some("vtb-1".into()),
        depends_on: vec!["VTB-2".into(), "vtb-3".into()],
        workflow: Some(WF_PREFIX.into()),
        ..Default::default()
    });
    add.resolve_ids(&services).await.unwrap();
    let Command::Add(add) = add else {
        panic!("expected Add");
    };
    assert_eq!(add.parent.as_deref(), Some(TASK_FULL));
    assert_eq!(add.depends_on, vec![TASK_2, TASK_3]);
    assert_eq!(add.workflow.as_deref(), Some(WF_FULL));

    // list --parent
    let mut list = Command::List(ListCommand {
        parent: Some("vtb-1".into()),
        ..Default::default()
    });
    list.resolve_ids(&services).await.unwrap();
    let Command::List(list) = list else {
        panic!("expected List");
    };
    assert_eq!(list.parent.as_deref(), Some(TASK_FULL));

    // update id and --parent
    let mut update = Command::Update(UpdateCommand {
        id: "vtb-2".into(),
        parent: Some("VTB-1".into()),
        ..Default::default()
    });
    update.resolve_ids(&services).await.unwrap();
    let Command::Update(update) = update else {
        panic!("expected Update");
    };
    assert_eq!(update.id, TASK_2);
    assert_eq!(update.parent.as_deref(), Some(TASK_FULL));

    // depend, undepend, path
    let mut depend = Command::Depend(DependCommand {
        id: "VTB-2".into(),
        blocker_id: "vtb-1".into(),
    });
    depend.resolve_ids(&services).await.unwrap();
    let Command::Depend(depend) = depend else {
        panic!("expected Depend");
    };
    assert_eq!(depend.id, TASK_2);
    assert_eq!(depend.blocker_id, TASK_FULL);

    let mut undepend = Command::Undepend(UndependCommand {
        id: "vtb-2".into(),
        blocker_id: "VTB-1".into(),
    });
    undepend.resolve_ids(&services).await.unwrap();
    let Command::Undepend(undepend) = undepend else {
        panic!("expected Undepend");
    };
    assert_eq!(undepend.id, TASK_2);
    assert_eq!(undepend.blocker_id, TASK_FULL);

    let mut path = Command::Path(PathCommand {
        from_id: "VTB-2".into(),
        to_id: "vtb-1".into(),
    });
    path.resolve_ids(&services).await.unwrap();
    let Command::Path(path) = path else {
        panic!("expected Path");
    };
    assert_eq!(path.from_id, TASK_2);
    assert_eq!(path.to_id, TASK_FULL);

    // start-taskrun, stop-taskrun, archive, unarchive, workflow assign
    let mut run_cmd = Command::RunWorkflow(RunWorkflowCommand {
        task_id: "vtb-1".into(),
        max_concurrency: None,
    });
    run_cmd.resolve_ids(&services).await.unwrap();
    let Command::RunWorkflow(run_cmd) = run_cmd else {
        panic!("expected RunWorkflow");
    };
    assert_eq!(run_cmd.task_id, TASK_FULL);

    let mut stop_cmd = Command::Stop(StopCommand {
        task_id: "VTB-1".into(),
    });
    stop_cmd.resolve_ids(&services).await.unwrap();
    let Command::Stop(stop_cmd) = stop_cmd else {
        panic!("expected Stop");
    };
    assert_eq!(stop_cmd.task_id, TASK_FULL);

    let mut archive = Command::Archive(ArchiveCommand { id: "vtb-1".into() });
    archive.resolve_ids(&services).await.unwrap();
    let Command::Archive(archive) = archive else {
        panic!("expected Archive");
    };
    assert_eq!(archive.id, TASK_FULL);

    let mut unarchive = Command::Unarchive(UnarchiveCommand { id: "VTB-1".into() });
    unarchive.resolve_ids(&services).await.unwrap();
    let Command::Unarchive(unarchive) = unarchive else {
        panic!("expected Unarchive");
    };
    assert_eq!(unarchive.id, TASK_FULL);

    let mut assign = Command::Workflow(WorkflowCommand::Assign(WorkflowAssignCommand {
        task_id: "vtb-1".into(),
        workflow_id: WF_PREFIX.into(),
    }));
    assign.resolve_ids(&services).await.unwrap();
    let Command::Workflow(WorkflowCommand::Assign(assign)) = assign else {
        panic!("expected Workflow::Assign");
    };
    assert_eq!(assign.task_id, TASK_FULL);
    assert_eq!(assign.workflow_id, WF_FULL);

    // artifact list --task-id and task-targeted add/lookup/update
    let mut artifact_list = Command::Artifact(ArtifactCommand::List(ArtifactListCommand {
        task_id: Some("vtb-1".into()),
    }));
    artifact_list.resolve_ids(&services).await.unwrap();
    let Command::Artifact(ArtifactCommand::List(artifact_list)) = artifact_list else {
        panic!("expected Artifact::List");
    };
    assert_eq!(artifact_list.task_id.as_deref(), Some(TASK_FULL));

    let mut artifact_add = Command::Artifact(ArtifactCommand::Add(ArtifactAddCommand {
        filename: "out.md".into(),
        body: Some("ok".into()),
        body_file: None,
        subject_type: Some("task".into()),
        subject_id: Some("vtb-1".into()),
        logical_name: Some("result".into()),
        metadata: None,
        metadata_file: None,
    }));
    artifact_add.resolve_ids(&services).await.unwrap();
    let Command::Artifact(ArtifactCommand::Add(artifact_add)) = artifact_add else {
        panic!("expected Artifact::Add");
    };
    assert_eq!(artifact_add.subject_id.as_deref(), Some(TASK_FULL));

    let mut artifact_lookup = Command::Artifact(ArtifactCommand::Lookup(ArtifactLookupCommand {
        logical_name: "result".into(),
        subject_type: "task".into(),
        subject_id: "VTB-2".into(),
    }));
    artifact_lookup.resolve_ids(&services).await.unwrap();
    let Command::Artifact(ArtifactCommand::Lookup(artifact_lookup)) = artifact_lookup else {
        panic!("expected Artifact::Lookup");
    };
    assert_eq!(artifact_lookup.subject_id, TASK_2);

    let mut artifact_update = Command::Artifact(ArtifactCommand::Update(ArtifactUpdateCommand {
        id: ARTIFACT_ID.into(),
        filename: Some("out.md".into()),
        body: None,
        body_file: None,
        subject_type: Some("task".into()),
        subject_id: Some("vtb-3".into()),
        logical_name: None,
        metadata: None,
        metadata_file: None,
    }));
    artifact_update.resolve_ids(&services).await.unwrap();
    let Command::Artifact(ArtifactCommand::Update(artifact_update)) = artifact_update else {
        panic!("expected Artifact::Update");
    };
    assert_eq!(artifact_update.subject_id.as_deref(), Some(TASK_3));

    // Non-task artifact subject rejects task keys with entity-scoped validation error.
    let mut project_lookup = Command::Artifact(ArtifactCommand::Lookup(ArtifactLookupCommand {
        logical_name: "result".into(),
        subject_type: "project".into(),
        subject_id: "VTB-1".into(),
    }));
    let err = project_lookup
        .resolve_ids(&services)
        .await
        .expect_err("non-task artifact subject must reject task key");
    assert!(
        err.to_string().contains("project subject ID") && err.to_string().contains("VTB-1"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn test_resolve_ids_distinguishes_invalid_task_key_from_task_not_found() {
    use vertebrae_core::ServiceError;

    let services = mock_services();

    // Unknown valid key -> TaskNotFound
    let mut unknown = Command::Show(vertebrae_cli::commands::show::ShowCommand {
        id: "VTB-999".into(),
    });
    let err = unknown
        .resolve_ids(&services)
        .await
        .expect_err("unknown key should fail");
    assert!(
        matches!(err, ServiceError::TaskNotFound { ref task_id } if task_id == "VTB-999"),
        "expected TaskNotFound for VTB-999, got: {err:?}"
    );

    // Malformed key -> InvalidTaskKey
    let mut malformed =
        Command::Show(vertebrae_cli::commands::show::ShowCommand { id: "VTB-0".into() });
    let err = malformed
        .resolve_ids(&services)
        .await
        .expect_err("malformed key should fail");
    assert!(
        matches!(err, ServiceError::InvalidTaskKey { ref key, .. } if key == "VTB-0"),
        "expected InvalidTaskKey for VTB-0, got: {err:?}"
    );
}

#[tokio::test]
async fn test_resolve_ids_scopes_task_key_lookup_to_active_project() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use vertebrae_core::ServiceError;
    use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock GraphQL server");
    let addr = listener.local_addr().expect("mock server addr");

    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept connection");
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).expect("read request");
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
            let parsed: serde_json::Value =
                serde_json::from_str(body).expect("valid GraphQL JSON body");
            let project_id = parsed["variables"]["projectId"].as_str().unwrap_or("");
            let key = parsed["variables"]["key"].as_str().unwrap_or("");

            let response_json = if project_id == "project-alpha" && key == "VTB-12" {
                format!(r#"{{"data":{{"taskByKey":{{"id":"{TASK_FULL}"}}}}}}"#)
            } else {
                r#"{"data":{"taskByKey":null}}"#.to_string()
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_json.len(),
                response_json
            );
            stream.write_all(reply.as_bytes()).expect("write response");
        }
    });

    let alpha_client = GraphqlClient::new(SacrumConfig::new(
        format!("http://{addr}/graphql"),
        "test-token".into(),
        "project-alpha".into(),
    ));
    let mut alpha_cmd = Command::Show(vertebrae_cli::commands::show::ShowCommand {
        id: "vtb-12".into(),
    });
    alpha_cmd
        .resolve_ids(&alpha_client)
        .await
        .expect("project-alpha should resolve vtb-12");
    let Command::Show(alpha_show) = alpha_cmd else {
        panic!("expected Show");
    };
    assert_eq!(alpha_show.id, TASK_FULL);

    let beta_client = GraphqlClient::new(SacrumConfig::new(
        format!("http://{addr}/graphql"),
        "test-token".into(),
        "project-beta".into(),
    ));
    let mut beta_cmd = Command::Show(vertebrae_cli::commands::show::ShowCommand {
        id: "VTB-12".into(),
    });
    let err = beta_cmd
        .resolve_ids(&beta_client)
        .await
        .expect_err("project-beta must not resolve project-alpha's VTB-12");
    assert!(
        matches!(err, ServiceError::TaskNotFound { ref task_id } if task_id == "VTB-12"),
        "expected TaskNotFound in project-beta, got: {err:?}"
    );

    server.join().expect("mock server thread should finish");
}
