use super::*;
use crate::HostPlatform;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use vertebrae_test_executables::fake_executable;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::body_string_contains};

/// A location with a working Claude CLI that records being started, on a
/// simulated Linux machine without Docker or Xcode.
struct Location {
    root: tempfile::TempDir,
    server: MockServer,
    project: ActorRef<ProjectMessage>,
    handle: tokio::task::JoinHandle<()>,
    resources: Arc<ResourceMonitor>,
}

impl Location {
    async fn start(task_response: ResponseTemplate) -> Self {
        Self::start_with(task_response, |_| {}).await
    }

    async fn start_with(
        task_response: ResponseTemplate,
        configure: impl FnOnce(&mut ProjectConfig),
    ) -> Self {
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
        configure(&mut config);
        let resources = Arc::clone(&config.resources);
        let (project, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();

        Self {
            root,
            server,
            project,
            handle,
            resources,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn started(&self) -> bool {
        self.path("started").exists()
    }

    fn launches(&self) -> usize {
        let started = std::fs::read_to_string(self.path("started")).unwrap_or_default();
        started.lines().count()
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

    /// Waits until the project has handled everything sent to it so far.
    async fn handled(&self) {
        // A dispatch is two messages: the project sends itself the second one
        // while it handles the first.
        for _ in 0..2 {
            let answer = self.project.call(ProjectMessage::Barrier, None);
            let answer = tokio::time::timeout(Duration::from_secs(10), answer).await;
            answer.unwrap().unwrap().unwrap();
        }
    }

    /// Runs a complete recovery now, without waiting for the timer.
    async fn recover(&self) {
        self.project.cast(ProjectMessage::RecoverReceipts).unwrap();
        self.handled().await;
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
    location.handled().await;
    assert_eq!(execution_requests(&location.server, 1).await.len(), 1);
    assert!(!location.started());
    location.stop().await;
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
    outage.handled().await;
    assert!(requirements_reads(&outage.server).await > 0);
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
    outage.recover().await;

    let updates = outage.settled().await;

    assert_eq!(updates.last().unwrap()["status"], "completed");
    assert!(outage.started());
    outage.stop().await;
}

/// A machine with this much memory, which the test can change.
fn with_memory(config: &mut ProjectConfig, memory: &Arc<AtomicU64>) {
    let memory = Arc::clone(memory);
    config.resources = Arc::new(ResourceMonitor::new(move |_| {
        let memory = ("memory_mib".to_owned(), memory.load(Ordering::SeqCst));
        Ok([memory].into())
    }));
}

async fn requirements_reads(server: &MockServer) -> usize {
    let requests = server.received_requests().await.unwrap();
    requests
        .iter()
        .filter(|r| String::from_utf8_lossy(&r.body).contains("GetTaskPlacementRequirements"))
        .count()
}

/// Changes the free memory, and has it measured at the next check.
async fn set_memory(location: &Location, memory: &AtomicU64, mib: u64) {
    memory.store(mib, Ordering::SeqCst);
    location.resources.expire_sample().await;
}

fn statuses(updates: &[Value]) -> Vec<&str> {
    updates
        .iter()
        .map(|update| update["status"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn malformed_resource_requests_refuse_the_step() {
    let location = Location::start(task(&["memory_mib:lots", "os:linux"], true)).await;
    assert_refused(
        location,
        claude_step(None),
        "requirements: memory_mib:lots.",
    )
    .await;
}

/// A step that does not fit stays pending, however often it is dispatched, and
/// starts once when memory becomes free.
#[tokio::test]
async fn a_step_short_of_memory_starts_once_when_it_fits() {
    let memory = Arc::new(AtomicU64::new(99));
    let location = Location::start_with(task(&["memory_mib:100"], true), |config| {
        with_memory(config, &memory);
    })
    .await;
    let step = script_step(&location);

    for _ in 0..3 {
        location.dispatch(step.clone());
        location.handled().await;
        location.recover().await;
    }
    assert!(execution_requests(&location.server, 0).await.is_empty());
    assert!(!location.started());

    set_memory(&location, &memory, 100).await;
    location.recover().await;
    let updates = execution_requests(&location.server, 0).await;
    assert_eq!(updates[0]["status"], "in_progress", "{updates:?}");
    location.settled().await;

    location.dispatch(step);
    location.handled().await;
    location.recover().await;
    let updates = execution_requests(&location.server, 0).await;
    assert_eq!(statuses(&updates), ["in_progress", "completed"]);
    assert_eq!(location.launches(), 1);
    location.stop().await;
}

/// Without any new dispatch, one timer retries a waiting step after each
/// interval, no matter how many recoveries ran in between.
#[tokio::test]
async fn a_waiting_step_is_retried_once_per_interval() {
    let margin = Duration::from_millis(10);
    let memory = Arc::new(AtomicU64::new(99));
    let (measured, mut measurements) = tokio::sync::mpsc::unbounded_channel();
    let location = Location::start_with(task(&["memory_mib:100"], true), |config| {
        let memory = Arc::clone(&memory);
        config.resources = Arc::new(ResourceMonitor::new(move |_| {
            let amount = memory.load(Ordering::SeqCst);
            let _ = measured.send(amount);
            Ok([("memory_mib".to_owned(), amount)].into())
        }));
    })
    .await;
    location.dispatch(script_step(&location));
    location.handled().await;
    assert_eq!(measurements.recv().await, Some(99));

    let clock = FrozenClock::start();
    for _ in 0..3 {
        location.recover().await;
    }
    // A slow machine may have measured again before the clock stopped.
    while measurements.try_recv().is_ok() {}
    let checks = requirements_reads(&location.server).await;

    tokio::time::advance(RECOVERY_INTERVAL - margin).await;
    location.handled().await;
    assert_eq!(requirements_reads(&location.server).await, checks);

    tokio::time::advance(2 * margin).await;
    let retried = tokio::time::timeout(Duration::from_secs(10), measurements.recv()).await;
    assert_eq!(retried.unwrap(), Some(99));
    location.handled().await;
    assert_eq!(requirements_reads(&location.server).await, checks + 1);
    assert!(!location.started());

    memory.store(100, Ordering::SeqCst);
    tokio::time::advance(RECOVERY_INTERVAL + margin).await;
    let retried = tokio::time::timeout(Duration::from_secs(10), measurements.recv()).await;
    assert_eq!(retried.unwrap(), Some(100));
    drop(clock);

    let updates = location.settled().await;
    assert_eq!(statuses(&updates), ["in_progress", "completed"]);
    assert_eq!(location.launches(), 1);
    location.stop().await;
}

#[tokio::test]
async fn a_waiting_step_can_be_cancelled_and_never_starts() {
    let memory = Arc::new(AtomicU64::new(0));
    let location = Location::start_with(task(&["memory_mib:100"], true), |config| {
        with_memory(config, &memory);
    })
    .await;
    let step = script_step(&location);
    location.dispatch(step.clone());
    location.handled().await;

    let cancel = ProjectMessage::CancelStep {
        step_execution_id: step["id"].as_str().unwrap().into(),
        task_id: step["task_id"].as_str().unwrap().into(),
    };
    location.project.cast(cancel).unwrap();
    location.handled().await;
    let checks = requirements_reads(&location.server).await;

    set_memory(&location, &memory, 100).await;
    location.dispatch(step);
    location.handled().await;
    location.recover().await;

    assert_eq!(requirements_reads(&location.server).await, checks);
    assert!(execution_requests(&location.server, 0).await.is_empty());
    assert!(!location.started());
    location.stop().await;
}

/// Waits until no running step reserves the memory anymore. A step's result can
/// arrive before its reservation ends.
async fn wait_until_free(location: &Location, mib: u64) {
    let limits = Default::default();
    let freed = async {
        loop {
            let request = [("memory_mib".to_owned(), mib)].into();
            let reserved = location
                .resources
                .reserve(request, location.root.path(), Some(&limits))
                .await;
            if reserved.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), freed)
        .await
        .unwrap();
}

/// Two projects compete for memory that fits one step. The second starts when
/// the first has ended, not before.
#[tokio::test]
async fn projects_share_one_machine() {
    let memory = Arc::new(AtomicU64::new(100));
    let mut shared = None;
    let first = Location::start_with(task(&["memory_mib:60"], true), |config| {
        with_memory(config, &memory);
        shared = Some(Arc::clone(&config.resources));
    })
    .await;
    let second = Location::start_with(task(&["memory_mib:60"], true), |config| {
        config.resources = shared.take().unwrap();
    })
    .await;

    let mut long = script_step(&first);
    long["script"] = json!(format!(
        r#"vtb::cmd::run("/bin/sh", ["-c", "echo script > '{}'; while [ -d '{}' ] && [ ! -e '{}' ]; do /bin/sleep 0.02 || exit; done"], #{{}}).exit_code"#,
        first.path("started").display(),
        first.root.path().display(),
        first.path("finish").display()
    ));
    first.dispatch(long);
    wait_for_file(&first.path("started")).await;

    second.dispatch(script_step(&second));
    second.handled().await;
    second.recover().await;
    assert!(!second.started());

    std::fs::write(first.path("finish"), "").unwrap();
    assert_eq!(first.settled().await.last().unwrap()["status"], "completed");
    wait_until_free(&second, 60).await;
    second.recover().await;
    assert_eq!(
        second.settled().await.last().unwrap()["status"],
        "completed"
    );
    assert!(second.started());
    first.stop().await;
    second.stop().await;
}

/// Restarting the daemon forgets reservations but not that a step was waiting.
#[tokio::test]
async fn a_waiting_step_survives_a_restart() {
    let memory = Arc::new(AtomicU64::new(0));
    let mut restarted = None;
    let location = Location::start_with(task(&["memory_mib:100"], true), |config| {
        with_memory(config, &memory);
        restarted = Some(ProjectConfig {
            receipt_dir: config.receipt_dir.clone(),
            project_id: config.project_id.clone(),
            services: Arc::clone(&config.services),
            project_root: config.project_root.clone(),
            capabilities: Arc::clone(&config.capabilities),
            script_worker: Arc::clone(&config.script_worker),
            harness_startups: Arc::clone(&config.harness_startups),
            resources: Arc::default(),
        });
    })
    .await;
    location.dispatch(script_step(&location));
    location.handled().await;
    location
        .project
        .stop_and_wait(Some("restart".into()), None)
        .await
        .unwrap();
    assert!(!location.started());

    let mut config = restarted.unwrap();
    memory.store(100, Ordering::SeqCst);
    with_memory(&mut config, &memory);
    let (project, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
    let updates = location.settled().await;

    assert_eq!(updates.last().unwrap()["status"], "completed");
    assert_eq!(location.launches(), 1);
    project.stop(None);
    handle.await.unwrap();
}
