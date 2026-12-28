use super::*;
use vertebrae_core::ProviderProfile;
use vertebrae_sacrum_client::GraphqlClient;

#[tokio::test]
async fn named_acp_provider_runs_its_model_on_workflow_dispatch() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().canonicalize().unwrap();
    let worktree = cwd.join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let shell_path = format!(
        "{}:{}",
        cwd.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../harness/tests/acp/fixtures/agent.py");
    let args = vec![
        "python3".into(),
        fixture.display().to_string(),
        "--workflow".into(),
        "literal $HOME; value".into(),
    ];
    for (scenario, expected_status, expected_output) in [
        ("saved", "completed", "Hello workflow"),
        ("provider", "completed", "Hello workflow"),
        ("cancel", "in_progress", ""),
        (
            "unlisted-model",
            "failed",
            "is not configured for provider 'workflow-agent'",
        ),
        ("missing", "failed", "Check [providers.workflow-agent]"),
        (
            "startup-failure",
            "failed",
            "Could not start ACP workflow agent",
        ),
    ] {
        let executable = match scenario {
            "missing" => cwd.join("missing-acp-agent"),
            "startup-failure" => "/usr/bin/false".into(),
            _ => "/usr/bin/env".into(),
        };
        let provider_id = ProviderId::new("workflow-agent").unwrap();
        let text_persisted = Arc::new(tokio::sync::Notify::new());
        let signal = text_persisted.clone();
        let server = provider_execution_server_with_logs(move |request| {
            if normalized_event(request).is_some_and(|event| event["type"] == "text") {
                signal.notify_one();
            }
        })
        .await;
        let mut config = test_execute_config(
            &server,
            Arc::new(ScriptWorker::default()),
            temp.path().join("receipts").join(scenario),
        );
        let profiles = [
            (
                provider_id,
                ProviderProfile {
                    executable: Some(executable),
                    args: args.clone(),
                    env: [
                        ("VTB_ACP_WORKSPACE".into(), worktree.display().to_string()),
                        ("VTB_ACP_PATH_HEAD".into(), cwd.display().to_string()),
                    ]
                    .into(),
                    models: vec!["selected".into()],
                    ..ProviderProfile::new(StepHarness::Acp)
                },
            ),
            (
                ProviderId::new("other-agent").unwrap(),
                ProviderProfile {
                    executable: Some("/usr/bin/false".into()),
                    ..ProviderProfile::new(StepHarness::Acp)
                },
            ),
        ]
        .into();
        let path = cwd.join("config.toml");
        let file = vertebrae_sacrum_client::VertebraeConfigFile {
            providers: profiles,
            ..Default::default()
        };
        std::fs::write(&path, toml::to_string(&file).unwrap()).unwrap();
        let mut capabilities = (*config.capabilities)
            .clone()
            .with_provider_config_path(Some(path));
        capabilities.shell_path = shell_path.clone();
        config.capabilities = Arc::new(capabilities);
        config.project_root = cwd.clone();
        let prompt = if scenario == "cancel" {
            "cancel"
        } else {
            "complete"
        };
        let mut payload = serde_json::json!({
            "id": vertebrae_core::fixture_id("session-attempt"),
            "task_id": vertebrae_core::fixture_id("session-task"),
            "project_id": vertebrae_core::fixture_id("execute-project"),
            "step_type": "llm_inference",
            "agent_config": {"provider": "workflow-agent", "model": "selected"},
            "worktree": worktree,
            "prompt": prompt,
        });
        if scenario != "provider" {
            payload["harness"] = "acp".into();
        }
        if scenario == "saved" {
            let step = create_named_acp_step(&server, &config.services).await;
            payload["harness"] = serde_json::to_value(step.harness).unwrap();
            payload["agent_config"] = serde_json::to_value(step.agent_config()).unwrap();
            payload["prompt"] = serde_json::to_value(step.prompt()).unwrap();
        }
        let (project, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
        if scenario == "unlisted-model" {
            payload["agent_config"]["model"] = "unlisted".into();
        }
        project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                payload,
            )))
            .unwrap();
        if scenario == "cancel" {
            tokio::time::timeout(Duration::from_secs(5), text_persisted.notified())
                .await
                .expect("agent did not reach the cancellation checkpoint");
            project
                .cast(ProjectMessage::CancelStep {
                    step_execution_id: vertebrae_core::fixture_id("session-attempt"),
                    task_id: vertebrae_core::fixture_id("session-task"),
                })
                .unwrap();
            wait_for_cancellation_read(&server).await;
            tokio::time::timeout(Duration::from_secs(5), async {
                while !normalized_events(&server)
                    .await
                    .iter()
                    .any(|event| event["type"] == "run_finished")
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("agent did not finish after cancellation");
            let updates = execution_requests(&server, 1).await;
            assert!(
                updates
                    .iter()
                    .all(|update| update["status"] == expected_status),
                "{updates:?}"
            );
        } else {
            let updates = execution_updates(&server, |updates| {
                updates
                    .iter()
                    .any(|update| update["status"] != "in_progress")
            })
            .await;
            let terminal = updates.last().unwrap();
            assert_eq!(
                terminal["status"], expected_status,
                "{scenario}: {updates:?}"
            );
            assert!(
                terminal["output"]
                    .as_str()
                    .is_some_and(|output| output.contains(expected_output)),
                "{scenario}: {updates:?}"
            );
        }
        if expected_status == "completed" || scenario == "cancel" {
            let normalized = normalized_events(&server).await;
            assert!(
                normalized
                    .iter()
                    .any(|event| event["type"] == "text" && event["data"]["text"] == "Hello "),
                "{scenario}: {normalized:?}"
            );
            assert_eq!(
                normalized
                    .iter()
                    .filter(|event| event["type"] == "run_finished")
                    .count(),
                1
            );
        }
        project
            .stop_and_wait(None, Some(Duration::from_secs(5)))
            .await
            .unwrap();
        handle.await.unwrap();
    }
}

async fn create_named_acp_step(
    server: &wiremock::MockServer,
    services: &GraphqlClient,
) -> vertebrae_core::Step {
    wiremock::Mock::given(wiremock::matchers::body_string_contains(
        "create_workflow_step",
    ))
    .respond_with(|request: &wiremock::Request| {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        let variables = &body["variables"];
        let config: serde_json::Value =
            serde_json::from_str(variables["config"].as_str().unwrap()).unwrap();
        assert_eq!(variables["harness"], "acp");
        assert_eq!(config["agent_config"]["provider"], "workflow-agent");
        assert_eq!(config["agent_config"]["model"], "selected");
        wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {"create_workflow_step": {
                "id": vertebrae_core::fixture_id("workflow-step"), "name": variables["name"], "goal": null,
                "step_type": "llm_inference", "harness": variables["harness"],
                "config": config, "persistence_options": null, "step_order": 0,
                "workflow_id": variables["workflow_id"], "project_id": vertebrae_core::fixture_id("execute-project"),
                "inserted_at": null, "updated_at": null, "transitions": []
            }}
        }))
    })
    .with_priority(1)
    .expect(1)
    .mount(server)
    .await;
    services
        .create_step(
            &vertebrae_core::Step::new("Run an ACP agent", vertebrae_core::Id::fixture("workflow"))
                .with_harness(StepHarness::Acp)
                .with_prompt("complete")
                .with_agent_config(
                    AgentConfig::new()
                        .with_provider(ProviderId::new("workflow-agent").unwrap())
                        .with_model("selected"),
                ),
        )
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires an authenticated ACP agent or an isolated inference endpoint"]
async fn real_acp_daemon_step() {
    let model = std::env::var("ACP_SMOKE_MODEL").expect("set ACP_SMOKE_MODEL");
    let executable = std::env::var_os("ACP_SMOKE_EXECUTABLE").expect("set ACP_SMOKE_EXECUTABLE");
    let shell_path = std::env::var("PATH").unwrap_or_default();
    let temp = tempfile::tempdir().unwrap();
    let server = provider_execution_server().await;
    let mut config = test_execute_config(
        &server,
        Arc::new(ScriptWorker::default()),
        temp.path().join("receipts"),
    );
    let mut capabilities = (*config.capabilities).clone().with_provider_profiles(
        [(
            ProviderId::new("smoke-agent").unwrap(),
            ProviderProfile {
                executable: Some(executable.into()),
                models: vec![model.clone()],
                ..ProviderProfile::new(StepHarness::Acp)
            },
        )]
        .into(),
    );
    capabilities.shell_path = shell_path;
    config.capabilities = Arc::new(capabilities);
    config.project_root = temp.path().to_path_buf();
    let (project, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
    project
        .cast(ProjectMessage::ChannelEvent(msg(
            "daemon:test",
            "run_step",
            serde_json::json!({
                "id": vertebrae_core::fixture_id("session-attempt"),
                "task_id": vertebrae_core::fixture_id("session-task"),
                "project_id": vertebrae_core::fixture_id("execute-project"),
                "step_type": "llm_inference",
                "harness": "acp",
                "prompt": "Reply with ACP_OK. Do not use tools.",
                "agent_config": {"provider": "smoke-agent", "model": model}
            }),
        )))
        .unwrap();
    let updates = execution_updates(&server, |updates| {
        updates
            .iter()
            .any(|update| update["status"] != "in_progress")
    })
    .await;
    let normalized = normalized_events(&server).await;
    let streamed: String = normalized
        .iter()
        .filter(|event| event["type"] == "text")
        .filter_map(|event| event["data"]["text"].as_str())
        .collect();
    assert!(streamed.contains("ACP_OK"), "{normalized:?}");
    assert_eq!(
        normalized
            .iter()
            .filter(|event| event["type"] == "run_finished")
            .count(),
        1
    );
    project
        .stop_and_wait(None, Some(Duration::from_secs(5)))
        .await
        .unwrap();
    handle.await.unwrap();
    let terminal = updates.last().unwrap();
    assert_eq!(terminal["status"], "completed", "{updates:?}");
    assert!(
        terminal["output"]
            .as_str()
            .is_some_and(|text| text.contains("ACP_OK")),
        "{updates:?}"
    );
}

async fn normalized_events(server: &wiremock::MockServer) -> Vec<serde_json::Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter_map(normalized_event)
        .collect()
}

fn normalized_event(request: &wiremock::Request) -> Option<serde_json::Value> {
    let body = serde_json::from_slice::<serde_json::Value>(&request.body).ok()?;
    serde_json::from_str(body["variables"]["content"].as_str()?).ok()
}

#[derive(Debug, serde::Deserialize, PartialEq, Eq)]
struct AgentReply {
    session: String,
    model: String,
    transcript: Vec<String>,
}

struct SessionAgent {
    worktree: tempfile::TempDir,
    server: wiremock::MockServer,
    project: ActorRef<ProjectMessage>,
    handle: ractor::concurrency::JoinHandle<()>,
}

impl SessionAgent {
    async fn spawn(capabilities: &str) -> Self {
        Self::spawn_on(provider_execution_server().await, capabilities).await
    }

    async fn spawn_on(server: wiremock::MockServer, capabilities: &str) -> Self {
        let worktree = tempfile::tempdir().unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../harness/tests/acp/fixtures/session_agent.py");
        let mut config = test_execute_config(
            &server,
            Arc::new(ScriptWorker::default()),
            worktree.path().join("receipts"),
        );
        let mut daemon_capabilities = (*config.capabilities).clone().with_provider_profiles(
            [(
                ProviderId::new("session-agent").unwrap(),
                ProviderProfile {
                    executable: Some("/usr/bin/env".into()),
                    args: vec![
                        "python3".into(),
                        fixture.display().to_string(),
                        capabilities.into(),
                    ],
                    ..ProviderProfile::new(StepHarness::Acp)
                },
            )]
            .into(),
        );
        daemon_capabilities.shell_path = std::env::var("PATH").unwrap_or_default();
        config.capabilities = Arc::new(daemon_capabilities);
        config.project_root = worktree.path().to_path_buf();
        let (project, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();

        Self {
            worktree,
            server,
            project,
            handle,
        }
    }

    fn dispatch(&self, id: &str, prompt: &str, session: serde_json::Value) {
        let payload = serde_json::json!({
            "id": vertebrae_core::fixture_id(id),
            "task_id": vertebrae_core::fixture_id("session-task"),
            "project_id": vertebrae_core::fixture_id("execute-project"),
            "step_type": "llm_inference",
            "harness": "acp",
            "agent_config": {"provider": "session-agent", "model": "chosen"},
            "worktree": self.worktree.path(),
            "prompt": prompt,
            "session": session,
        });
        self.project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                payload,
            )))
            .unwrap();
    }

    async fn settled(&self, ids: &[&str]) -> Vec<serde_json::Value> {
        execution_updates(&self.server, |updates| {
            ids.iter().all(|id| {
                attempt_updates(updates, id).iter().any(|update| {
                    update["status"]
                        .as_str()
                        .is_some_and(|status| status != "in_progress")
                })
            })
        })
        .await
    }

    async fn run(
        &self,
        id: &str,
        prompt: &str,
        session: serde_json::Value,
    ) -> Vec<serde_json::Value> {
        self.dispatch(id, prompt, session);
        attempt_updates(&self.settled(&[id]).await, id)
    }

    async fn hold_turn(&self, id: &str, session: serde_json::Value) {
        let started = self.worktree.path().join("turn-started");
        self.dispatch(id, "held", session);
        wait_for_file(&started).await;
        std::fs::remove_file(started).unwrap();
    }

    fn hold(&self) {
        std::fs::write(self.worktree.path().join("hold"), "").unwrap();
    }

    fn release(&self) {
        std::fs::remove_file(self.worktree.path().join("hold")).unwrap();
    }

    async fn stop(self) {
        self.project
            .stop_and_wait(None, Some(Duration::from_secs(5)))
            .await
            .unwrap();
        self.handle.await.unwrap();
    }
}

fn attempt_updates(updates: &[serde_json::Value], id: &str) -> Vec<serde_json::Value> {
    updates
        .iter()
        .filter(|update| update["id"] == vertebrae_core::fixture_id(id).as_str())
        .cloned()
        .collect()
}

fn completed_reply(updates: &[serde_json::Value]) -> AgentReply {
    let terminal = updates.last().unwrap();
    assert_eq!(terminal["status"], "completed", "{updates:?}");
    serde_json::from_str(terminal["output"].as_str().unwrap()).unwrap()
}

fn failure(updates: &[serde_json::Value]) -> &str {
    let terminal = updates.last().unwrap();
    assert_eq!(terminal["status"], "failed", "{updates:?}");
    terminal["output"].as_str().unwrap()
}

fn new_session() -> serde_json::Value {
    serde_json::json!({"mode": "new"})
}

fn continue_session(mode: &str, resume_id: &str) -> serde_json::Value {
    serde_json::json!({"mode": mode, "resume_id": resume_id})
}

#[tokio::test]
async fn acp_steps_resume_and_fork_the_bound_agent_session() {
    let agent = SessionAgent::spawn("resume,fork,close").await;

    let first = agent.run("first-attempt", "first", new_session()).await;
    let reply = completed_reply(&first);
    let reported = first
        .iter()
        .position(|update| update["native_session_id"].is_string())
        .unwrap_or_else(|| panic!("native id must be reported: {first:?}"));
    assert!(first[reported].get("status").is_none(), "{first:?}");
    assert_eq!(native_session_ids(&first), vec![reply.session.as_str()]);
    assert_eq!(reply.model, "chosen");
    assert_eq!(reply.transcript, ["first"]);
    let source = reply.session;

    let resumed = agent
        .run(
            "resume-attempt",
            "second",
            continue_session("resume", &source),
        )
        .await;
    assert_eq!(
        completed_reply(&resumed),
        AgentReply {
            session: source.clone(),
            model: "chosen".into(),
            transcript: vec!["first".into(), "second".into()],
        }
    );
    assert_eq!(native_session_ids(&resumed), vec![source.as_str()]);

    agent.hold();
    for id in ["first-fork", "second-fork"] {
        agent.hold_turn(id, continue_session("fork", &source)).await;
    }
    agent.release();
    let updates = agent.settled(&["first-fork", "second-fork"]).await;
    let forks: Vec<_> = ["first-fork", "second-fork"]
        .iter()
        .map(|id| {
            let updates = attempt_updates(&updates, id);
            let reply = completed_reply(&updates);
            assert_eq!(native_session_ids(&updates), vec![reply.session.as_str()]);
            assert_eq!(reply.transcript, ["first", "second", "held"]);
            reply.session
        })
        .collect();
    assert_ne!(forks[0], forks[1]);
    assert!(!forks.contains(&source), "{forks:?}");

    let source_after_forks = agent
        .run(
            "third-attempt",
            "third",
            continue_session("resume", &source),
        )
        .await;
    assert_eq!(
        completed_reply(&source_after_forks).transcript,
        ["first", "second", "third"]
    );
    agent.stop().await;
}

/// Sacrum stores whatever status an update carries. A cancel it accepts while
/// the provider session is starting must outlive the session id reported next.
#[tokio::test]
async fn reporting_the_session_id_keeps_a_cancel_accepted_during_startup() {
    use wiremock::{Mock, ResponseTemplate, matchers::method};
    let status = Arc::new(std::sync::Mutex::new(String::from("started")));
    let remote = Arc::clone(&status);
    let server = session_log_server(|_| {}).await;
    Mock::given(method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: serde_json::Value = request.body_json().unwrap();
            let vars = &body["variables"];
            let mut status = remote.lock().unwrap();
            if vars["native_session_id"].is_string() {
                *status = "cancelling".into();
            }
            if let Some(update) = vars["status"].as_str() {
                *status = update.into();
            }
            let execution = serde_json::json!({
                "id": vars["id"],
                "task_id": vertebrae_core::fixture_id("session-task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-28T00:00:00Z",
                "status": *status,
            });
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {"update_step_execution": execution, "step_execution": execution}
            }))
        })
        .mount(&server)
        .await;
    let agent = SessionAgent::spawn_on(server, "resume,fork,close").await;
    agent.hold();
    agent.hold_turn("cancelled-attempt", new_session()).await;
    assert_eq!(*status.lock().unwrap(), "cancelling");

    agent
        .project
        .cast(ProjectMessage::CancelStep {
            step_execution_id: vertebrae_core::fixture_id("cancelled-attempt"),
            task_id: vertebrae_core::fixture_id("session-task"),
        })
        .unwrap();
    // The turn may only end once the supervisor has journaled the cancel.
    let receipt = agent.worktree.path().join(format!(
        "receipts/{}.json",
        vertebrae_core::fixture_id("cancelled-attempt")
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !matches!(
            serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap(),
            Receipt::Pending(_)
        ) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancellation was not journaled");
    agent.release();
    let updates = agent.settled(&["cancelled-attempt"]).await;

    assert_eq!(updates.last().unwrap()["status"], "cancelled");
    assert_eq!(*status.lock().unwrap(), "cancelled");
    agent.stop().await;
}

#[tokio::test]
async fn busy_acp_session_rejects_a_concurrent_resume() {
    let agent = SessionAgent::spawn("resume,fork,close").await;
    agent.hold();
    agent.hold_turn("first-attempt", new_session()).await;
    let updates = execution_updates(&agent.server, |updates| {
        !native_session_ids(&attempt_updates(updates, "first-attempt")).is_empty()
    })
    .await;
    let source = native_session_ids(&attempt_updates(&updates, "first-attempt"))[0].to_owned();

    let second = agent
        .run(
            "second-attempt",
            "rejected",
            continue_session("resume", &source),
        )
        .await;
    agent.release();
    let first = attempt_updates(&agent.settled(&["first-attempt"]).await, "first-attempt");
    agent.stop().await;

    assert_rejected_as_busy(&second);
    assert_eq!(completed_reply(&first).transcript, ["held"]);
}

#[tokio::test]
async fn acp_session_routes_fail_without_capability_or_known_session() {
    let unsupported = SessionAgent::spawn("").await;
    let started = unsupported
        .run("first-attempt", "first", new_session())
        .await;
    assert_eq!(completed_reply(&started).transcript, ["first"]);
    assert!(native_session_ids(&started).is_empty(), "{started:?}");
    for (id, mode, expected) in [
        (
            "resume-attempt",
            "resume",
            "cannot continue the saved conversation",
        ),
        ("fork-attempt", "fork", "cannot fork a saved conversation"),
    ] {
        let updates = unsupported
            .run(id, "never sent", continue_session(mode, "any-session"))
            .await;
        assert!(failure(&updates).contains(expected), "{updates:?}");
        assert!(native_session_ids(&updates).is_empty(), "{updates:?}");
    }
    unsupported.stop().await;

    let capable = SessionAgent::spawn("resume,fork").await;
    for (id, mode) in [("resume-attempt", "resume"), ("fork-attempt", "fork")] {
        let updates = capable
            .run(id, "never sent", continue_session(mode, "missing-session"))
            .await;
        let error = failure(&updates);
        assert!(
            error.contains("no longer has this saved session"),
            "{error}"
        );
        assert!(!error.contains("private"), "{error}");
        assert!(native_session_ids(&updates).is_empty(), "{updates:?}");
    }
    assert!(
        std::fs::read_dir(capable.worktree.path().join("acp-sessions"))
            .map_or(true, |mut sessions| sessions.next().is_none())
    );
    capable.stop().await;
}
