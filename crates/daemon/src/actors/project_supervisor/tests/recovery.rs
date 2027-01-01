use super::*;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Mutex;
use wiremock::{Mock, Request, ResponseTemplate, matchers::method};

#[derive(Default)]
struct Backend {
    available: bool,
    commit_before_loss: bool,
    commits: HashMap<String, Value>,
    terminal_requests: Vec<Value>,
}

impl Backend {
    fn respond(&mut self, request: &Request) -> ResponseTemplate {
        let body: Value = request.body_json().unwrap();
        let vars = &body["variables"];
        let id = vars["id"].as_str().unwrap();
        if body["query"]
            .as_str()
            .unwrap()
            .contains("update_step_execution")
        {
            if vars["status"] != "in_progress" {
                self.terminal_requests.push(vars.clone());
                if self.available || self.commit_before_loss {
                    assert_eq!(
                        self.commits
                            .entry(id.to_owned())
                            .or_insert_with(|| vars.clone()),
                        vars
                    );
                }
                if !self.available {
                    return ResponseTemplate::new(503);
                }
            }
            return acknowledge_execution(request);
        }
        let terminal = self.commits.get(id);
        ResponseTemplate::new(200).set_body_json(json!({"data":{"step_execution":{
            "id":id,"task_id":vertebrae_core::fixture_id("task"),"workflow_id":vertebrae_core::fixture_id("workflow"),"step_name":id,
            "status":terminal.map_or(json!("in_progress"), |v| v["status"].clone()),
            "output":terminal.map(|v| &v["output"])
        }}}))
    }
}

fn marker_payload(id: &str) -> Value {
    let mut payload = execute_payload();
    payload["id"] = json!(vertebrae_core::fixture_id(id));
    payload["script"] = json!(format!(
        r#"vtb::cmd::run("/bin/sh", ["-c", "echo {id} >> markers"], #{{}}).exit_code"#
    ));
    payload["output_schema"] = json!({"type":"integer"});
    payload
}

fn dispatch(actor: &ActorRef<ProjectMessage>, id: &str) {
    actor
        .cast(ProjectMessage::ChannelEvent(msg(
            "daemon:test",
            "run_step",
            marker_payload(id),
        )))
        .unwrap();
}

async fn wait_until(mut predicate: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !predicate() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

/// Runs this many complete recoveries, without waiting for the timer.
async fn recover(actor: &ActorRef<ProjectMessage>, times: usize) {
    for _ in 0..times {
        actor.cast(ProjectMessage::RecoverReceipts).unwrap();
    }
    handled(actor).await;
}

/// Moves the clock to when the actor's own timer runs a recovery.
async fn reach_recovery_timer(actor: &ActorRef<ProjectMessage>) {
    handled(actor).await;
    let _clock = FrozenClock::start();
    tokio::time::advance(RECOVERY_INTERVAL).await;
}

fn acknowledged(dir: &Path, id: &str) -> bool {
    std::fs::read(dir.join(format!("{}.json", vertebrae_core::fixture_id(id))))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok())
        .is_some_and(|receipt| matches!(receipt, Receipt::Acknowledged))
}

#[tokio::test]
async fn marker_oracle_across_rejection_lost_ack_and_restart() {
    for restart in [false, true] {
        for commit_before_loss in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().join("receipts");
            let server = session_log_server(|_| {}).await;
            let backend = Arc::new(Mutex::new(Backend {
                commit_before_loss,
                ..Backend::default()
            }));
            let responder = Arc::clone(&backend);
            Mock::given(method("POST"))
                .respond_with(move |r: &Request| responder.lock().unwrap().respond(r))
                .mount(&server)
                .await;
            let config = || {
                let mut config =
                    test_execute_config(&server, Arc::new(ScriptWorker::default()), dir.clone());
                config.project_id = "recovery".into();
                config.project_root = temp.path().into();
                config
            };
            let (mut actor, mut handle) = Actor::spawn(None, ProjectSupervisor, config())
                .await
                .unwrap();
            dispatch(&actor, "A");
            dispatch(&actor, "A");
            wait_until(|| !backend.lock().unwrap().terminal_requests.is_empty()).await;
            if restart {
                actor.stop(None);
                handle.await.unwrap();
                backend.lock().unwrap().available = true;
                (actor, handle) = Actor::spawn(None, ProjectSupervisor, config())
                    .await
                    .unwrap();
            } else {
                backend.lock().unwrap().available = true;
                reach_recovery_timer(&actor).await;
            }
            wait_until(|| acknowledged(&dir, "A")).await;
            dispatch(&actor, "A");
            dispatch(&actor, "B");
            wait_until(|| acknowledged(&dir, "B")).await;
            actor.stop(None);
            handle.await.unwrap();
            assert_eq!(
                std::fs::read_to_string(temp.path().join("markers")).unwrap(),
                "A\nB\n"
            );
            let backend = backend.lock().unwrap();
            assert_eq!(
                backend.commits[&vertebrae_core::fixture_id("A")]["status"],
                "completed"
            );
            assert_eq!(
                backend.commits[&vertebrae_core::fixture_id("A")]["output"],
                "0"
            );
            assert_eq!(backend.terminal_requests.len(), 3);
            assert_eq!(
                backend.terminal_requests[0],
                backend.commits[&vertebrae_core::fixture_id("A")]
            );
        }
    }
}

#[tokio::test]
async fn restart_after_external_effect_without_outcome_suppresses_redelivery() {
    const CRASH_DIR: &str = "VTB_RECEIPT_CRASH_TEST_DIR";
    if let Some(path) = std::env::var_os(CRASH_DIR) {
        let root = PathBuf::from(path);
        let server = execution_server().await;
        let mut config = test_execute_config(
            &server,
            Arc::new(ScriptWorker::default()),
            root.join("receipts"),
        );
        config.project_root = root.clone();
        let (actor, _handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
        let mut payload = marker_payload("A");
        payload["script"] = json!(format!(
            "{}; loop {{}}",
            payload["script"].as_str().unwrap()
        ));
        actor
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                payload,
            )))
            .unwrap();
        wait_until(|| {
            std::fs::read_to_string(root.join("markers")).is_ok_and(|text| text == "A\n")
        })
        .await;
        std::process::exit(19);
    }

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("receipts");
    let crash = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "actors::project_supervisor::tests::recovery::restart_after_external_effect_without_outcome_suppresses_redelivery"])
        .env(CRASH_DIR,temp.path()).status().await.unwrap();
    assert_eq!(
        crash.code(),
        Some(19),
        "child must exit between effect and terminal persistence"
    );
    let server = execution_server().await;
    let mut config = test_execute_config(&server, Arc::new(ScriptWorker::default()), dir.clone());
    config.project_root = temp.path().into();
    let (actor, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
    dispatch(&actor, "A");
    dispatch(&actor, "B");
    wait_until(|| acknowledged(&dir, "B")).await;
    actor.stop(None);
    handle.await.unwrap();
    assert_eq!(
        std::fs::read_to_string(temp.path().join("markers")).unwrap(),
        "A\nB\n"
    );
    assert!(matches!(
        Receipts::open(dir)
            .unwrap()
            .read(&vertebrae_core::fixture_id("A"))
            .unwrap(),
        Some(Receipt::Started)
    ));
}

#[derive(Clone, Debug)]
enum RemoteReadMode {
    Normal,
    ActiveStatus(&'static str),
    Unavailable,
    MismatchedId { remote_status: &'static str },
}

#[derive(Clone, Debug)]
enum UpdateMode {
    Accept,
    Transient(u16),
    RejectGraphql(String),
}

struct ReconciliationBackend {
    update_mode: UpdateMode,
    read_mode: RemoteReadMode,
    commits: HashMap<String, Value>,
    update_requests: Vec<Value>,
    read_requests: Vec<String>,
}

impl Default for ReconciliationBackend {
    fn default() -> Self {
        Self {
            update_mode: UpdateMode::Accept,
            read_mode: RemoteReadMode::Normal,
            commits: HashMap::new(),
            update_requests: Vec::new(),
            read_requests: Vec::new(),
        }
    }
}

impl ReconciliationBackend {
    fn commit_terminal(&mut self, id: &str, status: &str, output: Option<&str>) {
        let mut entry = json!({ "id": id, "status": status });
        if let Some(output) = output {
            entry["output"] = json!(output);
        }
        self.commits.insert(id.to_owned(), entry);
    }

    fn respond(&mut self, request: &Request) -> ResponseTemplate {
        let body: Value = request.body_json().unwrap();
        let vars = &body["variables"];
        let id = vars["id"].as_str().unwrap();

        if body["query"]
            .as_str()
            .unwrap()
            .contains("update_step_execution")
        {
            if vars["status"] != "in_progress" {
                self.update_requests.push(vars.clone());

                if self.commits.contains_key(id) {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "data": null,
                        "errors": [{"message": "committed result conflict"}]
                    }));
                }

                match &self.update_mode {
                    UpdateMode::Accept => {
                        self.commits.insert(id.to_owned(), vars.clone());
                        return acknowledge_execution(request);
                    }
                    UpdateMode::Transient(status) => {
                        return ResponseTemplate::new(*status)
                            .set_body_string("service unavailable");
                    }
                    UpdateMode::RejectGraphql(message) => {
                        return ResponseTemplate::new(200).set_body_json(json!({
                            "data": null,
                            "errors": [{"message": message}]
                        }));
                    }
                }
            }

            if self.commits.contains_key(id) {
                return ResponseTemplate::new(200).set_body_json(json!({
                    "data": null,
                    "errors": [{"message": "committed result conflict"}]
                }));
            }

            return acknowledge_execution(request);
        }

        // `read_mode` scripts execution reads, not the check before launch.
        if body["query"]
            .as_str()
            .unwrap()
            .contains("GetTaskPlacementRequirements")
        {
            return ResponseTemplate::new(200).set_body_json(json!({"data": {"task": {
                "placement_requirements": [],
                "project": {"require_capabilities": false},
            }}}));
        }

        self.read_requests.push(id.to_owned());

        match &self.read_mode {
            RemoteReadMode::Unavailable => {
                ResponseTemplate::new(503).set_body_string("read unavailable")
            }
            RemoteReadMode::ActiveStatus(status) => {
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "step_execution": {
                            "id": id,
                            "task_id": vertebrae_core::fixture_id("task"),
                            "workflow_id": vertebrae_core::fixture_id("workflow"),
                            "step_name": id,
                            "inserted_at": "2026-12-12T00:00:00Z",
                            "status": status,
                            "output": null
                        }
                    }
                }))
            }
            RemoteReadMode::MismatchedId { remote_status } => ResponseTemplate::new(200)
                .set_body_json(json!({
                    "data": {
                        "step_execution": {
                            "id": vertebrae_core::fixture_id("different-execution"),
                            "task_id": vertebrae_core::fixture_id("task"),
                            "workflow_id": vertebrae_core::fixture_id("workflow"),
                            "step_name": id,
                            "inserted_at": "2026-12-12T00:00:00Z",
                            "status": remote_status,
                            "output": null
                        }
                    }
                })),
            RemoteReadMode::Normal => {
                let terminal = self.commits.get(id);
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "step_execution": {
                            "id": id,
                            "task_id": vertebrae_core::fixture_id("task"),
                            "workflow_id": vertebrae_core::fixture_id("workflow"),
                            "step_name": id,
                            "inserted_at": "2026-12-12T00:00:00Z",
                            "status": terminal.map_or(json!("in_progress"), |v| v["status"].clone()),
                            "output": terminal.and_then(|v| v.get("output"))
                        }
                    }
                }))
            }
        }
    }
}

#[derive(Clone, Default)]
struct CapturedLogs(Arc<Mutex<Vec<u8>>>);

impl CapturedLogs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl std::io::Write for CapturedLogs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLogs {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn cancellation_followed_by_interrupted_executor_preserves_remote_cancelled_status() {
    exercise_cancellation("cancel-recovery", false, false).await;
}

#[tokio::test]
async fn cancellation_during_read_outage_recovers_after_restart_without_mutations() {
    exercise_cancellation("cancel-outage", true, false).await;
}

#[tokio::test]
async fn individual_cancel_finalizes_once_after_executor_cleanup() {
    exercise_cancellation("cancel-individual", false, true).await;
    exercise_cancellation("cancel-individual-outage", true, true).await;
}

/// A script execution that runs until it is cancelled, on a scripted Sacrum.
struct HangingExecution {
    id: String,
    root: tempfile::TempDir,
    server: wiremock::MockServer,
    backend: Arc<Mutex<ReconciliationBackend>>,
    actor: ActorRef<ProjectMessage>,
    handle: tokio::task::JoinHandle<()>,
}

impl HangingExecution {
    async fn start(project: &str, read_mode: RemoteReadMode) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("receipts");
        let server = session_log_server(|_| {}).await;
        let backend = Arc::new(Mutex::new(ReconciliationBackend {
            read_mode,
            ..ReconciliationBackend::default()
        }));
        let responder = Arc::clone(&backend);
        Mock::given(method("POST"))
            .respond_with(move |r: &Request| responder.lock().unwrap().respond(r))
            .mount(&server)
            .await;
        let worker = Arc::new(ScriptWorker::with_host_api(
            crate::script_worker::test_support::hanging_host_api(),
        ));
        let mut config = test_execute_config(&server, worker, dir.clone());
        config.project_id = project.into();
        config.project_root = root.path().into();
        let (actor, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();

        let id = vertebrae_core::fixture_id("cancel-A");
        let mut payload = execute_payload();
        payload["id"] = json!(id);
        payload["script"] = json!("test::hang()");
        actor
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                payload,
            )))
            .unwrap();
        wait_until(|| {
            std::fs::read(dir.join(format!("{id}.json")))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok())
                .is_some_and(|receipt| matches!(receipt, Receipt::Started))
        })
        .await;
        Self {
            id,
            root,
            server,
            backend,
            actor,
            handle,
        }
    }

    fn cancel(&self) {
        self.actor
            .cast(ProjectMessage::CancelStep {
                step_execution_id: self.id.clone(),
                task_id: vertebrae_core::fixture_id("execute-task"),
            })
            .unwrap();
    }
}

/// The daemon's own `in_progress` update can replace `cancelling` on Sacrum,
/// and Sacrum can be unreachable when the executor ends. Either way the
/// cancellation is delivered once, without a restart.
#[tokio::test]
async fn cancellation_is_delivered_when_sacrum_reads_in_progress_or_was_unreachable() {
    for (project, read_mode) in [
        (
            "cancel-overwritten",
            RemoteReadMode::ActiveStatus("in_progress"),
        ),
        ("cancel-unreachable", RemoteReadMode::Unavailable),
    ] {
        let execution = HangingExecution::start(project, read_mode).await;
        let backend = &execution.backend;
        let dir = execution.root.path().join("receipts");
        execution.cancel();
        wait_until(|| !backend.lock().unwrap().read_requests.is_empty()).await;
        backend.lock().unwrap().read_mode = RemoteReadMode::ActiveStatus("in_progress");

        // No message is sent: the supervisor's own timer has to retry.
        reach_recovery_timer(&execution.actor).await;
        wait_until(|| acknowledged(&dir, "cancel-A")).await;

        execution.actor.stop(None);
        execution.handle.await.unwrap();
        let backend = backend.lock().unwrap();
        assert_eq!(backend.update_requests.len(), 1, "{project}");
        assert_eq!(
            backend.update_requests[0]["status"], "cancelled",
            "{project}"
        );
    }
}

async fn exercise_cancellation(project: &str, read_outage: bool, individual: bool) {
    let execution = HangingExecution::start(
        project,
        if read_outage {
            RemoteReadMode::Unavailable
        } else {
            RemoteReadMode::Normal
        },
    )
    .await;
    let dir = execution.root.path().join("receipts");

    let read_mode = if individual {
        RemoteReadMode::ActiveStatus("cancelling")
    } else {
        execution
            .backend
            .lock()
            .unwrap()
            .commit_terminal(&execution.id, "cancelled", None);
        RemoteReadMode::Normal
    };
    if !read_outage {
        execution.backend.lock().unwrap().read_mode = read_mode.clone();
    }

    execution.cancel();
    let HangingExecution {
        id: exec_id,
        root: temp,
        server,
        backend,
        actor,
        handle,
    } = execution;

    let (actor, handle) = if read_outage {
        wait_until(|| !backend.lock().unwrap().read_requests.is_empty()).await;
        actor.stop(None);
        handle.await.unwrap();
        assert!(matches!(
            Receipts::open(dir.clone()).unwrap().read(&exec_id).unwrap(),
            Some(Receipt::Pending(params)) if params.status == ExecutionStatus::Cancelled
        ));
        backend.lock().unwrap().read_mode = read_mode;
        let mut config =
            test_execute_config(&server, Arc::new(ScriptWorker::default()), dir.clone());
        config.project_id = project.into();
        config.project_root = temp.path().into();
        Actor::spawn(None, ProjectSupervisor, config).await.unwrap()
    } else {
        (actor, handle)
    };

    wait_until(|| acknowledged(&dir, "cancel-A")).await;

    recover(&actor, 3).await;

    actor.stop(None);
    handle.await.unwrap();

    let backend = backend.lock().unwrap();
    assert_eq!(backend.commits[&exec_id]["status"], "cancelled");
    assert_eq!(backend.update_requests.len(), usize::from(individual));
    if individual {
        assert_eq!(backend.update_requests[0]["status"], "cancelled");
    }
}

#[tokio::test]
async fn restart_with_pending_failure_and_conflicting_remote_terminal_logs_once_and_acknowledges() {
    for (label, remote_status, rejection_message) in [
        (
            "cancelled",
            "cancelled",
            "opaque rejection without keywords",
        ),
        ("completed", "completed", "already committed"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("receipts");
        let exec_id = vertebrae_core::fixture_id(label);

        {
            let mut receipts = Receipts::open(dir.clone()).unwrap();
            let pending = UpdateExecutionStatusParams::new(ExecutionStatus::Failed)
                .with_output("Interrupted");
            assert!(receipts.record(&exec_id, &pending).unwrap());
        }

        let server = session_log_server(|_| {}).await;
        let backend = Arc::new(Mutex::new(ReconciliationBackend {
            update_mode: UpdateMode::RejectGraphql(rejection_message.to_owned()),
            ..ReconciliationBackend::default()
        }));
        backend
            .lock()
            .unwrap()
            .commit_terminal(&exec_id, remote_status, Some("remote outcome"));

        let responder = Arc::clone(&backend);
        Mock::given(method("POST"))
            .respond_with(move |r: &Request| responder.lock().unwrap().respond(r))
            .mount(&server)
            .await;

        let config = || {
            let mut config =
                test_execute_config(&server, Arc::new(ScriptWorker::default()), dir.clone());
            config.project_id = format!("restart-{label}");
            config.project_root = temp.path().into();
            config
        };

        let logs = CapturedLogs::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let (actor, handle) = Actor::spawn(None, ProjectSupervisor, config())
            .await
            .unwrap();

        wait_until(|| acknowledged(&dir, label)).await;

        recover(&actor, 3).await;

        actor.stop(None);
        handle.await.unwrap();

        let updates_after_first_restart = backend.lock().unwrap().update_requests.len();
        assert_eq!(updates_after_first_restart, 1);

        let (actor, handle) = Actor::spawn(None, ProjectSupervisor, config())
            .await
            .unwrap();
        recover(&actor, 1).await;
        actor.stop(None);
        handle.await.unwrap();

        let backend = backend.lock().unwrap();
        assert_eq!(backend.commits[&exec_id]["status"], remote_status);
        assert_eq!(backend.update_requests.len(), 1);
        assert!(!temp.path().join("markers").exists());

        let discrepancy_logs = logs
            .text()
            .lines()
            .filter(|line| {
                line.contains("conflicts with terminal remote status") && line.contains(&exec_id)
            })
            .count();
        assert_eq!(
            discrepancy_logs,
            1,
            "expected exactly one discrepancy log for {label}, got:\n{}",
            logs.text()
        );
    }
}

#[tokio::test]
async fn pending_result_retained_across_transient_active_unavailable_and_mismatched_id_then_delivers()
 {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("receipts");
    let server = session_log_server(|_| {}).await;
    let backend = Arc::new(Mutex::new(ReconciliationBackend {
        update_mode: UpdateMode::Transient(503),
        read_mode: RemoteReadMode::Normal,
        ..ReconciliationBackend::default()
    }));

    let responder = Arc::clone(&backend);
    Mock::given(method("POST"))
        .respond_with(move |r: &Request| responder.lock().unwrap().respond(r))
        .mount(&server)
        .await;

    let mut config = test_execute_config(&server, Arc::new(ScriptWorker::default()), dir.clone());
    config.project_id = "retain-pending".into();
    config.project_root = temp.path().into();

    let (actor, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();

    dispatch(&actor, "retain-A");
    wait_until(|| backend.lock().unwrap().update_requests.len() == 1).await;
    assert!(!acknowledged(&dir, "retain-A"));

    let retention_cases = [
        (
            UpdateMode::RejectGraphql("temporary conflict".into()),
            RemoteReadMode::ActiveStatus("in_progress"),
        ),
        (
            UpdateMode::RejectGraphql("temporary conflict".into()),
            RemoteReadMode::ActiveStatus("cancelling"),
        ),
        (
            UpdateMode::RejectGraphql("temporary conflict".into()),
            RemoteReadMode::Unavailable,
        ),
        (
            UpdateMode::RejectGraphql("temporary conflict".into()),
            RemoteReadMode::MismatchedId {
                remote_status: "cancelled",
            },
        ),
    ];

    let mut expected_updates = 1;
    let mut expected_reads = 0;

    for (update_mode, read_mode) in retention_cases {
        {
            let mut state = backend.lock().unwrap();
            state.update_mode = update_mode;
            state.read_mode = read_mode;
        }

        expected_updates += 1;
        expected_reads += 1;
        actor.cast(ProjectMessage::RecoverReceipts).unwrap();

        wait_until(|| {
            let state = backend.lock().unwrap();
            state.update_requests.len() == expected_updates
                && state.read_requests.len() == expected_reads
        })
        .await;

        assert!(!acknowledged(&dir, "retain-A"));
    }

    {
        let mut state = backend.lock().unwrap();
        state.update_mode = UpdateMode::Accept;
        state.read_mode = RemoteReadMode::Normal;
    }

    actor.cast(ProjectMessage::RecoverReceipts).unwrap();
    wait_until(|| acknowledged(&dir, "retain-A")).await;

    actor.stop(None);
    handle.await.unwrap();

    let exec_id = vertebrae_core::fixture_id("retain-A");
    let backend = backend.lock().unwrap();
    assert_eq!(backend.commits[&exec_id]["status"], "completed");
    assert_eq!(backend.commits[&exec_id]["output"], "0");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("markers")).unwrap(),
        "retain-A\n"
    );
}

#[hegel::test(test_cases = 64)]
fn reconciliation_model_only_settles_verified_terminal_same_execution(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let error_kind = tc.draw(gs::integers::<u8>().max_value(7));
    let error_message = tc.draw(gs::from_regex("[a-zA-Z0-9 _:-]{0,40}"));
    let remote_kind = tc.draw(gs::integers::<u8>().max_value(9));

    use vertebrae_core::error::ServiceError;

    let expected_id = vertebrae_core::fixture_id("prop-exec");
    let other_id = vertebrae_core::fixture_id("prop-other");

    let (error, expected_transient) = match error_kind {
        0 => (ServiceError::network_error(error_message), true),
        1 => (ServiceError::api_error(408, error_message), true),
        2 => (ServiceError::api_error(429, error_message), true),
        3 => (ServiceError::api_error(503, error_message), true),
        4 => (ServiceError::api_error(500, error_message), true),
        5 => (ServiceError::invalid_input(error_message), false),
        6 => (ServiceError::validation_failed(error_message), false),
        _ => (ServiceError::api_error(409, error_message), false),
    };

    let (remote_json, expected_match) = match remote_kind {
        0 => (None, RemoteExecutionMatch::Unverified),
        1 => (
            Some(json!({
                "id": null,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "cancelled"
            })),
            RemoteExecutionMatch::Unverified,
        ),
        2 => (
            Some(json!({
                "id": other_id,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "cancelled"
            })),
            RemoteExecutionMatch::Unverified,
        ),
        3 => (
            Some(json!({
                "id": expected_id,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "in_progress"
            })),
            RemoteExecutionMatch::Active,
        ),
        4 => (
            Some(json!({
                "id": expected_id,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "cancelling"
            })),
            RemoteExecutionMatch::Cancelling,
        ),
        5 => (
            Some(json!({
                "id": expected_id,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "pending"
            })),
            RemoteExecutionMatch::Active,
        ),
        6 => (
            Some(json!({
                "id": expected_id,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "entered"
            })),
            RemoteExecutionMatch::Active,
        ),
        7 => (
            Some(json!({
                "id": expected_id,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "completed"
            })),
            RemoteExecutionMatch::Terminal(ExecutionStatus::Completed),
        ),
        8 => (
            Some(json!({
                "id": expected_id,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "failed"
            })),
            RemoteExecutionMatch::Terminal(ExecutionStatus::Failed),
        ),
        _ => (
            Some(json!({
                "id": expected_id,
                "task_id": vertebrae_core::fixture_id("task"),
                "workflow_id": vertebrae_core::fixture_id("workflow"),
                "step_name": "step",
                "inserted_at": "2026-12-12T00:00:00Z",
                "status": "cancelled"
            })),
            RemoteExecutionMatch::Terminal(ExecutionStatus::Cancelled),
        ),
    };

    let remote: Option<vertebrae_core::StepExecution> =
        remote_json.map(|value| serde_json::from_value(value).unwrap());

    let failure = classify_delivery_error(&error);
    let evaluated = evaluate_remote_execution(&expected_id, remote.as_ref());

    assert_eq!(failure == DeliveryFailure::Transient, expected_transient);
    assert_eq!(evaluated, expected_match);

    let should_settle = failure == DeliveryFailure::Rejected
        && matches!(evaluated, RemoteExecutionMatch::Terminal(_));
    let oracle_settle =
        !expected_transient && matches!(expected_match, RemoteExecutionMatch::Terminal(_));
    assert_eq!(should_settle, oracle_settle);
}
