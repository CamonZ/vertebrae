mod steps;

pub(crate) fn id<K>(text: &str) -> vertebrae_core::Id<K> {
    text.parse().expect("Sacrum IDs are UUIDs")
}

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cucumber::World;
use cucumber::writer::Stats;
use fantoccini::Client;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use vertebrae_core::StopRunTarget;
use vertebrae_sacrum_client::GraphqlClient;
use vertebrae_sacrum_client::daemon_service::{DaemonRefusal, DaemonServiceError};

#[derive(World)]
#[world(init = Self::new)]
pub struct GuiWorld {
    /// Shared WebDriver session (persists across scenarios).
    webdriver: Option<Arc<Mutex<Client>>>,

    /// GraphQL client for Sacrum — used to create/cleanup test projects.
    graphql_client: Option<GraphqlClient>,

    /// The project slug registered for this scenario (unique per run).
    project_slug: Option<String>,

    /// Sacrum project ID returned after creation.
    project_id: Option<String>,

    /// Temporary directory used as the project path in config.toml.
    temp_dir: Option<PathBuf>,

    /// Slug of a second project provisioned for `@multi_project` scenarios.
    /// Registered in config.toml but NOT selected — the test switches to it
    /// via the title-bar project switcher. `None` for single-project scenarios.
    second_project_slug: Option<String>,

    /// Temp directory backing the second project's config.toml entry.
    second_temp_dir: Option<PathBuf>,

    /// Directory selected by the project-creation acceptance scenario.
    project_creation_dir: Option<PathBuf>,

    /// Slug expected from creating `project_creation_dir` through the GUI.
    gui_created_project_slug: Option<String>,

    /// Path to the vtb binary used for CLI mutations.
    vtb_binary: PathBuf,

    /// Environment variables passed to vtb CLI commands.
    env: HashMap<String, String>,

    /// The most recently created/referenced task ID.
    task_id: Option<String>,

    /// All task IDs created during this scenario (for cleanup).
    created_task_ids: Vec<String>,

    /// Run and execution IDs captured before opening a Resolve chat.
    resolvable_gate_ids: Option<(String, String)>,

    /// The most recently created artifact ID.
    artifact_id: Option<String>,

    /// The most recently created workflow ID.
    workflow_id: Option<String>,

    /// All workflow IDs created during this scenario (for cleanup).
    created_workflow_ids: Vec<String>,

    /// Map from workflow name to workflow ID for named lookups.
    workflow_ids_by_name: HashMap<String, String>,

    /// The most recently created step ID.
    pub step_id: Option<String>,

    /// All step IDs created during this scenario.
    created_step_ids: Vec<String>,

    /// Last CLI stdout output.
    last_stdout: String,

    /// Last CLI stderr output.
    last_stderr: String,

    /// Last CLI exit code.
    last_exit_code: i32,

    /// Scenario name, used as the screenshot subdirectory.
    pub scenario_name: String,

    scenario_timing: Option<gui_acceptance::Timing>,

    /// Per-scenario screenshot sequence counter for ordered filenames.
    screenshot_seq: u32,

    /// Running vtb-daemon process for the current scenario, if any.
    pub daemon: Option<Child>,

    /// Daemon created through the GUI during this scenario.
    pub daemon_id: Option<String>,

    pub daemon_enrollment_token: Option<String>,

    /// Display name generated for the GUI-created daemon.
    pub daemon_name: Option<String>,

    /// Slugified feature name, used to namespace mock fixtures.
    pub feature_slug: String,

    /// Slugified scenario name, used to namespace mock fixtures.
    pub scenario_slug: String,

    pub streaming_mock: Option<daemon_acceptance::StreamingMock>,
    /// Output dir for mock provider fixtures (matches MOCK_OUTPUT_DIR env).
    pub mock_output_dir: PathBuf,

    pub standalone_home: Option<PathBuf>,
    pub backend_snapshot: Option<serde_json::Value>,
    pub backend_token: Option<Vec<u8>>,
    pub backend_result: Option<serde_json::Value>,

    pub daemon_log_path: Option<PathBuf>,
}

impl std::fmt::Debug for GuiWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuiWorld")
            .field("project_slug", &self.project_slug)
            .field("project_id", &self.project_id)
            .field("temp_dir", &self.temp_dir)
            .field("task_id", &self.task_id)
            .field("last_exit_code", &self.last_exit_code)
            .finish()
    }
}

impl GuiWorld {
    pub fn wd(&self) -> Arc<Mutex<Client>> {
        self.webdriver
            .as_ref()
            .expect("WebDriver session not initialized")
            .clone()
    }
    fn new() -> Self {
        Self {
            webdriver: None,
            graphql_client: None,
            project_slug: None,
            project_id: None,
            temp_dir: None,
            second_project_slug: None,
            second_temp_dir: None,
            project_creation_dir: None,
            gui_created_project_slug: None,
            vtb_binary: PathBuf::new(),
            env: HashMap::new(),
            task_id: None,
            created_task_ids: Vec::new(),
            resolvable_gate_ids: None,
            artifact_id: None,
            workflow_id: None,
            created_workflow_ids: Vec::new(),
            workflow_ids_by_name: HashMap::new(),
            step_id: None,
            created_step_ids: Vec::new(),
            last_stdout: String::new(),
            last_stderr: String::new(),
            last_exit_code: 0,
            scenario_name: String::new(),
            scenario_timing: None,
            screenshot_seq: 0,
            daemon: None,
            daemon_id: None,
            daemon_enrollment_token: None,
            daemon_name: None,
            feature_slug: String::new(),
            scenario_slug: String::new(),
            streaming_mock: None,
            mock_output_dir: PathBuf::from(
                std::env::var("MOCK_OUTPUT_DIR").unwrap_or_else(|_| "/mocks".to_string()),
            ),
            standalone_home: None,
            backend_snapshot: None,
            backend_token: None,
            backend_result: None,
            daemon_log_path: None,
        }
    }

    pub fn mock_response(&self, step_label: &str) -> daemon_acceptance::MockResponse {
        daemon_acceptance::MockResponse::new(
            self.mock_output_dir.clone(),
            &self.feature_slug,
            &self.scenario_slug,
            step_label,
        )
    }

    pub fn project_path(&self, project: &str) -> String {
        match project {
            "primary" => self
                .temp_dir
                .as_ref()
                .expect("primary project path not provisioned")
                .to_string_lossy()
                .into_owned(),
            "second" => self
                .second_temp_dir
                .as_ref()
                .expect("second project path requires @multi_project")
                .to_string_lossy()
                .into_owned(),
            other => panic!("unknown acceptance project {other:?}; use primary or second"),
        }
    }

    pub async fn start_daemon(&mut self) {
        assert!(self.daemon.is_none(), "daemon already running");
        let project_id = self
            .project_id
            .as_ref()
            .expect("project_id not set — setup hook must run first")
            .clone();

        let client = self
            .graphql_client
            .as_ref()
            .expect("graphql_client not initialized")
            .clone();
        let bootstrap = client
            .create_daemon(Some(&format!("gui-acceptance-{}", uuid::Uuid::new_v4())))
            .await
            .expect("create standalone daemon enrollment");
        let daemon_id = bootstrap.daemon.id.clone();
        self.daemon_id = Some(daemon_id.clone());
        self.daemon_enrollment_token = Some(bootstrap.enrollment_token.clone());
        let endpoint =
            std::env::var("VTB_URL").unwrap_or_else(|_| "http://localhost:4000".to_string());
        let home = PathBuf::from(format!(
            "/tmp/gui-acc-standalone-home-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let config_dir = home.join(".config/vertebrae");
        std::fs::create_dir_all(&config_dir).expect("create standalone daemon home");
        let project_path = self
            .temp_dir
            .as_ref()
            .expect("primary project path not provisioned")
            .to_string_lossy();
        std::fs::write(
            config_dir.join("config.toml"),
            format!(
                "[sacrum]\nurl = \"{endpoint}\"\n\n[projects.acceptance]\nid = \"{project_id}\"\npath = \"{project_path}\"\n"
            ),
        )
        .expect("write standalone daemon config");

        let daemon_binary = std::env::var("VTB_DAEMON_BINARY")
            .unwrap_or_else(|_| "/app/target/debug/vtb-daemon".to_string());
        let claude_path = std::env::var("CLAUDE_CODE_PATH")
            .unwrap_or_else(|_| "/usr/local/bin/mock-claude".to_string());
        let mock_dir = self.mock_output_dir.clone();
        let log_path = PathBuf::from(format!("/tmp/gui-acc-daemon-{project_id}.log"));
        self.daemon_log_path = Some(log_path.clone());
        let log = std::fs::File::create(&log_path).expect("create daemon log");
        let log_dup = log.try_clone().expect("dup daemon log");

        let mut enroll = Command::new(&daemon_binary);
        enroll
            .args([
                "enroll",
                "--endpoint",
                &endpoint,
                "--daemon-id",
                &daemon_id,
                "--token-stdin",
            ])
            .env("HOME", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut enroll = enroll.spawn().expect("spawn standalone enrollment");
        enroll
            .stdin
            .take()
            .expect("standalone enrollment stdin")
            .write_all(bootstrap.enrollment_token.as_bytes())
            .await
            .expect("write standalone enrollment token");
        let enrollment_output = enroll
            .wait_with_output()
            .await
            .expect("wait for standalone enrollment");
        assert!(
            enrollment_output.status.success(),
            "standalone enrollment failed: stdout={} stderr={}",
            String::from_utf8_lossy(&enrollment_output.stdout),
            String::from_utf8_lossy(&enrollment_output.stderr)
        );

        let mut cmd = Command::new(&daemon_binary);
        // Harness capture is for the GUI's launches; daemon runs keep the
        // uncaptured mock behaviour.
        cmd.env("HOME", &home)
            .env_remove("MOCK_CAPTURE_DIR")
            .env("CLAUDE_CODE_PATH", claude_path)
            .env("MOCK_OUTPUT_DIR", &mock_dir)
            .env("RUST_LOG", "info")
            .stdout(Stdio::from(log_dup))
            .stderr(Stdio::from(log))
            .kill_on_drop(true);

        let child = cmd.spawn().expect("spawn vtb-daemon");
        self.daemon = Some(child);
        self.standalone_home = Some(home);

        let expected = "Standalone daemon identity registered";
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if Instant::now() >= deadline {
                let tail = std::fs::read_to_string(&log_path).unwrap_or_default();
                self.stop_daemon().await;
                panic!("daemon did not log {expected:?} within 30s. log:\n{tail}");
            }
            if let Ok(text) = std::fs::read_to_string(&log_path)
                && text.contains(expected)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn stop_daemon(&mut self) {
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        if let Some(home) = self.standalone_home.take() {
            let _ = std::fs::remove_dir_all(home);
        }
    }

    async fn cleanup_backend(&mut self) {
        self.stop_daemon().await;
        let Some(client) = &self.graphql_client else {
            return;
        };

        for task_id in self.created_task_ids.iter().rev() {
            let task_id = id(task_id);
            if self.daemon_id.is_some()
                && let Err(error) = client.stop_run(StopRunTarget::TaskId(task_id)).await
            {
                eprintln!("Failed to stop scenario task {task_id}: {error}");
            }
            if let Err(error) = client.delete_task(task_id, true).await {
                eprintln!("Failed to delete scenario task {task_id}: {error}");
            }
        }

        if let Some(daemon_id) = &self.daemon_id {
            match client.unregister_daemon(daemon_id).await {
                Ok(_) | Err(DaemonServiceError::Refused(DaemonRefusal::NotFound)) => {}
                Err(error) => {
                    eprintln!("Failed to unregister scenario daemon {daemon_id}: {error}")
                }
            }
        }

        for workflow_id in self.created_workflow_ids.iter().rev() {
            if let Err(error) = client.delete_workflow(id(workflow_id)).await {
                eprintln!("Failed to delete scenario workflow {workflow_id}: {error}");
            }
        }
    }

    pub async fn start_standalone_daemon(&mut self) {
        assert!(self.daemon.is_none(), "daemon already running");
        let daemon_id = self
            .daemon_id
            .as_ref()
            .expect("registered daemon ID not captured")
            .clone();
        let enrollment_token = self
            .daemon_enrollment_token
            .as_ref()
            .expect("daemon enrollment token not captured")
            .clone();
        let endpoint =
            std::env::var("VTB_URL").unwrap_or_else(|_| "http://localhost:4000".to_string());
        let home = PathBuf::from(format!(
            "/tmp/gui-acc-standalone-home-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let cfg_dir = home.join(".config").join("vertebrae");
        std::fs::create_dir_all(&cfg_dir).expect("create standalone daemon home");
        std::fs::write(
            cfg_dir.join("config.toml"),
            format!("[sacrum]\nurl = \"{endpoint}\"\n"),
        )
        .expect("write standalone daemon config");

        let daemon_binary = std::env::var("VTB_DAEMON_BINARY")
            .unwrap_or_else(|_| "/app/target/debug/vtb-daemon".to_string());
        let mut enroll = Command::new(&daemon_binary);
        enroll
            .args([
                "enroll",
                "--endpoint",
                &endpoint,
                "--daemon-id",
                &daemon_id,
                "--token-stdin",
            ])
            .env("HOME", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut enroll = enroll.spawn().expect("spawn standalone enrollment");
        enroll
            .stdin
            .take()
            .expect("standalone enrollment stdin")
            .write_all(enrollment_token.as_bytes())
            .await
            .expect("write standalone enrollment token");
        let enrollment_output = enroll
            .wait_with_output()
            .await
            .expect("wait for standalone enrollment");
        assert!(
            enrollment_output.status.success(),
            "standalone enrollment failed: stdout={} stderr={}",
            String::from_utf8_lossy(&enrollment_output.stdout),
            String::from_utf8_lossy(&enrollment_output.stderr)
        );

        let log_path = PathBuf::from(format!(
            "/tmp/gui-acc-standalone-{}.log",
            uuid::Uuid::new_v4().simple()
        ));
        let log = std::fs::File::create(&log_path).expect("create standalone daemon log");
        let log_dup = log.try_clone().expect("dup standalone daemon log");
        let mut cmd = Command::new(&daemon_binary);
        cmd.env("HOME", &home)
            .env_remove("MOCK_CAPTURE_DIR")
            .env(
                "CLAUDE_CODE_PATH",
                std::env::var("CLAUDE_CODE_PATH").unwrap_or_default(),
            )
            .env(
                "CODEX_PATH",
                std::env::var("CODEX_PATH").unwrap_or_default(),
            )
            .env("MOCK_OUTPUT_DIR", &self.mock_output_dir)
            .env("RUST_LOG", "info")
            .stdout(Stdio::from(log_dup))
            .stderr(Stdio::from(log))
            .kill_on_drop(true);
        self.daemon = Some(cmd.spawn().expect("spawn standalone daemon"));
        self.standalone_home = Some(home);

        let expected = "Standalone daemon identity registered";
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if Instant::now() >= deadline {
                self.stop_daemon().await;
                let tail = std::fs::read_to_string(&log_path).unwrap_or_default();
                panic!("daemon did not log {expected:?} within 30s. log:\n{tail}");
            }
            if let Ok(text) = std::fs::read_to_string(&log_path)
                && text.contains(expected)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn next_seq(&mut self) -> u32 {
        self.screenshot_seq += 1;
        self.screenshot_seq
    }

    /// Take a sequenced screenshot in the current scenario's output directory.
    async fn screenshot(&mut self, client: &Client, label: &str) {
        let seq = self.next_seq();
        gui_acceptance::screenshot(client, &self.scenario_name, seq, label).await;
    }

    /// Execute a vtb CLI command and capture its output.
    async fn run_vtb(&mut self, args: &[&str]) {
        let output = tokio::process::Command::new(&self.vtb_binary)
            .args(args)
            .envs(&self.env)
            .output()
            .await
            .expect("failed to execute vtb");

        self.last_stdout = String::from_utf8_lossy(&output.stdout).to_string();
        self.last_stderr = String::from_utf8_lossy(&output.stderr).to_string();
        self.last_exit_code = output.status.code().unwrap_or(-1);
    }

    /// Extract a task ID from vtb add output ("Created task: <uuid>").
    fn extract_task_id_from_output(&self) -> Option<String> {
        let stdout = self.last_stdout.trim();
        if let Some(rest) = stdout.strip_prefix("Created task: ") {
            let uuid = rest.trim();
            if !uuid.is_empty() {
                return Some(uuid.to_string());
            }
        }
        None
    }

    /// Extract an artifact ID from `vtb artifact add` output.
    fn extract_artifact_id_from_output(&self) -> Option<String> {
        let stdout = self.last_stdout.trim();
        stdout
            .strip_prefix("Created artifact: ")
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
    }

    fn track_artifact(&mut self, id: String) {
        self.artifact_id = Some(id);
    }

    /// Track a newly created task for cleanup.
    fn track_task(&mut self, id: String) {
        self.task_id = Some(id.clone());
        self.created_task_ids.push(id);
    }

    /// Extract a workflow ID from vtb workflow add output ("Created workflow: <uuid>").
    fn extract_workflow_id_from_output(&self) -> Option<String> {
        let stdout = self.last_stdout.trim();
        if let Some(rest) = stdout.strip_prefix("Created workflow: ") {
            let uuid = rest.trim();
            if !uuid.is_empty() {
                return Some(uuid.to_string());
            }
        }
        None
    }

    /// Track a newly created workflow for cleanup.
    fn track_workflow(&mut self, id: String, name: Option<String>) {
        self.workflow_id = Some(id.clone());
        self.created_workflow_ids.push(id.clone());
        if let Some(n) = name {
            self.workflow_ids_by_name.insert(n, id);
        }
    }

    /// Look up a workflow ID by name.
    pub fn workflow_id_by_name(&self, name: &str) -> Option<&String> {
        self.workflow_ids_by_name.get(name)
    }

    pub fn workflow_id_required(&self, name: &str) -> String {
        self.workflow_id_by_name(name)
            .unwrap_or_else(|| panic!("no workflow ID found for '{name}' — create it first"))
            .clone()
    }

    pub async fn run_vtb_ok(&mut self, args: &[&str], label: &str) {
        self.run_vtb(args).await;
        assert_eq!(
            self.last_exit_code, 0,
            "{label} failed:\nstdout: {}\nstderr: {}",
            self.last_stdout, self.last_stderr
        );
    }

    /// Extract a step ID from vtb step add output ("Created step: <uuid>").
    fn extract_step_id_from_output(&self) -> Option<String> {
        let stdout = self.last_stdout.trim();
        if let Some(rest) = stdout.strip_prefix("Created step: ") {
            let uuid = rest.trim();
            if !uuid.is_empty() {
                return Some(uuid.to_string());
            }
        }
        None
    }

    /// Track a newly created step for reference.
    pub fn track_step(&mut self, id: String) {
        self.step_id = Some(id.clone());
        self.created_step_ids.push(id);
    }
}

#[tokio::main]
async fn main() {
    let summary = GuiWorld::cucumber()
        .max_concurrent_scenarios(Some(1))
        .before(|feature, _rule, scenario, world| {
            let scenario_name = scenario.name.clone();
            let feature_name = feature.name.clone();
            // `@first_run` may live on either the scenario or the feature.
            let first_run = is_first_run(feature, scenario);
            let podman = is_podman(feature, scenario);
            let colima = is_colima(feature, scenario);
            // `@multi_project` provisions a second project for switcher tests.
            let multi_project = is_multi_project(feature, scenario);
            Box::pin(async move {
                world.scenario_timing =
                    Some(gui_acceptance::Timing::new("scenario", &scenario_name));
                gui_acceptance::clear_mock_chat_fixtures();
                let _ = std::fs::remove_dir_all(gui_acceptance::HARNESS_CAPTURE_DIR);
                world.feature_slug = slugify(&feature_name);
                world.scenario_slug = slugify(&scenario_name);
                if colima {
                    steps::colima::before_scenario(world, &scenario_name).await;
                } else if podman {
                    steps::local_backend::before_scenario(world, &scenario_name).await;
                } else {
                    steps::setup::before_scenario(world, &scenario_name, first_run, multi_project)
                        .await;
                }
            })
        })
        .after(|feature, _rule, scenario, ev, world| {
            let first_run = is_first_run(feature, scenario);
            let podman = is_podman(feature, scenario);
            let colima = is_colima(feature, scenario);
            let prefix = match ev {
                cucumber::event::ScenarioFinished::StepFailed(..)
                | cucumber::event::ScenarioFinished::BeforeHookFailed(..) => "F",
                _ => "S",
            };
            let scenario_name = world
                .as_ref()
                .map(|w| w.scenario_name.clone())
                .unwrap_or_else(|| scenario.name.clone());
            Box::pin(async move {
                gui_acceptance::clear_mock_chat_fixtures();
                let _cleanup_timing = gui_acceptance::Timing::new("cleanup", &scenario_name);
                if prefix == "F" {
                    // Covers every step and before-hook failure, including assertions
                    // that never call the optional diagnostic screenshot helper.
                    if let Some(wd) = world.as_ref().and_then(|w| w.webdriver.as_ref()) {
                        let client = wd.lock().await;
                        gui_acceptance::screenshot(&client, &scenario_name, 999, "fail-scenario")
                            .await;
                    } else {
                        gui_acceptance::screenshot_existing_session(&scenario_name).await;
                    }
                }
                // Rename the screenshot folder to include the outcome prefix.
                let safe_name = gui_acceptance::sanitize_name(&scenario_name);
                if !safe_name.is_empty() {
                    let src = format!("{}/{safe_name}", gui_acceptance::output_dir().display());
                    let dst = format!(
                        "{}/{prefix} - {safe_name}",
                        gui_acceptance::output_dir().display()
                    );
                    // Remove stale destination from a previous run so rename succeeds.
                    let _ = std::fs::remove_dir_all(&dst);
                    // Also remove the opposite-prefix folder so stale F→S flips are cleaned.
                    let other = if prefix == "S" { "F" } else { "S" };
                    let _ = std::fs::remove_dir_all(format!(
                        "{}/{other} - {safe_name}",
                        gui_acceptance::output_dir().display()
                    ));
                    let _ = std::fs::rename(&src, &dst);
                }

                if !colima
                    && !podman
                    && let Some(world) = world.as_deref()
                {
                    steps::gate_chat::reset_default_local_chat_provider(world).await;
                    steps::gate_chat::reset_gate_steering_thresholds(world).await;
                    steps::selection_discussions::reset_ui_preferences(world).await;
                }

                // Own one app/WebKit network process per scenario. A cancelled
                // document load can poison a reused session and fail unrelated
                // scenarios before they reach their first step. Close after
                // diagnostics and before deleting the app's backend fixtures,
                // including when setup failed before a world was returned.
                gui_acceptance::close_webdriver().await;

                if let Some(world) = world {
                    if colima {
                        world.scenario_timing.take();
                        return;
                    }
                    if podman {
                        steps::local_backend::after_scenario().await;
                        steps::setup::after_scenario(world, false).await;
                        world.scenario_timing.take();
                        return;
                    }
                    world.cleanup_backend().await;
                    steps::setup::after_scenario(world, first_run).await;
                    world.scenario_timing.take();
                }
            })
        })
        .filter_run("tests/features", |feature, _rule, scenario| {
            // `@skip` features/scenarios are excluded from the run.
            !is_skipped(feature, scenario)
                && is_colima(feature, scenario)
                    == (std::env::var("GUI_ACCEPTANCE_COLIMA").as_deref() == Ok("1"))
                && is_podman(feature, scenario)
                    == (std::env::var("GUI_ACCEPTANCE_PODMAN").as_deref() == Ok("1"))
        })
        .await;

    gui_acceptance::close_webdriver().await;

    if summary.execution_has_failed() {
        std::process::exit(1);
    }
}

/// `true` when the scenario (or its feature) carries the `@first_run` tag.
/// cucumber-rs strips the leading `@`, so we match the bare `first_run`.
/// First-run scenarios skip the project-selection setup and instead exercise
/// machine setup, so the before/after hooks branch on this.
fn is_first_run(
    feature: &cucumber::gherkin::Feature,
    scenario: &cucumber::gherkin::Scenario,
) -> bool {
    const TAG: &str = "first_run";
    scenario.tags.iter().any(|t| t == TAG) || feature.tags.iter().any(|t| t == TAG)
}

/// `true` when the scenario (or its feature) carries the `@skip` tag.
/// cucumber-rs strips the leading `@`, so we match the bare `skip`.
/// Skipped scenarios are filtered out of the run entirely (no setup, no
/// WebDriver) — used to park tests whose surface is temporarily disabled.
fn is_skipped(
    feature: &cucumber::gherkin::Feature,
    scenario: &cucumber::gherkin::Scenario,
) -> bool {
    const TAG: &str = "skip";
    scenario.tags.iter().any(|t| t == TAG) || feature.tags.iter().any(|t| t == TAG)
}

/// `true` when the scenario (or its feature) carries the `@multi_project` tag.
/// cucumber-rs strips the leading `@`, so we match the bare `multi_project`.
/// Multi-project scenarios provision a SECOND project (registered in
/// config.toml but not selected) so the sidebar project switcher has another
/// project to switch to.
fn is_multi_project(
    feature: &cucumber::gherkin::Feature,
    scenario: &cucumber::gherkin::Scenario,
) -> bool {
    const TAG: &str = "multi_project";
    scenario.tags.iter().any(|t| t == TAG) || feature.tags.iter().any(|t| t == TAG)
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

fn is_podman(feature: &cucumber::gherkin::Feature, scenario: &cucumber::gherkin::Scenario) -> bool {
    scenario.tags.iter().any(|tag| tag == "podman")
        || feature.tags.iter().any(|tag| tag == "podman")
}

fn is_colima(feature: &cucumber::gherkin::Feature, scenario: &cucumber::gherkin::Scenario) -> bool {
    scenario
        .tags
        .iter()
        .chain(feature.tags.iter())
        .any(|tag| tag == "colima")
}
