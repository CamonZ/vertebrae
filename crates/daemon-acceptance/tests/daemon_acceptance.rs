mod steps;
mod support;

pub(crate) fn id<K>(text: &str) -> vertebrae_core::Id<K> {
    text.parse().expect("Sacrum IDs are UUIDs")
}

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cucumber::World;
use tokio::process::Command;
use vertebrae_core::StepExecution;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::MockServer;

use support::standalone_daemon::StandaloneDaemon;

#[derive(World)]
#[world(init = Self::new)]
pub struct DaemonWorld {
    pub vtb_binary: PathBuf,
    pub env: HashMap<String, String>,

    pub sacrum_url: String,
    pub sacrum_token: String,
    pub mock_output_dir: PathBuf,

    pub project_id: Option<String>,
    pub workflow_id: Option<String>,
    pub step_id: Option<String>,
    pub task_id: Option<String>,
    pub execution_id: Option<String>,

    pub created_task_ids: Vec<String>,
    pub created_workflow_ids: Vec<String>,
    pub created_project_ids: Vec<String>,
    pub created_daemon_ids: Vec<String>,

    pub daemon_id: Option<String>,
    pub daemon_providers: String,

    // Parent/child orchestration scenario state.
    pub parent_workflow_id: Option<String>,
    pub child_workflow_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub intermediate_task_id: Option<String>,
    pub child_task_ids: Vec<String>,
    pub grandchild_task_ids: Vec<String>,

    // Rhai host-read scenario fixtures, by role.
    pub fixture_ids: HashMap<String, String>,

    pub last_stdout: String,
    pub last_stderr: String,
    pub last_exit_code: i32,

    pub last_execution: Option<PolledExecution>,

    pub graphql_client: Option<Arc<GraphqlClient>>,

    pub feature_slug: String,
    pub scenario_slug: String,

    pub vtb_daemon_binary: PathBuf,
    pub daemon: Option<StandaloneDaemon>,
    /// A second daemon with its own home, for scenarios that need two.
    pub peer_daemon: Option<StandaloneDaemon>,
    /// Put the account token in new daemon homes, as a signed-in GUI user has.
    /// The local API needs it to reach Sacrum.
    pub daemon_has_account_token: bool,
    /// Bind new daemon homes to their own location when they enroll.
    pub daemon_binds_location: bool,
    pub capture_dir: PathBuf,
    pub managed_plugin_root: Option<PathBuf>,
    pub typesafe_server: Option<MockServer>,
    /// Credential state observed by the renewal scenarios.
    pub renewal: steps::credential_renewal::RenewalObservations,
    /// Connections and endpoints used by the local API scenarios.
    pub local_api: steps::local_api::LocalApiState,
    /// Conversations and anchors used by the review discussion scenarios.
    pub review_discussions: steps::review_discussions::ReviewDiscussionState,
    /// Repository and anchor used by the review anchor scenarios.
    pub review_anchors: steps::review_anchors::ReviewAnchorState,
    /// Projects and chats used by the local chat scenarios.
    pub local_chat: steps::local_chat::LocalChatState,
    /// Where new daemon homes reach Sacrum, when not at `sacrum_url`.
    pub daemon_sacrum_url: Option<String>,
    /// Entities changed by the realtime scenarios.
    pub realtime: steps::realtime_changes::RealtimeState,

    /// The run tree read by the run history scenario.
    pub run_history: Option<steps::run_history::History>,
    /// Records observed by the run log scenarios.
    pub run_logs: steps::run_logs::RunLogState,
    /// Projects, daemons and discussions of the review sync scenarios.
    pub review_sync: Option<steps::review_sync::ReviewSync>,

    /// The gate run and chat used by the human input scenarios.
    pub human_gate: steps::human_input_gate::GateState,

    /// The daemon and credentials issued by the fleet scenarios.
    pub fleet: steps::fleet::FleetState,
    /// Results of the project initialization scenarios.
    pub project_init: steps::project_init::ProjectInitState,
    /// Installations and tickets of the distributed execution scenarios.
    pub distributed: Option<steps::distributed_execution::Distributed>,
}

impl std::fmt::Debug for DaemonWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DaemonWorld")
            .field("project_id", &self.project_id)
            .field("workflow_id", &self.workflow_id)
            .field("task_id", &self.task_id)
            .field("execution_id", &self.execution_id)
            .field("last_exit_code", &self.last_exit_code)
            .finish()
    }
}

impl DaemonWorld {
    fn new() -> Self {
        let sacrum_url =
            std::env::var("VTB_URL").unwrap_or_else(|_| "http://localhost:4000".to_string());
        let sacrum_token = std::env::var("VTB_TOKEN").unwrap_or_default();
        let mock_output_dir = PathBuf::from(
            std::env::var("MOCK_OUTPUT_DIR").unwrap_or_else(|_| "/mocks".to_string()),
        );
        let vtb_binary = PathBuf::from(
            std::env::var("VTB_BINARY").unwrap_or_else(|_| "/app/target/debug/vtb".to_string()),
        );
        let vtb_daemon_binary = PathBuf::from(
            std::env::var("VTB_DAEMON_BINARY")
                .unwrap_or_else(|_| "/app/target/debug/vtb-daemon".to_string()),
        );

        Self {
            vtb_binary,
            env: HashMap::new(),
            sacrum_url,
            sacrum_token,
            mock_output_dir,
            project_id: None,
            workflow_id: None,
            step_id: None,
            task_id: None,
            execution_id: None,
            created_task_ids: Vec::new(),
            created_workflow_ids: Vec::new(),
            created_project_ids: Vec::new(),
            created_daemon_ids: Vec::new(),
            daemon_id: None,
            daemon_providers: String::new(),
            parent_workflow_id: None,
            child_workflow_id: None,
            parent_task_id: None,
            intermediate_task_id: None,
            child_task_ids: Vec::new(),
            grandchild_task_ids: Vec::new(),
            fixture_ids: HashMap::new(),
            last_stdout: String::new(),
            last_stderr: String::new(),
            last_exit_code: 0,
            last_execution: None,
            graphql_client: None,
            feature_slug: "feature".to_string(),
            scenario_slug: "scenario".to_string(),
            vtb_daemon_binary,
            daemon: None,
            peer_daemon: None,
            daemon_has_account_token: false,
            daemon_binds_location: false,
            capture_dir: PathBuf::from(format!(
                "/tmp/daemon-acc-cap-{}",
                uuid::Uuid::new_v4().simple()
            )),
            managed_plugin_root: None,
            typesafe_server: None,
            renewal: Default::default(),
            local_api: Default::default(),
            review_discussions: Default::default(),
            review_anchors: Default::default(),
            local_chat: Default::default(),
            daemon_sacrum_url: None,
            realtime: Default::default(),

            run_history: None,
            run_logs: Default::default(),
            review_sync: None,

            human_gate: Default::default(),

            fleet: Default::default(),
            project_init: Default::default(),
            distributed: None,
        }
    }

    /// Read the argv the mock was invoked with. Fails if the mock hasn't run yet.
    pub fn captured_argv(&self) -> Vec<String> {
        let path = self.capture_dir.join("argv.json");
        let body = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("no captured argv at {}: {e}", path.display()));
        serde_json::from_str(&body).expect("argv.json parses")
    }

    pub fn captured_cwd(&self) -> String {
        let path = self.capture_dir.join("cwd.txt");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("no captured cwd at {}: {e}", path.display()))
    }

    /// Read JSON-RPC requests captured by the mock Codex App Server.
    pub fn captured_codex_requests(&self) -> Vec<serde_json::Value> {
        let path = self.capture_dir.join("codex_requests.jsonl");
        let body = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("no captured Codex requests at {}: {e}", path.display()));
        body.lines()
            .map(|line| serde_json::from_str(line).expect("captured Codex request parses"))
            .collect()
    }

    /// Stop the daemon and remove its home.
    pub async fn stop_daemon(&mut self) {
        self.stop_daemon_process().await;
        self.daemon = None;
    }

    /// Stop the running daemon but keep its home and persisted enrollment.
    pub async fn stop_daemon_process(&mut self) {
        if let Some(daemon) = &mut self.daemon {
            daemon.stop().await;
        }
    }

    pub fn standalone_daemon(&self) -> &StandaloneDaemon {
        self.daemon.as_ref().expect("standalone daemon is enrolled")
    }

    /// Path of `daemon.toml` inside the standalone daemon home (Linux layout).
    pub fn daemon_toml_path(&self) -> PathBuf {
        self.standalone_daemon()
            .home()
            .join(".config/vertebrae/daemon.toml")
    }

    pub fn daemon_log(&self) -> String {
        self.daemon
            .as_ref()
            .map(StandaloneDaemon::log)
            .unwrap_or_default()
    }

    pub async fn start_standalone_daemon(&mut self, daemon_id: &str, enrollment_token: &str) {
        self.start_standalone_daemon_with_projects(daemon_id, enrollment_token, &[])
            .await;
    }

    pub async fn start_standalone_daemon_with_projects(
        &mut self,
        daemon_id: &str,
        enrollment_token: &str,
        projects: &[(&str, &str)],
    ) {
        self.enroll_standalone_daemon(daemon_id, enrollment_token, projects)
            .await;
        self.launch_enrolled_daemon(&Self::registration_logs(projects))
            .await;
    }

    /// Log lines that prove the daemon registered and started every project.
    pub fn registration_logs(projects: &[(&str, &str)]) -> Vec<String> {
        let mut expected = vec!["Standalone daemon identity registered".to_string()];
        expected.extend(projects.iter().flat_map(|(project_id, _)| {
            [
                format!("Registered daemon project mapping {project_id}"),
                format!("ProjectSupervisor starting for project {project_id}"),
            ]
        }));
        expected
    }

    /// Create a standalone home, map `projects`, and run `vtb-daemon enroll`.
    pub async fn enroll_standalone_daemon(
        &mut self,
        daemon_id: &str,
        enrollment_token: &str,
        projects: &[(&str, &str)],
    ) {
        assert!(self.daemon.is_none(), "daemon already running for scenario");
        let daemon = self
            .enroll_daemon_home(daemon_id, enrollment_token, projects)
            .await
            .unwrap_or_else(|output| panic!("standalone enrollment failed: {output}"));
        self.managed_plugin_root = Some(daemon.data_dir());
        self.daemon = Some(daemon);
    }

    /// Enroll a new home that no scenario daemon owns yet. `Err` holds the
    /// output of a refused enrollment.
    pub async fn enroll_daemon_home(
        &self,
        daemon_id: &str,
        enrollment_token: &str,
        projects: &[(&str, &str)],
    ) -> Result<StandaloneDaemon, String> {
        let sacrum_url = self.daemon_sacrum_url.as_ref().unwrap_or(&self.sacrum_url);
        let mut config = format!("[sacrum]\nurl = \"{sacrum_url}\"\n");
        if self.daemon_has_account_token {
            config.push_str(&format!("token = \"{}\"\n", self.sacrum_token));
        }
        for (index, (project_id, project_path)) in projects.iter().enumerate() {
            config.push_str(&format!(
                "\n[projects.\"project-{index}\"]\nid = \"{project_id}\"\npath = \"{project_path}\"\n"
            ));
        }
        config.push_str(&self.daemon_providers);
        StandaloneDaemon::enroll(
            &self.vtb_daemon_binary,
            sacrum_url,
            daemon_id,
            enrollment_token,
            self.daemon_binds_location,
            &config,
        )
        .await
    }

    /// Start `vtb-daemon` against the enrolled home and wait until every
    /// `expected` log line appears. An empty list only waits for spawn.
    pub async fn launch_enrolled_daemon(&mut self, expected: &[String]) {
        let mut daemon = self.daemon.take().expect("standalone daemon is enrolled");
        daemon
            .launch(
                |command| self.configure_daemon(command, &self.capture_dir),
                expected,
            )
            .await;
        self.daemon = Some(daemon);
    }

    /// Enroll and start a second daemon with its own home and mock captures.
    pub async fn start_peer_daemon(
        &mut self,
        daemon_id: &str,
        enrollment_token: &str,
        projects: &[(&str, &str)],
    ) {
        self.enroll_peer_daemon(daemon_id, enrollment_token, projects)
            .await;
        self.launch_peer_daemon(&Self::registration_logs(projects))
            .await;
    }

    /// Create the peer's home without starting it.
    pub async fn enroll_peer_daemon(
        &mut self,
        daemon_id: &str,
        enrollment_token: &str,
        projects: &[(&str, &str)],
    ) {
        assert!(self.peer_daemon.is_none(), "peer daemon already enrolled");
        let peer = self
            .enroll_daemon_home(daemon_id, enrollment_token, projects)
            .await
            .unwrap_or_else(|output| panic!("standalone enrollment failed: {output}"));
        self.peer_daemon = Some(peer);
    }

    /// Start the enrolled peer and wait until every `expected` log line
    /// appears. An empty list only waits for spawn.
    pub async fn launch_peer_daemon(&mut self, expected: &[String]) {
        let mut peer = self.peer_daemon.take().expect("peer daemon is enrolled");
        let capture_dir = peer.home().join("mock-captures");
        peer.launch(
            |command| self.configure_daemon(command, &capture_dir),
            expected,
        )
        .await;
        self.peer_daemon = Some(peer);
    }

    fn configure_daemon(&self, command: &mut Command, capture_dir: &Path) {
        command
            .envs(&self.env)
            .env(
                "CLAUDE_CODE_PATH",
                std::env::var("CLAUDE_CODE_PATH").unwrap_or_default(),
            )
            .env(
                "CODEX_PATH",
                std::env::var("CODEX_PATH").unwrap_or_default(),
            )
            .env("MOCK_OUTPUT_DIR", &self.mock_output_dir)
            .env("MOCK_CAPTURE_DIR", capture_dir);
        if let Some(url) = &self.daemon_sacrum_url {
            // The runner's own VTB_URL would override the daemon's config.
            command.env("VTB_URL", url);
        }
    }

    pub async fn wait_for_daemon_online(&self, daemon_id: &str) {
        let client = self
            .graphql_client
            .as_ref()
            .expect("graphql client configured")
            .clone();
        let service = (*client).clone();
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut last_observation = String::from("no daemon snapshot");

        loop {
            if let Ok(Some(daemon)) = service.get_daemon(daemon_id).await {
                last_observation = format!("{daemon:?}");
                if daemon.connection_status.as_deref() == Some("online") {
                    return;
                }
            }
            if Instant::now() >= deadline {
                panic!("daemon {daemon_id} did not become online within 30s: {last_observation}");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn wait_for_daemon_offline(&self, daemon_id: &str) {
        let client = self
            .graphql_client
            .as_ref()
            .expect("graphql client configured")
            .clone();
        let service = (*client).clone();
        let deadline = Instant::now() + Duration::from_secs(30);

        loop {
            let online = service
                .get_daemon(daemon_id)
                .await
                .ok()
                .flatten()
                .and_then(|daemon| daemon.connection_status)
                .is_some_and(|status| status == "online");
            if !online || Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn run_vtb(&mut self, args: &[&str]) {
        let output = Command::new(&self.vtb_binary)
            .args(args)
            .envs(&self.env)
            .output()
            .await
            .expect("failed to invoke vtb");
        self.last_stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        self.last_stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        self.last_exit_code = output.status.code().unwrap_or(-1);
    }

    pub async fn run_vtb_json(&mut self, args: &[&str]) -> Option<serde_json::Value> {
        let mut full = vec!["--json"];
        full.extend_from_slice(args);
        self.run_vtb(&full).await;
        if self.last_exit_code == 0 {
            serde_json::from_str(&self.last_stdout).ok()
        } else {
            None
        }
    }

    pub fn assert_vtb_ok(&self, context: &str) {
        assert_eq!(
            self.last_exit_code, 0,
            "{context} failed: stdout={} stderr={}",
            self.last_stdout, self.last_stderr
        );
    }

    pub async fn run_vtb_ok(&mut self, args: &[&str], context: &str) {
        self.run_vtb(args).await;
        self.assert_vtb_ok(context);
    }

    pub fn graphql(&self) -> Arc<GraphqlClient> {
        self.graphql_client
            .as_ref()
            .expect("graphql_client not configured")
            .clone()
    }

    pub async fn create_workflow(&mut self, prefix: &str, extra: &[&str]) -> String {
        let name = format!("daemon-acc-{prefix}-{}", uuid::Uuid::new_v4().simple());
        let mut args = vec!["workflow", "add", &name];
        args.extend_from_slice(extra);
        self.run_vtb_ok(&args, "workflow add").await;

        let id = self
            .last_stdout
            .trim()
            .strip_prefix("Created workflow: ")
            .unwrap_or_else(|| panic!("unexpected workflow output: {}", self.last_stdout))
            .trim()
            .to_string();
        self.created_workflow_ids.push(id.clone());
        id
    }

    pub async fn add_step_ok(&mut self, workflow_id: &str, name: &str, extra: &[&str]) -> String {
        let mut args = vec!["step", "add", name, "--workflow", workflow_id];
        args.extend_from_slice(extra);
        self.run_vtb_ok(&args, &format!("step add {name}")).await;
        self.last_stdout
            .trim()
            .strip_prefix("Created step: ")
            .unwrap_or_else(|| panic!("unexpected step add output: {}", self.last_stdout))
            .trim()
            .to_string()
    }

    pub async fn update_step_ok(&mut self, step_id: &str, extra: &[&str]) {
        let mut args = vec!["step", "update", step_id];
        args.extend_from_slice(extra);
        self.run_vtb_ok(&args, "step update").await;
    }

    pub async fn assign_workflow(&mut self, task_id: &str, workflow_id: &str) {
        self.run_vtb_ok(
            &["workflow", "assign", task_id, workflow_id],
            "workflow assign",
        )
        .await;
    }

    pub async fn step_id_by_name(&mut self, workflow_id: &str, name: &str) -> String {
        let steps = self
            .run_vtb_json(&["step", "list", workflow_id])
            .await
            .expect("step list JSON");
        steps
            .as_array()
            .expect("step list is an array")
            .iter()
            .find(|step| step["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("step {name:?} not found in {steps}"))["id"]
            .as_str()
            .expect("step id")
            .to_string()
    }

    /// Return the most recently inserted step_execution for `task_id`, or an
    /// error message if none is found or the query fails.
    pub async fn latest_execution_id(&self, task_id: &str) -> Result<String, String> {
        let client = self
            .graphql_client
            .as_ref()
            .ok_or("graphql_client not configured")?;
        let query = vertebrae_sacrum_client::client::with_fragments(
            vertebrae_sacrum_client::queries::executions::LIST_EXECUTIONS,
            &[vertebrae_sacrum_client::queries::executions::EXECUTION_FIELDS],
        );
        let resp: serde_json::Value = client
            .execute(
                &query,
                serde_json::json!({ "task_id": task_id }),
                "step_executions",
            )
            .await
            .map_err(|e| format!("list_executions failed: {e}"))?;
        let arr = resp
            .as_array()
            .ok_or_else(|| format!("step_executions response is not an array: {resp}"))?;
        let newest = arr
            .iter()
            .max_by_key(|e| e["inserted_at"].as_str().unwrap_or("").to_string())
            .ok_or_else(|| "no step_executions for task".to_string())?;
        newest["id"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| format!("execution missing id: {newest}"))
    }

    pub fn mock_response(&self, step_label: &str) -> daemon_acceptance::MockResponse {
        daemon_acceptance::MockResponse::new(
            self.mock_output_dir.clone(),
            &self.feature_slug,
            &self.scenario_slug,
            step_label,
        )
    }

    /// Poll the `step_execution` GraphQL node for `execution_id` until its
    /// `status` matches one of `target_statuses` or `timeout` elapses.
    pub async fn poll_execution(
        &self,
        execution_id: &str,
        target_statuses: &[&str],
        timeout: Duration,
    ) -> Result<PolledExecution, String> {
        let client = self
            .graphql_client
            .as_ref()
            .ok_or("graphql_client not configured")?
            .clone();

        let deadline = Instant::now() + timeout;
        let mut last_status = "unknown".to_string();
        let query = vertebrae_sacrum_client::client::with_fragments(
            vertebrae_sacrum_client::queries::executions::GET_EXECUTION,
            &[vertebrae_sacrum_client::queries::executions::EXECUTION_FIELDS],
        );

        while Instant::now() < deadline {
            let resp = client
                .execute::<serde_json::Value>(
                    &query,
                    serde_json::json!({ "id": execution_id }),
                    "step_execution",
                )
                .await
                .map_err(|e| e.to_string())
                .and_then(PolledExecution::decode);

            match resp {
                Ok(exec) => {
                    last_status = exec.status.clone();
                    if target_statuses
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(&last_status))
                    {
                        return Ok(exec);
                    }
                    if last_status.eq_ignore_ascii_case("failed")
                        && !target_statuses
                            .iter()
                            .any(|target| target.eq_ignore_ascii_case("failed"))
                    {
                        return Err(format!(
                            "execution {execution_id} failed while waiting for {target_statuses:?}: output={:?}, context={:?}",
                            exec.execution.output, exec.execution.context
                        ));
                    }
                }
                Err(e) => {
                    last_status = format!("<query error: {e}>");
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        Err(format!(
            "timed out after {timeout:?} waiting for execution {execution_id} to reach {target_statuses:?} (last status: {last_status})"
        ))
    }
}

/// A polled execution: the core model plus Sacrum's own status string.
/// Scenarios wait on statuses such as `entered`, `pending` and `cancelled`,
/// which the core `ExecutionStatus` folds together.
#[derive(Debug, Clone)]
pub struct PolledExecution {
    pub status: String,
    /// Sacrum's raw per-step token columns. `execution.token_usage` also folds
    /// in the session and context-window counters, so it can be present (all
    /// zeros) for a step that recorded no tokens of its own.
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub execution: StepExecution,
}

impl PolledExecution {
    fn decode(value: serde_json::Value) -> Result<Self, String> {
        let status = value["status"].as_str().unwrap_or_default().to_string();
        let input_tokens = value["input_tokens"].as_i64();
        let output_tokens = value["output_tokens"].as_i64();
        let execution = serde_json::from_value(value).map_err(|e| e.to_string())?;
        Ok(Self {
            status,
            input_tokens,
            output_tokens,
            execution,
        })
    }
}

#[tokio::main]
async fn main() {
    DaemonWorld::cucumber()
        .max_concurrent_scenarios(1)
        .before(|feature, _rule, scenario, world| {
            let feature_name = feature.name.clone();
            let scenario_name = scenario.name.clone();
            Box::pin(async move {
                world.feature_slug = slugify(&feature_name);
                world.scenario_slug = slugify(&scenario_name);
            })
        })
        .after(|_feature, _rule, _scenario, _ev, world| {
            Box::pin(async move {
                if let Some(world) = world {
                    cleanup(world).await;
                }
            })
        })
        .run_and_exit("tests/features")
        .await;
}

async fn cleanup(world: &mut DaemonWorld) {
    // Stop the daemon first so it can't hold DB locks while we delete tasks
    // and workflows underneath it.
    world.stop_daemon().await;
    if let Some(mut peer) = world.peer_daemon.take() {
        peer.stop().await;
    }
    for daemon_id in world.created_daemon_ids.iter() {
        world.wait_for_daemon_offline(daemon_id).await;
    }
    let _ = std::fs::remove_dir_all(&world.capture_dir);

    let Some(client) = world.graphql_client.clone() else {
        return;
    };
    for id in world.created_task_ids.drain(..).rev() {
        let svc = (*client).clone();
        let _ = svc.delete_task(crate::id(&id), true).await;
    }
    for id in world.created_workflow_ids.drain(..).rev() {
        let svc = (*client).clone();
        let _ = svc.delete_workflow(crate::id(&id)).await;
    }
    for id in world.created_daemon_ids.drain(..).rev() {
        let svc = (*client).clone();
        let _ = svc.unregister_daemon(&id).await;
    }
    // Sacrum exposes no delete-project mutation in the client queries module;
    // projects survive until the test container is torn down — same pattern
    // as the existing CLI acceptance crate.
    world.created_project_ids.clear();
}

fn slugify(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "scenario".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn graphql_client_for(
    sacrum_url: &str,
    sacrum_token: &str,
    project_id: &str,
) -> Arc<GraphqlClient> {
    Arc::new(GraphqlClient::new(SacrumConfig::new(
        sacrum_url.to_string(),
        sacrum_token.to_string(),
        project_id.to_string(),
    )))
}
