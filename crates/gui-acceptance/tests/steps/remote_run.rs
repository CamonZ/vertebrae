//! Observing a run whose checkout exists only at another installation.

use std::path::Path;
use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use fantoccini::Locator;
use tokio::process::Command;

use super::streaming::element_reads;
use crate::GuiWorld;

const READY_LIMIT: Duration = Duration::from_secs(60);
const CLOSE_LIMIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(200);

async fn git(folder: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "user.name=Fixture"])
        .args(["-c", "user.email=fixture@example.test"])
        .args(args)
        .current_dir(folder)
        .output()
        .await
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[given("only a headless installation has a checkout of the project")]
async fn headless_checkout(world: &mut GuiWorld) {
    let desktop_folder = world.temp_dir.as_ref().expect("desktop project folder");
    assert!(
        !desktop_folder.join(".git").exists(),
        "the desktop must not have a checkout"
    );

    let checkout = tempfile::tempdir().expect("headless checkout");
    git(checkout.path(), &["init", "-q", "-b", "master"]).await;
    git(
        checkout.path(),
        &["commit", "-q", "--allow-empty", "-m", "Start"],
    )
    .await;

    world.create_daemon_enrollment().await;
    world.enroll_daemon(Some(checkout.path()), true).await;
    world.remote_checkout = Some(checkout);

    let project = world.project_id.clone().expect("scenario project");
    let daemon = world.daemon_id.clone().expect("headless daemon");
    world
        .run_vtb_ok(
            &["location", "enable", &project, &daemon],
            "location enable",
        )
        .await;
    world.launch_daemon().await;
    wait_until_ready(world, &project).await;
}

async fn wait_until_ready(world: &mut GuiWorld, project: &str) {
    let deadline = Instant::now() + READY_LIMIT;
    loop {
        world
            .run_vtb_ok(&["--json", "location", "list"], "location list")
            .await;
        let list: serde_json::Value =
            serde_json::from_str(&world.last_stdout).expect("location list JSON");
        let rows = list["projects"].as_array().expect("projects");
        let ready = rows
            .iter()
            .filter(|row| row["id"] == project)
            .any(|row| row["locations"][0]["state"] == "ready");
        if ready {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the headless checkout is not ready: {list}"
        );
        tokio::time::sleep(POLL).await;
    }
}

#[when(
    expr = "the task is placed in a worktree of the headless checkout that adds {string} with {string}"
)]
async fn place_in_worktree(world: &mut GuiWorld, file: String, content: String) {
    let task = world.task_id.clone().expect("created task");
    let daemon = world.daemon_id.clone().expect("headless daemon");
    let checkout = world.remote_checkout.as_ref().expect("headless checkout");
    let worktree = checkout.path().join(".worktrees").join(&task);
    let path = worktree.display().to_string();
    git(
        checkout.path(),
        &["worktree", "add", "-q", "-b", "remote-task", &path],
    )
    .await;
    std::fs::write(worktree.join(file), format!("{content}\n")).expect("write the result");

    world
        .run_vtb_ok(&["place", &task, "--at", &daemon], "place")
        .await;
    world
        .run_vtb_ok(&["update", &task, "--worktree", &path], "set the worktree")
        .await;
}

fn gui_is_running() -> bool {
    let binary = gui_acceptance::gui_binary();
    std::fs::read_dir("/proc")
        .expect("list processes")
        .flatten()
        .any(|process| {
            std::fs::read_link(process.path().join("exe"))
                .is_ok_and(|executable| executable == Path::new(&binary))
        })
}

#[when("I close the GUI application")]
async fn close_gui(world: &mut GuiWorld) {
    assert!(gui_is_running(), "the app must be open before it is closed");
    world.webdriver = None;
    gui_acceptance::close_webdriver().await;

    let deadline = Instant::now() + CLOSE_LIMIT;
    while gui_is_running() {
        assert!(Instant::now() < deadline, "the app is still running");
        tokio::time::sleep(POLL).await;
    }
}

#[when("I start the GUI application again")]
async fn start_gui(world: &mut GuiWorld) {
    world.webdriver = Some(gui_acceptance::webdriver().await);
}

#[then("the run should be shown at the headless installation")]
async fn shown_at_headless(world: &mut GuiWorld) {
    let name = world.daemon_name.clone().expect("headless daemon name");
    element_reads(world, "run-pane-location".into(), format!("on {name}"), 15).await;
}

#[when("I follow the run's work link")]
async fn follow_work_link(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(Locator::Css(
            "[data-testid='run-pane-meta'] .task-work-link",
        ))
        .await
        .expect("the run links to its work")
        .click()
        .await
        .expect("open the task's work");
}

#[then(expr = "the work should add {string} with {string}")]
async fn work_adds(world: &mut GuiWorld, file: String, content: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    // The diff viewer draws each file inside a shadow root.
    gui_acceptance::wait_for_js(
        &client,
        "the added file",
        r#"const section = document.querySelector('.task-work-section');
        if (!section) return false;
        const drawn = [...section.querySelectorAll('*')]
            .map((element) => element.shadowRoot?.textContent ?? '')
            .join(' ');
        return [...arguments].every((text) => drawn.includes(text));"#,
        vec![file.into(), content.into()],
        Duration::from_secs(30),
    )
    .await;
}
