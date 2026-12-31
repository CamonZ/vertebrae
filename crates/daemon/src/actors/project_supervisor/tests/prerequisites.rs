use super::*;
use crate::HostPlatform;
use serde_json::{Value, json};
use std::path::Path;
use vertebrae_test_executables::fake_executable;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::body_string_contains};

/// A location with a working Claude CLI that records being started, on a
/// simulated Linux machine without Docker or Xcode.
struct Location {
    root: tempfile::TempDir,
    server: MockServer,
    project: ActorRef<ProjectMessage>,
    handle: tokio::task::JoinHandle<()>,
}

impl Location {
    async fn start(task_response: ResponseTemplate) -> Self {
        let root = tempfile::tempdir().unwrap();
        for dir in ["bin", "checkout", "worktree"] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        let started = root.path().join("started");
        let cli = fake_executable(
            &root.path().join("bin"),
            "claude",
            &format!("echo claude >> '{}'\nexit 1\n", started.display()),
        )
        .unwrap();

        let server = provider_execution_server().await;
        Mock::given(body_string_contains("GetTaskPlacementRequirements"))
            .respond_with(task_response)
            .with_priority(1)
            .mount(&server)
            .await;

        let mut config = test_execute_config(
            &server,
            Arc::new(ScriptWorker::default()),
            root.path().join("receipts"),
        );
        let mut capabilities = (*config.capabilities).clone();
        capabilities.platform = HostPlatform::Other { os: "linux".into() };
        capabilities.provider_binaries.anthropic = Some(cli);
        capabilities.shell_path = root.path().join("bin").display().to_string();
        config.capabilities = Arc::new(capabilities);
        config.project_root = root.path().join("checkout");
        let (project, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();

        Self {
            root,
            server,
            project,
            handle,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn started(&self) -> bool {
        self.path("started").exists()
    }

    fn dispatch(&self, payload: Value) {
        self.project
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                payload,
            )))
            .unwrap();
    }

    async fn settled(&self) -> Vec<Value> {
        execution_updates(&self.server, |updates| {
            updates
                .last()
                .is_some_and(|update| update["status"] != "in_progress")
        })
        .await
    }

    async fn stop(self) {
        self.project.stop(None);
        self.handle.await.unwrap();
    }
}

fn task(requirements: &[&str], enforced: bool) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"data": {"task": {
        "placement_requirements": requirements,
        "project": {"require_capabilities": enforced},
    }}}))
}

fn claude_step(worktree: Option<&Path>) -> Value {
    json!({
        "id": vertebrae_core::fixture_id("attempt"),
        "task_id": vertebrae_core::fixture_id("task"),
        "project_id": vertebrae_core::fixture_id("execute-project"),
        "step_type": "llm_inference",
        "harness": "claude",
        "agent_config": {},
        "worktree": worktree,
        "prompt": "run",
    })
}

fn script_step(location: &Location) -> Value {
    let mut payload = execute_payload();
    payload["script"] = json!(format!(
        r#"vtb::cmd::run("/bin/sh", ["-c", "echo script >> '{}'"], #{{}}).exit_code"#,
        location.path("started").display()
    ));
    payload["output_schema"] = json!({"type": "integer"});
    payload
}

/// The step fails with `reason` as its only update: it was never reported as
/// running, nothing was launched, and a repeated dispatch changes nothing.
async fn assert_refused(location: Location, payload: Value, reason: &str) {
    location.dispatch(payload.clone());
    let updates = location.settled().await;
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert_eq!(updates[0]["status"], "failed");
    let output = updates[0]["output"].as_str().unwrap();
    assert!(output.contains(reason), "{output}");
    assert!(
        !output.contains(location.root.path().to_str().unwrap()),
        "local path in {output}"
    );

    location.dispatch(payload);
    location
        .project
        .stop_and_wait(Some("drain".into()), None)
        .await
        .unwrap();
    assert_eq!(execution_requests(&location.server, 1).await.len(), 1);
    assert!(!location.started());
}

#[tokio::test]
async fn unmet_requirements_refuse_inference_and_scripts() {
    let requirements = ["os:macos", "tool:xcode", "provider:anthropic"];

    let location = Location::start(task(&requirements, true)).await;
    assert_refused(
        location,
        claude_step(None),
        "placement requirements: os:macos, tool:xcode.",
    )
    .await;

    let location = Location::start(task(&requirements, true)).await;
    let script = script_step(&location);
    assert_refused(
        location,
        script,
        "placement requirements: os:macos, tool:xcode.",
    )
    .await;
}

#[tokio::test]
async fn lost_provider_or_directory_refuses_inference() {
    let location = Location::start(task(&[], true)).await;
    std::fs::remove_file(location.path("bin/claude")).unwrap();
    assert_refused(location, claude_step(None), "no longer available").await;

    let location = Location::start(task(&[], true)).await;
    std::fs::remove_dir(location.path("checkout")).unwrap();
    assert_refused(location, claude_step(None), "project checkout").await;

    let location = Location::start(task(&[], true)).await;
    let worktree = location.path("missing-worktree");
    assert_refused(location, claude_step(Some(&worktree)), "worktree assigned").await;
}

#[tokio::test]
async fn compatible_or_unenforced_work_still_starts() {
    let older_sacrum = ResponseTemplate::new(200).set_body_json(json!({
        "errors": [{"message": "Cannot query field \"placement_requirements\" on type \"Task\"."}]
    }));

    for response in [
        task(&["os:linux", "provider:anthropic"], true),
        task(&["tool:xcode"], false),
        older_sacrum,
    ] {
        let location = Location::start(response).await;
        location.dispatch(claude_step(Some(&location.path("worktree"))));

        let updates = location.settled().await;

        assert_eq!(updates[0]["status"], "in_progress", "{updates:?}");
        assert!(location.started());
        location.stop().await;
    }
}

#[tokio::test]
async fn unreachable_requirements_defer_the_step_until_sacrum_answers() {
    let outage = Location::start(ResponseTemplate::new(503)).await;
    outage.dispatch(script_step(&outage));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !requirements_read(&outage.server).await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!outage.started());

    outage.server.reset().await;
    Mock::given(body_string_contains("GetTaskPlacementRequirements"))
        .respond_with(task(&[], true))
        .mount(&outage.server)
        .await;
    Mock::given(body_string_contains("update_step_execution"))
        .respond_with(acknowledge_execution)
        .mount(&outage.server)
        .await;
    outage
        .project
        .cast(ProjectMessage::RecoverReceipts)
        .unwrap();

    let updates = outage.settled().await;

    assert_eq!(updates.last().unwrap()["status"], "completed");
    assert!(outage.started());
    outage.stop().await;
}

async fn requirements_read(server: &MockServer) -> bool {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .any(|r| String::from_utf8_lossy(&r.body).contains("GetTaskPlacementRequirements"))
}
