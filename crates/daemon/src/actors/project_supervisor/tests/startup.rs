use super::*;
use crate::startup_gate::{StartupGate, StartupSlot};
use std::path::Path;
use vertebrae_test_executables::fake_executable;

/// A Claude step queued at a full startup gate, with a stand-in CLI that
/// records being spawned.
struct QueuedStep {
    project: ActorRef<ProjectMessage>,
    handle: tokio::task::JoinHandle<()>,
    server: wiremock::MockServer,
    spawned: PathBuf,
    startups: Arc<HarnessStartups>,
    held: StartupSlot,
    _temp: tempfile::TempDir,
}

/// A project whose Claude CLI is the shell `script`, behind a startup gate
/// with one slot that never times out: only a freed slot or a cancel ends
/// a wait at it.
async fn project_with_one_startup_slot(
    root: &Path,
    script: &str,
) -> (
    ActorRef<ProjectMessage>,
    tokio::task::JoinHandle<()>,
    wiremock::MockServer,
    Arc<HarnessStartups>,
) {
    let cli = fake_executable(root, "claude", script).unwrap();

    let server = provider_execution_server_with_logs(|_| {}).await;
    let mut config = test_execute_config(
        &server,
        Arc::new(ScriptWorker::default()),
        root.join("receipts"),
    );
    let mut capabilities = (*config.capabilities).clone();
    capabilities.provider_binaries.anthropic = Some(cli);
    capabilities.shell_path = std::env::var("PATH").unwrap_or_default();
    config.capabilities = Arc::new(capabilities);
    config.project_root = root.to_path_buf();
    let startups = Arc::new(HarnessStartups {
        gate: StartupGate::new(1, Duration::from_secs(3600)),
        ..Default::default()
    });
    config.harness_startups = Arc::clone(&startups);
    let (project, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
    (project, handle, server, startups)
}

fn run_claude_step(project: &ActorRef<ProjectMessage>, root: &Path, name: &str) {
    project
        .cast(ProjectMessage::ChannelEvent(msg(
            "daemon:test",
            "run_step",
            serde_json::json!({
                "id": vertebrae_core::fixture_id(&format!("{name}-attempt")),
                "task_id": vertebrae_core::fixture_id(&format!("{name}-task")),
                "project_id": vertebrae_core::fixture_id("execute-project"),
                "step_type": "llm_inference",
                "harness": "claude",
                "agent_config": {},
                "worktree": root,
                "prompt": "run",
            }),
        )))
        .unwrap();
}

async fn queue_claude_step_at_a_full_gate() -> QueuedStep {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let spawned = root.join("spawned");
    let (project, handle, server, startups) = project_with_one_startup_slot(
        &root,
        &format!("touch '{}'\nexec sleep 30", spawned.display()),
    )
    .await;
    let held = startups.gate.admit().await;
    run_claude_step(&project, &root, "queued");
    wait_for("the step at the gate", || startups.gate.claims() == 2).await;
    QueuedStep {
        project,
        handle,
        server,
        spawned,
        startups,
        held,
        _temp: temp,
    }
}

impl QueuedStep {
    async fn stop(self) {
        stop(self.project, self.handle).await;
    }
}

async fn stop(project: ActorRef<ProjectMessage>, handle: tokio::task::JoinHandle<()>) {
    project
        .stop_and_wait(None, Some(Duration::from_secs(5)))
        .await
        .unwrap();
    handle.await.unwrap();
}

/// A step waiting for a startup slot still hears Cancel: it ends cancelled
/// without its provider process ever being spawned, and without taking the
/// slot it was waiting for.
#[tokio::test]
async fn a_step_cancelled_while_queued_at_the_startup_gate_never_spawns() {
    let step = queue_claude_step_at_a_full_gate().await;

    step.project
        .cast(ProjectMessage::CancelStep {
            step_execution_id: vertebrae_core::fixture_id("queued-attempt"),
            task_id: vertebrae_core::fixture_id("queued-task"),
        })
        .unwrap();
    wait_for_cancellation_read(&step.server).await;
    let gate = &step.startups.gate;
    wait_for("the step to leave the gate", || gate.claims() == 1).await;
    // The slot a cancelled step was queued for goes to nobody.
    step.held.release();
    assert_eq!(gate.claims(), 0);
    let updates = execution_requests(&step.server, 1).await;
    assert!(
        updates
            .iter()
            .all(|update| update["status"] == "in_progress"),
        "{updates:?}"
    );
    stop(step.project, step.handle).await;
    assert!(!step.spawned.exists());
}

/// The queued step starts its provider process once a slot is freed.
#[tokio::test]
async fn a_queued_step_spawns_once_a_startup_slot_is_freed() {
    let step = queue_claude_step_at_a_full_gate().await;
    assert!(!step.spawned.exists());

    step.held.release();

    wait_for_file(&step.spawned).await;
    step.stop().await;
}

/// With one startup slot, a second Claude step is not spawned while the
/// first is still starting, and is as soon as the first reports its session
/// (`system/init`), though that step goes on running.
#[tokio::test]
async fn a_step_whose_session_started_frees_its_startup_slot_while_it_runs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let spawns = root.join("spawns");
    std::fs::create_dir(&spawns).unwrap();
    let initialize = root.join("initialize");
    let early = root.join("early");
    // Each process records being spawned, reports its session once told
    // to, and then stays up. The first is the only one to start before that.
    let script = format!(
        r#"[ -e '{initialize}' ] || echo >> '{early}'
: > '{spawns}'/$$
while [ ! -f '{initialize}' ]; do sleep 0.02; done
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"session-'$$'","model":"sonnet"}}'
exec sleep 30"#,
        early = early.display(),
        spawns = spawns.display(),
        initialize = initialize.display(),
    );
    let (project, handle, _server, startups) = project_with_one_startup_slot(&root, &script).await;
    let pids = || {
        let spawns = std::fs::read_dir(&spawns).unwrap();
        let names = spawns.map(|spawn| spawn.unwrap().file_name());
        names.collect::<Vec<_>>()
    };

    run_claude_step(&project, &root, "first");
    wait_for("the first process", || pids().len() == 1).await;
    run_claude_step(&project, &root, "second");
    wait_for("the second step at the gate", || {
        startups.gate.claims() == 2
    })
    .await;
    assert_eq!(pids().len(), 1, "the second step started beside the first");

    std::fs::write(&initialize, b"").unwrap();

    wait_for("the second process", || pids().len() == 2).await;
    assert_eq!(std::fs::read(&early).unwrap(), b"\n", "only the first");
    let alive = std::process::Command::new("kill")
        .arg("-0")
        .args(pids())
        .status();
    assert!(alive.unwrap().success(), "the first is still up");
    stop(project, handle).await;
}
