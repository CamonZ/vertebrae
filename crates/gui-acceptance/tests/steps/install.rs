//! Step definitions for first-run machine setup
//! (`features/first_run_install.feature`, tagged `@first_run`).
//!
//! These mirror the fantoccini/WebDriver style in `navigation.rs`: they drive
//! the shared `world.webdriver` session, locate elements via `Locator`, take
//! ordered screenshots, and assert with concrete data. The install scenario
//! additionally verifies real filesystem side effects under `$HOME/.local`.

use std::path::PathBuf;
use std::time::Duration;

use cucumber::{given, then};

use crate::GuiWorld;

/// Resolve `$HOME/.local/bin/<name>` — the user-facing symlink the installer
/// creates. Mirrors `vertebrae_installer::symlink_path` for the Linux/test
/// container where `dirs::home_dir()` resolves to `$HOME`.
fn cli_symlink_path(name: &str) -> PathBuf {
    let home = std::env::var_os("HOME").expect("HOME must be set");
    PathBuf::from(home).join(".local").join("bin").join(name)
}

/// Load the app root. On a `@first_run` scenario the managed links have been
/// removed, so the machine setup checklist opens and installs the tools.
#[given("the GUI is open on a clean machine")]
async fn gui_open_on_clean_machine(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;

    let url = format!("{}/", gui_acceptance::tauri_base_url());
    client
        .goto(&url)
        .await
        .expect("failed to open the app root");
    gui_acceptance::wait_for_js(
        &client,
        "app rendered",
        "return !!document.querySelector('main');",
        vec![],
        Duration::from_secs(30),
    )
    .await;
    world.screenshot(&client, "first-run-open").await;
}

/// Once the tools are installed and this machine already has a backend and a
/// registered daemon, the checklist gives way to the app.
#[then(expr = "the GUI should leave machine setup within {int} seconds")]
async fn gui_leaves_machine_setup(world: &mut GuiWorld, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;

    gui_acceptance::wait_for_js(
        &client,
        "machine setup finished",
        "return !!document.querySelector('main') && \
            !document.querySelector('[data-testid=\"machine-setup-checklist\"]') && \
            !document.body.innerText.includes('Checking this machine');",
        vec![],
        Duration::from_secs(timeout),
    )
    .await;
    world.screenshot(&client, "first-run-finished").await;
}

/// Assert the installer created the `$HOME/.local/bin/<name>` symlink. Polls
/// briefly because the install runs asynchronously after the button click.
#[then(expr = "the installed CLI binary {string} should exist on the filesystem")]
async fn installed_binary_should_exist(world: &mut GuiWorld, name: String) {
    let path = cli_symlink_path(&name);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        // `symlink_metadata` so we see the symlink itself, dangling or not.
        if std::fs::symlink_metadata(&path).is_ok() {
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            // Surface the machine setup state to help diagnose a failed install.
            if let Some(wd) = world.webdriver.clone() {
                let client = wd.lock().await;
                world
                    .screenshot(&client, &format!("fail-binary-exists-{name}"))
                    .await;
            }
            panic!(
                "expected installed CLI binary at '{}' to exist, but it was not found",
                path.display()
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}
