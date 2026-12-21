use std::time::Duration;

use cucumber::{given, then, when};
use fantoccini::{
    Client, Locator,
    actions::{InputSource, KeyAction, KeyActions},
};

use crate::GuiWorld;

pub async fn navigate_to(world: &mut GuiWorld, path: &str, label: &str) {
    let wd = world.wd();
    let client = wd.lock().await;
    let url = format!("{}{}", gui_acceptance::tauri_base_url(), path);
    client
        .goto(&url)
        .await
        .unwrap_or_else(|_| panic!("failed to navigate to {path}"));
    gui_acceptance::wait_for_page(&client, path, world.project_slug.as_deref()).await;
    world.screenshot(&client, label).await;
}

async fn assert_element_appears(
    world: &mut GuiWorld,
    locator: Locator<'_>,
    timeout: u64,
    tag: &str,
    message: &str,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    world
        .screenshot(&client, &format!("before-assert-{tag}"))
        .await;
    let element = client
        .wait()
        .at_most(Duration::from_secs(timeout))
        .for_element(locator)
        .await;
    if element.is_err() {
        world.screenshot(&client, &format!("fail-{tag}")).await;
    }
    assert!(element.is_ok(), "{message}");
    world
        .screenshot(&client, &format!("after-assert-{tag}"))
        .await;
}

async fn assert_element_absent(
    world: &mut GuiWorld,
    locator: Locator<'_>,
    timeout: u64,
    tag: &str,
    message: &str,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    world
        .screenshot(&client, &format!("before-assert-{tag}"))
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout);
    loop {
        if client.find(locator).await.is_err() {
            world
                .screenshot(&client, &format!("after-assert-{tag}"))
                .await;
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            world.screenshot(&client, &format!("fail-{tag}")).await;
            panic!("{message}");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn poll_until(
    world: &mut GuiWorld,
    timeout: u64,
    interval_ms: u64,
    tag: &str,
    before_shot: bool,
    mut check: impl AsyncFnMut(&Client) -> bool,
    on_timeout: impl FnOnce() -> String,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    if before_shot {
        world
            .screenshot(&client, &format!("before-assert-{tag}"))
            .await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout);
    loop {
        if check(&client).await {
            world
                .screenshot(&client, &format!("after-assert-{tag}"))
                .await;
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            world.screenshot(&client, &format!("fail-{tag}")).await;
            panic!("{}", on_timeout());
        }
        tokio::time::sleep(Duration::from_millis(interval_ms)).await;
    }
}

fn write_mock_chat_reply(response: &str) {
    std::fs::write(gui_acceptance::MOCK_CHAT_RESPONSE_FILE, response)
        .expect("write mock local chat response");
}

#[given("the GUI is showing the task list")]
async fn gui_showing_task_list(world: &mut GuiWorld) {
    navigate_to(world, "/tasks", "nav-tasks").await;
}

#[given("the GUI is showing project artifacts")]
async fn gui_showing_project_artifacts(world: &mut GuiWorld) {
    navigate_to(world, "/artifacts", "nav-artifacts").await;
}

#[given("the GUI is on the kanban board")]
async fn gui_on_kanban_board(world: &mut GuiWorld) {
    navigate_to(world, "/design", "nav-pipeline").await;
    select_factory(world, "No Factory".to_string()).await;

    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath(
            "//*[@role='radiogroup'][@aria-label='Workflow view']//button[@role='radio'][normalize-space(.)='Board']",
        ),
        "Atlas Board view option",
    )
    .await;
    client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(Locator::Css("[data-testid='board-task-search-button']"))
        .await
        .expect("the Atlas Board view should show the board search button");
    world.screenshot(&client, "nav-board").await;
}

#[given("the GUI is on the pipeline view")]
#[when("the GUI is on the pipeline view")]
async fn gui_on_pipeline_view(world: &mut GuiWorld) {
    navigate_to(world, "/design", "nav-pipeline").await;
}

#[given(expr = "I select factory {string}")]
#[when(expr = "I select factory {string}")]
async fn select_factory(world: &mut GuiWorld, factory: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let card = format!("[data-testid=\"factory-card-{factory}\"] .uv-factories-open");
    let value = if factory == "No Factory" {
        "__no_factory__"
    } else {
        factory.as_str()
    };

    gui_acceptance::wait_until(
        &format!("factory '{factory}' to open"),
        Duration::from_secs(15),
        || async {
            let attempt: Result<bool, fantoccini::error::CmdError> = async {
                if let Some(open) = client
                    .find_all(Locator::Css(&card))
                    .await?
                    .into_iter()
                    .next()
                {
                    open.click().await?;
                    return Ok(true);
                }
                if client
                    .find_all(Locator::Css("[data-testid='atlas-factory-filter-select']"))
                    .await?
                    .is_empty()
                {
                    return Ok(false);
                }
                gui_acceptance::try_select(
                    &client,
                    Locator::Css("[data-testid='atlas-factory-filter-select']"),
                    value,
                )
                .await
            }
            .await;
            Ok(attempt.unwrap_or(false))
        },
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));

    world
        .screenshot(&client, &format!("after-select-factory-{factory}"))
        .await;
}

#[then(expr = "the GUI shows {string}")]
async fn gui_shows_text(world: &mut GuiWorld, expected_text: String) {
    let xpath = format!("//*[contains(normalize-space(.), '{expected_text}')]");
    assert_element_appears(
        world,
        Locator::XPath(&xpath),
        10,
        &format!("shows-{expected_text}"),
        &format!("expected the GUI to show text '{expected_text}'"),
    )
    .await;
}

#[then(expr = "the GUI should show {string} within {int} seconds")]
async fn gui_should_show_text_within(world: &mut GuiWorld, expected_text: String, timeout: u64) {
    let xpath = format!("//*[contains(normalize-space(.), '{expected_text}')]");
    assert_element_appears(
        world,
        Locator::XPath(&xpath),
        timeout,
        &format!("show-{expected_text}"),
        &format!("expected the GUI to show text '{expected_text}' within {timeout} seconds"),
    )
    .await;
}

#[then(expr = "the GUI should not show {string} within {int} seconds")]
async fn gui_should_not_show_text_within(world: &mut GuiWorld, absent_text: String, timeout: u64) {
    let xpath = format!("//*[contains(text(), '{absent_text}')]");
    assert_element_absent(
        world,
        Locator::XPath(&xpath),
        timeout,
        &format!("not-show-{absent_text}"),
        &format!("expected the GUI to NOT show text '{absent_text}' within {timeout} seconds"),
    )
    .await;
}

#[when(expr = "I click on the element containing text {string}")]
async fn click_element_containing_text(world: &mut GuiWorld, text: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let text_xpath = format!("//*[contains(text(), '{text}')]");
    let clickable_xpath = format!(
        "//*[contains(text(), '{text}')]/ancestor-or-self::*[self::button or @role='button' or @role='treeitem'][1]"
    );

    let element = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::XPath(&text_xpath))
        .await
        .unwrap_or_else(|_| panic!("element containing text '{text}' not found within 5 seconds"));

    if let Err(element_click_err) = element.click().await {
        let clickable = client
            .wait()
            .at_most(Duration::from_secs(5))
            .for_element(Locator::XPath(&clickable_xpath))
            .await
            .unwrap_or_else(|_| panic!("clickable element containing text '{text}' not found"));

        if let Err(clickable_click_err) = clickable.click().await {
            let clickable_json = serde_json::to_value(&clickable).expect("serialize element");
            client
                .execute(
                    "arguments[0].scrollIntoView({ block: 'center', inline: 'center' }); arguments[0].click();",
                    vec![clickable_json],
                )
                .await
                .unwrap_or_else(|js_click_err| {
                    panic!(
                        "failed to click '{text}': element: {element_click_err}; clickable: {clickable_click_err}; js: {js_click_err}"
                    )
                });
        }
    }

    world
        .screenshot(&client, &format!("after-click-{text}"))
        .await;
}

#[then(expr = "the GUI should show an element with title {string} within {int} seconds")]
async fn gui_should_show_element_with_title_within(
    world: &mut GuiWorld,
    title: String,
    timeout: u64,
) {
    let xpath = format!(
        "//*[@title='{title}'] | //*[local-name()='title' and normalize-space()='{title}']"
    );
    assert_element_appears(
        world,
        Locator::XPath(&xpath),
        timeout,
        &format!("title-{title}"),
        &format!("expected element with title '{title}' within {timeout} seconds"),
    )
    .await;
}

#[then(expr = "the GUI should show a button labelled {string} within {int} seconds")]
async fn gui_should_show_button_labelled_within(world: &mut GuiWorld, label: String, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        &format!("button labelled '{label}'"),
        r#"const [label] = arguments;
        return [...document.querySelectorAll('button[aria-label]')]
            .some((button) => button.getAttribute('aria-label') === label &&
                button.getClientRects().length > 0);"#,
        vec![label.clone().into()],
        Duration::from_secs(timeout),
    )
    .await;
    world
        .screenshot(&client, &format!("after-assert-label-{label}"))
        .await;
}

#[then(
    expr = "the pipeline step {string} should show an element with title {string} within {int} seconds"
)]
async fn pipeline_step_should_show_element_with_title_within(
    world: &mut GuiWorld,
    step_name: String,
    title: String,
    timeout: u64,
) {
    let xpath =
        format!("//button[contains(normalize-space(.), '{step_name}')]//*[@title='{title}']");
    assert_element_appears(
        world,
        Locator::XPath(&xpath),
        timeout,
        &format!("step-title-{step_name}-{title}"),
        &format!(
            "expected pipeline step '{step_name}' to show title '{title}' within {timeout} seconds"
        ),
    )
    .await;
}

#[then(expr = "the GUI should show a disabled element with title {string} within {int} seconds")]
async fn gui_should_show_disabled_element_with_title_within(
    world: &mut GuiWorld,
    title: String,
    timeout: u64,
) {
    let xpath = format!("//*[@title='{title}']");
    poll_until(
        world,
        timeout,
        250,
        &format!("disabled-title-{title}"),
        true,
        async |client| {
            if let Ok(element) = client.find(Locator::XPath(&xpath)).await {
                return element
                    .attr("disabled")
                    .await
                    .expect("read disabled")
                    .is_some();
            }
            false
        },
        || format!("expected disabled element with title '{title}' within {timeout} seconds"),
    )
    .await;
}

#[then(expr = "the GUI should show an element with test id {string} within {int} seconds")]
async fn gui_should_show_element_with_test_id_within(
    world: &mut GuiWorld,
    test_id: String,
    timeout: u64,
) {
    let css = format!("[data-testid=\"{test_id}\"]");
    assert_element_appears(
        world,
        Locator::Css(&css),
        timeout,
        &format!("testid-{test_id}"),
        &format!("expected element with test id '{test_id}' within {timeout} seconds"),
    )
    .await;
}

#[then(
    expr = "the local chat selection action should be visible above the panel within {int} seconds"
)]
async fn local_chat_selection_action_visible_above_panel(world: &mut GuiWorld, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "local chat selection action to be visible above the chat panel",
        r#"
          const action = document.querySelector('[data-testid="local-chat-add-comment"]');
          const panel = document.querySelector('.hc-panel');
          if (!action || !panel) return false;
          const style = getComputedStyle(action);
          const rect = action.getBoundingClientRect();
          const panelZ = Number.parseInt(getComputedStyle(panel).zIndex, 10) || 0;
          const actionZ = Number.parseInt(style.zIndex, 10) || 0;
          const hit = document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2);
          return style.display !== 'none' && style.visibility === 'visible' &&
            rect.width > 0 && rect.height > 0 && rect.top >= 0 && rect.left >= 0 &&
            rect.bottom <= window.innerHeight && rect.right <= window.innerWidth &&
            actionZ > panelZ && (hit === action || action.contains(hit));
        "#,
        vec![],
        Duration::from_secs(timeout),
    )
    .await;
}

#[then("the local chat comment popover should fit within the viewport")]
async fn local_chat_comment_popover_fits_viewport(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "visible comment popover within the transcript viewport",
        r#"
          const popover = document.querySelector('[data-testid="local-chat-comment-popover"]');
          const transcript = document.querySelector('[data-transcript-viewport]');
          if (!popover || !transcript) return false;
          const card = popover.getBoundingClientRect();
          const pane = transcript.getBoundingClientRect();
          const hit = document.elementFromPoint(card.left + card.width / 2, card.top + card.height / 2);
          return card.width > 0 && card.height > 0 && popover.contains(hit) &&
            card.left >= Math.max(0, pane.left) &&
            card.right <= Math.min(window.innerWidth, pane.right) &&
            card.top >= Math.max(0, pane.top) &&
            card.bottom <= Math.min(window.innerHeight, pane.bottom);
        "#,
        vec![],
        Duration::from_secs(5),
    )
    .await;
}

#[then(
    expr = "the GUI should show exactly {int} elements with test id {string} within {int} seconds"
)]
async fn gui_should_show_exactly_elements_with_test_id_within(
    world: &mut GuiWorld,
    expected_count: u64,
    test_id: String,
    timeout: u64,
) {
    let css = format!("[data-testid=\"{test_id}\"]");
    poll_until(
        world,
        timeout,
        250,
        &format!("count-testid-{test_id}"),
        false,
        async |client| {
            client
                .find_all(Locator::Css(&css))
                .await
                .is_ok_and(|els| els.len() as u64 == expected_count)
        },
        || format!("expected exactly {expected_count} elements with test id '{test_id}' within {timeout} seconds"),
    )
    .await;
}

#[when("I configure the mock local chat reply with a link to the current task")]
async fn configure_mock_local_chat_reply_with_task_link(world: &mut GuiWorld) {
    let id = world.task_id.as_deref().expect("no current task ID stored");
    write_mock_chat_reply(&format!("Open [the linked task](vtb://task/{id})"));
}

#[given("I configure the mock local chat reply with a link to the current workflow")]
#[when("I configure the mock local chat reply with a link to the current workflow")]
async fn configure_mock_local_chat_reply_with_workflow_link(world: &mut GuiWorld) {
    let id = world
        .workflow_id
        .as_deref()
        .expect("no current workflow ID stored");
    write_mock_chat_reply(&format!("Open [the linked workflow](vtb://workflow/{id})"));
}

#[given("I configure the mock local chat reply with a link to the current step")]
#[when("I configure the mock local chat reply with a link to the current step")]
async fn configure_mock_local_chat_reply_with_step_link(world: &mut GuiWorld) {
    let id = world.step_id.as_deref().expect("no current step ID stored");
    write_mock_chat_reply(&format!("Open [the linked step](vtb://step/{id})"));
}

#[when(expr = "I configure the mock local chat reply as {string}")]
async fn configure_mock_local_chat_reply(_world: &mut GuiWorld, response: String) {
    write_mock_chat_reply(&response.replace("\\n", "\n"));
}

#[when(expr = "I select {string} from a completed local chat response")]
async fn select_text_from_completed_local_chat_response(
    world: &mut GuiWorld,
    selected_text: String,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    let result = client
        .execute(
            r#"
              const phrase = arguments[0];
              const response = [...document.querySelectorAll('[data-local-chat-assistant-response-id]')].at(-1);
              if (!response) return false;
              const walker = document.createTreeWalker(response, NodeFilter.SHOW_TEXT);
              let node;
              while ((node = walker.nextNode())) {
                const start = node.textContent.indexOf(phrase);
                if (start < 0) continue;
                const range = document.createRange();
                range.setStart(node, start);
                range.setEnd(node, start + phrase.length);
                const selection = window.getSelection();
                selection.removeAllRanges();
                selection.addRange(range);
                response.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
                return true;
              }
              return false;
            "#,
            vec![serde_json::Value::String(selected_text.clone())],
        )
        .await
        .expect("select text in completed assistant response");
    assert_eq!(
        result.as_bool(),
        Some(true),
        "could not find '{selected_text}' in latest response"
    );
    world
        .screenshot(&client, "after-select-assistant-response-text")
        .await;
}

#[when("I select the first paragraph of the latest completed local chat response")]
async fn select_first_paragraph_of_latest_completed_local_chat_response(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let result = client
        .execute(
            r#"
              const response = [...document.querySelectorAll('[data-local-chat-assistant-response-id]')].at(-1);
              const paragraph = response?.querySelector('p');
              if (!paragraph) return false;
              const range = document.createRange();
              range.selectNodeContents(paragraph);
              const selection = window.getSelection();
              selection.removeAllRanges();
              selection.addRange(range);
              response.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
              return true;
            "#,
            vec![],
        )
        .await
        .expect("select paragraph in completed assistant response");
    assert_eq!(
        result.as_bool(),
        Some(true),
        "latest response has no rendered paragraph"
    );
    world
        .screenshot(&client, "after-select-assistant-response-paragraph")
        .await;
}

#[when(expr = "I hover over the element with test id {string}")]
async fn hover_over_element_with_test_id(world: &mut GuiWorld, test_id: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let result = client
        .execute(
            r#"
              const element = [...document.querySelectorAll('[data-testid]')]
                .find((c) => c.getAttribute('data-testid') === arguments[0]);
              if (!element) return false;
              element.dispatchEvent(new MouseEvent('mouseover', { bubbles: true, view: window }));
              return true;
            "#,
            vec![serde_json::Value::String(test_id.clone())],
        )
        .await
        .expect("hover over GUI element");
    assert_eq!(
        result.as_bool(),
        Some(true),
        "could not find element with test id '{test_id}'"
    );
    world
        .screenshot(&client, "after-hover-local-chat-comment")
        .await;
}

#[when(expr = "I clear text in the element with test id {string}")]
async fn clear_text_in_element_with_test_id(world: &mut GuiWorld, test_id: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let element = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css(&format!("[data-testid=\"{test_id}\"]")))
        .await
        .unwrap_or_else(|_| panic!("element with test id '{test_id}' not found"));
    gui_acceptance::wait_actionable(&element).await;
    element
        .clear()
        .await
        .unwrap_or_else(|_| panic!("failed to clear '{test_id}'"));
}

#[then(
    expr = "the local chat should show {int} completed assistant responses within {int} seconds"
)]
async fn local_chat_should_show_completed_responses(
    world: &mut GuiWorld,
    expected_count: usize,
    timeout: u64,
) {
    poll_until(
        world,
        timeout,
        100,
        "completed-assistant-response-count",
        false,
        async |client| {
            client
                .find_all(Locator::Css("[data-local-chat-assistant-response-id]"))
                .await
                .is_ok_and(|els| els.len() == expected_count)
        },
        || {
            format!(
                "expected {expected_count} completed assistant responses within {timeout} seconds"
            )
        },
    )
    .await;
}

#[then(expr = "the latest local chat user message should contain {string} within {int} seconds")]
async fn latest_local_chat_user_message_should_contain(
    world: &mut GuiWorld,
    expected_text: String,
    timeout: u64,
) {
    poll_until(
        world,
        timeout,
        100,
        "latest-local-chat-user-message",
        false,
        async |client| {
            client
                .execute(
                    r#"const rows = [...document.querySelectorAll('[data-testid="chat-messages-scroll"] .evrow--user:not(.is-prompt):not(.is-system)')];
                    return rows.at(-1)?.textContent ?? '';"#,
                    vec![],
                )
                .await
                .ok()
                .and_then(|v| v.as_str().map(|s| s.contains(&expected_text)))
                .unwrap_or(false)
        },
        || format!("latest local chat user message did not contain '{expected_text}'"),
    )
    .await;
}

#[then("the artifact preview has no composer")]
async fn artifact_preview_has_no_composer(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let inspector = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css("[data-testid='artifact-inspector-panel']"))
        .await
        .expect("artifact inspector was not open");
    let inspector_json = serde_json::to_value(&inspector).expect("serialize inspector");
    let composer_count = client
        .execute(
            "return arguments[0].querySelectorAll('input, textarea, [contenteditable=\"true\"]').length;",
            vec![inspector_json],
        )
        .await
        .expect("inspect artifact preview")
        .as_u64()
        .unwrap_or(u64::MAX);
    assert_eq!(
        composer_count, 0,
        "artifact conversation preview must not mount composer controls"
    );
}

#[then(
    expr = "the GUI element with test id {string} should have text {string} within {int} seconds"
)]
async fn gui_element_with_test_id_should_have_text_within(
    world: &mut GuiWorld,
    test_id: String,
    expected_text: String,
    timeout: u64,
) {
    let css = format!("[data-testid=\"{test_id}\"]");
    poll_until(
        world,
        timeout,
        250,
        &format!("testid-{test_id}-text-{expected_text}"),
        true,
        async |client| {
            if let Ok(el) = client.find(Locator::Css(&css)).await {
                return el.text().await.unwrap_or_default().trim() == expected_text;
            }
            false
        },
        || format!("expected test id '{test_id}' to have text '{expected_text}' within {timeout} seconds"),
    )
    .await;
}

#[then(expr = "the highlighted Rhai script should contain {string} within {int} seconds")]
async fn highlighted_rhai_script_contains(world: &mut GuiWorld, expected: String, timeout: u64) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        &format!("highlighted Rhai script to contain {expected:?}"),
        r#"
          const host = document.querySelector('[data-testid="rhai-script-highlighted"] diffs-container');
          const code = host?.shadowRoot?.querySelector('[data-code]');
          if (!code?.querySelector('span[style]')) return false;
          return Array.from(code.querySelectorAll('[data-line]'), line => line.textContent)
            .join("\n")
            .includes(arguments[0]);
        "#,
        vec![expected.into()],
        Duration::from_secs(timeout),
    )
    .await;
}

#[then(
    expr = "the GUI element with test id {string} should contain text {string} within {int} seconds"
)]
async fn gui_element_with_test_id_should_contain_text_within(
    world: &mut GuiWorld,
    test_id: String,
    expected_text: String,
    timeout: u64,
) {
    let css = format!("[data-testid=\"{test_id}\"]");
    poll_until(
        world,
        timeout,
        250,
        &format!("testid-{test_id}-contains-{expected_text}"),
        true,
        async |client| {
            if let Ok(el) = client.find(Locator::Css(&css)).await {
                let el_json = serde_json::to_value(&el).expect("serialize element");
                return client
                    .execute("return arguments[0].textContent || '';", vec![el_json])
                    .await
                    .ok()
                    .and_then(|v| v.as_str().map(|s| s.contains(&expected_text)))
                    .unwrap_or(false);
            }
            false
        },
        || {
            format!(
                "expected test id '{test_id}' to contain '{expected_text}' within {timeout} seconds"
            )
        },
    )
    .await;
}

#[when(expr = "I click on the element with title {string}")]
async fn click_element_with_title(world: &mut GuiWorld, title: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_pane_action(
        &client,
        &format!("[title=\"{title}\"]"),
        &format!("element with title '{title}'"),
    )
    .await;
    world
        .screenshot(&client, &format!("after-click-title-{title}"))
        .await;
}

#[when(expr = "I click on the inactive local chat row with title {string}")]
async fn click_inactive_local_chat_row_with_title(world: &mut GuiWorld, title: String) {
    click_local_chat_row_with_title(world, &title, false).await;
}

#[when(expr = "I click on the active local chat row with title {string}")]
async fn click_active_local_chat_row_with_title(world: &mut GuiWorld, title: String) {
    click_local_chat_row_with_title(world, &title, true).await;
}

async fn click_local_chat_row_with_title(world: &mut GuiWorld, title: &str, active: bool) {
    let wd = world.wd();
    let client = wd.lock().await;
    let state = if active { "active" } else { "inactive" };
    let active_predicate = if active {
        "@data-active='true'"
    } else {
        "not(@data-active='true')"
    };
    let title_literal = xpath_literal(title);
    let xpath = format!(
        "//*[@data-testid='local-chat-history-drawer']\
         //*[contains(concat(' ', normalize-space(@class), ' '), ' hc-mini-history-row ') and {active_predicate}]\
         //*[@title={title_literal} or starts-with(@title, concat({title_literal}, ' ('))]"
    );

    let element = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::XPath(&xpath))
        .await
        .unwrap_or_else(|_| panic!("local chat {state} row with title '{title}' not found"));
    gui_acceptance::wait_actionable(&element).await;
    element
        .click()
        .await
        .unwrap_or_else(|_| panic!("failed to click local chat {state} row '{title}'"));
    world
        .screenshot(&client, &format!("after-click-{state}-local-chat-{title}"))
        .await;
}

fn xpath_literal(value: &str) -> String {
    if !value.contains('\'') {
        return format!("'{value}'");
    }
    if !value.contains('"') {
        return format!("\"{value}\"");
    }
    let parts = value
        .split('\'')
        .map(|p| format!("'{p}'"))
        .collect::<Vec<_>>()
        .join(", \"'\", ");
    format!("concat({parts})")
}

#[when("I open the chat history")]
async fn open_chat_history(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_pane_action(&client, gui_acceptance::CHAT_HISTORY_ACTION, "chat history")
        .await;
}

#[when("I expand the chat workspace")]
async fn expand_chat_workspace(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::expand_chat_workspace(&client).await;
}

#[when(expr = "I click on the element with test id {string}")]
async fn click_element_with_test_id(world: &mut GuiWorld, test_id: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let css = format!("[data-testid=\"{test_id}\"]");

    let element = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css(&css))
        .await
        .unwrap_or_else(|_| panic!("element with test id '{test_id}' not found within 5 seconds"));

    let element_json = serde_json::to_value(&element).expect("serialize element");
    let is_svg = client
        .execute(
            "return arguments[0] instanceof SVGElement;",
            vec![element_json.clone()],
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if is_svg {
        gui_acceptance::pointer_click_svg_when_ready(
            &client,
            &css,
            &format!("element with test id '{test_id}'"),
        )
        .await;
        world
            .screenshot(&client, &format!("after-click-testid-{test_id}"))
            .await;
        return;
    }

    let _ = client
        .execute(
            "arguments[0].scrollIntoView({block: 'center', inline: 'center'});",
            vec![element_json],
        )
        .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css(&css),
        &format!("element with test id '{test_id}'"),
    )
    .await;
    world
        .screenshot(&client, &format!("after-click-testid-{test_id}"))
        .await;
}

#[given(expr = "I open workflow {string} in the Graph")]
#[when(expr = "I open workflow {string} in the Graph")]
async fn open_workflow_in_graph(world: &mut GuiWorld, workflow: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let css = format!("[data-testid=\"workflow-station-{workflow}\"]");
    let station = client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(Locator::Css(&format!("{css} [role='button']")))
        .await
        .unwrap_or_else(|_| panic!("workflow station '{workflow}' is not a button"));
    client
        .execute(
            "arguments[0].focus();",
            vec![serde_json::to_value(&station).expect("serialize station")],
        )
        .await
        .unwrap_or_else(|_| panic!("failed to focus workflow station '{workflow}'"));
    station
        .send_keys("\u{E007}")
        .await
        .unwrap_or_else(|_| panic!("failed to press Enter on '{workflow}'"));

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while client
        .find_all(Locator::Css(&css))
        .await
        .is_ok_and(|f| !f.is_empty())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "workflow '{workflow}' did not open its steps"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    world
        .screenshot(&client, &format!("after-open-workflow-{workflow}"))
        .await;
}

#[when(expr = "I create a step {string} with provider {string} in the open workflow panel")]
async fn create_step_with_provider_in_open_workflow_panel(
    world: &mut GuiWorld,
    step_name: String,
    provider: String,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Add step']"),
        "Add step button",
    )
    .await;

    let name_input = client
        .wait()
        .at_most(Duration::from_secs(5))
        .for_element(Locator::Css(
            "[data-testid='step-create-editor'] input[placeholder='Step name']",
        ))
        .await
        .expect("step name input did not appear");
    gui_acceptance::wait_actionable(&name_input).await;
    name_input
        .send_keys(&step_name)
        .await
        .expect("enter step name");

    gui_acceptance::select_when_ready(
        &client,
        Locator::Css("[data-testid='step-create-editor'] [data-testid='step-provider-select']"),
        &provider,
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Create step']"),
        "Create step button",
    )
    .await;
    world
        .screenshot(&client, &format!("after-create-step-provider-{provider}"))
        .await;
}

#[when(expr = "I set the selected step provider to {string}")]
async fn set_selected_step_provider(world: &mut GuiWorld, provider: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//div[contains(concat(' ', normalize-space(@class), ' '), ' wfd-hd-top ')]//button[normalize-space(.)='Edit']"),
        "step Edit button",
    )
    .await;
    gui_acceptance::select_when_ready(
        &client,
        Locator::Css("[data-testid='step-editor'] [data-testid='step-provider-select']"),
        &provider,
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Save step']"),
        "Save step button",
    )
    .await;
    world
        .screenshot(&client, &format!("after-update-step-provider-{provider}"))
        .await;
}

#[then(expr = "the GUI should not show an element with test id {string} within {int} seconds")]
async fn gui_should_not_show_element_with_test_id_within(
    world: &mut GuiWorld,
    absent_test_id: String,
    timeout: u64,
) {
    let css = format!("[data-testid=\"{absent_test_id}\"]");
    assert_element_absent(
        world,
        Locator::Css(&css),
        timeout,
        &format!("no-testid-{absent_test_id}"),
        &format!("expected NOT to show test id '{absent_test_id}' within {timeout} seconds"),
    )
    .await;
}

const PALETTE_LABELS_SCRIPT: &str = r#"const [label, expected] = arguments;
    const labels = [...document.querySelectorAll('[data-testid="command-palette"] [role="option"] .cmdk-label')]
        .map((row) => row.textContent.trim());
    return labels.includes(label) === expected;"#;

#[then(expr = "the command palette should list {string} within {int} seconds")]
async fn command_palette_should_list(world: &mut GuiWorld, label: String, timeout: u64) {
    assert_command_palette_lists(world, label, true, timeout).await;
}

#[then(expr = "the command palette should not list {string} within {int} seconds")]
async fn command_palette_should_not_list(world: &mut GuiWorld, label: String, timeout: u64) {
    assert_command_palette_lists(world, label, false, timeout).await;
}

async fn assert_command_palette_lists(
    world: &mut GuiWorld,
    label: String,
    expected: bool,
    timeout: u64,
) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        &format!(
            "command palette {} '{label}'",
            if expected { "listing" } else { "not listing" }
        ),
        PALETTE_LABELS_SCRIPT,
        vec![label.clone().into(), expected.into()],
        Duration::from_secs(timeout),
    )
    .await;
    world
        .screenshot(&client, &format!("after-assert-palette-{expected}-{label}"))
        .await;
}

#[when(expr = "I type {string} into the element with test id {string}")]
async fn type_into_element_with_test_id(world: &mut GuiWorld, text: String, test_id: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let selector = format!("[data-testid=\"{test_id}\"]");
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css(&selector),
        &format!("focus '{test_id}'"),
    )
    .await;
    let element = client
        .find(Locator::Css(&selector))
        .await
        .unwrap_or_else(|e| panic!("focused element '{test_id}' not found: {e}"));
    element
        .send_keys(&text)
        .await
        .unwrap_or_else(|_| panic!("failed to type '{text}' into '{test_id}'"));
    world
        .screenshot(&client, &format!("after-type-{test_id}"))
        .await;
}

#[when(expr = "I type the current task ID into the element with test id {string}")]
async fn type_current_task_id_into_element_with_test_id(world: &mut GuiWorld, test_id: String) {
    let task_id = world.task_id.as_ref().expect("no task ID stored").clone();
    type_into_element_with_test_id(world, task_id, test_id).await;
}

#[when(expr = "I type the current task short ID into the element with test id {string}")]
async fn type_current_task_short_id_into_element_with_test_id(
    world: &mut GuiWorld,
    test_id: String,
) {
    let short_id: String = world
        .task_id
        .as_ref()
        .expect("no task ID stored")
        .chars()
        .take(8)
        .collect();
    type_into_element_with_test_id(world, short_id, test_id).await;
}

#[when("I double-tap Alt")]
async fn double_tap_alt(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let alt = '\u{E00A}';
    let keys = KeyActions::new("chat-launcher-alt".into())
        .then(KeyAction::Down { value: alt })
        .then(KeyAction::Up { value: alt })
        .then(KeyAction::Down { value: alt })
        .then(KeyAction::Up { value: alt });
    client.perform_actions(keys).await.expect("double-tap Alt");
    client.release_actions().await.expect("release Alt actions");
}

#[when(expr = "I press the {string} key")]
async fn press_key(world: &mut GuiWorld, key_name: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let key = match key_name.as_str() {
        "Enter" => "\u{E007}",
        "Escape" => "\u{E00C}",
        "slash" => "/",
        "j" => "j",
        "k" => "k",
        "Meta+1" => "\u{E03D}1",
        "Meta+5" => "\u{E03D}5",
        "Meta+Comma" => "\u{E03D},",
        "Meta+O" => "\u{E03D}o",
        other => panic!("unsupported key name '{other}'"),
    };
    gui_acceptance::wait_until(
        &format!("key '{key_name}' sent to active element"),
        Duration::from_secs(5),
        || async {
            let active = client.active_element().await.map_err(|e| e.to_string())?;
            Ok(active.send_keys(key).await.is_ok())
        },
    )
    .await
    .unwrap_or_else(|e| panic!("failed to send key '{key_name}': {e}"));
    world
        .screenshot(&client, &format!("after-key-{key_name}"))
        .await;
}

#[when(expr = "I navigate to {string}")]
async fn navigate_to_path(world: &mut GuiWorld, path: String) {
    navigate_to(world, &path, &format!("nav-{}", path.replace('/', "_"))).await;
}

#[then(expr = "the URL should contain {string}")]
async fn url_should_contain(world: &mut GuiWorld, needle: String) {
    poll_until(
        world,
        5,
        250,
        &format!("url-contains-{needle}"),
        false,
        async |client| {
            client
                .current_url()
                .await
                .is_ok_and(|url| url.as_str().contains(&needle))
        },
        || format!("expected URL to contain '{needle}'"),
    )
    .await;
}

#[then(expr = "the focused element has test id {string}")]
async fn focused_element_has_test_id(world: &mut GuiWorld, expected_test_id: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "expected focused element",
        "return document.activeElement?.getAttribute('data-testid') === arguments[0];",
        vec![expected_test_id.clone().into()],
        Duration::from_secs(5),
    )
    .await;
    let active = client.active_element().await.expect("get active element");
    let actual = active.attr("data-testid").await.expect("read data-testid");
    if actual.as_deref() != Some(expected_test_id.as_str()) {
        world
            .screenshot(&client, &format!("fail-focused-testid-{expected_test_id}"))
            .await;
        panic!("expected focused test id '{expected_test_id}', got {actual:?}");
    }
    world
        .screenshot(&client, &format!("after-assert-focused-{expected_test_id}"))
        .await;
}

#[then(expr = "the GUI should not show an element with title {string} within {int} seconds")]
async fn gui_should_not_show_element_with_title_within(
    world: &mut GuiWorld,
    absent_title: String,
    timeout: u64,
) {
    let xpath = format!("//*[@title='{absent_title}']");
    assert_element_absent(
        world,
        Locator::XPath(&xpath),
        timeout,
        &format!("no-title-{absent_title}"),
        &format!(
            "expected NOT to show element with title '{absent_title}' within {timeout} seconds"
        ),
    )
    .await;
}

#[then(
    expr = "the pipeline step {string} should not show an element with title {string} within {int} seconds"
)]
async fn pipeline_step_should_not_show_element_with_title_within(
    world: &mut GuiWorld,
    step_name: String,
    absent_title: String,
    timeout: u64,
) {
    let xpath =
        format!("//button[.//h3[normalize-space()='{step_name}']]//*[@title='{absent_title}']");
    assert_element_absent(
        world,
        Locator::XPath(&xpath),
        timeout,
        &format!("no-step-title-{step_name}-{absent_title}"),
        &format!("expected pipeline step '{step_name}' NOT to show title '{absent_title}' within {timeout} seconds"),
    )
    .await;
}

/// Beside a page the title bar shows only the side chat's tab; every other
/// open chat is behind the "+N" menu, so pick from whichever holds it.
#[when(expr = "I pick the chat {string} from the title bar")]
async fn pick_chat_from_title_bar(world: &mut GuiWorld, title: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    let pick_script = r#"
        const title = arguments[0];
        const named = (selector) =>
          [...document.querySelectorAll(selector)].find((node) => node.textContent.includes(title));

        const target = named("[role=tab]") ?? named("[data-testid=chat-tabs-overflow-item]");
        if (target) { target.click(); return true; }

        const overflow = document.querySelector("[data-testid=chat-tabs-overflow]");
        if (overflow && overflow.getAttribute("aria-expanded") !== "true") overflow.click();
        return false;
    "#;

    gui_acceptance::wait_for_js(
        &client,
        &format!("chat '{title}' in the title bar"),
        pick_script,
        vec![serde_json::Value::String(title.clone())],
        std::time::Duration::from_secs(10),
    )
    .await;
}
