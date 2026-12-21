use std::time::Duration;

use cucumber::{then, when};
use fantoccini::Locator;

use crate::GuiWorld;

fn second_project_slug(world: &GuiWorld) -> String {
    world
        .second_project_slug
        .clone()
        .expect("no second project slug — tag the scenario @multi_project")
}

fn active_project_slug(world: &GuiWorld) -> String {
    world
        .project_slug
        .clone()
        .expect("no active project slug — the setup hook must register a project")
}

async fn wait_for_element_with_screenshots(
    world: &mut GuiWorld,
    locator: Locator<'_>,
    timeout: u64,
    label: &str,
    message: &str,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    let element = client
        .wait()
        .at_most(Duration::from_secs(timeout))
        .for_element(locator)
        .await;
    if element.is_err() {
        world.screenshot(&client, &format!("fail-{label}")).await;
    }
    assert!(element.is_ok(), "{message}");
    world.screenshot(&client, &format!("after-{label}")).await;
}

#[when("I initialize the prepared project directory through the GUI command")]
async fn initialize_prepared_project_directory(world: &mut GuiWorld) {
    let dir = tempfile::Builder::new()
        .prefix("gui-add-project-")
        .tempdir()
        .expect("failed to create project directory for GUI acceptance");
    let path = dir.path().to_path_buf();
    let slug = path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("temporary project directory should have a UTF-8 name")
        .to_ascii_lowercase();
    std::mem::forget(dir);
    world.project_creation_dir = Some(path.clone());
    world.gui_created_project_slug = Some(slug);

    let wd = world.wd();
    let client = wd.lock().await;
    let result = client
        .execute_async(
            r#"
                const done = arguments[arguments.length - 1];
                const internals = window.__TAURI_INTERNALS__;
                if (!internals || typeof internals.invoke !== "function") {
                    done({ error: "Tauri invoke API was not available" });
                    return;
                }
                internals.invoke("initialize_project", {
                    path: arguments[0],
                    name: null,
                    numbering: { key_prefix: null, number_existing: false },
                })
                    .then(async project => {
                        await internals.invoke("set_current_project", { slug: project.slug });
                        done({ slug: project.slug });
                    })
                    .catch(error => done({ error: String(error) }));
            "#,
            vec![serde_json::Value::String(
                path.to_string_lossy().into_owned(),
            )],
        )
        .await
        .expect("failed to invoke GUI project commands");
    assert_eq!(
        result.get("slug").and_then(serde_json::Value::as_str),
        world.gui_created_project_slug.as_deref(),
        "GUI project command failed: {result}"
    );
    client
        .goto(&gui_acceptance::tauri_base_url())
        .await
        .expect("failed to reload GUI after selecting the new project");
}

#[then(expr = "the GUI-created project should be active within {int} seconds")]
async fn gui_created_project_should_be_active(world: &mut GuiWorld, timeout: u64) {
    let slug = world
        .gui_created_project_slug
        .clone()
        .expect("project-creation step did not prepare a directory");
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "GUI-created project selected",
        "return document.querySelector('[data-testid=\"topbar-breadcrumb-project\"]')?.getAttribute('aria-label') === 'Switch project, current: ' + arguments[0];",
        vec![slug.clone().into()],
        Duration::from_secs(timeout),
    )
    .await;

    let projects: Vec<vertebrae_sacrum_client::ProjectResponse> = world
        .graphql_client
        .as_ref()
        .expect("configured Sacrum client not initialized")
        .execute(
            vertebrae_sacrum_client::queries::projects::LIST_PROJECTS,
            serde_json::json!({}),
            "projects",
        )
        .await
        .expect("failed to list projects after GUI creation");
    assert!(
        projects.iter().any(|p| p.slug == slug),
        "GUI did not create project {slug} in Sacrum"
    );
    world.screenshot(&client, "after-gui-project-created").await;
}

async fn click_project_entry(world: &mut GuiWorld, slug: &str) {
    let test_id = format!("project-switcher-entry-{slug}");
    let wd = world.wd();
    let client = wd.lock().await;
    let element = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css(&format!("[data-testid=\"{test_id}\"]")))
        .await
        .unwrap_or_else(|_| panic!("element with test id '{test_id}' not found within 5 seconds"));

    let element_json = serde_json::to_value(&element).expect("serialize element");
    let _ = client
        .execute(
            "arguments[0].scrollIntoView({block: 'center', inline: 'center'});",
            vec![element_json],
        )
        .await;
    gui_acceptance::wait_actionable(&element).await;
    element
        .click()
        .await
        .unwrap_or_else(|err| panic!("failed to click element with test id '{test_id}': {err}"));

    gui_acceptance::wait_for_js(
        &client,
        "selected project and closed switcher",
        "return document.querySelector('[data-testid=\"topbar-breadcrumb-project\"]')?.getAttribute('aria-label') === 'Switch project, current: ' + arguments[0] && !document.querySelector('[data-testid=\"project-switcher\"]');",
        vec![slug.into()],
        Duration::from_secs(10),
    )
    .await;
    world
        .screenshot(&client, &format!("after-click-testid-{test_id}"))
        .await;
}

#[when("I switch to the second project")]
async fn switch_to_second_project(world: &mut GuiWorld) {
    click_project_entry(world, &second_project_slug(world)).await;
}

#[then("the second project is selected")]
async fn second_project_selected(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "restored second project",
        "return document.querySelector('[data-testid=topbar-breadcrumb-project]')?.getAttribute('aria-label') === 'Switch project, current: ' + arguments[0];",
        vec![second_project_slug(world).into()],
        Duration::from_secs(10),
    )
    .await;
}

#[when("I return to the primary project")]
#[when("I click the active project entry")]
async fn click_primary_project_entry(world: &mut GuiWorld) {
    click_project_entry(world, &active_project_slug(world)).await;
}

#[when("I mark the current webview")]
async fn mark_current_webview(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    client
        .execute("window.__acceptanceProjectSwitch = true;", vec![])
        .await
        .unwrap();
}

#[then("the marked webview is still open")]
async fn assert_same_webview(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let marked = client
        .execute("return window.__acceptanceProjectSwitch === true;", vec![])
        .await
        .unwrap();
    assert_eq!(marked, true, "project selection reloaded the webview");
}

#[when(expr = "I create a task {string} in the second project")]
async fn create_second_project_task(world: &mut GuiWorld, title: String) {
    let config =
        vertebrae_sacrum_client::SacrumConfig::load_for_project(&second_project_slug(world))
            .unwrap();
    let previous = world.env.insert("VTB_PROJECT_ID".into(), config.project_id);
    world.run_vtb(&["add", &title]).await;
    world.env.insert("VTB_PROJECT_ID".into(), previous.unwrap());
    assert_eq!(
        world.last_exit_code, 0,
        "second project task creation failed: {}",
        world.last_stderr
    );
}

#[then(
    expr = "the active local chat should use the {string} project directory within {int} seconds"
)]
async fn active_local_chat_uses_project_directory(
    world: &mut GuiWorld,
    project: String,
    timeout: u64,
) {
    let expected_path = world.project_path(&project);
    let xpath =
        format!("//*[@data-testid='local-chat-window' and @data-project-path='{expected_path}']");
    wait_for_element_with_screenshots(
        world,
        Locator::XPath(&xpath),
        timeout,
        &format!("active-project-path-{project}"),
        &format!("expected the active local chat to use project '{project}' directory '{expected_path}' within {timeout}s"),
    )
    .await;
}

async fn set_model_settings_open(client: &fantoccini::Client, open: bool) {
    let css = "[data-testid='local-chat-model-settings']";
    let trigger = if open {
        Some(
            client
                .wait()
                .at_most(Duration::from_secs(10))
                .for_element(Locator::Css(css))
                .await
                .expect("local chat model settings trigger not found"),
        )
    } else {
        client.find(Locator::Css(css)).await.ok()
    };
    if let Some(trigger) = trigger {
        let is_open = trigger
            .attr("aria-expanded")
            .await
            .ok()
            .flatten()
            .as_deref()
            == Some("true");
        if is_open != open {
            gui_acceptance::click_when_ready(
                client,
                Locator::Css(css),
                "local chat model settings",
            )
            .await;
        }
    }
}

#[when(expr = "I choose local chat provider {string}")]
async fn choose_local_chat_provider(world: &mut GuiWorld, provider: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    set_model_settings_open(&client, true).await;
    gui_acceptance::select_when_ready(
        &client,
        Locator::Css("[data-testid='local-chat-provider-picker']"),
        &provider,
    )
    .await;
    set_model_settings_open(&client, false).await;
    world
        .screenshot(&client, &format!("after-select-provider-{provider}"))
        .await;
}

#[then(expr = "the local chat provider should be {string} within {int} seconds")]
async fn local_chat_provider_should_be(world: &mut GuiWorld, provider: String, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;
    set_model_settings_open(&client, true).await;
    gui_acceptance::wait_for_js(
        &client,
        "selected local chat provider",
        "return document.querySelector('[data-testid=\"local-chat-provider-picker\"]')?.getAttribute('data-value') === arguments[0];",
        vec![provider.clone().into()],
        Duration::from_secs(timeout),
    )
    .await;
    set_model_settings_open(&client, false).await;
    world
        .screenshot(&client, &format!("after-assert-provider-{provider}"))
        .await;
}

#[then(expr = "the second project is the active project within {int} seconds")]
async fn second_project_is_active_within(world: &mut GuiWorld, timeout: u64) {
    let slug = second_project_slug(world);
    {
        let wd = world.wd();
        let client = wd.lock().await;
        let trigger = client
            .wait()
            .at_most(Duration::from_secs(5))
            .for_element(Locator::Css("[data-testid=\"topbar-breadcrumb-project\"]"))
            .await
            .expect("title-bar project switcher not found within 5 seconds");
        gui_acceptance::wait_actionable(&trigger).await;
        trigger
            .click()
            .await
            .expect("failed to click the title-bar project name to re-open the switcher");
        world
            .screenshot(&client, "before-assert-second-project-active")
            .await;
    }

    let css = format!("[data-testid=\"project-switcher-entry-{slug}\"][aria-current=\"true\"]");
    wait_for_element_with_screenshots(
        world,
        Locator::Css(&css),
        timeout,
        "assert-second-project-active",
        &format!("expected the second project '{slug}' to be active within {timeout} seconds"),
    )
    .await;
}

#[then(
    expr = "the local chat history drawer should show the {string} project within {int} seconds"
)]
async fn local_chat_history_drawer_shows_project(
    world: &mut GuiWorld,
    project: String,
    timeout: u64,
) {
    let slug = match project.as_str() {
        "primary" => active_project_slug(world),
        "second" => second_project_slug(world),
        other => panic!("unknown acceptance project {other:?}; use primary or second"),
    };
    let xpath = format!(
        "//*[@data-testid='local-chat-mini-panel']//section[@aria-label='{slug} chats']//*[@data-testid='local-chat-history-drawer']"
    );
    wait_for_element_with_screenshots(
        world,
        Locator::XPath(&xpath),
        timeout,
        "assert-local-chat-project-group",
        &format!(
            "expected local chat history drawer for project '{slug}' within {timeout} seconds"
        ),
    )
    .await;
}

#[when("I configure a gate chat reply that pauses between chunks")]
async fn configure_paused_gate_chat(_world: &mut GuiWorld) {
    std::fs::write(
        gui_acceptance::MOCK_CHAT_TURN_FIXTURE_FILE,
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"Beginning primary review "}}
{"mock_wait_for_release":"reply"}
{"type":"content_block_delta","delta":{"type":"text_delta","text":"and finishing it"}}
{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-4","content":[{"type":"text","text":"Beginning primary review and finishing it"}]}}
{"type":"result","subtype":"success","result":"done"}
"#,
    )
    .expect("install the split gate chat reply");
}

#[when("I release the gate chat reply")]
async fn release_gate_chat(_world: &mut GuiWorld) {
    std::fs::write(gui_acceptance::mock_chat_release_file(), "").expect("release gate chat");
}
