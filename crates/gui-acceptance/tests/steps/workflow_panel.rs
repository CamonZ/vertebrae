use std::time::{Duration, Instant};

use cucumber::{then, when};
use fantoccini::{Client, Locator};
use serde_json::Value;

use crate::GuiWorld;

const CLI_TIMEOUT: Duration = Duration::from_secs(10);

const ALT: &str = "\u{E00A}";
const ARROW_UP: &str = "\u{E013}";
const ARROW_DOWN: &str = "\u{E015}";
const RELEASE_MODIFIERS: &str = "\u{E000}";
const BACKSPACE: &str = "\u{E003}";
const ENTER: &str = "\u{E007}";

fn names(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn xpath_literal(text: &str) -> String {
    if !text.contains('\'') {
        return format!("'{text}'");
    }

    let parts: Vec<String> = text.split('\'').map(|part| format!("'{part}'")).collect();
    format!("concat({})", parts.join(", \"'\", "))
}

async fn read_js(client: &Client, script: &str, args: Vec<Value>) -> Value {
    client
        .execute(script, args)
        .await
        .unwrap_or_else(|error| panic!("browser script failed: {error}"))
}

async fn wait_for_value(
    world: &mut GuiWorld,
    tag: &str,
    description: &str,
    script: &str,
    args: Vec<Value>,
    expected: &Value,
    timeout: Duration,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    let deadline = Instant::now() + timeout;

    loop {
        let observed = read_js(&client, script, args.clone()).await;
        if &observed == expected {
            world
                .screenshot(&client, &format!("after-assert-{tag}"))
                .await;
            return;
        }

        if Instant::now() >= deadline {
            world.screenshot(&client, &format!("fail-{tag}")).await;
            panic!("{description}: expected {expected}, observed {observed}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn js_click(world: &mut GuiWorld, css: &str, description: &str, tag: &str) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        description,
        r#"const element = document.querySelector(arguments[0]);
        if (!element || element.disabled) return false;
        element.scrollIntoView({block: 'center', inline: 'nearest', behavior: 'instant'});
        element.focus();
        element.click();
        return true;"#,
        vec![css.into()],
        Duration::from_secs(5),
    )
    .await;
    world.screenshot(&client, tag).await;
}

async fn vtb_json(world: &mut GuiWorld, args: &[&str]) -> Value {
    let full: Vec<&str> = std::iter::once("--json")
        .chain(args.iter().copied())
        .collect();
    world
        .run_vtb_ok(&full, &format!("vtb {}", args.join(" ")))
        .await;
    serde_json::from_str(&world.last_stdout).unwrap_or_else(|error| {
        panic!(
            "vtb {} returned invalid JSON ({error}):\n{}",
            args.join(" "),
            world.last_stdout
        )
    })
}

async fn find_workflow_id(world: &mut GuiWorld, name: &str) -> Option<String> {
    if let Some(id) = world.workflow_id_by_name(name) {
        return Some(id.clone());
    }

    let workflows = vtb_json(world, &["workflow", "list"]).await;
    let id = workflows
        .as_array()
        .into_iter()
        .flatten()
        .find(|workflow| workflow["name"] == name)
        .and_then(|workflow| workflow["id"].as_str())
        .map(ToOwned::to_owned)?;

    world.track_workflow(id.clone(), Some(name.to_owned()));
    Some(id)
}

async fn workflow_id(world: &mut GuiWorld, name: &str) -> String {
    let deadline = Instant::now() + CLI_TIMEOUT;

    loop {
        if let Some(id) = find_workflow_id(world, name).await {
            return id;
        }

        assert!(
            Instant::now() < deadline,
            "workflow '{name}' does not exist in the CLI"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn workflow_steps(world: &mut GuiWorld, workflow_id: &str) -> Vec<(String, String)> {
    let detail = vtb_json(world, &["workflow", "show", workflow_id]).await;
    let mut steps: Vec<(i64, String, String)> = detail["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|step| {
            (
                step["order"].as_i64().unwrap_or_default(),
                step["id"].as_str().unwrap_or_default().to_owned(),
                step["name"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();

    steps.sort_by_key(|(order, _, _)| *order);
    steps.into_iter().map(|(_, id, name)| (id, name)).collect()
}

async fn step_transitions(world: &mut GuiWorld, workflow: &str, step: &str) -> Vec<String> {
    let id = workflow_id(world, workflow).await;
    let steps = workflow_steps(world, &id).await;
    let step_id = steps
        .iter()
        .find(|(_, name)| name == step)
        .map(|(id, _)| id.clone())
        .unwrap_or_else(|| panic!("step '{step}' is not in workflow '{workflow}'"));

    let detail = vtb_json(world, &["step", "show", &step_id]).await;
    let mut targets: Vec<String> = detail["transitions_to"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|target| {
            steps.iter().find(|(id, _)| id == target).map_or_else(
                || format!("<other workflow step {target}>"),
                |(_, name)| name.clone(),
            )
        })
        .collect();

    targets.sort();
    targets
}

async fn workflow_routes(world: &mut GuiWorld, workflow: &str) -> Vec<String> {
    let id = workflow_id(world, workflow).await;
    let workflows = vtb_json(world, &["workflow", "list"]).await;
    let transitions = vtb_json(
        world,
        &["workflow", "transition", "list", "--workflow-id", &id],
    )
    .await;

    transitions
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|transition| transition["to_workflow"].as_str())
        .map(|target| {
            workflows
                .as_array()
                .into_iter()
                .flatten()
                .find(|workflow| workflow["id"] == target)
                .and_then(|workflow| workflow["name"].as_str())
                .unwrap_or(target)
                .to_owned()
        })
        .collect()
}

async fn eventually<T, F>(world: &mut GuiWorld, description: &str, expected: &T, mut observe: F)
where
    T: PartialEq + std::fmt::Debug,
    F: for<'w> FnMut(
        &'w mut GuiWorld,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + 'w>>,
{
    let deadline = Instant::now() + CLI_TIMEOUT;

    loop {
        let observed = observe(world).await;
        if &observed == expected {
            return;
        }

        assert!(
            Instant::now() < deadline,
            "{description}: expected {expected:?}, observed {observed:?}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[when(expr = "I set the {string} field to {string} in the element with test id {string}")]
async fn set_inline_field(world: &mut GuiWorld, label: String, value: String, container: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let scope = format!("[data-testid=\"{container}\"]");

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css(&format!("{scope} [data-inline-edit=\"{label}\"]")),
        &format!("{label} field"),
    )
    .await;

    let input = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css(&format!(
            "{scope} input[aria-label=\"{label}\"]"
        )))
        .await
        .unwrap_or_else(|_| panic!("{label} input did not open"));
    gui_acceptance::wait_actionable(&input).await;
    let replacement = if value.is_empty() {
        BACKSPACE
    } else {
        value.as_str()
    };
    input
        .send_keys(&format!("{replacement}{ENTER}"))
        .await
        .unwrap_or_else(|_| panic!("type into {label}"));

    world
        .screenshot(&client, &format!("after-set-{label}"))
        .await;
}

#[then(
    expr = "the {string} field in the element with test id {string} should show {string} within {int} seconds"
)]
async fn inline_field_shows(
    world: &mut GuiWorld,
    label: String,
    container: String,
    expected: String,
    timeout: u64,
) {
    wait_for_value(
        world,
        &format!("field-{label}"),
        &format!("{label} field in {container}"),
        r#"const field = document.querySelector(`[data-testid="${arguments[0]}"] [data-inline-edit="${arguments[1]}"]`);
        return field ? field.textContent.trim() : null;"#,
        vec![container.into(), label.into()],
        &Value::String(expected),
        Duration::from_secs(timeout),
    )
    .await;
}

#[when(expr = "I add the step {string} in the open workflow panel")]
async fn add_step_in_panel(world: &mut GuiWorld, name: String) {
    let wd = world.wd();
    let client = wd.lock().await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[data-testid='workflow-add-step']"),
        "Add step button",
    )
    .await;
    let input = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css(
            "[data-testid='step-create-editor'] input[placeholder='Step name']",
        ))
        .await
        .expect("step name input did not appear");
    gui_acceptance::wait_actionable(&input).await;
    input
        .send_keys(&format!("{name}{ENTER}"))
        .await
        .expect("type step name and press Enter");

    gui_acceptance::wait_for_js(
        &client,
        &format!("step '{name}' in the workflow panel"),
        r#"return [...document.querySelectorAll('[data-testid="workflow-step-name"]')]
            .some((element) => element.textContent.trim() === arguments[0]);"#,
        vec![name.clone().into()],
        Duration::from_secs(10),
    )
    .await;
    world
        .screenshot(&client, &format!("after-add-step-{name}"))
        .await;
}

#[when(expr = "I move the step {string} {word} in the open workflow panel")]
async fn move_step_in_panel(world: &mut GuiWorld, name: String, direction: String) {
    let arrow = match direction.as_str() {
        "up" => ARROW_UP,
        "down" => ARROW_DOWN,
        other => panic!("unsupported direction '{other}'"),
    };

    let wd = world.wd();
    let client = wd.lock().await;
    let handle = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css(&format!(
            "[data-testid='workflow-steps'] button[aria-label=\"Move {name}\"]"
        )))
        .await
        .unwrap_or_else(|_| panic!("drag handle for '{name}' not found"));
    gui_acceptance::wait_actionable(&handle).await;
    handle
        .send_keys(&format!("{ALT}{arrow}{RELEASE_MODIFIERS}"))
        .await
        .unwrap_or_else(|_| panic!("move '{name}' {direction}"));

    world
        .screenshot(&client, &format!("after-move-{name}-{direction}"))
        .await;
}

#[when(expr = "I open the step {string} from the open workflow panel")]
async fn open_step_from_panel(world: &mut GuiWorld, name: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let xpath = format!(
        "//*[@data-testid='workflow-step-row']//button[.//*[@data-testid='workflow-step-name' and normalize-space(.)={}]]",
        xpath_literal(&name)
    );

    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath(&xpath),
        &format!("step row '{name}'"),
    )
    .await;
    world
        .screenshot(&client, &format!("after-open-step-{name}"))
        .await;
}

#[when("I edit the open step")]
async fn edit_open_step(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//div[contains(concat(' ', normalize-space(@class), ' '), ' wfd-hd-top ')]//button[normalize-space(.)='Edit']"),
        "step Edit button",
    )
    .await;
    client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css("[data-testid='step-editor']"))
        .await
        .expect("step editor did not open");
    world.screenshot(&client, "after-edit-open-step").await;
}

#[when("I save the open step")]
async fn save_open_step(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Save step']"),
        "Save step button",
    )
    .await;
    gui_acceptance::wait_for_js(
        &client,
        "step editor to close after saving",
        "return !document.querySelector('[data-testid=\"step-editor\"]');",
        vec![],
        Duration::from_secs(10),
    )
    .await;
    world.screenshot(&client, "after-save-open-step").await;
}

#[then(expr = "the step editor should offer transitions to exactly {string}")]
async fn step_editor_offers_transitions(world: &mut GuiWorld, expected: String) {
    js_click(
        world,
        "[data-testid='step-editor'] [data-testid='step-transitions-add']",
        "step transition picker to open",
        "after-open-transition-picker",
    )
    .await;

    let expected = Value::from(names(&expected));
    wait_for_value(
        world,
        "transition-options",
        "transition candidates",
        r#"return [...document.querySelectorAll('[data-testid="step-editor"] [data-testid^="step-transition-option-"]')]
            .map((option) => option.textContent.replace(/^\+/, '').trim());"#,
        vec![],
        &expected,
        Duration::from_secs(5),
    )
    .await;
}

#[when(expr = "I add a transition to {string} in the step editor")]
async fn add_transition(world: &mut GuiWorld, name: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let xpath = format!(
        "//*[@data-testid='step-editor']//button[starts-with(@data-testid, 'step-transition-option-') and normalize-space(substring-after(., '+'))={}]",
        xpath_literal(&name)
    );

    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath(&xpath),
        &format!("transition option '{name}'"),
    )
    .await;
    world
        .screenshot(&client, &format!("after-add-transition-{name}"))
        .await;
}

#[when(expr = "I remove the transition to {string} in the step editor")]
async fn remove_transition(world: &mut GuiWorld, name: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css(&format!(
            "[data-testid='step-editor'] button[aria-label=\"Remove transition to {name}\"]"
        )),
        &format!("remove transition to '{name}'"),
    )
    .await;
    world
        .screenshot(&client, &format!("after-remove-transition-{name}"))
        .await;
}

#[when(expr = "I add a route to {string} in the open workflow panel")]
async fn add_route(world: &mut GuiWorld, name: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let xpath = format!(
        "//*[starts-with(@data-testid, 'workflow-route-option-') and normalize-space(.)={}]",
        xpath_literal(&name)
    );

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[data-testid='workflow-add-route']"),
        "Add route menu",
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath(&xpath),
        &format!("route option '{name}'"),
    )
    .await;
    world
        .screenshot(&client, &format!("after-add-route-{name}"))
        .await;
}

#[when(expr = "I remove the route to {string} in the open workflow panel")]
async fn remove_route(world: &mut GuiWorld, name: String) {
    js_click(
        world,
        &format!("[data-testid='workflow-routes'] button[aria-label=\"Remove route to {name}\"]"),
        &format!("remove route to '{name}'"),
        &format!("after-remove-route-{name}"),
    )
    .await;
}

#[then(expr = "the open workflow panel should list the steps {string} within {int} seconds")]
async fn panel_lists_steps(world: &mut GuiWorld, expected: String, timeout: u64) {
    wait_for_value(
        world,
        "panel-steps",
        "workflow panel step order",
        r#"return [...document.querySelectorAll('[data-testid="workflow-panel"] [data-testid="workflow-step-name"]')]
            .map((element) => element.textContent.trim());"#,
        vec![],
        &Value::from(names(&expected)),
        Duration::from_secs(timeout),
    )
    .await;
}

#[when(expr = "I click the {string} button in the element with test id {string}")]
async fn click_button_in(world: &mut GuiWorld, label: String, container: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let xpath = format!(
        "//*[@data-testid={}]//button[normalize-space(.)={}]",
        xpath_literal(&container),
        xpath_literal(&label)
    );

    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath(&xpath),
        &format!("'{label}' button in {container}"),
    )
    .await;
    world
        .screenshot(&client, &format!("after-click-{label}"))
        .await;
}

#[then(expr = "the {string} button in the element with test id {string} should be disabled")]
async fn button_is_disabled(world: &mut GuiWorld, label: String, container: String) {
    wait_for_value(
        world,
        &format!("disabled-{label}"),
        &format!("'{label}' button in {container}"),
        r#"const button = [...document.querySelectorAll(`[data-testid="${arguments[0]}"] button`)]
            .find((candidate) => candidate.textContent.trim() === arguments[1]);
        return button ? button.disabled : null;"#,
        vec![container.into(), label.into()],
        &Value::Bool(true),
        Duration::from_secs(5),
    )
    .await;
}

#[then(expr = "the workflow {string} should have the steps {string} via the CLI")]
async fn cli_workflow_steps(world: &mut GuiWorld, workflow: String, expected: String) {
    let id = workflow_id(world, &workflow).await;
    let expected = names(&expected);

    eventually(
        world,
        &format!("steps of '{workflow}' in the CLI"),
        &expected,
        |world| {
            let id = id.clone();
            Box::pin(async move {
                workflow_steps(world, &id)
                    .await
                    .into_iter()
                    .map(|(_, name)| name)
                    .collect::<Vec<_>>()
            })
        },
    )
    .await;
}

#[then(expr = "the workflow {string} should have factory {string} via the CLI")]
async fn cli_workflow_factory(world: &mut GuiWorld, workflow: String, expected: String) {
    let id = workflow_id(world, &workflow).await;
    let expected = Some(expected).filter(|factory| !factory.is_empty());

    eventually(
        world,
        &format!("factory of '{workflow}' in the CLI"),
        &expected,
        |world| {
            let id = id.clone();
            Box::pin(async move {
                let detail = vtb_json(world, &["workflow", "show", &id]).await;
                detail["factory_name"].as_str().map(ToOwned::to_owned)
            })
        },
    )
    .await;
}

#[then(expr = "the step {string} of workflow {string} should transition to {string} via the CLI")]
async fn cli_step_transitions(
    world: &mut GuiWorld,
    step_name: String,
    workflow: String,
    expected: String,
) {
    let mut expected = names(&expected);
    expected.sort();

    eventually(
        world,
        &format!("transitions of '{step_name}' in the CLI"),
        &expected,
        |world| {
            let (workflow, step) = (workflow.clone(), step_name.clone());
            Box::pin(async move { step_transitions(world, &workflow, &step).await })
        },
    )
    .await;
}

#[then(expr = "the workflow {string} should route to {string} via the CLI")]
async fn cli_workflow_routes(world: &mut GuiWorld, workflow: String, expected: String) {
    let expected = names(&expected);

    eventually(
        world,
        &format!("routes of '{workflow}' in the CLI"),
        &expected,
        |world| {
            let workflow = workflow.clone();
            Box::pin(async move { workflow_routes(world, &workflow).await })
        },
    )
    .await;
}

#[then(expr = "the workflow {string} should not exist via the CLI")]
async fn cli_workflow_absent(world: &mut GuiWorld, workflow: String) {
    eventually(
        world,
        &format!("'{workflow}' removed in the CLI"),
        &false,
        |world| {
            let workflow = workflow.clone();
            Box::pin(async move {
                let workflows = vtb_json(world, &["workflow", "list"]).await;
                workflows
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|candidate| candidate["name"] == workflow.as_str())
            })
        },
    )
    .await;
}
