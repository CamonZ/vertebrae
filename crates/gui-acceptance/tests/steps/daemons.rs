use std::time::Duration;

use cucumber::{given, then, when};
use fantoccini::{Client, Locator};

use crate::GuiWorld;

fn registered_daemon_name(world: &GuiWorld) -> &str {
    world
        .daemon_name
        .as_deref()
        .expect("the scenario has not registered a daemon")
}

fn registered_daemon_row_xpath(name: &str) -> String {
    format!("//button[starts-with(@aria-label, '{name},')]")
}

async fn element_text(client: &Client, css: &str, timeout: u64, label: &str) -> String {
    let el = client
        .wait()
        .at_most(Duration::from_secs(timeout))
        .for_element(Locator::Css(css))
        .await
        .unwrap_or_else(|_| panic!("{label} was not rendered"));
    let json = serde_json::to_value(&el).expect("serialize element");
    client
        .execute("return arguments[0].textContent || '';", vec![json])
        .await
        .unwrap_or_else(|_| panic!("failed to read {label}"))
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

async fn click_test_id(world: &mut GuiWorld, test_id: &str) {
    let wd = world.wd();
    let client = wd.lock().await;
    let element = client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(Locator::Css(&format!("[data-testid='{test_id}']")))
        .await
        .unwrap_or_else(|_| panic!("element with test id '{test_id}' was not found"));
    gui_acceptance::wait_actionable(&element).await;
    element
        .click()
        .await
        .unwrap_or_else(|_| panic!("failed to click element with test id '{test_id}'"));
    world
        .screenshot(&client, &format!("after-click-{test_id}"))
        .await;
}

#[then(expr = "the renamed daemon row should be visible within {int} seconds")]
#[then(expr = "the registered daemon row should be visible within {int} seconds")]
async fn wait_for_registered_daemon_row(world: &mut GuiWorld, timeout: u64) {
    let name = registered_daemon_name(world).to_string();
    let wd = world.wd();
    let client = wd.lock().await;
    let row = client
        .wait()
        .at_most(Duration::from_secs(timeout))
        .for_element(Locator::XPath(&registered_daemon_row_xpath(&name)))
        .await
        .unwrap_or_else(|_| {
            panic!("registered daemon '{name}' was not visible within {timeout} seconds")
        });

    let test_id = row
        .attr("data-testid")
        .await
        .expect("failed to read registered daemon row test id")
        .expect("registered daemon row has no test id");
    let daemon_id = test_id
        .strip_prefix("daemon-row-")
        .expect("registered daemon row test id has an unexpected format")
        .to_string();
    world.daemon_id = Some(daemon_id);
    world
        .screenshot(&client, "registered-daemon-row-visible")
        .await;
}

#[given("the GUI is showing the daemon fleet")]
async fn gui_showing_daemon_fleet(world: &mut GuiWorld) {
    crate::steps::navigation::navigate_to(world, "/daemons", "nav-daemons").await;
}

#[when("I register a uniquely named daemon")]
async fn register_unique_daemon(world: &mut GuiWorld) {
    let name = format!("gui-acceptance-daemon-{}", uuid::Uuid::new_v4());
    world.daemon_name = Some(name.clone());

    click_test_id(world, "daemon-register").await;

    let wd = world.wd();
    {
        let client = wd.lock().await;
        let input = client
            .wait()
            .at_most(Duration::from_secs(10))
            .for_element(Locator::Css("[data-testid='daemon-enrollment-name']"))
            .await
            .expect("daemon enrollment name input was not rendered");
        gui_acceptance::wait_actionable(&input).await;
        input
            .send_keys(&name)
            .await
            .expect("failed to enter the daemon name");
    }

    click_test_id(world, "daemon-enrollment-create").await;

    let client = wd.lock().await;
    client
        .wait()
        .at_most(Duration::from_secs(15))
        .for_element(Locator::Css("[data-testid='daemon-enrollment-token-step']"))
        .await
        .expect("daemon enrollment token step was not rendered");

    let daemon_id = element_text(
        &client,
        "[data-testid='daemon-enrollment-token-step'] code",
        5,
        "daemon ID",
    )
    .await
    .trim()
    .to_owned();
    world.daemon_id = Some(daemon_id);
    world
        .screenshot(&client, "daemon-enrollment-token-step-visible")
        .await;
}

#[when("I rename the registered daemon to a new unique name")]
async fn rename_registered_daemon(world: &mut GuiWorld) {
    let new_name = format!("gui-acceptance-renamed-{}", uuid::Uuid::new_v4());
    let wd = world.wd();
    let client = wd.lock().await;
    let editor = Locator::Css("[data-testid='daemon-inspector-name-editor']");
    client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(editor)
        .await
        .expect("daemon name editor was not rendered");
    gui_acceptance::click_when_ready(&client, editor, "daemon name editor").await;

    let input = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css(
            "[data-testid='daemon-inspector-name-editor'] input",
        ))
        .await
        .expect("daemon name input was not rendered");
    gui_acceptance::wait_actionable(&input).await;
    input
        .send_keys(&format!("{new_name}\u{E007}"))
        .await
        .expect("failed to submit the daemon rename");
    world.daemon_name = Some(new_name);
    world.screenshot(&client, "daemon-rename-submitted").await;
}

#[when("I reveal the registered daemon enrollment token")]
async fn reveal_registered_daemon_enrollment_token(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let reveal = client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(Locator::XPath(
            "//div[@data-testid='daemon-enrollment-token-step']//button[normalize-space()='Reveal']",
        ))
        .await
        .expect("daemon enrollment token reveal button was not rendered");
    gui_acceptance::wait_actionable(&reveal).await;
    reveal
        .click()
        .await
        .expect("failed to reveal daemon enrollment token");

    let token = element_text(
        &client,
        "[data-testid='daemon-enrollment-token-step'] [aria-label='Enrollment token']",
        5,
        "revealed daemon enrollment token",
    )
    .await;
    assert!(
        !token.trim().is_empty(),
        "daemon enrollment token was empty"
    );
    world.daemon_enrollment_token = Some(token);
}

#[when("I start the registered daemon")]
async fn start_registered_daemon(world: &mut GuiWorld) {
    world.start_standalone_daemon().await;
}

#[then(expr = "the GUI should show the renamed daemon in the inspector within {int} seconds")]
async fn renamed_daemon_is_in_inspector(world: &mut GuiWorld, timeout: u64) {
    let name = registered_daemon_name(world).to_string();
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        &format!("renamed daemon '{name}' in inspector"),
        "return document.querySelector('[data-testid=\"daemon-inspector-title\"]')?.textContent?.trim() === arguments[0];",
        vec![name.into()],
        Duration::from_secs(timeout),
    )
    .await;
    world.screenshot(&client, "renamed-daemon-inspector").await;
}

#[when("I search for the registered daemon")]
async fn search_for_registered_daemon(world: &mut GuiWorld) {
    let name = registered_daemon_name(world).to_string();
    let wd = world.wd();
    let client = wd.lock().await;
    let input = client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(Locator::Css("[data-testid='daemons-search']"))
        .await
        .expect("daemon search input was not rendered");
    gui_acceptance::wait_actionable(&input).await;
    input
        .send_keys(&name)
        .await
        .expect("failed to search for the registered daemon");
    world
        .screenshot(&client, "searched-registered-daemon")
        .await;
}

#[when("I open the registered daemon inspector")]
async fn open_registered_daemon_inspector(world: &mut GuiWorld) {
    let name = registered_daemon_name(world).to_string();
    let wd = world.wd();
    let client = wd.lock().await;
    let row = client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(Locator::XPath(&registered_daemon_row_xpath(&name)))
        .await
        .expect("registered daemon row was not rendered");
    gui_acceptance::wait_actionable(&row).await;
    row.click().await.expect("failed to open daemon inspector");
    world
        .screenshot(&client, "registered-daemon-inspector-open")
        .await;
}

#[then(expr = "the daemon group {string} should be expanded within {int} seconds")]
async fn daemon_group_expanded(world: &mut GuiWorld, status: String, timeout: u64) {
    assert_daemon_group_expanded(world, &status, true, timeout).await;
}

#[then(expr = "the daemon group {string} should be collapsed within {int} seconds")]
async fn daemon_group_collapsed(world: &mut GuiWorld, status: String, timeout: u64) {
    assert_daemon_group_expanded(world, &status, false, timeout).await;
}

async fn assert_daemon_group_expanded(
    world: &mut GuiWorld,
    status: &str,
    expected: bool,
    timeout: u64,
) {
    let test_id = format!("daemon-group-toggle-{status}");
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        &format!("daemon group '{status}' expanded={expected}"),
        "return document.querySelector(`[data-testid='${arguments[0]}']`)?.getAttribute('aria-expanded') === arguments[1];",
        vec![test_id.into(), (if expected { "true" } else { "false" }).into()],
        Duration::from_secs(timeout),
    )
    .await;
    world
        .screenshot(&client, &format!("assert-group-{status}-{expected}"))
        .await;
}

#[then(expr = "the daemon inspector should close within {int} seconds")]
async fn daemon_inspector_closes(world: &mut GuiWorld, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "daemon inspector closed",
        "return !document.querySelector('[data-testid=\"daemon-inspector\"]');",
        vec![],
        Duration::from_secs(timeout),
    )
    .await;
    world.screenshot(&client, "daemon-inspector-closed").await;
}

#[then(expr = "the registered daemon row should disappear within {int} seconds")]
async fn registered_daemon_row_disappears(world: &mut GuiWorld, timeout: u64) {
    let name = registered_daemon_name(world).to_string();
    let wd = world.wd();
    let client = wd.lock().await;
    let xpath = registered_daemon_row_xpath(&name);
    gui_acceptance::wait_for_js(
        &client,
        "registered daemon row disappeared",
        "return !document.evaluate(arguments[0], document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null).singleNodeValue;",
        vec![xpath.into()],
        Duration::from_secs(timeout),
    )
    .await;
    world
        .screenshot(&client, "registered-daemon-row-disappeared")
        .await;
}
