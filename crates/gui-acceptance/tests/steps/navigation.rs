use cucumber::{given, then, when};
use fantoccini::{
    Locator,
    actions::{InputSource, KeyAction, KeyActions},
};

use crate::GuiWorld;

// Generic actions wait for their target to become actionable. Their effects
// (a menu, route, search result, etc.) are checked by the next bounded assertion
// or action, so no fixed post-action delay is needed.

pub async fn navigate_to(world: &mut GuiWorld, path: &str, label: &str) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    let url = format!("{}{}", gui_acceptance::tauri_base_url(), path);
    client
        .goto(&url)
        .await
        .unwrap_or_else(|_| panic!("failed to navigate to {path}"));

    gui_acceptance::wait_for_page(&client, path, world.project_slug.as_deref()).await;
    world.screenshot(&client, label).await;
}

#[given("the GUI is showing the task list")]
async fn gui_showing_task_list(world: &mut GuiWorld) {
    navigate_to(world, "/tasks", "nav-tasks").await;
}

#[given("the GUI is showing project artifacts")]
async fn gui_showing_project_artifacts(world: &mut GuiWorld) {
    navigate_to(world, "/artifacts", "nav-artifacts").await;
}

/// The board is the Atlas's Board view, scoped to the "No Factory" workflows.
/// Scenarios must create a workflow without a factory before this step.
#[given("the GUI is on the kanban board")]
async fn gui_on_kanban_board(world: &mut GuiWorld) {
    navigate_to(world, "/design", "nav-pipeline").await;
    select_factory(world, "No Factory".to_string()).await;

    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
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
        .at_most(std::time::Duration::from_secs(10))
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

/// The factories page is the picker: open the factory's card. Inside a
/// factory, switch with the header's factory dropdown.
#[given(expr = "I select factory {string}")]
#[when(expr = "I select factory {string}")]
async fn select_factory(world: &mut GuiWorld, factory: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let card = format!("[data-testid=\"factory-card-{factory}\"] .uv-factories-open");
    let value = if factory == "No Factory" {
        "__no_factory__"
    } else {
        factory.as_str()
    };
    // The root page lists factories as cards; inside a factory the header
    // dropdown picks another. Re-check both each pass: leaving a factory
    // (for example after its last workflow is renamed out of it) swaps the
    // dropdown for the cards mid-step.
    gui_acceptance::wait_until(
        &format!("factory '{factory}' to open"),
        std::time::Duration::from_secs(15),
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
            // Stale or covered elements are expected while the page swaps.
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(&client, &format!("before-assert-shows-{expected_text}"))
        .await;

    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(10))
        .for_element(Locator::XPath(&format!(
            "//*[contains(normalize-space(.), '{}')]",
            expected_text
        )))
        .await;

    if element.is_err() {
        world
            .screenshot(&client, &format!("fail-shows-{expected_text}"))
            .await;
    }

    assert!(
        element.is_ok(),
        "expected the GUI to show text '{}' but it was not found on the page",
        expected_text
    );

    world
        .screenshot(&client, &format!("after-assert-shows-{expected_text}"))
        .await;
}

#[then(expr = "the GUI should show {string} within {int} seconds")]
async fn gui_should_show_text_within(world: &mut GuiWorld, expected_text: String, timeout: u64) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(&client, &format!("before-assert-show-{expected_text}"))
        .await;

    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(timeout))
        .for_element(Locator::XPath(&format!(
            "//*[contains(normalize-space(.), '{}')]",
            expected_text
        )))
        .await;

    if element.is_err() {
        world
            .screenshot(&client, &format!("fail-show-{expected_text}"))
            .await;
    }

    assert!(
        element.is_ok(),
        "expected the GUI to show text '{}' within {} seconds, but it was not found",
        expected_text,
        timeout
    );

    world
        .screenshot(&client, &format!("after-assert-show-{expected_text}"))
        .await;
}

#[then(expr = "the GUI should not show {string} within {int} seconds")]
async fn gui_should_not_show_text_within(world: &mut GuiWorld, absent_text: String, timeout: u64) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(&client, &format!("before-assert-not-show-{absent_text}"))
        .await;

    // Poll until the element disappears or the timeout expires.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        let found = client
            .find(Locator::XPath(&format!(
                "//*[contains(text(), '{}')]",
                absent_text
            )))
            .await;

        if found.is_err() {
            // Element is absent — assertion passes.
            world
                .screenshot(&client, &format!("after-assert-not-show-{absent_text}"))
                .await;
            return;
        }

        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(&client, &format!("fail-not-show-{absent_text}"))
                .await;
            panic!(
                "expected the GUI to NOT show text '{}' within {} seconds, but it was still present",
                absent_text, timeout
            );
        }

        tokio::time::sleep(poll_interval).await;
    }
}

#[when(expr = "I click on the element containing text {string}")]
async fn click_element_containing_text(world: &mut GuiWorld, text: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    let text_xpath = format!("//*[contains(text(), '{}')]", text);
    let clickable_xpath = format!(
        "//*[contains(text(), '{}')]/ancestor-or-self::*[self::button or @role='button' or @role='treeitem'][1]",
        text
    );

    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(5))
        .for_element(Locator::XPath(&text_xpath))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "element containing text '{}' not found within 5 seconds",
                text
            )
        });

    // Text matches can be non-interactive labels inside a clickable ancestor.
    // Preserve the native-click/ancestor fallback instead of requiring the
    // label itself to report an enabled interaction state.
    let click_result = element.click().await;
    if let Err(element_click_err) = click_result {
        let clickable = client
            .wait()
            .at_most(std::time::Duration::from_secs(5))
            .for_element(Locator::XPath(&clickable_xpath))
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "clickable element containing text '{}' not found within 5 seconds",
                    text
                )
            });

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
                        "failed to click element containing text '{}': element click: {}; clickable click: {}; js click: {}",
                        text, element_click_err, clickable_click_err, js_click_err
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(&client, &format!("before-assert-title-{title}"))
        .await;

    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(timeout))
        // HTML elements carry a title attribute; SVG scenes use a <title> child.
        .for_element(Locator::XPath(&format!(
            "//*[@title='{title}'] | //*[local-name()='title' and normalize-space()='{title}']"
        )))
        .await;

    if element.is_err() {
        world
            .screenshot(&client, &format!("fail-title-{title}"))
            .await;
    }

    assert!(
        element.is_ok(),
        "expected the GUI to show an element with title '{}' within {} seconds, but it was not found",
        title,
        timeout
    );

    world
        .screenshot(&client, &format!("after-assert-title-{title}"))
        .await;
}

/// Icon buttons with a styled tooltip carry an accessible name, not a title.
#[then(expr = "the GUI should show a button labelled {string} within {int} seconds")]
async fn gui_should_show_button_labelled_within(world: &mut GuiWorld, label: String, timeout: u64) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        &format!("button labelled '{label}'"),
        r#"const [label] = arguments;
        return [...document.querySelectorAll('button[aria-label]')]
            .some((button) => button.getAttribute('aria-label') === label &&
                button.getClientRects().length > 0);"#,
        vec![label.clone().into()],
        std::time::Duration::from_secs(timeout),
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let locator_xpath = format!(
        "//button[contains(normalize-space(.), '{}')]//*[@title='{}']",
        step_name, title
    );

    world
        .screenshot(
            &client,
            &format!("before-assert-step-title-{step_name}-{title}"),
        )
        .await;

    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(timeout))
        .for_element(Locator::XPath(&locator_xpath))
        .await;

    if element.is_err() {
        world
            .screenshot(&client, &format!("fail-step-title-{step_name}-{title}"))
            .await;
    }

    assert!(
        element.is_ok(),
        "expected pipeline step '{}' to show an element with title '{}' within {} seconds",
        step_name,
        title,
        timeout
    );

    world
        .screenshot(
            &client,
            &format!("after-assert-step-title-{step_name}-{title}"),
        )
        .await;
}

#[then(expr = "the GUI should show a disabled element with title {string} within {int} seconds")]
async fn gui_should_show_disabled_element_with_title_within(
    world: &mut GuiWorld,
    title: String,
    timeout: u64,
) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(&client, &format!("before-assert-disabled-title-{title}"))
        .await;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        if let Ok(element) = client
            .find(Locator::XPath(&format!("//*[@title='{}']", title)))
            .await
        {
            let disabled = element
                .attr("disabled")
                .await
                .expect("failed to read disabled attribute");
            if disabled.is_some() {
                world
                    .screenshot(&client, &format!("after-assert-disabled-title-{title}"))
                    .await;
                return;
            }
        }

        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(&client, &format!("fail-disabled-title-{title}"))
                .await;
            panic!(
                "expected the GUI to show a disabled element with title '{}' within {} seconds",
                title, timeout
            );
        }

        tokio::time::sleep(poll_interval).await;
    }
}

#[then(expr = "the GUI should show an element with test id {string} within {int} seconds")]
async fn gui_should_show_element_with_test_id_within(
    world: &mut GuiWorld,
    test_id: String,
    timeout: u64,
) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(&client, &format!("before-assert-testid-{test_id}"))
        .await;

    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(timeout))
        .for_element(Locator::Css(&format!("[data-testid=\"{}\"]", test_id)))
        .await;

    if element.is_err() {
        world
            .screenshot(&client, &format!("fail-testid-{test_id}"))
            .await;
    }

    assert!(
        element.is_ok(),
        "expected the GUI to show an element with test id '{}' within {} seconds, but it was not found",
        test_id,
        timeout
    );

    world
        .screenshot(&client, &format!("after-assert-testid-{test_id}"))
        .await;
}

#[then(
    expr = "the local chat selection action should be visible above the panel within {int} seconds"
)]
async fn local_chat_selection_action_visible_above_panel(world: &mut GuiWorld, timeout: u64) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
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
        std::time::Duration::from_secs(timeout),
    )
    .await;
}

#[then("the local chat comment popover should fit within the viewport")]
async fn local_chat_comment_popover_fits_viewport(world: &mut GuiWorld) {
    let wd = world.webdriver.as_ref().expect("WebDriver session").clone();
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
        std::time::Duration::from_secs(5),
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let locator = Locator::Css(&format!("[data-testid=\"{}\"]", test_id));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);

    loop {
        if let Ok(elements) = client.find_all(locator).await
            && elements.len() as u64 == expected_count
        {
            world
                .screenshot(&client, &format!("after-assert-count-testid-{test_id}"))
                .await;
            return;
        }

        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(&client, &format!("fail-assert-count-testid-{test_id}"))
                .await;
            let actual_count = client
                .find_all(locator)
                .await
                .map(|elements| elements.len())
                .unwrap_or(usize::MAX);
            panic!(
                "expected exactly {} GUI elements with test id '{}' within {} seconds, found {}",
                expected_count, test_id, timeout, actual_count
            );
        }

        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

#[when("I configure the mock local chat reply with a link to the current task")]
async fn configure_mock_local_chat_reply_with_task_link(world: &mut GuiWorld) {
    let task_id = world
        .task_id
        .as_deref()
        .expect("no current task ID stored")
        .to_string();
    let response = format!("Open [the linked task](vtb://task/{task_id})");
    std::fs::write(gui_acceptance::MOCK_CHAT_RESPONSE_FILE, response)
        .expect("write mock local chat response");
}

#[when("I configure the mock local chat reply with a link to the current workflow")]
async fn configure_mock_local_chat_reply_with_workflow_link(world: &mut GuiWorld) {
    let workflow_id = world
        .workflow_id
        .as_deref()
        .expect("no current workflow ID stored")
        .to_string();
    let response = format!("Open [the linked workflow](vtb://workflow/{workflow_id})");
    std::fs::write(gui_acceptance::MOCK_CHAT_RESPONSE_FILE, response)
        .expect("write mock local chat response");
}

#[when("I configure the mock local chat reply with a link to the current step")]
async fn configure_mock_local_chat_reply_with_step_link(world: &mut GuiWorld) {
    let step_id = world
        .step_id
        .as_deref()
        .expect("no current step ID stored")
        .to_string();
    let response = format!("Open [the linked step](vtb://step/{step_id})");
    std::fs::write(gui_acceptance::MOCK_CHAT_RESPONSE_FILE, response)
        .expect("write mock local chat response");
}

#[when(expr = "I configure the mock local chat reply as {string}")]
async fn configure_mock_local_chat_reply(_world: &mut GuiWorld, response: String) {
    let response = response.replace("\\n", "\n");
    std::fs::write(gui_acceptance::MOCK_CHAT_RESPONSE_FILE, response)
        .expect("write mock local chat response");
}

#[when(expr = "I select {string} from a completed local chat response")]
async fn select_text_from_completed_local_chat_response(
    world: &mut GuiWorld,
    selected_text: String,
) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let result = client
        .execute(
            r#"
              const phrase = arguments[0];
              const responses = [...document.querySelectorAll('[data-local-chat-assistant-response-id]')];
              const response = responses.at(-1);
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
        "could not find selected text '{selected_text}' in the latest completed response"
    );
    world
        .screenshot(&client, "after-select-assistant-response-text")
        .await;
}

#[when("I select the first paragraph of the latest completed local chat response")]
async fn select_first_paragraph_of_latest_completed_local_chat_response(world: &mut GuiWorld) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let result = client
        .execute(
            r#"
              const responses = [...document.querySelectorAll('[data-local-chat-assistant-response-id]')];
              const response = responses.at(-1);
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
        "the latest completed local chat response has no rendered paragraph"
    );
    world
        .screenshot(&client, "after-select-assistant-response-paragraph")
        .await;
}

#[when(expr = "I hover over the element with test id {string}")]
async fn hover_over_element_with_test_id(world: &mut GuiWorld, test_id: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let result = client
        .execute(
            r#"
              const element = [...document.querySelectorAll('[data-testid]')]
                .find(
                  (candidate) => candidate.getAttribute('data-testid') === arguments[0]
                );
              if (!element) return false;
              element.dispatchEvent(
                new MouseEvent('mouseover', { bubbles: true, view: window })
              );
              return true;
            "#,
            vec![serde_json::Value::String(test_id.clone())],
        )
        .await
        .expect("hover over GUI element");
    assert_eq!(
        result.as_bool(),
        Some(true),
        "could not find element with test id '{test_id}' to hover over"
    );
    world
        .screenshot(&client, "after-hover-local-chat-comment")
        .await;
}

#[when(expr = "I clear text in the element with test id {string}")]
async fn clear_text_in_element_with_test_id(world: &mut GuiWorld, test_id: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(5))
        .for_element(Locator::Css(&format!("[data-testid=\"{test_id}\"]")))
        .await
        .unwrap_or_else(|_| panic!("element with test id '{test_id}' not found"));
    gui_acceptance::wait_actionable(&element).await;
    element
        .clear()
        .await
        .unwrap_or_else(|_| panic!("failed to clear element with test id '{test_id}'"));
}

#[then(
    expr = "the local chat should show {int} completed assistant responses within {int} seconds"
)]
async fn local_chat_should_show_completed_responses(
    world: &mut GuiWorld,
    expected_count: usize,
    timeout: u64,
) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let locator = Locator::Css("[data-local-chat-assistant-response-id]");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    loop {
        let actual_count = client
            .find_all(locator)
            .await
            .map(|elements| elements.len())
            .unwrap_or_default();
        if actual_count == expected_count {
            world
                .screenshot(&client, "after-assert-completed-assistant-response-count")
                .await;
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(&client, "fail-completed-assistant-response-count")
                .await;
            panic!("expected {expected_count} completed assistant responses, found {actual_count}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

#[then(expr = "the latest local chat user message should contain {string} within {int} seconds")]
async fn latest_local_chat_user_message_should_contain(
    world: &mut GuiWorld,
    expected_text: String,
    timeout: u64,
) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    loop {
        let result = client
            .execute(
                r#"
                  const rows = [...document.querySelectorAll(
                    '[data-testid="chat-messages-scroll"] .evrow--user:not(.is-prompt):not(.is-system)'
                  )];
                  return rows.at(-1)?.textContent ?? '';
                "#,
                vec![],
            )
            .await
            .expect("read latest local chat user message");
        let actual_text = result.as_str().unwrap_or_default();
        if actual_text.contains(&expected_text) {
            world
                .screenshot(&client, "after-assert-latest-local-chat-user-message")
                .await;
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(&client, "fail-latest-local-chat-user-message")
                .await;
            panic!(
                "latest local chat user message did not contain '{expected_text}'; actual text: '{actual_text}'"
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

#[then("the artifact preview has no composer")]
async fn artifact_preview_has_no_composer(world: &mut GuiWorld) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let inspector = client
        .wait()
        .at_most(std::time::Duration::from_secs(5))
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(
            &client,
            &format!("before-assert-testid-{test_id}-text-{expected_text}"),
        )
        .await;

    let locator = Locator::Css(&format!("[data-testid=\"{}\"]", test_id));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        if let Ok(element) = client.find(locator).await {
            let actual_text = element.text().await.unwrap_or_default();
            if actual_text.trim() == expected_text {
                world
                    .screenshot(
                        &client,
                        &format!("after-assert-testid-{test_id}-text-{expected_text}"),
                    )
                    .await;
                return;
            }
        }

        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(
                    &client,
                    &format!("fail-testid-{test_id}-text-{expected_text}"),
                )
                .await;
            panic!(
                "expected GUI element with test id '{}' to have text '{}' within {} seconds",
                test_id, expected_text, timeout
            );
        }

        tokio::time::sleep(poll_interval).await;
    }
}

#[then(expr = "the highlighted Rhai script should contain {string} within {int} seconds")]
async fn highlighted_rhai_script_contains(world: &mut GuiWorld, expected: String, timeout: u64) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized");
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
        std::time::Duration::from_secs(timeout),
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(
            &client,
            &format!("before-assert-testid-{test_id}-contains-{expected_text}"),
        )
        .await;

    let locator = Locator::Css(&format!("[data-testid=\"{}\"]", test_id));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        if let Ok(element) = client.find(locator).await {
            let element_json = serde_json::to_value(&element).expect("serialize element");
            let actual_text = client
                .execute("return arguments[0].textContent || '';", vec![element_json])
                .await
                .ok()
                .and_then(|value| value.as_str().map(ToOwned::to_owned))
                .unwrap_or_default();
            if actual_text.contains(&expected_text) {
                world
                    .screenshot(
                        &client,
                        &format!("after-assert-testid-{test_id}-contains-{expected_text}"),
                    )
                    .await;
                return;
            }
        }

        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(
                    &client,
                    &format!("fail-testid-{test_id}-contains-{expected_text}"),
                )
                .await;
            panic!(
                "expected GUI element with test id '{}' to contain text '{}' within {} seconds",
                test_id, expected_text, timeout
            );
        }

        tokio::time::sleep(poll_interval).await;
    }
}

#[when(expr = "I click on the element with title {string}")]
async fn click_element_with_title(world: &mut GuiWorld, title: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    // Secondary pane actions sit in the pane's overflow menu.
    gui_acceptance::click_pane_action(
        &client,
        &format!("[title=\"{}\"]", title),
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    let active_predicate = if active {
        "@data-active='true'"
    } else {
        "not(@data-active='true')"
    };
    let title_literal = xpath_literal(title);
    let locator = Locator::XPath(&format!(
        "//*[@data-testid='local-chat-history-drawer']\
         //*[contains(concat(' ', normalize-space(@class), ' '), ' hc-mini-history-row ') and {active_predicate}]\
         //*[@title={title_literal} or starts-with(@title, concat({title_literal}, ' ('))]"
    ));

    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(5))
        .for_element(locator)
        .await
        .unwrap_or_else(|_| {
            let state = if active { "active" } else { "inactive" };
            panic!("local chat {state} row with title '{title}' not found within 5 seconds")
        });

    gui_acceptance::wait_actionable(&element).await;
    element.click().await.unwrap_or_else(|_| {
        let state = if active { "active" } else { "inactive" };
        panic!("failed to click local chat {state} row with title '{title}'")
    });

    let state = if active { "active" } else { "inactive" };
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
        .map(|part| format!("'{part}'"))
        .collect::<Vec<_>>()
        .join(", \"'\", ");
    format!("concat({parts})")
}

#[when("I open the chat history")]
async fn open_chat_history(world: &mut GuiWorld) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    gui_acceptance::click_pane_action(&client, gui_acceptance::CHAT_HISTORY_ACTION, "chat history")
        .await;
}

#[when("I expand the chat workspace")]
async fn expand_chat_workspace(world: &mut GuiWorld) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    gui_acceptance::expand_chat_workspace(&client).await;
}

#[when(expr = "I click on the element with test id {string}")]
async fn click_element_with_test_id(world: &mut GuiWorld, test_id: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    let element = client
        .wait()
        .at_most(std::time::Duration::from_secs(5))
        .for_element(Locator::Css(&format!("[data-testid=\"{}\"]", test_id)))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "element with test id '{}' not found within 5 seconds",
                test_id
            )
        });

    let element_json = serde_json::to_value(&element).expect("serialize element");
    let css = format!("[data-testid=\"{}\"]", test_id);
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
        // Machine-diagram parts live in a clipped stage: never scroll it.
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

    // Scroll the element into the viewport before clicking. Targets inside
    // scrollable panels (TaskDetailPanel, react-flow canvas) are otherwise
    // reported as found but get intercepted on click when off-screen.
    let _ = client
        .execute(
            "arguments[0].scrollIntoView({block: 'center', inline: 'center'});",
            vec![element_json],
        )
        .await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css(&format!("[data-testid=\"{}\"]", test_id)),
        &format!("element with test id '{test_id}'"),
    )
    .await;

    world
        .screenshot(&client, &format!("after-click-testid-{test_id}"))
        .await;
}

/// Opens a workflow station of the factory Graph one level down, to its steps.
#[given(expr = "I open workflow {string} in the Graph")]
#[when(expr = "I open workflow {string} in the Graph")]
async fn open_workflow_in_graph(world: &mut GuiWorld, workflow: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let css = format!("[data-testid=\"workflow-station-{workflow}\"]");
    // Focus and Enter open the station: the keyboard twin of a double-click,
    // which WebKitGTK's WebDriver does not dispatch. A click would also open
    // the workflow inspector over the steps the scenario goes on to use.
    let station = client
        .wait()
        .at_most(std::time::Duration::from_secs(10))
        .for_element(Locator::Css(&format!("{css} [role='button']")))
        .await
        .unwrap_or_else(|_| panic!("workflow station '{workflow}' is not a button"));
    client
        .execute(
            "arguments[0].focus();",
            vec![serde_json::to_value(&station).expect("serialize station element")],
        )
        .await
        .unwrap_or_else(|_| panic!("failed to focus workflow station '{workflow}'"));
    station
        .send_keys("\u{E007}")
        .await
        .unwrap_or_else(|_| panic!("failed to press Enter on workflow station '{workflow}'"));
    // An opened workflow is drawn as a region of its steps, not a station.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while client
        .find_all(Locator::Css(&css))
        .await
        .is_ok_and(|found| !found.is_empty())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "workflow '{workflow}' did not open its steps"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    world
        .screenshot(&client, &format!("after-open-workflow-{workflow}"))
        .await;
}

#[when(expr = "I create a step {string} with harness {string} in the open workflow panel")]
async fn create_step_with_harness_in_open_workflow_panel(
    world: &mut GuiWorld,
    step_name: String,
    harness: String,
) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Add step']"),
        "Add step button",
    )
    .await;

    let name_input = client
        .wait()
        .at_most(std::time::Duration::from_secs(5))
        .for_element(Locator::Css(
            "[data-testid='step-create-editor'] input[placeholder='Step name']",
        ))
        .await
        .expect("step name input did not appear");
    gui_acceptance::wait_actionable(&name_input).await;
    name_input
        .send_keys(&step_name)
        .await
        .expect("failed to enter the step name");

    gui_acceptance::select_when_ready(
        &client,
        Locator::Css("[data-testid='step-create-editor'] select[aria-label='Step harness']"),
        &harness,
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Create step']"),
        "Create step button",
    )
    .await;
    world
        .screenshot(&client, &format!("after-create-step-harness-{harness}"))
        .await;
}

#[when(expr = "I set the selected step harness to {string}")]
async fn set_selected_step_harness(world: &mut GuiWorld, harness: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath(
            "//div[contains(concat(' ', normalize-space(@class), ' '), ' wfd-hd-top ')]//button[normalize-space(.)='Edit']",
        ),
        "step Edit button",
    )
    .await;
    gui_acceptance::select_when_ready(
        &client,
        Locator::Css("[data-testid='step-editor'] select[aria-label='Step harness']"),
        &harness,
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Save step']"),
        "Save step button",
    )
    .await;
    world
        .screenshot(&client, &format!("after-update-step-harness-{harness}"))
        .await;
}

#[then(expr = "the GUI should not show an element with test id {string} within {int} seconds")]
async fn gui_should_not_show_element_with_test_id_within(
    world: &mut GuiWorld,
    absent_test_id: String,
    timeout: u64,
) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(
            &client,
            &format!("before-assert-no-testid-{absent_test_id}"),
        )
        .await;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        let found = client
            .find(Locator::Css(&format!(
                "[data-testid=\"{}\"]",
                absent_test_id
            )))
            .await;

        if found.is_err() {
            world
                .screenshot(&client, &format!("after-assert-no-testid-{absent_test_id}"))
                .await;
            return;
        }

        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(&client, &format!("fail-no-testid-{absent_test_id}"))
                .await;
            panic!(
                "expected the GUI to NOT show an element with test id '{}' within {} seconds, but it was still present",
                absent_test_id, timeout
            );
        }

        tokio::time::sleep(poll_interval).await;
    }
}

/// Labels of the ⌘K palette's result rows (task titles, pages, actions…).
const PALETTE_LABELS_SCRIPT: &str = r#"const [label, expected] = arguments;
    const labels = [...document.querySelectorAll(
        '[data-testid="command-palette"] [role="option"] .cmdk-label'
    )].map((row) => row.textContent.trim());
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        &format!(
            "command palette {} '{label}'",
            if expected { "listing" } else { "not listing" }
        ),
        PALETTE_LABELS_SCRIPT,
        vec![label.clone().into(), expected.into()],
        std::time::Duration::from_secs(timeout),
    )
    .await;
    world
        .screenshot(&client, &format!("after-assert-palette-{expected}-{label}"))
        .await;
}

#[when(expr = "I type {string} into the element with test id {string}")]
async fn type_into_element_with_test_id(world: &mut GuiWorld, text: String, test_id: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    let selector = format!("[data-testid=\"{test_id}\"]");
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css(&selector),
        &format!("focus element with test id '{test_id}'"),
    )
    .await;

    let element = client
        .find(Locator::Css(&selector))
        .await
        .unwrap_or_else(|error| panic!("focused element '{test_id}' not found: {error}"));

    element.send_keys(&text).await.unwrap_or_else(|_| {
        panic!(
            "failed to send keys '{}' to element with test id '{}'",
            text, test_id
        )
    });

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
    let task_id = world.task_id.as_ref().expect("no task ID stored").clone();
    let short_id: String = task_id.chars().take(8).collect();
    type_into_element_with_test_id(world, short_id, test_id).await;
}

#[when("I double-tap Alt")]
async fn double_tap_alt(world: &mut GuiWorld) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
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
        other => panic!("unsupported key name '{}'", other),
    };

    // A control that just unmounted (a Save button, say) can still be the
    // reported focus for a moment; re-read focus until a live element takes it.
    gui_acceptance::wait_until(
        &format!("key '{key_name}' sent to the active element"),
        std::time::Duration::from_secs(5),
        || async {
            let active = client.active_element().await.map_err(|e| e.to_string())?;
            Ok(active.send_keys(key).await.is_ok())
        },
    )
    .await
    .unwrap_or_else(|error| panic!("failed to send key '{key_name}': {error}"));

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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        let url = client
            .current_url()
            .await
            .unwrap_or_else(|_| panic!("failed to read current URL"));
        let url_str = url.as_str();
        if url_str.contains(&needle) {
            world
                .screenshot(&client, &format!("after-assert-url-contains-{needle}"))
                .await;
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(&client, &format!("fail-url-contains-{needle}"))
                .await;
            panic!(
                "expected URL to contain '{}', but current URL is '{}'",
                needle, url_str
            );
        }
        tokio::time::sleep(poll_interval).await;
    }
}

#[then(expr = "the focused element has test id {string}")]
async fn focused_element_has_test_id(world: &mut GuiWorld, expected_test_id: String) {
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    gui_acceptance::wait_for_js(
        &client,
        "expected focused element",
        "return document.activeElement?.getAttribute('data-testid') === arguments[0];",
        vec![expected_test_id.clone().into()],
        std::time::Duration::from_secs(5),
    )
    .await;
    let active = client
        .active_element()
        .await
        .unwrap_or_else(|_| panic!("failed to get active element"));

    let actual = active
        .attr("data-testid")
        .await
        .unwrap_or_else(|_| panic!("failed to read data-testid attr from active element"));

    if actual.as_deref() != Some(expected_test_id.as_str()) {
        world
            .screenshot(&client, &format!("fail-focused-testid-{expected_test_id}"))
            .await;
        panic!(
            "expected focused element to have test id '{}', got {:?}",
            expected_test_id, actual
        );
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;

    world
        .screenshot(&client, &format!("before-assert-no-title-{absent_title}"))
        .await;

    // Poll until the element disappears or the timeout expires.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        let found = client
            .find(Locator::XPath(&format!("//*[@title='{}']", absent_title)))
            .await;

        if found.is_err() {
            // Element is absent — assertion passes.
            world
                .screenshot(&client, &format!("after-assert-no-title-{absent_title}"))
                .await;
            return;
        }

        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(&client, &format!("fail-no-title-{absent_title}"))
                .await;
            panic!(
                "expected the GUI to NOT show an element with title '{}' within {} seconds, but it was still present",
                absent_title, timeout
            );
        }

        tokio::time::sleep(poll_interval).await;
    }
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
    let wd = world
        .webdriver
        .as_ref()
        .expect("WebDriver session not initialized")
        .clone();
    let client = wd.lock().await;
    let locator_xpath = format!(
        "//button[.//h3[normalize-space()='{}']]//*[@title='{}']",
        step_name, absent_title
    );

    world
        .screenshot(
            &client,
            &format!("before-assert-no-step-title-{step_name}-{absent_title}"),
        )
        .await;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        let found = client.find(Locator::XPath(&locator_xpath)).await;

        if found.is_err() {
            world
                .screenshot(
                    &client,
                    &format!("after-assert-no-step-title-{step_name}-{absent_title}"),
                )
                .await;
            return;
        }

        if tokio::time::Instant::now() >= deadline {
            world
                .screenshot(
                    &client,
                    &format!("fail-no-step-title-{step_name}-{absent_title}"),
                )
                .await;
            panic!(
                "expected pipeline step '{}' to NOT show an element with title '{}' within {} seconds, but it was still present",
                step_name, absent_title, timeout
            );
        }

        tokio::time::sleep(poll_interval).await;
    }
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
