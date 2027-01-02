use super::*;

pub(super) fn execute_payload() -> serde_json::Value {
    serde_json::json!({
        "id": vertebrae_core::fixture_id("execute-attempt"),
        "task_id": vertebrae_core::fixture_id("execute-task"),
        "project_id": vertebrae_core::fixture_id("execute-project"),
        "step_type": "execute",
        "version": 1,
        "script": "#{ name: execution.previous_output.name, total: execution.previous_output.quantity * execution.previous_output.unit_price }",
        "context": {"task":{},"execution":{"previous_output":{"name":"example","quantity":3,"unit_price":12}},"inputs":{},"steps":{},"workflow":{},"artifacts":{}},
        "output_schema": {"type":"object","required":["name","total"]}
    })
}

pub(super) fn msg(topic: &str, event: &str, payload: serde_json::Value) -> PhoenixMessage {
    PhoenixMessage {
        join_ref: None,
        msg_ref: None,
        topic: topic.to_string(),
        event: event.to_string(),
        payload,
    }
}

pub(super) fn test_execute_config(
    server: &wiremock::MockServer,
    worker: Arc<ScriptWorker>,
    receipt_dir: PathBuf,
) -> ProjectConfig {
    use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
    let services = Arc::new(GraphqlClient::new(SacrumConfig::new(
        server.uri(),
        "token".into(),
        vertebrae_core::fixture_id("execute-project"),
    )));
    let capabilities = Arc::new(DaemonCapabilities {
        platform: crate::HostPlatform::current(),
        harnesses: HashMap::new(),
        provider_binaries: crate::helpers::ProviderBinaries {
            anthropic: None,
            openai: None,
        },
        shell_path: String::new(),
        installed_skills_roots: Vec::new(),
        installed_skills_diagnostic: None,
        claude_plugin_dir: vertebrae_installer::ClaudePluginDirResolution {
            plugin_root: None,
            warning: None,
        },
        typesafe_api_key: None,
        typesafe_api_key_secret: None,
        typesafe_base_url: None,
        typesafe_url: None,
        provider_config_path: None,
        resource_limits: Some(Default::default()),
        capability_checks: Some(Default::default()),
        logins: Arc::default(),
        provider_profiles: Default::default(),
    });
    ProjectConfig {
        receipt_dir,
        project_id: format!("execute-project-{}", uuid::Uuid::new_v4()),
        services,
        project_root: PathBuf::from("/nonexistent/provider/root"),
        capabilities,
        script_worker: worker,
        harness_startups: Arc::default(),
        resources: Arc::default(),
    }
}

pub(super) fn acknowledge_execution(request: &wiremock::Request) -> wiremock::ResponseTemplate {
    let body: serde_json::Value = request.body_json().unwrap();
    wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "data": {"update_step_execution": {"id": body["variables"]["id"], "status": body["variables"]["status"]}}
    }))
}

pub(super) async fn execution_server() -> wiremock::MockServer {
    use wiremock::{
        Mock, MockServer,
        matchers::{method, path},
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(acknowledge_execution)
        .mount(&server)
        .await;
    server
}

pub(super) async fn provider_execution_server() -> wiremock::MockServer {
    provider_execution_server_with_logs(|_| {}).await
}

pub(super) async fn provider_execution_server_with_logs(
    on_log: impl Fn(&wiremock::Request) + Send + Sync + 'static,
) -> wiremock::MockServer {
    use wiremock::{
        Mock,
        matchers::{method, path},
    };
    let server = session_log_server(on_log).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(acknowledge_execution)
        .with_priority(2)
        .mount(&server)
        .await;
    server
}

pub(super) async fn session_log_server(
    on_log: impl Fn(&wiremock::Request) + Send + Sync + 'static,
) -> wiremock::MockServer {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_string_contains, method, path},
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("create_session_log"))
        .respond_with(move |request: &wiremock::Request| {
            on_log(request);
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {"create_session_log": {"id": vertebrae_core::fixture_id("log-1")}}
            }))
        })
        .with_priority(1)
        .mount(&server)
        .await;
    server
}

pub(super) async fn execution_requests(
    server: &wiremock::MockServer,
    count: usize,
) -> Vec<serde_json::Value> {
    execution_updates(server, |updates| updates.len() >= count).await
}

pub(super) async fn execution_updates(
    server: &wiremock::MockServer,
    done: impl Fn(&[serde_json::Value]) -> bool,
) -> Vec<serde_json::Value> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let updates: Vec<serde_json::Value> = server
                .received_requests()
                .await
                .unwrap()
                .into_iter()
                .map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).unwrap())
                .filter(|b| {
                    b["query"]
                        .as_str()
                        .is_some_and(|q| q.contains("update_step_execution"))
                })
                .map(|b| b["variables"].clone())
                .collect();
            if done(&updates) {
                return updates;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected execution updates did not arrive")
}

pub(super) async fn wait_for_cancellation_read(server: &wiremock::MockServer) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if server.received_requests().await.unwrap().iter().any(|r| {
                let body: serde_json::Value = r.body_json().unwrap();
                body["query"].as_str().unwrap().contains("GetExecution")
            }) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancellation was not reconciled");
}

pub(super) async fn wait_for(what: &str, mut reached: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !reached() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

pub(super) async fn wait_for_file(path: &std::path::Path) {
    wait_for(&path.display().to_string(), || path.exists()).await;
}

/// Waits until the project has handled everything sent to it so far.
pub(super) async fn handled(project: &ActorRef<ProjectMessage>) {
    let answer = project.call(ProjectMessage::Barrier, None);
    let answer = tokio::time::timeout(Duration::from_secs(10), answer).await;
    answer.unwrap().unwrap().unwrap();
}

pub(super) fn native_session_ids(updates: &[serde_json::Value]) -> Vec<&str> {
    updates
        .iter()
        .filter_map(|u| {
            u.get("native_session_id")
                .and_then(serde_json::Value::as_str)
        })
        .collect()
}

pub(super) fn assert_rejected_as_busy(second: &[serde_json::Value]) {
    assert_eq!(second.len(), 1, "{second:?}");
    assert_eq!(second[0]["status"], "failed");
    assert!(
        second[0]["output"]
            .as_str()
            .unwrap_or_default()
            .contains("already running a turn"),
        "{second:?}"
    );
}

/// Stops Tokio's clock until dropped, while sockets and processes go on.
///
/// A paused clock skips ahead whenever the runtime is idle, except during
/// blocking work. So blocking work is kept running, but not forever: if a test
/// hangs, the clock skips ahead after all and the test's timeouts expire.
pub(super) struct FrozenClock {
    _hold: std::sync::mpsc::Sender<()>,
}

impl FrozenClock {
    pub(super) fn start() -> Self {
        let (hold, released) = std::sync::mpsc::channel::<()>();
        tokio::task::spawn_blocking(move || released.recv_timeout(Duration::from_secs(30)));
        tokio::time::pause();
        Self { _hold: hold }
    }
}

impl Drop for FrozenClock {
    fn drop(&mut self) {
        tokio::time::resume();
    }
}
