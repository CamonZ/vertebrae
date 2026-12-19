use super::*;

async fn spawn_execute_project(
    server: &wiremock::MockServer,
    worker: Arc<ScriptWorker>,
) -> (
    ActorRef<ProjectMessage>,
    tokio::task::JoinHandle<()>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let config = test_execute_config(server, worker, dir.path().into());
    let (actor, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
    (actor, handle, dir)
}

#[tokio::test]
async fn execute_cancel_reconciles_and_project_shutdown_reports_one_failure() {
    for (shutdown, script) in [
        (false, "loop {}"),
        (true, "loop {}"),
        (true, "test::hang()"),
    ] {
        let server = execution_server().await;
        let worker = Arc::new(ScriptWorker::with_host_api(
            crate::script_worker::test_support::hanging_host_api(),
        ));
        let (project, handle, _dir) = spawn_execute_project(&server, Arc::clone(&worker)).await;
        let mut payload = execute_payload();
        payload["script"] = serde_json::json!(script);
        project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                payload,
            )))
            .unwrap();
        execution_requests(&server, 1).await;
        if shutdown {
            project
                .stop_and_wait(
                    Some("test project shutdown".into()),
                    Some(Duration::from_secs(5)),
                )
                .await
                .unwrap();
        } else {
            project
                .cast(ProjectMessage::CancelStep {
                    step_execution_id: vertebrae_core::fixture_id("execute-attempt"),
                    task_id: vertebrae_core::fixture_id("execute-task"),
                })
                .unwrap();
            wait_for_cancellation_read(&server).await;
            project
                .stop_and_wait(None, Some(Duration::from_secs(5)))
                .await
                .unwrap();
        }
        handle.await.unwrap();
        let requests = execution_requests(&server, 1).await;
        assert_eq!(requests.len(), if shutdown { 2 } else { 1 }, "{script}");
        if shutdown {
            assert_eq!(requests[1]["status"], "failed");
            assert!(
                requests[1]["output"]
                    .as_str()
                    .unwrap()
                    .contains("Cancelled"),
                "{requests:?}"
            );
            assert!(requests[1].get("model_provider").is_none());
        }
        let recovered = worker
            .admit(
                vertebrae_core::models::ExecuteConfig {
                    version: 1,
                    script: "42".into(),
                    context: Some(execute_payload()["context"].clone()),
                    output_schema: serde_json::json!({}),
                },
                crate::script_worker::test_support::scope(),
                |_| {},
            )
            .unwrap()
            .settle()
            .await;
        assert!(
            matches!(recovered, StepResult::Completed { output: Some(ref out), .. } if out == "42")
        );
    }
}

#[tokio::test]
async fn project_shutdown_drains_a_settled_result_queued_behind_stop_once() {
    let server = execution_server().await;
    let worker = Arc::new(ScriptWorker::default());
    let (project, handle, _dir) = spawn_execute_project(&server, Arc::clone(&worker)).await;
    let temp = tempfile::tempdir().unwrap();
    let mut state = ProjectSupervisor
        .pre_start(
            project.clone(),
            test_execute_config(&server, worker, temp.path().into()),
        )
        .await
        .unwrap();
    let completion = Arc::new(ScriptCompletion::default());
    completion.record(StepResult::Completed {
        exit_code: 0,
        metrics: None,
        output: Some("42".into()),
    });
    let exec_id = vertebrae_core::fixture_id("queued-completion");
    state
        .script_completions
        .insert(exec_id.clone(), Arc::clone(&completion));
    ProjectSupervisor
        .post_stop(project.clone(), &mut state)
        .await
        .unwrap();
    let requests = execution_requests(&server, 1).await;
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["id"], exec_id.as_str());
    assert_eq!(requests[0]["status"], "completed");
    assert_eq!(requests[0]["output"], "42");
    // A duplicate shutdown handoff observes the acknowledged receipt.
    state.script_completions.insert(exec_id, completion);
    ProjectSupervisor
        .post_stop(project.clone(), &mut state)
        .await
        .unwrap();
    assert_eq!(execution_requests(&server, 1).await.len(), 1);
    assert!(state.script_completions.is_empty());
    project
        .stop_and_wait(None, Some(Duration::from_secs(5)))
        .await
        .unwrap();
    handle.await.unwrap();
}

#[tokio::test]
async fn busy_session_resume_fails_without_spawning_executor() {
    let server = execution_server().await;
    let worker = Arc::new(ScriptWorker::default());
    let (project, handle, _dir) = spawn_execute_project(&server, Arc::clone(&worker)).await;
    let temp = tempfile::tempdir().unwrap();
    let mut state = ProjectSupervisor
        .pre_start(
            project.clone(),
            test_execute_config(&server, worker, temp.path().into()),
        )
        .await
        .unwrap();
    let busy_id = vertebrae_core::fixture_id("busy-exec");
    let second_id = vertebrae_core::fixture_id("second-exec");
    project_step(
        &mut state.model,
        ProjectEvent::ExecutionStarted {
            execution_id: busy_id,
            metadata: None,
            resume_id: Some("sess-busy".into()),
        },
    );
    let payload = serde_json::json!({
        "id": second_id,
        "task_id": vertebrae_core::fixture_id("busy-task"),
        "step_type": "llm_inference",
        "harness": "claude",
        "prompt": "continue",
        "session": {"mode": "resume", "resume_id": "sess-busy"}
    });
    let parsed = parse_run_step_payload(&payload).unwrap();
    let step_config = build_step_config_from_payload(&parsed).unwrap();
    ProjectSupervisor
        .handle(
            project.clone(),
            ProjectMessage::ExecuteStep {
                execution_id: second_id.clone(),
                task_id: parsed.task_id,
                step_config: Box::new(step_config),
                worktree: None,
            },
            &mut state,
        )
        .await
        .unwrap();
    let updates = execution_requests(&server, 1).await;
    assert_rejected_as_busy(&updates);
    assert!(state.running_executors.is_empty());
    project
        .stop_and_wait(None, Some(Duration::from_secs(5)))
        .await
        .unwrap();
    handle.await.unwrap();
}
