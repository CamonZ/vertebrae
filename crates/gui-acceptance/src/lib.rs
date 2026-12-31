use fantoccini::Client;
use std::sync::Arc;
use tokio::sync::Mutex;

/// Default WebDriver URL where tauri-driver listens.
pub const WEBDRIVER_URL: &str = "http://localhost:4444";

/// Path to the built Tauri app binary (debug build inside Docker).
pub const GUI_BINARY: &str = "/app/target/debug/gui";

/// Shared fixture path used by the mock Claude process for per-scenario local
/// chat responses. The mock output directory is inherited by GUI child
/// processes, so responses can contain IDs created during the scenario.
pub const MOCK_CHAT_RESPONSE_FILE: &str = "/mocks/gui-acceptance-chat-response.txt";

/// Optional stream-json fixture the mock Claude process plays for each
/// non-envelope turn instead of [`MOCK_CHAT_RESPONSE_FILE`]'s text reply.
pub const MOCK_CHAT_TURN_FIXTURE_FILE: &str = "/mocks/gui-acceptance-chat-turn.jsonl";

pub fn mock_chat_release_file() -> std::path::PathBuf {
    std::path::Path::new(MOCK_CHAT_TURN_FIXTURE_FILE).with_extension("reply.release")
}

pub fn clear_mock_chat_fixtures() {
    let _ = std::fs::remove_file(MOCK_CHAT_RESPONSE_FILE);
    let _ = std::fs::remove_file(MOCK_CHAT_TURN_FIXTURE_FILE);
    let _ = std::fs::remove_file(mock_chat_release_file());
}

/// `MOCK_CAPTURE_DIR` of the harness processes the GUI launches, exported by
/// `docker/gui-test-entrypoint.sh` before tauri-driver starts: mock Claude
/// appends each launch's argv to `invocations.jsonl` and mock Codex each
/// app-server request to `codex_requests.jsonl`. Cleared before every scenario.
pub const HARNESS_CAPTURE_DIR: &str = "/tmp/gui-acceptance-harness-capture";

/// Base URL for the Tauri app inside WebDriver.
///
/// On Linux (WebKitGTK), Tauri v2 serves assets at `http://tauri.localhost`.
/// On macOS/Windows it uses the `tauri://localhost` custom scheme.
/// Override with the `TAURI_BASE_URL` environment variable if needed.
pub fn tauri_base_url() -> String {
    std::env::var("TAURI_BASE_URL").unwrap_or_else(|_| "http://tauri.localhost".to_string())
}

/// Scenario-owned WebDriver session, shared by its steps until explicitly closed.
///
/// The after-hook closes it after diagnostics, even for setup failures, so a
/// failed WebKit network process cannot contaminate the next scenario.
/// The `Mutex` ensures only one scenario drives the session at a time
/// (Cucumber concurrency is set to 1 anyway, but the Mutex makes it safe).
static WEBDRIVER: Mutex<Option<Arc<Mutex<Client>>>> = Mutex::const_new(None);

/// Get or initialize the global WebDriver session.
///
/// On first call, connects to the WebDriver endpoint and returns the
/// shared client handle. Subsequent calls return the same handle.
pub async fn webdriver() -> Arc<Mutex<Client>> {
    let mut saved = WEBDRIVER.lock().await;
    if let Some(client) = saved.as_ref() {
        return client.clone();
    }
    let client = create_webdriver().await;
    *saved = Some(client.clone());
    client
}

/// The application that a session opens.
pub fn gui_binary() -> String {
    std::env::var("GUI_BINARY").unwrap_or_else(|_| GUI_BINARY.to_string())
}

async fn create_webdriver() -> Arc<Mutex<Client>> {
    let webdriver_url =
        std::env::var("WEBDRIVER_URL").unwrap_or_else(|_| WEBDRIVER_URL.to_string());

    let gui_binary = gui_binary();

    let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":99".to_string());
    let claude_code_path = std::env::var("CLAUDE_CODE_PATH")
        .unwrap_or_else(|_| "/usr/local/bin/mock-claude".to_string());
    let codex_path =
        std::env::var("CODEX_PATH").unwrap_or_else(|_| "/usr/local/bin/mock-codex".to_string());
    let mock_output_dir = std::env::var("MOCK_OUTPUT_DIR").unwrap_or_else(|_| "/mocks".to_string());

    let mut app_env = serde_json::Map::new();
    app_env.insert("DISPLAY".to_string(), serde_json::Value::String(display));
    app_env.insert(
        "CLAUDE_CODE_PATH".to_string(),
        serde_json::Value::String(claude_code_path),
    );
    app_env.insert(
        "CODEX_PATH".to_string(),
        serde_json::Value::String(codex_path),
    );
    app_env.insert(
        "MOCK_OUTPUT_DIR".to_string(),
        serde_json::Value::String(mock_output_dir),
    );
    app_env.insert(
        "MOCK_STDIN_ASSISTANT_MESSAGE_FILE".to_string(),
        serde_json::Value::String(MOCK_CHAT_RESPONSE_FILE.to_string()),
    );
    app_env.insert(
        "MOCK_STDIN_TURN_FIXTURE_FILE".to_string(),
        serde_json::Value::String(MOCK_CHAT_TURN_FIXTURE_FILE.to_string()),
    );
    if let Ok(vtb_gate_path) = std::env::var("VTB_GATE_PATH") {
        app_env.insert(
            "VTB_GATE_PATH".to_string(),
            serde_json::Value::String(vtb_gate_path),
        );
    }

    if std::env::var("GUI_ACCEPTANCE_PODMAN").as_deref() == Ok("1")
        || std::env::var("GUI_ACCEPTANCE_COLIMA").as_deref() == Ok("1")
    {
        for name in [
            "HOME",
            "PATH",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_RUNTIME_DIR",
            "XDG_CACHE_HOME",
            "GSETTINGS_BACKEND",
            "DOCKER_HOST",
            "CONTAINER_HOST",
            "CONTAINER_CONNECTION",
            "PODMAN_COMPOSE_PROVIDER",
            "MOCK_CAPTURE_DIR",
        ] {
            if let Ok(value) = std::env::var(name) {
                app_env.insert(name.into(), value.into());
            }
        }
    }

    let capabilities = serde_json::json!({
        "tauri:options": {
            "application": gui_binary,
            "env": app_env
        }
    });

    let client = fantoccini::ClientBuilder::native()
        .capabilities(capabilities.as_object().unwrap().clone())
        .connect(&webdriver_url)
        .await
        .expect("failed to connect to tauri-driver — is it running on port 4444?");

    // Log the initial URL so we know what scheme Tauri is actually using.
    if let Ok(url) = client.current_url().await {
        eprintln!("DEBUG tauri initial URL: {}", url);
    }

    screenshot(&client, "startup", 0, "initial-app-state").await;

    Arc::new(Mutex::new(client))
}

/// Sanitise a string so it is safe to use as a filesystem path component.
///
/// Any character that is not alphanumeric or `-` is replaced with `_`.
pub fn sanitize_name(name: &str) -> String {
    name.replace(|c: char| !c.is_alphanumeric() && c != '-', "_")
}

/// Save a screenshot of the current WebDriver window to `/app/test-output/<dir>/`.
///
/// The file is named `<seq:03>-<label>.png` where `seq` is a per-scenario
/// sequence number so files sort in execution order.  Both `dir` and `label`
/// are sanitised so they are safe as filesystem path components.  Errors are
/// silently ignored so a failing screenshot never aborts the test.
pub async fn screenshot(client: &Client, dir: &str, seq: u32, label: &str) {
    if !capture_screenshot(full_screenshots(), label) {
        return;
    }
    let _timing = Timing::new("screenshot", label);
    if let Ok(Ok(png)) =
        tokio::time::timeout(std::time::Duration::from_secs(5), client.screenshot()).await
    {
        let safe_dir = sanitize_name(dir);
        let dir_path = format!("{}/{safe_dir}", output_dir().display());
        let _ = std::fs::create_dir_all(&dir_path);
        let safe = sanitize_name(label);
        let path = format!("{dir_path}/{seq:03}-{safe}.png");
        let _ = std::fs::write(&path, &png);
    }
}

/// Close and clear the session. Restart scenarios can then create a new app.
pub async fn close_webdriver() {
    let saved = WEBDRIVER.lock().await.take();
    if let Some(wd) = saved {
        let client = wd.lock().await;
        let _ = client.clone().close().await;
    }
}

/// Full diagnostics are opt-in; failures are always captured.
pub fn full_screenshots() -> bool {
    std::env::var("GUI_ACCEPTANCE_SCREENSHOTS").as_deref() == Ok("all")
}

fn capture_screenshot(full: bool, label: &str) -> bool {
    full || label.starts_with("fail-")
}

pub fn output_dir() -> std::path::PathBuf {
    std::env::var_os("ACCEPTANCE_OUTPUT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/app/test-output".into())
}

/// A drop guard records failures and unwinds as well as successful phases.
pub struct Timing {
    phase: &'static str,
    name: String,
    started: std::time::Instant,
}

impl Timing {
    pub fn new(phase: &'static str, name: &str) -> Self {
        Self {
            phase,
            name: name.into(),
            started: std::time::Instant::now(),
        }
    }
}

impl Drop for Timing {
    fn drop(&mut self) {
        use std::io::Write;
        let record = serde_json::json!({"suite": "gui", "phase": self.phase,
            "name": self.name, "duration_ms": self.started.elapsed().as_millis()});
        eprintln!("ACCEPTANCE_TIMING {record}");
        let dir = output_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("gui-timings.jsonl"))
        {
            let _ = writeln!(file, "{record}");
        }
    }
}

/// Poll immediately, bound both retries and slow predicates by one deadline,
/// and report the last observed state when readiness cannot be established.
pub async fn wait_until<F, Fut>(
    description: &str,
    timeout: std::time::Duration,
    mut probe: F,
) -> Result<(), String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<bool, String>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    let mut last = "condition was false".to_string();
    loop {
        match tokio::time::timeout_at(deadline, probe()).await {
            Ok(Ok(true)) => return Ok(()),
            Ok(Ok(false)) => last = "condition was false".into(),
            Ok(Err(error)) => last = error,
            Err(_) => {
                return Err(format!(
                    "Timed out after {timeout:?} waiting for {description}; {last}; probe exceeded deadline"
                ));
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "Timed out after {timeout:?} waiting for {description}; last observation: {last}"
            ));
        }
        tokio::time::sleep_until(std::cmp::min(
            deadline,
            tokio::time::Instant::now() + std::time::Duration::from_millis(50),
        ))
        .await;
    }
}

/// Evaluate an observable browser condition; include the final URL on failure.
pub async fn wait_for_js(
    client: &Client,
    description: &str,
    script: &str,
    args: Vec<serde_json::Value>,
    timeout: std::time::Duration,
) {
    let result = wait_until(description, timeout, || async {
        client
            .execute(script, args.clone())
            .await
            .map(|value| value.as_bool() == Some(true))
            .map_err(|error| error.to_string())
    })
    .await;
    if let Err(error) = result {
        // Bound diagnostics too: an unresponsive driver must not hang the suite.
        let url =
            tokio::time::timeout(std::time::Duration::from_secs(2), client.current_url()).await;
        panic!("{error}; current URL: {url:?}");
    }
}

pub async fn wait_for_page(client: &Client, path: &str, project: Option<&str>) {
    let selector = match path.split('?').next().unwrap_or(path) {
        "/attention" => "[data-testid='attention-list']",
        "/tasks" => "[data-testid='task-search-button']",
        "/design" => ".uv-controls",
        "/artifacts" => "[role='tree'][aria-label='Project artifacts']",
        "/settings" => "[data-testid='settings-page']",
        _ => "main",
    };
    wait_for_js(
        client,
        &format!("page {path} with project {project:?}"),
        r#"const [path, selector, project] = arguments;
        const expected = new URL(path, location.origin);
        const element = document.querySelector(selector);
        const trigger = document.querySelector('[data-testid="topbar-breadcrumb-project"]');
        return location.pathname === expected.pathname && location.search === expected.search &&
            !!element && element.getClientRects().length > 0 &&
            (!project || trigger?.getAttribute('aria-label') === 'Switch project, current: ' + project);"#,
        vec![path.into(), selector.into(), project.into()],
        std::time::Duration::from_secs(30),
    )
    .await;
}

/// Goes from the Attention landing page to Tasks through the rail, without
/// reloading the document.
pub async fn open_tasks_from_landing(client: &Client, project: Option<&str>) {
    wait_for_page(client, "/attention", project).await;

    click_when_ready(
        client,
        fantoccini::Locator::Css("[data-testid='sidebar-nav-tasks']"),
        "Tasks in the rail",
    )
    .await;

    wait_for_page(client, "/tasks", project).await;
}

/// Used before interacting with elements that may still be mounting or disabled.
pub async fn wait_actionable(element: &fantoccini::elements::Element) {
    wait_until(
        "visible, enabled interaction target",
        std::time::Duration::from_secs(5),
        || async {
            let visible = element.is_displayed().await.map_err(|e| e.to_string())?;
            let enabled = element.is_enabled().await.map_err(|e| e.to_string())?;
            Ok(visible && enabled)
        },
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

/// Retry only errors that guarantee the click was not dispatched. In particular,
/// do not repeat a command after a transport error with an unknown outcome.
fn retryable_click(error: &fantoccini::error::CmdError) -> bool {
    use fantoccini::error::{CmdError, ErrorStatus};
    matches!(error, CmdError::Standard(reply) if matches!(reply.error,
        ErrorStatus::ElementClickIntercepted | ErrorStatus::ElementNotInteractable
        | ErrorStatus::StaleElementReference | ErrorStatus::NoSuchElement))
}

/// Chat panes keep secondary actions (Files, start fresh…) in a `⋯`
/// overflow menu. Click the action matched by `css`: directly when it is on
/// the header, otherwise after opening the pane overflow menu that holds it.
pub async fn click_pane_action(client: &Client, css: &str, description: &str) {
    wait_for_js(
        client,
        &format!("{description} on a pane header or in its overflow menu"),
        r#"const [css] = arguments;
        const shown = (el) => el.getClientRects().length > 0;
        if ([...document.querySelectorAll(css)].some(shown)) return true;
        // Open one closed pane menu per pass; React renders it before the next.
        const closed = [...document.querySelectorAll('[data-testid="pane-overflow-menu"]')]
            .find((trigger) => shown(trigger) && trigger.getAttribute('aria-expanded') !== 'true');
        closed?.click();
        return false;"#,
        vec![css.into()],
        std::time::Duration::from_secs(10),
    )
    .await;
    click_when_ready(client, fantoccini::Locator::Css(css), description).await;
}

/// Chat history toggle: in the expanded pane header, or in the compact
/// pane's overflow menu. Pass to [`click_pane_action`].
pub const CHAT_HISTORY_ACTION: &str = "[data-testid='local-chat-workspace-history']";

/// Expand the compact chat panel into the workspace; a no-op when it is
/// already expanded. The compact panel keeps Expand in its overflow menu.
pub async fn expand_chat_workspace(client: &Client) {
    let expanded = client
        .find(fantoccini::Locator::Css(
            "[aria-label='Collapse chat workspace']",
        ))
        .await
        .is_ok();
    if !expanded {
        click_pane_action(
            client,
            "[data-testid='local-chat-workspace-expand']",
            "expand chat workspace",
        )
        .await;
    }
}

/// Set (`Some`) or flip (`None`) the chat list's "Show completed" filter,
/// which lives in the history drawer's filter menu. Leaves the menu closed.
pub async fn set_show_completed(client: &Client, on: Option<bool>) {
    wait_for_js(
        client,
        "Show completed in the chat list filters",
        r#"const [on] = arguments;
        const trigger = document.querySelector('[data-testid="local-chat-filters"]');
        if (!trigger) return false;
        const item = document.querySelector('[data-testid="local-chat-show-completed"]');
        if (!item) { trigger.click(); return false; }
        const checked = item.getAttribute('aria-checked') === 'true';
        // Selecting an item closes the menu; otherwise close it ourselves.
        if (on === null || checked !== on) item.click(); else trigger.click();
        return true;"#,
        vec![serde_json::json!(on)],
        std::time::Duration::from_secs(5),
    )
    .await;
}

/// Wait for a stable, unobstructed target after its panel finishes animating.
/// Re-resolve the locator so a React rerender cannot leave a stale target.
pub async fn click_when_ready(
    client: &Client,
    locator: fantoccini::Locator<'_>,
    description: &str,
) {
    let previous_rect = std::cell::Cell::new(None);
    wait_until(description, std::time::Duration::from_secs(5), || async {
        let result = async {
            let element = client.find(locator).await?;
            if !element.is_displayed().await? || !element.is_enabled().await? {
                previous_rect.set(None);
                return Ok(false);
            }
            let ready = client.execute(
                r#"const element = arguments[0];
                element.scrollIntoView({block: 'nearest', inline: 'nearest', behavior: 'instant'});
                for (let node = element; node; node = node.parentElement) {
                    if (node.getAnimations().some(animation =>
                        animation.playState === 'running' &&
                        Number.isFinite(animation.effect?.getComputedTiming().endTime))) return false;
                }
                const rect = element.getBoundingClientRect();
                const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
                if (hit && element.contains(hit)) return true;

                // Sticky diff headers can cover a target that nearest-edge
                // scrolling considers visible. Center it, then recheck on the
                // next probe; never click through an obstruction.
                element.scrollIntoView({block: 'center', inline: 'center', behavior: 'instant'});
                return false;"#,
                vec![serde_json::to_value(&element).expect("WebDriver element serializes")],
            ).await?;
            if ready.as_bool() != Some(true) {
                previous_rect.set(None);
                return Ok(false);
            }
            let rect = element.rectangle().await?;
            if previous_rect.replace(Some(rect)) != Some(rect) {
                return Ok(false);
            }
            element.click().await?;
            Ok::<_, fantoccini::error::CmdError>(true)
        }
        .await;
        match result {
            Ok(clicked) => Ok(clicked),
            Err(error) if retryable_click(&error) => {
                previous_rect.set(None);
                Err(error.to_string())
            }
            Err(error) => panic!("failed to click {description}: {error}"),
        }
    })
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

/// Click an SVG element with the real pointer, at the middle of its machine
/// part hit area (or its own box) once it has stopped moving and nothing
/// covers it. WebDriver's element click does not reach SVG groups in WebKitGTK.
pub async fn pointer_click_svg_when_ready(client: &Client, css: &str, description: &str) {
    pointer_clicks_svg_when_ready(client, css, description, 1).await;
}

async fn pointer_clicks_svg_when_ready(
    client: &Client,
    css: &str,
    description: &str,
    clicks: usize,
) {
    use fantoccini::actions::{InputSource, MouseActions, PointerAction};
    let point = std::cell::Cell::new(None);
    wait_until(description, std::time::Duration::from_secs(5), || async {
        let at = client
            .execute(
                r#"const el = document.querySelector(arguments[0]);
                if (!el) return null;
                const hit = el.querySelector('.md-part-hit') ?? el;
                const r = hit.getBoundingClientRect();
                if (r.width === 0 || r.height === 0) return null;
                const [x, y] = [Math.round(r.x + r.width / 2), Math.round(r.y + r.height / 2)];
                return el.contains(document.elementFromPoint(x, y)) ? [x, y] : null;"#,
                vec![css.into()],
            )
            .await
            .map_err(|e| e.to_string())?;
        let now = at
            .as_array()
            .map(|xy| (xy[0].as_i64().unwrap_or(0), xy[1].as_i64().unwrap_or(0)));
        // Settled: the same point on two probes in a row.
        Ok(now.is_some() && point.replace(now) == now)
    })
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    let (x, y) = point.get().expect("settled point");
    let pointer = MouseActions::new("svg-click".into()).then(PointerAction::MoveTo {
        duration: None,
        x,
        y,
    });
    let pointer = (0..clicks).fold(pointer, |actions, _| {
        actions
            .then(PointerAction::Down { button: 0 })
            .then(PointerAction::Up { button: 0 })
    });
    client
        .perform_actions(pointer)
        .await
        .unwrap_or_else(|error| panic!("failed to click {description}: {error}"));
    client
        .release_actions()
        .await
        .unwrap_or_else(|error| panic!("failed to release pointer after {description}: {error}"));
}

/// Choose `value` in a picker: a native `<select>`, or the app's `Dropdown`
/// (a trigger button whose open menu is an ARIA listbox of options carrying
/// `data-value`). Factory options can rerender while a workflow update
/// completes, and catalog-backed options can arrive disabled, so this retries.
/// One attempt to choose `value` in a native select or a listbox dropdown:
/// `Ok(true)` once it is selected, `Ok(false)` to retry.
pub async fn try_select(
    client: &Client,
    locator: fantoccini::Locator<'_>,
    value: &str,
) -> Result<bool, fantoccini::error::CmdError> {
    let element = client.find(locator).await?;
    if !element.is_displayed().await? || !element.is_enabled().await? {
        return Ok(false);
    }
    if element.tag_name().await?.eq_ignore_ascii_case("select") {
        element.select_by_value(value).await?;
        return Ok(true);
    }
    if element.attr("data-value").await?.as_deref() == Some(value) {
        return Ok(true);
    }
    if element.attr("aria-expanded").await?.as_deref() != Some("true")
        && let Err(error) = element.click().await
    {
        if !retryable_click(&error) {
            return Err(error);
        }
        client
            .execute(
                "arguments[0].click();",
                vec![serde_json::to_value(&element)?],
            )
            .await?;
    }
    let Some(list) = element.attr("aria-controls").await? else {
        return Ok(false);
    };
    // A missing or still-disabled option is retried; once chosen,
    // the next pass sees the trigger's new `data-value`. A menu
    // near a scroll edge can be reported as obscured, so an
    // intercepted pointer click falls back to activating the
    // option directly.
    let option_css =
        format!("[id='{list}'] [role='option'][data-value='{value}']:not([aria-disabled='true'])");
    let option = client.find(fantoccini::Locator::Css(&option_css)).await?;
    if let Err(error) = option.click().await {
        if !retryable_click(&error) {
            return Err(error);
        }
        client
            .execute(
                "document.querySelector(arguments[0])?.click();",
                vec![option_css.into()],
            )
            .await?;
    }
    Ok(false)
}

pub async fn select_when_ready(client: &Client, locator: fantoccini::Locator<'_>, value: &str) {
    wait_until(
        &format!("select option {value}"),
        std::time::Duration::from_secs(10),
        || async {
            let result = try_select(client, locator, value).await;
            match result {
                Ok(selected) => Ok(selected),
                Err(error) if retryable_click(&error) => Err(error.to_string()),
                Err(error) => panic!("failed to select {value}: {error}"),
            }
        },
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

/// Reuse the existing browser for a setup failure; never start one during cleanup.
pub async fn screenshot_existing_session(scenario: &str) {
    let saved = WEBDRIVER.lock().await.clone();
    if let Some(wd) = saved {
        let client = wd.lock().await;
        screenshot(&client, scenario, 999, "fail-setup").await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn readiness_returns_immediately() {
        let start = tokio::time::Instant::now();
        wait_until("ready", Duration::from_secs(10), || async { Ok(true) })
            .await
            .unwrap();
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn readiness_retries_until_state_changes() {
        let start = tokio::time::Instant::now();
        let calls = std::cell::Cell::new(0);
        wait_until("third probe", Duration::from_secs(10), || {
            calls.set(calls.get() + 1);
            std::future::ready(Ok(calls.get() == 3))
        })
        .await
        .unwrap();
        assert_eq!(calls.get(), 3);
        assert_eq!(start.elapsed(), Duration::from_millis(100));
    }

    #[tokio::test(start_paused = true)]
    async fn readiness_timeout_contains_condition_and_last_error() {
        let start = tokio::time::Instant::now();
        let error = wait_until(
            "project alpha on /tasks",
            Duration::from_secs(2),
            || async { Err("still on /design".into()) },
        )
        .await
        .unwrap_err();
        assert_eq!(start.elapsed(), Duration::from_secs(2));
        assert!(error.contains("project alpha on /tasks"), "{error}");
        assert!(error.contains("still on /design"), "{error}");
    }

    #[tokio::test(start_paused = true)]
    async fn readiness_bounds_hung_probe() {
        let start = tokio::time::Instant::now();
        let error = wait_until("hung driver", Duration::from_secs(2), || async {
            std::future::pending::<Result<bool, String>>().await
        })
        .await
        .unwrap_err();
        assert_eq!(start.elapsed(), Duration::from_secs(2));
        assert!(error.contains("probe exceeded deadline"), "{error}");
    }

    #[test]
    fn click_retries_only_known_pre_dispatch_errors() {
        use fantoccini::error::{CmdError, ErrorStatus, WebDriver};
        for status in [
            ErrorStatus::ElementClickIntercepted,
            ErrorStatus::ElementNotInteractable,
            ErrorStatus::StaleElementReference,
            ErrorStatus::NoSuchElement,
        ] {
            assert!(retryable_click(&CmdError::Standard(WebDriver::new(
                status,
                "not clicked"
            ))));
        }
        assert!(!retryable_click(&CmdError::Standard(WebDriver::new(
            ErrorStatus::Timeout,
            "unknown outcome"
        ))));
        assert!(!retryable_click(&CmdError::Lost(std::io::Error::other(
            "connection lost"
        ))));
    }

    #[test]
    fn screenshot_policy_keeps_failures_and_explicit_full_diagnostics() {
        assert!(!capture_screenshot(false, "after-click"));
        assert!(!capture_screenshot(false, "initial-app-state"));
        assert!(capture_screenshot(false, "fail-before-hook"));
        assert!(capture_screenshot(false, "fail-step"));
        assert!(capture_screenshot(true, "after-click"));
    }
}
