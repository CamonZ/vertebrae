//! Fixture setup uses production persistence; all selection gestures go through
//! the real renderer and WebDriver input, never renderer callback mocks.

use crate::GuiWorld;
use cucumber::{given, then, when};
use fantoccini::{
    Locator,
    actions::{
        InputSource, KeyAction, KeyActions, MouseActions, PointerAction, WheelAction, WheelActions,
    },
};
use serde_json::{Value, json};
use std::{io::Write, time::Duration};

const DEEP: &str = r#"
function deep(root, selector) {
  const found = root.querySelector(selector);
  if (found) return found;

  for (const node of root.querySelectorAll("*")) {
    if (node.shadowRoot) {
      const found = deep(node.shadowRoot, selector);

      if (found) return found;
    }
  }

  return null;
}
"#;

fn fixture_home() -> &'static std::path::Path {
    let home = std::path::Path::new("/root");
    assert!(
        std::env::var("VTB_GUI_ACCEPTANCE_FIXTURE_WRITES").as_deref() == Ok("1")
            && std::path::Path::new("/.dockerenv").is_file()
            && std::env::var_os("HOME").as_deref() == Some(home.as_os_str()),
        "Tool-patch fixtures require the disposable Docker GUI runner."
    );
    home
}

fn harness_capture(filename: &str) -> Vec<Value> {
    let path = std::path::Path::new(gui_acceptance::HARNESS_CAPTURE_DIR).join(filename);
    let contents = std::fs::read_to_string(path).unwrap_or_default();

    contents
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn captured_turns() -> Vec<String> {
    let turns = harness_capture("stdin_turns.jsonl");

    turns
        .into_iter()
        .filter_map(|turn| turn.as_str().map(ToOwned::to_owned))
        .collect()
}

/// The main conversation's drafted question; every other captured turn in
/// these scenarios belongs to an inline discussion.
const MAIN_DRAFT: &str = "Explain selected code before implementation";

fn discussion_prompts() -> Vec<String> {
    let turns = captured_turns();

    turns
        .into_iter()
        .filter(|turn| !turn.contains(MAIN_DRAFT))
        .collect()
}

fn launch_args(invocation: &Value) -> Option<Vec<String>> {
    let args = invocation
        .as_array()?
        .iter()
        .filter_map(|arg| arg.as_str().map(ToOwned::to_owned))
        .collect();

    Some(args)
}

/// New inline discussion runtimes. A resumed runtime keeps the system prompt
/// it was created with, so it carries no instructions to recognise it by.
fn discussion_launches() -> Vec<Vec<String>> {
    launches_since_reset()
        .into_iter()
        .filter(|args| {
            flag_values(args, "--append-system-prompt")
                .iter()
                .any(|prompt| prompt.contains("# Selection discussion"))
        })
        .collect()
}

fn launches_since_reset() -> Vec<Vec<String>> {
    harness_capture("invocations.jsonl")
        .iter()
        .filter_map(launch_args)
        .collect()
}

fn main_chat_launch() -> Vec<String> {
    // Setup also launches one-shot runs, such as the title classifier. Only a
    // chat runtime takes its turns on stdin.
    harness_capture("main_invocations.jsonl")
        .iter()
        .rev()
        .filter_map(launch_args)
        .find(|args| args.iter().any(|arg| arg == "--input-format"))
        .expect("the main conversation launched during fixture setup")
}

fn flag_values<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    args.windows(2)
        .filter(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
        .collect()
}

/// The app saves UI preferences, such as the inline discussion model, in
/// WebKit storage that outlives a scenario's app process.
pub async fn reset_ui_preferences(world: &GuiWorld) {
    let Some(wd) = world.webdriver.as_ref() else {
        return;
    };
    let client = wd.lock().await;
    let _ = client
        .execute(
            "window.localStorage.removeItem('vertebrae-ui-storage');",
            vec![],
        )
        .await;
}

#[given("a Changes selection fixture is open beside a drafted main conversation")]
async fn fixture(world: &mut GuiWorld) {
    selection_fixture(world, false, "").await;
}

#[given("an unborn Git checkout is open with a recorded tool patch")]
async fn unborn_fixture(world: &mut GuiWorld) {
    selection_fixture(world, true, "").await;
}

async fn selection_fixture(world: &mut GuiWorld, unborn: bool, source_link: &str) {
    let path = world.temp_dir.as_ref().expect("fixture project").clone();
    let selection_path = path.join("selection.ts");

    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.email", "fixture@example.test"],
        vec!["config", "user.name", "Fixture"],
    ] {
        let status = tokio::process::Command::new("git")
            .args(args)
            .current_dir(&path)
            .status()
            .await
            .unwrap();

        assert!(status.success());
    }

    std::fs::write(
        &selection_path,
        "const first = 1;\nconst second = 2;\nconst third = 3;\n",
    )
    .unwrap();

    if !unborn {
        for args in [vec!["add", "."], vec!["commit", "-m", "fixture"]] {
            let status = tokio::process::Command::new("git")
                .args(args)
                .current_dir(&path)
                .status()
                .await
                .unwrap();

            assert!(status.success());
        }

        std::fs::write(
            &selection_path,
            "const first = 1;\nconst selected = 42;\nconst third = 3;\n",
        )
        .unwrap();
    }

    if !source_link.is_empty() {
        extend_fixture_file(world);
    }

    let mock_response = "Fixture answer.\n\n".repeat(80);
    if source_link.is_empty() {
        std::fs::write(gui_acceptance::MOCK_CHAT_RESPONSE_FILE, mock_response).unwrap();
    } else {
        mock_recorded_reply("msg_recorded_first", &(mock_response + source_link));
    }

    super::navigation::navigate_to(world, "/tasks", "selection-fixture").await;

    let wd = world.wd();
    let client = wd.lock().await;

    let id = uuid::Uuid::new_v4().to_string();
    let entry = json!({
        "id": id,
        "label": "Project Chat",
        "title": null,
        "titleStatus": null,
        "titleConfidence": null,
        "titleUserMessageCount": 0,
        "harness": "claude",
        "providerId": "anthropic",
        "model": null,
        "selectedModelId": null,
        "selectedReasoningEffort": null,
        "selectedPersonality": null,
        "permissionMode": null,
        "createdAt": "2026-11-06T00:00:00Z",
        "updatedAt": "2026-11-06T00:00:00Z",
        "projectPath": path,
        "providerResumeId": null,
        "threadTotalTokens": null,
        "messageCount": 0,
        "lifecycle": "idle",
        "status": "open",
        "association": {
            "ticketId": null,
            "ticketTitle": null,
            "worktreePath": path,
            "branch": "main",
            "lastProcessedAt": null,
            "processedAtCount": 0,
            "awaitingWorktree": null,
            "recentWorktrees": [],
        },
    });

    let persist_session_script = r#"
            const done = arguments[arguments.length - 1];

            import("/src/localServerClient.ts")
              .then(({ localServerRpc }) => localServerRpc("save_local_chat_session_index", {
                input: { sessions: [arguments[0]] },
              }))
              .then(() => done(true))
              .catch((error) => done(String(error)));
        "#;

    let result = client
        .execute_async(persist_session_script, vec![entry])
        .await
        .unwrap();

    assert_eq!(result, json!(true));

    if unborn {
        std::fs::write(gui_acceptance::MOCK_CHAT_TURN_FIXTURE_FILE, READ_TOOL_TURN).unwrap();
    }

    client.refresh().await.unwrap();
    let project_slug = world.project_slug.as_deref();
    gui_acceptance::wait_for_page(&client, "/tasks", project_slug).await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[data-testid='local-chat-launcher']"),
        "open fixture chat",
    )
    .await;

    let composer = client
        .wait()
        .at_most(Duration::from_secs(10))
        .for_element(Locator::Css("[data-testid='local-chat-composer']"))
        .await
        .expect("the fixture chat composer should mount after opening chat");

    gui_acceptance::wait_actionable(&composer).await;
    if !unborn {
        widen_chat_for_side_column(&client).await;
    }

    composer
        .send_keys("Initial fixture conversation")
        .await
        .unwrap();
    composer.send_keys("\u{e007}").await.unwrap();

    let reply_completed_script = r#"
            return (
              document.querySelectorAll("[data-local-chat-assistant-response-id]").length >
                0 &&
              !document.querySelector(
                "[data-testid=local-chat-stop-generation]:not(:disabled)",
              )
            );
        "#;

    gui_acceptance::wait_for_js(
        &client,
        "fixture reply completed",
        reply_completed_script,
        vec![],
        Duration::from_secs(20),
    )
    .await;

    if unborn {
        let annotation = json!({
            "tool_id": "toolu_read_selection",
            "kind": "worktree_delta",
            "recorded_at": "2026-11-06T00:00:00Z",
            "payload": {
                "patch": "diff --git a/selection.ts b/selection.ts\n--- a/selection.ts\n+++ b/selection.ts\n@@ -1,3 +1,3 @@\n const first = 1;\n-const second = 2;\n+const selected = 42;\n const third = 3;\n",
                "files": [{"path": "selection.ts", "status": "modified"}],
                "worktree": path,
                "aggregate": false,
                "overlapping": false,
                "review_post_images": {"selection.ts": "const first = 1;\nconst selected = 42;\nconst third = 3;\n"}
            }
        });
        // Simulate the recorder publishing a tool patch through the same
        // native event the GUI receives when a tool actually edits a file.
        let emitted = client
            .execute_async(
                r#"
            const [annotation, done] = arguments;
            import("/src/stores/chatStore.ts").then(({useChatStore}) => {
                const {activeSessionId: id, sessions} = useChatStore.getState();
                const call = sessions[id]?.messages.find(message => message.kind === "tool_call");
                if (!id || !call) throw new Error("The fixture chat has no recorded tool call");
                annotation.session_id = id;
                annotation.tool_id = call.toolId;
                return import("/src/localServerClient.ts").then(({ emitLocalServerEvent }) => {
                    emitLocalServerEvent("chat:annotation", {session_id: id, annotation});
                }).then(() => annotation);
            })
                .then(done)
                .catch(error => done(String(error)));
        "#,
                vec![annotation],
            )
            .await
            .unwrap();
        let chat = emitted["session_id"]
            .as_str()
            .expect("published tool patch fixture");
        let dir = fixture_home().join(".local/share/vertebrae/local-chat-annotations");
        std::fs::create_dir_all(&dir).unwrap();
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{chat}.jsonl")))
            .unwrap();
        writeln!(log, "{emitted}").unwrap();
    }

    composer
        .send_keys("Explain selected code before implementation")
        .await
        .unwrap();

    if !unborn {
        scroll_into_earlier_history(&client).await;
    }

    let capture = std::path::Path::new(gui_acceptance::HARNESS_CAPTURE_DIR);
    let main_launches = std::fs::read(capture.join("invocations.jsonl")).unwrap_or_default();
    std::fs::write(capture.join("main_invocations.jsonl"), main_launches).unwrap();

    // The initial conversation is fixture setup. Observe only subsequent turns.
    for filename in ["stdin_turns.jsonl", "invocations.jsonl"] {
        let path = std::path::Path::new(gui_acceptance::HARNESS_CAPTURE_DIR).join(filename);
        std::fs::write(path, "").unwrap();
    }

    gui_acceptance::click_pane_action(
        &client,
        "[data-testid=local-chat-view-changes]",
        "open Changes alongside chat",
    )
    .await;

    if unborn {
        return;
    }
    wait_for_changes_diff(&client, "real diff mounted").await;
}

/// Expand the chat workspace without its history column, so the side column
/// opens beside the transcript (≥1100px) rather than in its place.
async fn widen_chat_for_side_column(client: &fantoccini::Client) {
    client.set_window_rect(0, 0, 1280, 1024).await.unwrap();
    gui_acceptance::expand_chat_workspace(client).await;
    gui_acceptance::wait_for_js(
        client,
        "chat wide enough for a side column beside the transcript",
        r#"
        const history = document.querySelector("[data-testid=local-chat-workspace-history][aria-pressed=true]");
        if (history) { history.click(); return false; }
        const chat = document.querySelector(".chat-with-changes");
        const panel = document.querySelector(".hc-panel");
        const moving = panel?.getAnimations({ subtree: true }).some((animation) =>
          animation.playState === "running" &&
          Number.isFinite(animation.effect?.getComputedTiming().endTime));
        return !moving && !!chat && chat.getBoundingClientRect().width >= 1100;
        "#,
        vec![],
        Duration::from_secs(10),
    )
    .await;
}

/// Wait until Changes shows the fixture's added line and its layout has
/// settled: semantic results arrive after the diff mounts and insert label
/// rows that shift lines, so a gesture measured earlier can miss its target.
async fn wait_for_changes_diff(client: &fantoccini::Client, description: &str) {
    let script = format!(
        r#"{DEEP}
            const changes = document.querySelector('[data-chat-area="changes"]');
            const line = changes && deep(
              changes,
              '[data-column-number="2"][data-line-type="change-addition"]',
            );
            const settled = !!line &&
              !!deep(changes, '[data-semantic]') &&
              !deep(changes, '[data-semantic="pending"]');
            const top = settled ? line.getBoundingClientRect().top : null;
            const steady = top !== null && window.__vtbChangesLineTop === top;
            window.__vtbChangesLineTop = top;
            return steady;
        "#
    );
    gui_acceptance::wait_for_js(
        client,
        description,
        &script,
        vec![],
        Duration::from_secs(15),
    )
    .await;
}

// Establish a real paused reading position before opening Changes. A bare
// scrollTop assignment does not express user intent to the chat's follow policy.
async fn scroll_into_earlier_history(client: &fantoccini::Client) {
    let ready_script = r#"
        const transcript = document.querySelector("[data-testid=chat-messages-scroll]");
        const panel = transcript.closest(".hc-panel");
        const animations = panel.getAnimations({ subtree: true });
        const moving = animations.some(animation => {
          const timing = animation.effect?.getComputedTiming();
          const finite = Number.isFinite(timing?.endTime);

          return animation.playState === "running" && finite;
        });
        const gap = transcript.scrollHeight - transcript.clientHeight - transcript.scrollTop;

        if (moving || transcript.scrollTop <= 100 || gap > 1) return false;

        // Floating panels can extend beyond the viewport. Target only the
        // visible intersection, and verify that the transcript receives input.
        const rect = transcript.getBoundingClientRect();
        const left = Math.max(0, rect.left) + 8;
        const right = Math.min(window.innerWidth, rect.right) - 8;
        const top = Math.max(0, rect.top) + 8;
        const bottom = Math.min(window.innerHeight, rect.bottom) - 8;

        if (right <= left || bottom <= top) return false;

        const x = Math.floor((left + right) / 2);
        const y = Math.floor((top + bottom) / 2);
        const hit = document.elementFromPoint(x, y);

        if (!hit || !transcript.contains(hit)) return false;

        const delta = Math.floor(20 - transcript.scrollTop);
        window.__selectionScrollTarget = { x, y, delta };
        return true;
    "#;

    gui_acceptance::wait_for_js(
        client,
        "initial bottom-follow and visible transcript wheel target",
        ready_script,
        vec![],
        Duration::from_secs(10),
    )
    .await;

    let target_script = "return window.__selectionScrollTarget;";
    let target = client.execute(target_script, vec![]).await.unwrap();
    let x = target["x"]
        .as_i64()
        .expect("visible transcript x coordinate");
    let y = target["y"]
        .as_i64()
        .expect("visible transcript y coordinate");
    let delta_y = target["delta"].as_i64().expect("upward transcript delta");

    let pointer_move = PointerAction::MoveTo {
        duration: None,
        x,
        y,
    };
    let pointer = MouseActions::new("conversation-scroll-pointer".to_owned());
    let pointer_actions = pointer.then(pointer_move);

    client.perform_actions(pointer_actions).await.unwrap();

    let scroll = WheelAction::Scroll {
        duration: None,
        x,
        y,
        delta_x: 0,
        delta_y,
    };
    let wheel = WheelActions::new("read-earlier-conversation".to_owned());
    let wheel_actions = wheel.then(scroll);

    client.perform_actions(wheel_actions).await.unwrap();
    client.release_actions().await.unwrap();

    let capture_script = r#"
        const done = arguments[arguments.length - 1];
        const transcript = document.querySelector("[data-testid=chat-messages-scroll]");
        const deadline = performance.now() + 10000;
        let previous = null;
        let stableFrames = 0;

        function sample() {
          const top = transcript.scrollTop;
          const height = transcript.scrollHeight;
          const viewport = transcript.clientHeight;
          const gap = height - viewport - top;
          const readingEarlier = top >= 0 && top < 100 && gap > 24;
          const unchanged = previous && previous.top === top &&
            previous.height === height && previous.viewport === viewport;

          stableFrames = readingEarlier && unchanged ? stableFrames + 1 : 0;
          previous = { top, height, viewport };

          if (stableFrames >= 3) {
            window.__selectionTranscript = transcript;
            window.__selectionScroll = top;
            done({ settled: true, ...previous });
          } else if (performance.now() >= deadline) {
            done({ settled: false, ...previous });
          } else {
            requestAnimationFrame(sample);
          }
        }

        requestAnimationFrame(sample);
    "#;
    let captured = client.execute_async(capture_script, vec![]).await.unwrap();

    assert_eq!(
        captured["settled"],
        json!(true),
        "native upward scroll should settle in earlier history: {captured}"
    );
}

async fn gesture(world: &mut GuiWorld, drag: bool, shift: bool) {
    gesture_on(world, "[data-chat-area='changes']", drag, shift).await;
}

async fn gesture_on(world: &mut GuiWorld, surface: &str, drag: bool, shift: bool) {
    let wd = world.wd();
    let client = wd.lock().await;

    // Scrolling re-renders the diff's rows, and semantic label rows mount a
    // moment later and push lines down; a point measured straight after the
    // scroll can land on a label instead of the line. Measure only once the
    // line has held still for a few frames and the point hits it.
    let selection_point_script = format!(
        r#"{DEEP}
            const done = arguments[arguments.length - 1];
            const panel = document.querySelector(arguments[0]);
            const find = () => deep(
              panel,
              '[data-column-number="2"][data-line-type="change-addition"]',
            );
            find().scrollIntoView({{ block: "center", inline: "center", behavior: "instant" }});

            const hit = (x, y) => {{
              let element = document.elementFromPoint(x, y);
              while (element?.shadowRoot) {{
                const inner = element.shadowRoot.elementFromPoint(x, y);
                if (!inner || inner === element) break;
                element = inner;
              }}
              return element;
            }};
            const deadline = performance.now() + 3000;
            let previous = null;
            let steady = 0;
            const sample = () => {{
              const node = find();
              const rect = node.getBoundingClientRect();
              const left = Math.max(0, rect.left);
              const right = Math.min(window.innerWidth - 1, rect.right);
              const top = Math.max(0, rect.top);
              const bottom = Math.min(window.innerHeight - 21, rect.bottom);
              const x = Math.round((left + right) / 2);
              const y = Math.round((top + bottom) / 2);
              const on = node.contains(hit(x, y));
              steady = on && previous?.x === x && previous?.y === y ? steady + 1 : 0;
              previous = {{ x, y, on }};
              if (steady >= 5) done({{ settled: true, x, y }});
              else if (performance.now() >= deadline) done({{ settled: false, ...previous }});
              else requestAnimationFrame(sample);
            }};
            requestAnimationFrame(sample);
        "#
    );

    let measured = client
        .execute_async(&selection_point_script, vec![json!(surface)])
        .await
        .unwrap();
    assert_eq!(
        measured["settled"],
        json!(true),
        "the changed line on {surface} should hold still under the pointer: {measured}"
    );
    let x = measured["x"].as_i64().unwrap();
    let y = measured["y"].as_i64().unwrap();

    if shift {
        let shift_actions =
            KeyActions::new("selection-shift".into()).then(KeyAction::Down { value: '\u{e008}' });

        client.perform_actions(shift_actions).await.unwrap();
    }

    let mut actions = MouseActions::new("diff-selection".into())
        .then(PointerAction::MoveTo {
            duration: None,
            x,
            y,
        })
        .then(PointerAction::Down { button: 0 });

    if drag {
        actions = actions.then(PointerAction::MoveTo {
            duration: Some(Duration::from_millis(150)),
            x,
            y: y + 20,
        });
    }

    let actions = actions.then(PointerAction::Up { button: 0 });

    client.perform_actions(actions).await.unwrap();
    client.release_actions().await.unwrap();
}

#[when("I select fixture code with the real diff renderer")]
async fn select(world: &mut GuiWorld) {
    gesture(world, false, false).await;
}

#[when("I exercise click drag shift-click and keyboard diff selections")]
async fn gestures(world: &mut GuiWorld) {
    gesture(world, false, false).await;
    gesture(world, true, false).await;
    gesture(world, false, true).await;

    let wd = world.wd();
    let client = wd.lock().await;

    let region = client
        .find(Locator::Css(
            "[data-chat-area='changes'] [aria-label='Code diff selection']",
        ))
        .await
        .unwrap();

    region
        .send_keys("\u{e015}\u{e008}\u{e015}\u{e000}")
        .await
        .unwrap();
}

#[then("selection alone opens no editor and sends no model request")]
async fn passive(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;

    let passive_selection_script = format!(
        r#"{DEEP}
            const panel = document.querySelector('[data-chat-area="changes"]');
            const selectedLine = deep(panel, "[data-line][data-selected-line]");

            return (
              !document.querySelector("[data-testid=diff-comment-draft-input]") &&
              !document.querySelector('[aria-label^="Document " ]') &&
              !!selectedLine
            );
        "#
    );

    let result = client
        .execute(&passive_selection_script, vec![])
        .await
        .unwrap();

    assert_eq!(result, json!(true));

    let turns = captured_turns();
    assert!(turns.is_empty(), "unexpected provider turns: {turns:#?}");
}

#[then("the main draft and conversation scroll are preserved")]
async fn draft(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;

    let preserved_conversation_script = r#"
            const composer = document.querySelector("[data-testid=local-chat-composer]");
            const transcript = document.querySelector("[data-testid=chat-messages-scroll]");
            const conversation = document.querySelector("[data-testid=main-conversation]");
            const conversationRect = conversation.getBoundingClientRect();

            return (
              composer.value === "Explain selected code before implementation" &&
              transcript === window.__selectionTranscript &&
              transcript.scrollTop === window.__selectionScroll &&
              conversationRect.width > 0
            );
        "#;

    let result = client
        .execute(preserved_conversation_script, vec![])
        .await
        .unwrap();

    assert_eq!(result, json!(true));
}

#[when("I attach the selection to the main composer")]
async fn attach(world: &mut GuiWorld) {
    open_comment_dialog(world).await;

    {
        let wd = world.wd();
        let client = wd.lock().await;

        let input = client
            .find(Locator::Css("[data-testid=diff-comment-draft-input]"))
            .await
            .unwrap();

        input
            .send_keys("Please explain selected code")
            .await
            .unwrap();
    }

    click(world, "Send to main chat").await;
}

async fn click(world: &mut GuiWorld, label: &str) {
    let wd = world.wd();
    let client = wd.lock().await;

    let xpath = format!("//button[normalize-space(.)='{label}']");
    let locator = Locator::XPath(&xpath);

    gui_acceptance::click_when_ready(&client, locator, label).await;
}

#[then("attachment alone sends no model request")]
async fn attachment(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;

    let attachment_context_script = r#"
            const comment = document.querySelector("[data-testid=local-chat-pending-comment]");
            const commentText = comment.textContent;

            return (
              commentText.includes("selection.ts:2")
            );
        "#;

    let result = client
        .execute(attachment_context_script, vec![])
        .await
        .unwrap();

    assert_eq!(result, json!(true));

    let turns = captured_turns();
    assert!(turns.is_empty(), "unexpected provider turns: {turns:#?}");
}

#[when("I explicitly send the main draft")]
async fn main_send(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;

    let composer = client
        .find(Locator::Css("[data-testid=local-chat-composer]"))
        .await
        .unwrap();

    composer.send_keys("\u{e007}").await.unwrap();
}

#[then("the main request contains the selected code and question")]
async fn main_context(_world: &mut GuiWorld) {
    gui_acceptance::wait_until(
        "main provider turn contains the attachment, question and draft",
        Duration::from_secs(10),
        || async {
            let turns = captured_turns();
            let delivered = turns.iter().any(|turn| {
                turn.contains("const selected = 42;")
                    && turn.contains("Please explain selected code")
                    && turn.contains("Explain selected code before implementation")
            });

            Ok(delivered)
        },
    )
    .await
    .unwrap();
}

async fn open_comment_dialog(world: &mut GuiWorld) {
    open_comment_dialog_on(world, "[data-chat-area='changes']").await;
}

async fn open_comment_dialog_on(world: &mut GuiWorld, surface: &str) {
    let wd = world.wd();
    let client = wd.lock().await;

    let gutter_visible_script = format!(
        r#"{DEEP}
            const panel = document.querySelector(arguments[0]);
            const node = deep(
              panel,
              "[data-gutter-utility-slot] button",
            );

            const rect = node?.getBoundingClientRect();

            return !!rect && rect.width > 0;
        "#
    );

    gui_acceptance::wait_for_js(
        &client,
        &format!("gutter plus visible on {surface}"),
        &gutter_visible_script,
        vec![json!(surface)],
        Duration::from_secs(5),
    )
    .await;

    let gutter_point_script = format!(
        r#"{DEEP}
            const panel = document.querySelector(arguments[0]);
            const node = deep(
              panel,
              "[data-gutter-utility-slot] button",
            );
            const rect = node.getBoundingClientRect();
            const left = Math.max(0, rect.left);
            const right = Math.min(window.innerWidth - 1, rect.right);
            const top = Math.max(0, rect.top);
            const bottom = Math.min(window.innerHeight - 21, rect.bottom);
            const x = Math.round((left + right) / 2);
            const y = Math.round((top + bottom) / 2);

            return [x, y];
        "#
    );

    let point = client
        .execute(&gutter_point_script, vec![json!(surface)])
        .await
        .unwrap();

    let x = point[0].as_i64().unwrap();
    let y = point[1].as_i64().unwrap();
    let actions = MouseActions::new("gutter-plus".into())
        .then(PointerAction::MoveTo {
            duration: None,
            x,
            y,
        })
        .then(PointerAction::Down { button: 0 })
        .then(PointerAction::Up { button: 0 });

    client.perform_actions(actions).await.unwrap();
    client.release_actions().await.unwrap();

    let dialog_open_script = r#"
            return (
              !!document.querySelector(
                '[role=dialog][aria-label="Comment on selected code"]',
              )
            );
        "#;

    gui_acceptance::wait_for_js(
        &client,
        "comment dialog opened by plus",
        dialog_open_script,
        vec![],
        Duration::from_secs(5),
    )
    .await;

    let model_disclosure_script = r#"
        const dialog = document.querySelector('[role=dialog][aria-label="Comment on selected code"]');

        return dialog && !dialog.querySelector('[role=alert]') &&
          !dialog.textContent.includes('Next reply:');
    "#;

    gui_acceptance::wait_for_js(
        &client,
        "inline catalog ready without routine model labels",
        model_disclosure_script,
        vec![],
        Duration::from_secs(10),
    )
    .await;

    let highlighted_selection_script = format!(
        r#"{DEEP}
            const panel = document.querySelector(arguments[0]);
            return !!deep(panel, "[data-selected-line]");
        "#
    );

    gui_acceptance::wait_for_js(
        &client,
        "selected lines remain highlighted in the comment dialog",
        &highlighted_selection_script,
        vec![json!(surface)],
        Duration::from_secs(5),
    )
    .await;

    let turns = captured_turns();
    assert!(
        turns.is_empty(),
        "opening the comment dialog sent provider turns: {turns:#?}"
    );
}

#[when("I ask about that selection and follow up")]
async fn ask(world: &mut GuiWorld) {
    open_comment_dialog(world).await;

    let questions = ["Why this value?", "Explain more"];

    for (index, question) in questions.into_iter().enumerate() {
        let wd = world.wd();
        let client = wd.lock().await;

        let selector = if index == 0 {
            "[data-testid=diff-comment-draft-input]"
        } else {
            "[aria-label='Ask about selected code']"
        };
        let input = client.find(Locator::Css(selector)).await.unwrap();

        input.send_keys(question).await.unwrap();

        let button = if index == 0 { "Discuss inline" } else { "Ask" };
        let button_xpath = format!("//button[normalize-space(.)='{button}']");
        let button_locator = Locator::XPath(&button_xpath);

        gui_acceptance::click_when_ready(&client, button_locator, "ask inline question").await;

        let expected_turns = index + 1;
        let delivered = gui_acceptance::wait_until(
            "inline question reached the provider",
            Duration::from_secs(10),
            || async { Ok(discussion_prompts().len() == expected_turns) },
        )
        .await;

        if let Err(reason) = delivered {
            let diagnostic_script = "return document.querySelector('[data-testid=selection-mini-thread]')?.textContent;";
            let diagnostic = client.execute(diagnostic_script, vec![]).await;
            let launches = harness_capture("invocations.jsonl");

            panic!("{reason}; discussion: {diagnostic:?}; launches: {launches:?}");
        }

        let discussion_completed_script = r#"
            const thread = document.querySelector("[data-testid=selection-mini-thread]");
            const replies = thread?.querySelectorAll(".selection-mini-messages .evrow--agent");
            const status = thread?.querySelector('[data-testid="selection-mini-announcement"]');
            const expectedReplies = arguments[0];

            return (
              thread?.closest(".diff-comment-thread") &&
              thread.textContent.includes("Fixture answer.") &&
              replies.length === expectedReplies &&
              status.textContent === "Reply complete."
            );
        "#;

        gui_acceptance::wait_for_js(
            &client,
            "discussion completed inside the code",
            discussion_completed_script,
            vec![json!(expected_turns)],
            Duration::from_secs(20),
        )
        .await;
    }
}

#[then("the discussion is one session whose follow-up carries only the question")]
async fn discussion_context(_world: &mut GuiWorld) {
    let prompts = discussion_prompts();

    assert_eq!(
        prompts.len(),
        2,
        "captured discussion prompts: {prompts:#?}"
    );

    let first = &prompts[0];

    assert!(
        first.starts_with("Context: {")
            && first.contains("const selected = 42;")
            && first.contains("Why this value?"),
        "first turn must carry the anchor and question: {first}"
    );

    // The follow-up is a new turn in the same session, not a replay.
    assert_eq!(prompts[1], "Explain more", "follow-up turn: {}", prompts[1]);

    let launches = discussion_launches();

    assert_eq!(
        launches.len(),
        1,
        "a thread must launch one runtime: {launches:#?}"
    );
}

async fn persisted_discussion(
    client: &fantoccini::Client,
    project_path: &std::path::Path,
) -> Value {
    client
        .execute_async(
            r#"
            const [projectPath, done] = arguments;
            import("/src/localServerClient.ts")
              .then(({ localServerRpc }) => localServerRpc("load_local_chat_session_index"))
              .then((sessions) => {
                const discussions = sessions.filter((session) =>
                  session.projectPath === projectPath && session.discussionBinding);
                done(discussions.length === 1 && discussions[0].providerResumeId
                  ? discussions[0] : null);
              }, () => done(null));
            "#,
            vec![json!(project_path)],
        )
        .await
        .unwrap()
}

#[then("the captured discussion has a resumable catalog entry")]
async fn persisted_before_restart(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    gui_acceptance::wait_until(
        "the discussion has a resume ID",
        Duration::from_secs(20),
        || async {
            Ok(
                !persisted_discussion(&client, world.temp_dir.as_deref().unwrap())
                    .await
                    .is_null(),
            )
        },
    )
    .await
    .unwrap();
    let mut updated = persisted_discussion(&client, world.temp_dir.as_deref().unwrap()).await;
    updated["title"] = json!("Persisted inline question");
    updated["titleStatus"] = json!("manual");
    updated["threadTotalTokens"] = json!(34);
    let saved = client
        .execute_async(
            r#"
        const done = arguments[arguments.length - 1];
        const session = arguments[0];
        import("/src/localServerClient.ts")
          .then(({ localServerRpc }) => localServerRpc("save_local_chat_session_index", {
            input: { sessions: [session], changedIds: [session.id] },
          }))
          .then(() => done(true), error => done(String(error)));
    "#,
            vec![updated.clone()],
        )
        .await
        .unwrap();
    assert_eq!(saved, true);

    let project = world.project_id.as_deref().unwrap();
    let installation = std::fs::read_to_string(
        std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".local/share/vertebrae/chat-installation-id"),
    )
    .unwrap();
    let graphql = world.graphql_client.as_ref().unwrap();
    let scope = json!({"project": project, "installation": installation.trim()});
    let result: Value = graphql.execute(
        "query($project:Uuid4!,$installation:Uuid4!){chatCatalog(projectId:$project,installationId:$installation,includeCompleted:true){entries{chatId payload}}}",
        scope.clone(),
        "chatCatalog",
    ).await.unwrap();
    let binding = &updated["discussionBinding"];
    let entries: Vec<_> = result["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| {
            entry["payload"]["review_thread_id"] == binding["reviewThreadId"]
                && entry["payload"]["deleted"] == false
        })
        .collect();
    assert_eq!(entries.len(), 1);
    let entry = entries[0];
    assert_eq!(entry["chatId"], updated["id"]);
    assert_eq!(entry["payload"]["parent_chat_id"], binding["parentChatId"]);
    assert!(entry["payload"]["task_id"].is_null());
    assert_eq!(entry["payload"]["metadata"]["kind"], "discussion");
    assert_eq!(entry["payload"]["metadata"]["title"], updated["title"]);
    assert_eq!(entry["payload"]["metadata"]["threadTotalTokens"], 34);
    let threads: Value = graphql.execute(
        "query($project:Uuid4!,$installation:Uuid4!){reviewThreads(projectId:$project,installationId:$installation){entries{threadId payload}}}",
        scope,
        "reviewThreads",
    ).await.unwrap();
    assert!(threads["entries"].as_array().unwrap().iter().any(|entry| {
        entry["threadId"] == binding["reviewThreadId"]
            && entry["payload"]["parent_chat_id"] == binding["parentChatId"]
    }));
}

async fn review_ipc(client: &fantoccini::Client, command: &str, args: Value) -> Value {
    let result = client
        .execute_async(
            r#"const [command, args, done] = arguments;
           const localOps = {
             list_review_threads: () =>
               import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                 localServerRpc("list_review_threads", { project_id: args.projectId })
               ),
             load_local_chat_session_index: () =>
               import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                 localServerRpc("load_local_chat_session_index")
               ),
             load_local_chat_annotations: () =>
               import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                 localServerRpc("load_local_chat_annotations", { session_id: args.sessionId })
               ),
             capture_review_anchor: () =>
               import("/src/localServerClient.ts").then(({ localServerRpc }) =>
                 localServerRpc("capture_review_anchor", { request: args.request })
               ),
           };
           const call = localOps[command]
             ? localOps[command]()
             : window.__TAURI_INTERNALS__.invoke(command, args);
           call.then(
             data => done({data}),
             error => done({error: error instanceof Error ? error.message : String(error)})
           );"#,
            vec![json!(command), args],
        )
        .await
        .unwrap();
    assert!(result.get("error").is_none(), "{command}: {result}");
    result["data"].clone()
}

async fn stored_discussion_identity(
    client: &fantoccini::Client,
    project: &str,
    path: &std::path::Path,
) -> Value {
    let session = persisted_discussion(client, path).await;
    let thread_id = &session["discussionBinding"]["reviewThreadId"];
    let rows = review_ipc(client, "list_review_threads", json!({"projectId": project})).await;
    let thread = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| &row["threadId"] == thread_id)
        .expect("saved thread");
    json!({"session": session["id"], "resume": session["providerResumeId"],
        "thread": thread_id, "status": thread["payload"]["status"],
        "start": thread["payload"]["startLine"], "line": thread["payload"]["line"]})
}

#[when("I close and reopen the Changes view")]
async fn remount_changes(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    let project = world.project_id.as_deref().unwrap();
    let path = world.temp_dir.as_deref().unwrap();
    let before = stored_discussion_identity(&client, project, path).await;
    let toggle = "[data-testid=local-chat-view-changes]";
    gui_acceptance::click_pane_action(&client, toggle, "close Changes").await;
    gui_acceptance::wait_for_js(
        &client,
        "Changes is unmounted",
        "return !document.querySelector('[data-chat-area=\"changes\"]');",
        vec![],
        Duration::from_secs(10),
    )
    .await;
    gui_acceptance::click_pane_action(&client, toggle, "reopen Changes").await;
    gui_acceptance::wait_for_js(
        &client,
        "the discussion returns after remount",
        r#"return !!document.querySelector('[data-testid="selection-mini-thread"], [aria-label="Reopen selection discussion"]');"#,
        vec![],
        Duration::from_secs(10),
    ).await;
    if client
        .find(Locator::Css("[data-testid=selection-mini-thread]"))
        .await
        .is_err()
    {
        gui_acceptance::click_when_ready(
            &client,
            Locator::Css("[aria-label='Reopen selection discussion']"),
            "reopen the discussion after remount",
        )
        .await;
    }
    assert_eq!(
        stored_discussion_identity(&client, project, path).await,
        before
    );
}

#[when("I ask an outdated follow-up and collapse the discussion")]
async fn note_outdated_and_collapse(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    client
        .find(Locator::Css("[aria-label='Ask about selected code']"))
        .await
        .unwrap()
        .send_keys("Is the selected code still correct?")
        .await
        .unwrap();
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Ask']"),
        "ask about the outdated code",
    )
    .await;
    gui_acceptance::wait_until(
        "the outdated note is saved",
        Duration::from_secs(20),
        || async {
            let saved = client
                .execute_async(
                    r#"
            const [projectId, done] = arguments;
            import("/src/localServerClient.ts")
              .then(({ localServerRpc }) =>
                localServerRpc("list_review_threads", { project_id: projectId })
              )
              .then((rows) => done(rows.length === 1 &&
                rows[0].payload.status === "outdated" && rows[0].payload.outdatedNoted),
                () => done(false));
            "#,
                    vec![json!(world.project_id)],
                )
                .await
                .map_err(|error| error.to_string())?;
            Ok(saved == true)
        },
    )
    .await
    .unwrap();
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Close discussion']"),
        "collapse the outdated discussion",
    )
    .await;
}

#[then("the outdated discussion resumes without repeating the note")]
async fn outdated_after_restart(world: &mut GuiWorld) {
    verify_resume_after_restart(world, true).await;
    assert_eq!(
        discussion_prompts()
            .iter()
            .filter(|prompt| prompt.starts_with("Note: the selected code has changed"))
            .count(),
        1
    );
}

#[then("the discussion stays out of chat history and resumes from its diff marker")]
async fn resume_after_restart(world: &mut GuiWorld) {
    verify_resume_after_restart(world, false).await;
}

async fn verify_resume_after_restart(world: &mut GuiWorld, outdated: bool) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    gui_acceptance::open_tasks_from_landing(&client, world.project_slug.as_deref()).await;
    let before = persisted_discussion(&client, world.temp_dir.as_deref().unwrap()).await;
    let resume_id = before["providerResumeId"]
        .as_str()
        .expect("persisted resume ID");
    if client
        .find(Locator::Css("[data-testid='local-chat-mini-panel']"))
        .await
        .is_err()
    {
        gui_acceptance::click_when_ready(
            &client,
            Locator::Css("[data-testid='local-chat-launcher']"),
            "open main chat",
        )
        .await;
    }
    if client
        .find(Locator::Css("[data-testid='local-chat-history-drawer']"))
        .await
        .is_err()
    {
        gui_acceptance::click_pane_action(
            &client,
            gui_acceptance::CHAT_HISTORY_ACTION,
            "open conversation history",
        )
        .await;
    }
    gui_acceptance::wait_for_js(
        &client,
        "the saved parent conversation appears in history",
        r#"return [...document.querySelectorAll('[data-testid="local-chat-history-drawer"] .hc-mini-history-open')]
            .some(row => !["Selection discussion", arguments[0]].includes(row.innerText.trim()));"#,
        vec![before["title"].clone()],
        Duration::from_secs(10),
    )
    .await;
    gui_acceptance::set_show_completed(&client, Some(true)).await;
    gui_acceptance::wait_for_js(
        &client,
        "no discussion history row or restored conversation pane",
        r#"
        const panel = document.querySelector('[data-testid="local-chat-mini-panel"]');
        const history = panel?.querySelector('[data-testid="local-chat-history-drawer"]');
        return history &&
          history.querySelectorAll('.hc-mini-history-open').length === 1 &&
          !history.querySelector('.hc-mini-history-ticket-toggle') &&
          !panel.innerText.includes(arguments[0]) &&
          !panel.innerText.includes("Selection discussion") &&
          !document.querySelector('[data-testid="selection-mini-thread"]');
        "#,
        vec![json!(
            before["title"].as_str().unwrap_or("Selection discussion")
        )],
        Duration::from_secs(10),
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[data-testid='local-chat-history-drawer'] .hc-mini-history-open"),
        "open the saved parent conversation",
    )
    .await;
    if client
        .find(Locator::Css("[data-chat-area='changes']"))
        .await
        .is_err()
    {
        gui_acceptance::click_pane_action(
            &client,
            "[data-testid=local-chat-view-changes]",
            "open Changes after restart",
        )
        .await;
    }
    if outdated {
        // A detached discussion is listed in Discussions, not on the diff.
        gui_acceptance::click_when_ready(
            &client,
            Locator::XPath("//*[@role='tab' and starts-with(normalize-space(.), 'Discussions')]"),
            "show Discussions",
        )
        .await;
        gui_acceptance::click_when_ready(
            &client,
            Locator::Css("button[aria-label^='Discussion on selection.ts']"),
            "reopen the saved discussion",
        )
        .await;
    } else {
        gui_acceptance::click_when_ready(
            &client,
            Locator::Css("[aria-label='Reopen selection discussion']"),
            "reopen the saved discussion",
        )
        .await;
    }
    if outdated {
        gui_acceptance::wait_for_js(
            &client,
            "the detached discussion shows the original anchor snippet",
            r#"return document.querySelector('[aria-label="Original selected code"]')
                ?.textContent === 'const selected = 42;';"#,
            vec![],
            Duration::from_secs(10),
        )
        .await;
    }
    client
        .find(Locator::Css("[aria-label='Ask about selected code']"))
        .await
        .unwrap()
        .send_keys("Continue after restart")
        .await
        .unwrap();
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Ask']"),
        "send a resumed follow-up",
    )
    .await;
    gui_acceptance::wait_until("the provider resumed", Duration::from_secs(20), || async {
        Ok(discussion_prompts()
            .last()
            .is_some_and(|prompt| prompt == "Continue after restart"))
    })
    .await
    .unwrap();
    let resume = format!("--resume={resume_id}");
    let resumed = launches_since_reset()
        .into_iter()
        .filter(|args| args.contains(&resume))
        .count();

    assert_eq!(discussion_launches().len(), 1);
    assert_eq!(resumed, 1);
    let after = persisted_discussion(&client, world.temp_dir.as_deref().unwrap()).await;
    assert_eq!(after["id"], before["id"]);
    assert_eq!(after["discussionBinding"], before["discussionBinding"]);
}

#[when("I close and reopen the discussion through its diff marker")]
async fn reopen(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Close discussion']"),
        "close discussion",
    )
    .await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Reopen selection discussion']"),
        "reopen diff marker",
    )
    .await;
}

#[then("the anchored discussion and main draft are preserved")]
async fn reopened(world: &mut GuiWorld) {
    draft(world).await;

    let wd = world.wd();
    let client = wd.lock().await;

    let reopened_discussion_script = r#"
            const thread = document.querySelector("[data-testid=selection-mini-thread]");

            return (
              thread.textContent.includes("selection.ts:2") &&
              thread.textContent.includes("Explain more")
            );
        "#;

    let result = client
        .execute(reopened_discussion_script, vec![])
        .await
        .unwrap();

    assert_eq!(result, json!(true));
}

#[when("I edit the selected file and try to close Changes")]
async fn dirty(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Open selection.ts']"),
        "open document",
    )
    .await;

    let editable_document_script = format!(
        r#"{DEEP}
            return !!deep(
              document.querySelector('[aria-label="Document selection.ts"]'),
              "[contenteditable=true]",
            );
        "#
    );

    gui_acceptance::wait_for_js(
        &client,
        "editable document",
        &editable_document_script,
        vec![],
        Duration::from_secs(10),
    )
    .await;

    let focus_editor_script = format!(
        r#"{DEEP}
            const documentView = document.querySelector('[aria-label="Document selection.ts"]');
            const editor = deep(documentView, "[contenteditable=true]");

            editor.focus();
        "#
    );

    let dirty_document_script = r#"
        const documentView = document.querySelector('[aria-label="Document selection.ts"]');
        const status = documentView?.querySelector('[role="status"]');

        return status?.textContent.includes("Unsaved");
    "#;

    let mut marked_unsaved = Err("the editor never took the edit".to_string());
    for _ in 0..3 {
        client.execute(&focus_editor_script, vec![]).await.unwrap();
        let editor = client.active_element().await.unwrap();
        editor.send_keys("unsaved").await.unwrap();

        marked_unsaved = gui_acceptance::wait_until(
            "document marked unsaved before closing Changes",
            Duration::from_secs(5),
            || async {
                client
                    .execute(dirty_document_script, vec![])
                    .await
                    .map(|marked| marked == json!(true))
                    .map_err(|error| error.to_string())
            },
        )
        .await;
        if marked_unsaved.is_ok() {
            break;
        }
    }
    if let Err(error) = marked_unsaved {
        world.screenshot(&client, "fail-document-unsaved").await;
        panic!("{error}");
    }

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[data-testid=local-chat-view-changes]"),
        "close dirty Changes",
    )
    .await;
}

#[then("unsaved document protection keeps Changes open")]
async fn protected(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;

    let unsaved_dialog_script = r#"
            const dialog = document.querySelector("[role=dialog]");
            const text = dialog?.textContent;

            return text?.includes("unsaved changes");
        "#;

    gui_acceptance::wait_for_js(
        &client,
        "unsaved protection",
        unsaved_dialog_script,
        vec![],
        Duration::from_secs(5),
    )
    .await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//*[@role='dialog']//button[normalize-space(.)='Cancel']"),
        "retain dirty document",
    )
    .await;

    let panel_open_script = r#"
            return !!document.querySelector('[data-chat-area="changes"]');
        "#;

    let result = client.execute(panel_open_script, vec![]).await.unwrap();

    assert_eq!(result, json!(true));
}

#[given("inline discussions use a dedicated model selected in Settings")]
async fn dedicated_model(world: &mut GuiWorld) {
    super::navigation::navigate_to(world, "/settings", "inline-model-settings").await;

    let wd = world.wd();
    let client = wd.lock().await;

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[data-testid=settings-nav-code-editor]"),
        "code editor settings",
    )
    .await;
    let catalog_loaded_script = r#"
        const mode = document.querySelector('[aria-label="Inline discussion mode"]');

        return !!mode && !mode.disabled;
    "#;

    gui_acceptance::wait_for_js(
        &client,
        "inline provider catalog loaded",
        catalog_loaded_script,
        vec![],
        Duration::from_secs(10),
    )
    .await;

    let selections = [
        ("Inline discussion mode", "dedicated"),
        ("Inline discussion provider", "anthropic"),
        ("Inline discussion model", "claude-fable-5-2"),
        ("Inline discussion reasoning effort", "high"),
        ("Inline discussion speed tier", "fast"),
    ];

    for (label, value) in selections {
        let selector = format!("[aria-label='{label}']");
        let locator = Locator::Css(&selector);

        gui_acceptance::select_when_ready(&client, locator, value).await;
    }

    let layout_script = r#"
        const labels = ['provider', 'model', 'reasoning effort', 'speed tier'];
        const boxes = labels.map(label => document.querySelector(`[aria-label="Inline discussion ${label}"]`).getBoundingClientRect());
        const mode = document.querySelector('[aria-label="Inline discussion mode"]').getBoundingClientRect();
        const aligned = boxes.every(box => Math.abs(box.top - boxes[0].top) < 1);
        const ordered = boxes.every((box, index) => index === 0 || box.left > boxes[index - 1].left);
        const personality = document.querySelector('[aria-label="Inline discussion personality"], [aria-label="Inline discussion output style"]');

        return aligned && ordered && boxes[0].top > mode.bottom && !personality;
    "#;

    gui_acceptance::wait_for_js(
        &client,
        "four custom options on one row below Answer using",
        layout_script,
        vec![],
        Duration::from_secs(5),
    )
    .await;
    world.screenshot(&client, "inline-model-options-row").await;
    client.refresh().await.unwrap();

    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[data-testid=settings-nav-code-editor]"),
        "restore code editor settings",
    )
    .await;

    let restored_model_script = r#"
        const picker = document.querySelector('[aria-label="Inline discussion model"]');

        const effort = document.querySelector('[aria-label="Inline discussion reasoning effort"]');
        const speed = document.querySelector('[aria-label="Inline discussion speed tier"]');
        const value = (el) => el?.getAttribute('data-value') ?? el?.value;
        return value(picker) === 'claude-fable-5-2' && value(effort) === 'high' && value(speed) === 'fast';
    "#;

    gui_acceptance::wait_for_js(
        &client,
        "dedicated inline model restored after reload",
        restored_model_script,
        vec![],
        Duration::from_secs(10),
    )
    .await;
}

#[then("inline requests use the dedicated model without routine labels")]
async fn dedicated_requests(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let disclosure_script = r#"
        const thread = document.querySelector('[data-testid=selection-mini-thread]');

        return thread && !/Next reply:|Reply:|Anthropic|Opus/.test(thread.textContent);
    "#;

    let disclosure = client.execute(disclosure_script, vec![]).await.unwrap();

    assert_eq!(disclosure, json!(true));

    let launches = harness_capture("invocations.jsonl");

    // Both turns ran in the one dedicated discussion runtime.
    assert_eq!(launches.len(), 1, "dedicated launches: {launches:?}");

    for launch in launches {
        let args = launch.as_array().unwrap();
        let uses_dedicated_model = args
            .windows(2)
            .any(|pair| pair[0] == "--model" && pair[1] == "claude-fable-5-2");

        assert!(uses_dedicated_model, "dedicated launch: {args:?}");
        let uses_effort = args
            .windows(2)
            .any(|pair| pair[0] == "--effort" && pair[1] == "high");
        let settings: Vec<Value> = args
            .iter()
            .filter_map(|arg| {
                arg.as_str()
                    .and_then(|text| serde_json::from_str(text).ok())
            })
            .collect();
        let uses_fast = settings.iter().any(|setting| setting["fastMode"] == true);
        let uses_custom_style = settings
            .iter()
            .any(|setting| setting.get("outputStyle").is_some());

        assert!(
            uses_effort && uses_fast && !uses_custom_style,
            "dedicated options missing: {args:?}"
        );
    }
}

#[then("the main conversation still uses its original model")]
async fn main_model_unchanged(_world: &mut GuiWorld) {
    gui_acceptance::wait_until(
        "main draft reaches the original runtime",
        Duration::from_secs(10),
        || async {
            let turns = captured_turns();
            let main_draft_delivered = turns
                .iter()
                .any(|turn| turn.contains(MAIN_DRAFT) && !turn.starts_with("Context: {"));

            Ok(main_draft_delivered)
        },
    )
    .await
    .unwrap();

    let launches = harness_capture("invocations.jsonl");

    // The original main runtime is already running when fixture capture resets.
    // Sending its next turn must not create a new runtime with the inline model.
    assert_eq!(launches.len(), 1, "main runtime was replaced: {launches:?}");
}

/// Claude stream-json records for one discussion turn: a Read of the selected
/// file, its result, and the answer. Synthetic; the session id is rewritten.
const READ_TOOL_TURN: &str = concat!(
    r#"{"type":"assistant","session_id":"fixture","message":{"id":"msg_read","role":"assistant","model":"claude-sonnet-4","usage":{"input_tokens":12,"output_tokens":3},"content":[{"type":"tool_use","id":"toolu_read_selection","name":"Read","input":{"file_path":"selection.ts"}}]}}"#,
    "\n",
    r#"{"type":"user","session_id":"fixture","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_read_selection","content":"const first = 1;\nconst selected = 42;\nconst third = 3;\n"}]}}"#,
    "\n",
    r#"{"type":"assistant","session_id":"fixture","message":{"id":"msg_answer","role":"assistant","model":"claude-sonnet-4","usage":{"input_tokens":30,"output_tokens":9},"content":[{"type":"text","text":"The file declares three constants; the selected line sets selected to 42."}]}}"#,
    "\n",
    r#"{"type":"result","subtype":"success","session_id":"fixture","duration_ms":25,"total_cost_usd":0.0,"is_error":false,"result":"done","num_turns":1}"#,
    "\n",
);

#[given("the inline discussion agent reads the selected file with the Read tool")]
async fn read_tool_fixture(_world: &mut GuiWorld) {
    std::fs::write(gui_acceptance::MOCK_CHAT_TURN_FIXTURE_FILE, READ_TOOL_TURN).unwrap();
}

#[when("I ask the discussion to explain the selected file")]
async fn ask_to_explain(world: &mut GuiWorld) {
    open_comment_dialog(world).await;

    let wd = world.wd();
    let client = wd.lock().await;
    let input = client
        .find(Locator::Css("[data-testid=diff-comment-draft-input]"))
        .await
        .unwrap();

    input
        .send_keys("Please explain what this file does")
        .await
        .unwrap();
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Discuss inline']"),
        "ask inline question",
    )
    .await;

    let answered = r#"
        const thread = document.querySelector("[data-testid=selection-mini-thread]");
        const status = thread?.querySelector('[data-testid="selection-mini-announcement"]');

        return !!thread &&
          thread.textContent.includes("The file declares three constants") &&
          status?.textContent === "Reply complete.";
    "#;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);

    loop {
        if client.execute(answered, vec![]).await.unwrap() == json!(true) {
            break;
        }
        if std::time::Instant::now() > deadline {
            let thread = client
                .execute(
                    "return document.querySelector('[data-testid=selection-mini-thread]')?.innerText;",
                    vec![],
                )
                .await;

            panic!(
                "inline discussion did not answer after reading the file; thread: {thread:?}; turns: {:?}; launches: {:?}",
                captured_turns(),
                discussion_launches(),
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[then("the Read tool call renders in the inline thread like the main chat")]
async fn read_tool_rendered(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let rendered = r#"
        const thread = document.querySelector("[data-testid=selection-mini-thread]");
        const messages = thread.querySelector(".selection-mini-messages");
        const transcript = messages.querySelector(".evlog.evlog--bare .thread");
        const tools = messages.querySelectorAll(".tool-activity-group, .evtool");
        const agents = [...messages.querySelectorAll(".evrow--agent")];
        const prose = agents.map(row => row.textContent).join("\n");

        return {
          sharedRenderer: !!transcript,
          toolRows: tools.length,
          answer: prose.includes("The file declares three constants"),
          rawToolMarkup: /tool_use|<invoke|toolu_read_selection|"file_path"/.test(prose),
          askedForPaste: /paste/i.test(prose),
        };
    "#;
    let result = client.execute(rendered, vec![]).await.unwrap();

    assert_eq!(
        result,
        json!({
            "sharedRenderer": true,
            "toolRows": 1,
            "answer": true,
            "rawToolMarkup": false,
            "askedForPaste": false,
        }),
        "inline thread rendering: {result}"
    );
    world.screenshot(&client, "inline-read-tool").await;
}

#[then("the discussion launch has the main chat's tools and permissions")]
async fn discussion_launch_matches_main(_world: &mut GuiWorld) {
    let launches = discussion_launches();

    assert_eq!(launches.len(), 1, "discussion launches: {launches:#?}");

    let discussion = &launches[0];
    let main = main_chat_launch();

    for flag in [
        "--permission-mode",
        "--setting-sources",
        "--tools",
        "--plugin-dir",
    ] {
        assert_eq!(
            flag_values(discussion, flag),
            flag_values(&main, flag),
            "{flag}: discussion {discussion:?}, main {main:?}"
        );
    }
    for flag in ["--mcp-config", "--permission-prompt-tool", "--safe-mode"] {
        assert_eq!(
            discussion.iter().any(|arg| arg == flag),
            main.iter().any(|arg| arg == flag),
            "{flag}: discussion {discussion:?}, main {main:?}"
        );
    }

    let instructions = flag_values(discussion, "--append-system-prompt");
    let main_instructions = flag_values(&main, "--append-system-prompt");

    assert!(
        instructions.iter().any(|text| {
            text.contains("# Selection discussion")
                && main_instructions.iter().all(|main| text.starts_with(main))
        }),
        "discussion instructions: {instructions:?}, main: {main_instructions:?}"
    );
}

#[then("inline discussions follow the main chat model")]
async fn follows_main_model(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    let mode = client
        .execute(
            r#"const stored = window.localStorage.getItem("vertebrae-ui-storage");
            return JSON.parse(stored ?? "null")?.state?.inlineDiscussionPreference?.mode ?? "follow";"#,
            vec![],
        )
        .await
        .unwrap();

    assert_eq!(
        mode,
        json!("follow"),
        "an earlier scenario's inline model preference leaked"
    );
}

/// Control only the session transport so waiting, text takeover and failure have
/// explicit milestones. Selection, composers, Markdown, theme CSS and geometry
/// use the real renderer. No production fixture hook is needed.
#[then("inline discussion rows and pending feedback render correctly across themes and widths")]
async fn themed_layout(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    let setup_timeout = Duration::from_secs(5);
    let request_timeout = Duration::from_secs(10);

    client.set_window_rect(0, 0, 1280, 1024).await.unwrap();

    gui_acceptance::expand_chat_workspace(&client).await;

    let geometry_settled = r#"
        const panel = document.querySelector('.hc-panel');
        const bounds = panel.getBoundingClientRect();
        const animations = panel.getAnimations({ subtree: true });
        const moving = animations.some(animation => {
          const timing = animation.effect?.getComputedTiming();
          const finite = Number.isFinite(timing?.endTime);

          return animation.playState === 'running' && finite;
        });

        return bounds.width > 1000 && !moving;
    "#;

    gui_acceptance::wait_for_js(
        &client,
        "expanded panel geometry settled",
        geometry_settled,
        vec![],
        setup_timeout,
    )
    .await;

    // Widening reflows the Changes controls; clicking before it settles can
    // land on whatever moved under the old position (a diff's fold toggle).
    let hide_files_button = Locator::Css("[aria-label='Hide files']");

    if let Ok(button) = client.find(hide_files_button).await {
        gui_acceptance::wait_actionable(&button).await;
        button.click().await.unwrap();
    }

    drop(client);

    gesture(world, false, false).await;
    open_comment_dialog(world).await;

    let client = wd.lock().await;
    let install = r#"
        const done = arguments[arguments.length - 1];
        const bindingsImport = import('/src/bindings.ts');
        const storeImport = import('/src/stores/preferencesStore.ts');

        Promise.all([bindingsImport, storeImport]).then(([{ commands }, { usePreferencesStore }]) => {
          const { theme: previousTheme, setTheme } = usePreferencesStore.getState();
          const state = {
            commands,
            previousTheme,
            setTheme,
            create: commands.createLocalChatSession,
            send: commands.sendLocalChatMessage,
            interrupt: commands.interruptLocalChatTurn,
            close: commands.closeLocalChatSession,
            original: window.__TAURI_INTERNALS__.invoke,
            turns: [],
          };

          window.__inlineTransport = state;

          commands.createLocalChatSession = input => {
            if (!input.discussion) return state.create(input);

            return new Promise((resolve, reject) => {
              state.turns.push({ input, resolve, reject });
            });
          };

          const inline = id => state.turns.some(turn => turn.input.backend_session_id === id);

          // Follow-ups are turns sent into the live inline session.
          commands.sendLocalChatMessage = (id, content, settings) => {
            if (!inline(id)) return state.send(id, content, settings);

            return new Promise((resolve, reject) => {
              state.turns.push({ input: { backend_session_id: id, content }, resolve, reject });
            });
          };

          commands.interruptLocalChatTurn = id =>
            inline(id) ? Promise.resolve({ status: 'ok', data: null }) : state.interrupt(id);

          commands.closeLocalChatSession = id => {
            if (inline(id)) {
              return Promise.resolve({ status: 'ok', data: null });
            }

            return state.close(id);
          };

          const style = document.createElement('style');

          style.id = 'inline-freeze-animations';
          style.textContent = `
            .selection-mini-thread *,
            .selection-mini-thread *::before {
              animation: none !important;
              transition: none !important;
            }
          `;
          document.head.append(style);
          done(true);
        }).catch(error => {
          const message = String(error);

          done(message);
        });
    "#;
    let installed = client.execute_async(install, vec![]).await.unwrap();

    assert_eq!(installed, json!(true));

    let questions = [
        "Initial question\nwith multiple lines",
        "Follow-up\nwithaverylongunbrokentokenthatmustwrapwithoutanyhorizontaloverflowinthecardatnarrowwidths123456789012345678901234567890",
    ];

    for (index, question) in questions.into_iter().enumerate() {
        let selector = if index == 0 {
            "[data-testid=diff-comment-draft-input]"
        } else {
            "[aria-label='Ask about selected code']"
        };
        let input_locator = Locator::Css(selector);
        let input = client.find(input_locator).await.unwrap();

        type_inline_question(&client, &input, question).await;

        let button = if index == 0 { "Discuss inline" } else { "Ask" };
        let xpath = format!("//button[normalize-space(.)='{button}']");
        let button_locator = Locator::XPath(&xpath);

        gui_acceptance::click_when_ready(&client, button_locator, "controlled inline ask").await;

        let waiting = r#"
            const thread = document.querySelector('[data-testid=selection-mini-thread]');
            const questions = thread?.querySelectorAll('.evrow--user .ev-text');
            const question = questions?.[arguments[0] - 1];
            const indicator = thread?.querySelector('[data-testid=thinking-indicator]');
            const turnCount = window.__inlineTransport.turns.length;
            const words = text => text.replace(/\s+/g, ' ').trim();

            return turnCount === arguments[0] && !!question &&
              words(question.textContent) === words(arguments[1]) && !!indicator;
        "#;
        let expected_question = vec![json!(index + 1), json!(question)];

        gui_acceptance::wait_for_js(
            &client,
            "visible pending turn",
            waiting,
            expected_question,
            request_timeout,
        )
        .await;

        let mut colors = Vec::new();

        for theme in ["dark", "light"] {
            for width in [440, 280] {
                let metrics = inline_layout_metrics(&client, theme, width, true).await;

                assert_eq!(metrics["pass"], json!(true), "{theme}/{width}: {metrics}");
                println!("Inline pending layout turn {index}, {theme}/{width}: {metrics}");

                if index == 1 {
                    assert!(
                        metrics["historyHeight"].as_u64().unwrap() > 420,
                        "follow-up must grow beyond the former height cap: {metrics}"
                    );
                }

                let background = metrics["background"].clone();
                let screenshot = format!("inline-{index}-{theme}-{width}-pending");

                colors.push(background);
                world.screenshot(&client, &screenshot).await;
            }
        }

        assert_ne!(
            colors[0], colors[2],
            "theme must change the computed transcript color"
        );

        let respond = r#"
            const done = arguments[arguments.length - 1];
            const turn = window.__inlineTransport.turns.at(-1);
            const history = '- Preserved history\n'.repeat(16);
            const text = '**Markdown answer**\n\n' + history;
            const backend_session_id = turn.input.backend_session_id;
            const turn_id = `inline-turn-${window.__inlineTransport.turns.length}`;
            const emit = (event, payload) =>
              import("/src/localServerClient.ts").then(({ emitLocalServerEvent }) => {
                emitLocalServerEvent(event, payload);
              });
            const payload = {
              backend_session_id,
              harness: 'claude',
              text,
              turn_id,
              // A completed item renders as Markdown, as in the main chat;
              // the turn stays in flight until it is cancelled below.
              is_partial: false,
              is_root: true,
              parent_tool_use_id: null,
            };

            window.__inlineTransport.turnId = turn_id;
            turn.resolve({ status: 'ok', data: null });

            emit('chat:turn_started', {
              backend_session_id,
              harness: 'claude',
              turn_id,
              is_root: true,
            })
              .then(() => emit('chat:text', payload))
              .then(() => done(true))
              .catch(error => {
                const message = String(error);

                done(message);
              });
        "#;
        let responded = client.execute_async(respond, vec![]).await.unwrap();

        assert_eq!(responded, json!(true));

        let text_takeover = r#"
            const thread = document.querySelector('[data-testid=selection-mini-thread]');
            const replies = thread.querySelectorAll('.evrow--agent strong');

            return replies.length === arguments[0];
        "#;
        let expected_replies = vec![json!(index + 1)];

        gui_acceptance::wait_for_js(
            &client,
            "Markdown reply renders in the thread",
            text_takeover,
            expected_replies,
            setup_timeout,
        )
        .await;

        // Cancelling a streamed turn permits the next controlled follow-up.
        let cancel_button = Locator::XPath("//button[normalize-space(.)='Cancel response']");

        gui_acceptance::click_when_ready(&client, cancel_button, "finish controlled turn").await;

        // The provider reports the interrupted turn, which settles it.
        let interrupted = r#"
            const done = arguments[arguments.length - 1];
            const state = window.__inlineTransport;
            const turn = state.turns.at(-1);
            const payload = {
              backend_session_id: turn.input.backend_session_id,
              harness: 'claude',
              turn_id: state.turnId,
              is_root: true,
              duration_ms: 1,
              cost_usd: 0,
              num_turns: 1,
              result: '',
              is_error: false,
              context_tokens: 0,
              context_window: 0,
              completion_status: 'interrupted',
            };
            import("/src/localServerClient.ts")
              .then(({ emitLocalServerEvent }) => {
                emitLocalServerEvent('chat:session_end', payload);
              })
              .then(() => done(true))
              .catch(error => done(String(error)));
        "#;
        let ended = client.execute_async(interrupted, vec![]).await.unwrap();

        assert_eq!(ended, json!(true));
        gui_acceptance::wait_for_js(
            &client,
            "interrupted turn settles",
            "return !document.querySelector('[data-testid=selection-mini-thread] [data-testid=thinking-indicator]');",
            vec![],
            setup_timeout,
        )
        .await;
    }

    // Measure completed history as well, including assistant alignment/Markdown.
    for theme in ["dark", "light"] {
        for width in [440, 280] {
            let metrics = inline_layout_metrics(&client, theme, width, false).await;

            assert_eq!(metrics["pass"], json!(true), "{theme}/{width}: {metrics}");
            println!("Inline history layout {theme}/{width}: {metrics}");

            let screenshot = format!("inline-{theme}-{width}-history");

            world.screenshot(&client, &screenshot).await;
        }
    }

    let input_locator = Locator::Css("[aria-label='Ask about selected code']");
    let input = client.find(input_locator).await.unwrap();

    type_inline_question(&client, &input, "Show an\nactionable error").await;

    let ask_button = Locator::XPath("//button[normalize-space(.)='Ask']");

    gui_acceptance::click_when_ready(&client, ask_button, "error fixture ask").await;
    gui_acceptance::wait_for_js(
        &client,
        "error turn setup",
        "return window.__inlineTransport.turns.length === 3;",
        vec![],
        setup_timeout,
    )
    .await;

    let reject_turn = r#"
        const turn = window.__inlineTransport.turns.at(-1);

        turn.reject('session unavailable');

        return true;
    "#;

    client.execute(reject_turn, vec![]).await.unwrap();

    let failure_visible = r#"
        const thread = document.querySelector('[data-testid=selection-mini-thread]');
        const alert = thread.querySelector('[role=alert]');
        const indicator = thread.querySelector('[data-testid=thinking-indicator]');

        return !!alert && !indicator;
    "#;

    gui_acceptance::wait_for_js(
        &client,
        "failure clears indicator",
        failure_visible,
        vec![],
        setup_timeout,
    )
    .await;

    for theme in ["dark", "light"] {
        let metrics = inline_layout_metrics(&client, theme, 280, false).await;

        assert_eq!(metrics["pass"], json!(true), "error {theme}: {metrics}");

        let screenshot = format!("inline-{theme}-error");

        world.screenshot(&client, &screenshot).await;
    }

    let cleanup = r#"
        const state = window.__inlineTransport;
        const frozenAnimations = document.querySelector('#inline-freeze-animations');

        state.commands.createLocalChatSession = state.create;
        state.commands.sendLocalChatMessage = state.send;
        state.commands.interruptLocalChatTurn = state.interrupt;
        state.commands.closeLocalChatSession = state.close;
        state.setTheme(state.previousTheme);

        delete window.__inlineTransport;
        frozenAnimations.remove();

        return true;
    "#;

    client.execute(cleanup, vec![]).await.unwrap();
}

async fn inline_layout_metrics(
    client: &fantoccini::Client,
    theme: &str,
    width: u32,
    pending: bool,
) -> Value {
    let measurement_script = include_str!("selection_discussion_layout.js");
    let frame_script = r#"
        const done = arguments[arguments.length - 1];
        const [theme, width, pending] = arguments;

        function afterTwoFrames(callback) {
          function afterFirstFrame() {
            requestAnimationFrame(callback);
          }

          requestAnimationFrame(afterFirstFrame);
        }

        function measureAfterThemePaint() {
          function readMetrics() {
            __MEASURE_LAYOUT__
          }

          const result = readMetrics(theme, width, pending);

          function finishAfterLayoutPaint() {
            done(result);
          }

          afterTwoFrames(finishAfterLayoutPaint);
        }

        window.__inlineTransport.setTheme(theme);
        afterTwoFrames(measureAfterThemePaint);
    "#;
    let script = frame_script.replace("__MEASURE_LAYOUT__", measurement_script);
    let arguments = vec![json!(theme), json!(width), json!(pending)];

    client.execute_async(&script, arguments).await.unwrap()
}

async fn type_inline_question(
    client: &fantoccini::Client,
    input: &fantoccini::elements::Element,
    text: &str,
) {
    let lines = text.split('\n');

    for (index, line) in lines.enumerate() {
        if index > 0 {
            let input_source = "inline-newline".to_owned();
            let keys = KeyActions::new(input_source)
                .then(KeyAction::Down { value: '\u{e008}' })
                .then(KeyAction::Down { value: '\u{e007}' })
                .then(KeyAction::Up { value: '\u{e007}' })
                .then(KeyAction::Up { value: '\u{e008}' });

            client.perform_actions(keys).await.unwrap();
            client.release_actions().await.unwrap();
        }

        input.send_keys(line).await.unwrap();
    }
}

#[then("the discussion follows shifted lines and shows the original snippet when edited")]
async fn moved_and_outdated_discussion(world: &mut GuiWorld) {
    let file = world.temp_dir.as_deref().unwrap().join("selection.ts");
    let original = std::fs::read_to_string(&file).unwrap();
    let client = world.webdriver.as_ref().unwrap().lock().await;

    std::fs::write(&file, format!("// shift the discussion\n{original}")).unwrap();
    gui_acceptance::wait_for_js(
        &client,
        "discussion moves to line three",
        r#"
        const thread = document.querySelector('[data-testid="selection-mini-thread"]');
        return thread?.closest('.diff-comment-thread') &&
          !!thread.querySelector('button[aria-label^="Highlight selected code: selection.ts:3 "]') &&
          !thread.textContent.includes('Outdated context');
        "#,
        vec![],
        Duration::from_secs(10),
    )
    .await;

    std::fs::write(&file, original.replace("42", "43")).unwrap();
    // Changes re-maps the thread against the edit; outdated, it leaves
    // Changes for the Discussions section.
    gui_acceptance::wait_for_js(
        &client,
        "outdated discussion leaves Changes",
        r#"return !document.querySelector('[data-testid="selection-mini-thread"]');"#,
        vec![],
        Duration::from_secs(10),
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//*[@role='tab' and starts-with(normalize-space(.), 'Discussions')]"),
        "show Discussions",
    )
    .await;
    gui_acceptance::wait_for_js(
        &client,
        "outdated discussion displays the original snippet",
        r#"
        const thread = document.querySelector('[data-testid="selection-mini-thread"]');
        return thread?.textContent.includes('Outdated context') &&
          !thread.closest('.diff-comment-thread') &&
          [...thread.querySelectorAll('pre')].some(pre => pre.textContent === 'const selected = 42;');
        "#,
        vec![],
        Duration::from_secs(10),
    )
    .await;
}

#[then("Changes and tool patches offer inline Ask only after the first commit")]
async fn first_commit_enables_inline_ask(world: &mut GuiWorld) {
    const CHANGES: &str = "[data-chat-area='changes']";
    const TOOL: &str = "[data-testid='tool-change-block']";
    const TOGGLE: &str = "[data-testid=local-chat-view-changes]";
    let wd = world.wd();
    {
        let client = wd.lock().await;
        client.set_window_rect(0, 0, 1280, 1024).await.unwrap();
        gui_acceptance::wait_for_js(
            &client,
            "unborn Changes reports no baseline",
            r#"const changes = document.querySelector(arguments[0]);
            return !!changes?.querySelector('[role="alert"]') &&
                !changes.querySelector('[aria-label="All file diffs"]');"#,
            vec![json!(CHANGES)],
            Duration::from_secs(15),
        )
        .await;
        // A narrow chat shows Changes in place of the transcript; close it
        // to reach the tool patch.
        gui_acceptance::click_pane_action(&client, TOGGLE, "close Changes").await;
        expand_tool_patch(&client).await;
    }
    gesture_on(world, TOOL, false, false).await;
    open_comment_dialog_on(world, TOOL).await;
    {
        let client = wd.lock().await;
        assert!(
            client
                .find_all(Locator::XPath(
                    "//button[normalize-space(.)='Discuss inline']"
                ))
                .await
                .unwrap()
                .is_empty()
        );
        gui_acceptance::click_when_ready(
            &client,
            Locator::XPath("//div[@role='dialog']//button[normalize-space(.)='Cancel']"),
            "close tool draft",
        )
        .await;
    }

    let path = world.temp_dir.as_deref().unwrap();
    for args in [
        vec!["add", "selection.ts"],
        vec!["commit", "-m", "first commit"],
    ] {
        assert!(
            tokio::process::Command::new("git")
                .args(args)
                .current_dir(path)
                .status()
                .await
                .unwrap()
                .success()
        );
    }
    std::fs::write(
        path.join("selection.ts"),
        "const first = 1;\nconst selected = 42;\nconst third = 3;\n",
    )
    .unwrap();
    for surface in [CHANGES, TOOL] {
        {
            let client = wd.lock().await;
            gui_acceptance::click_pane_action(&client, TOGGLE, "toggle Changes").await;
            if surface == CHANGES {
                wait_for_changes_diff(&client, "first-commit Changes diff").await;
            } else {
                expand_tool_patch(&client).await;
            }
        }
        gesture_on(world, surface, false, false).await;
        open_comment_dialog_on(world, surface).await;
        let client = wd.lock().await;
        gui_acceptance::wait_for_js(&client, "inline Ask is available",
            r#"const dialog = document.querySelector('[role=dialog][aria-label="Comment on selected code"]');
            return [...(dialog?.querySelectorAll('button') ?? [])]
                .some(button => button.textContent.trim() === 'Discuss inline');"#,
            vec![], Duration::from_secs(10)).await;
        gui_acceptance::click_when_ready(
            &client,
            Locator::XPath("//div[@role='dialog']//button[normalize-space(.)='Cancel']"),
            "close selection draft",
        )
        .await;
    }
}

/// Expand the recorded tool activity (once) and wait for its patch's line.
async fn expand_tool_patch(client: &fantoccini::Client) {
    if client
        .find(Locator::Css(
            ".tool-activity-summary[aria-expanded='false']",
        ))
        .await
        .is_ok()
    {
        gui_acceptance::click_when_ready(
            client,
            Locator::Css(".tool-activity-summary[aria-expanded='false']"),
            "expand recorded tool activity",
        )
        .await;
    }
    let ready = format!(
        r#"{DEEP}
        const tool = document.querySelector("[data-testid='tool-change-block']");
        return !!tool && !!deep(tool, '[data-column-number="2"][data-line-type="change-addition"]');
    "#
    );
    gui_acceptance::wait_for_js(
        client,
        "recorded tool patch",
        &ready,
        vec![],
        Duration::from_secs(15),
    )
    .await;
}

#[when("I save a tool-patch anchor without starting a discussion")]
async fn capture_sessionless_tool_thread(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    let path = world.temp_dir.as_deref().unwrap();
    let project = world.project_id.as_deref().unwrap();
    let sessions = review_ipc(&client, "load_local_chat_session_index", json!({})).await;
    let parent_session = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|session| {
            session["projectPath"] == json!(path) && session["providerResumeId"].is_string()
        })
        .expect("persisted parent chat");
    let parent = parent_session["id"].as_str().unwrap();
    let resume = parent_session["providerResumeId"].as_str().unwrap();

    // The mock emits a stream but does not write Claude's replay transcript.
    let project_dir: String = path
        .to_string_lossy()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    let replay_dir = fixture_home().join(".claude/projects").join(project_dir);
    std::fs::create_dir_all(&replay_dir).unwrap();
    let init = json!({"type": "system", "subtype": "init", "session_id": resume, "model": "claude-sonnet-4"});
    std::fs::write(
        replay_dir.join(format!("{resume}.jsonl")),
        format!(
            "{init}\n{}",
            READ_TOOL_TURN.replace("\"fixture\"", &json!(resume).to_string())
        ),
    )
    .unwrap();
    let annotations = review_ipc(
        &client,
        "load_local_chat_annotations",
        json!({"sessionId": parent}),
    )
    .await;
    let tool = annotations
        .as_array()
        .unwrap()
        .iter()
        .find(|annotation| annotation["kind"] == "worktree_delta")
        .expect("saved tool patch");
    let id = uuid::Uuid::new_v4();
    review_ipc(
        &client,
        "capture_review_anchor",
        json!({"request": {
            "worktree": path, "threadId": id,
            "location": {"path": "selection.ts", "side": "RIGHT",
                "source": {"kind": "tool_call", "chatId": parent, "toolUseId": tool["tool_id"]}},
            "range": {"startLine": 2, "line": 2}, "subject": {"kind": "selection", "selectedText": "const selected = 42;"},
            "parent": {"chatId": parent, "projectPath": path}
        }}),
    )
    .await;
    let rows = review_ipc(
        &client,
        "list_review_threads",
        json!({"projectId": project}),
    )
    .await;
    assert_eq!(rows[0]["threadId"], json!(id));
    assert_eq!(rows[0]["payload"]["toolUseId"], tool["tool_id"]);
    let sessions = review_ipc(&client, "load_local_chat_session_index", json!({})).await;
    assert!(
        !sessions
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["discussionBinding"]["reviewThreadId"] == json!(id))
    );
}

#[then("I can start the restored discussion on the recorded tool patch")]
async fn ask_restored_tool_thread(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    gui_acceptance::open_tasks_from_landing(&client, world.project_slug.as_deref()).await;
    if client
        .find(Locator::Css("[data-testid='local-chat-mini-panel']"))
        .await
        .is_err()
    {
        gui_acceptance::click_when_ready(
            &client,
            Locator::Css("[data-testid='local-chat-launcher']"),
            "open main chat",
        )
        .await;
    }
    if client
        .find(Locator::Css("[data-testid='local-chat-history-drawer']"))
        .await
        .is_err()
    {
        gui_acceptance::click_pane_action(
            &client,
            gui_acceptance::CHAT_HISTORY_ACTION,
            "open conversation history",
        )
        .await;
    }
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[data-testid='local-chat-history-drawer'] .hc-mini-history-open"),
        "open the saved parent",
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css(".tool-activity-summary[aria-expanded='false']"),
        "expand saved tool activity",
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css(
            "[data-testid='tool-change-block'] [aria-label='Reopen selection discussion']",
        ),
        "open the restored tool-patch discussion",
    )
    .await;
    client
        .find(Locator::Css("[aria-label='Ask about selected code']"))
        .await
        .unwrap()
        .send_keys("Explain the restored tool selection")
        .await
        .unwrap();
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//button[normalize-space(.)='Ask']"),
        "send the first question",
    )
    .await;
    gui_acceptance::wait_until(
        "the first question reached the provider",
        Duration::from_secs(20),
        || async {
            Ok(discussion_prompts().last().is_some_and(|prompt| {
                prompt.contains("const selected = 42;")
                    && prompt.contains("Question: Explain the restored tool selection")
            }))
        },
    )
    .await
    .unwrap();
}

fn extend_fixture_file(world: &GuiWorld) {
    let path = world.temp_dir.as_ref().unwrap().join("selection.ts");
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    for line in 4..=80 {
        writeln!(file, "// Fixture line {line}").unwrap();
    }
}

async fn verify_file_cursor_scroll(
    client: &fantoccini::Client,
    viewport_selector: &str,
    start: u32,
) {
    let visible_line = format!(
        r#"{DEEP}
        const viewport = document.querySelector(arguments[0]);
        const row = viewport && deep(viewport, `[data-line="${{arguments[1]}}"][data-selected-line]`);
        if (!row) return false;
        const bounds = row.getBoundingClientRect();
        const area = viewport.getBoundingClientRect();
        const cursor = viewport.closest('[data-diff-cursor-host="file"]');
        const tint = cursor && getComputedStyle(cursor, '::after');
        return document.activeElement === cursor &&
            getComputedStyle(cursor).boxShadow === 'none' &&
            tint?.position === 'absolute' && tint.backgroundColor !== 'rgba(0, 0, 0, 0)' &&
            bounds.top >= area.top - 1 &&
            bounds.bottom <= Math.min(area.bottom, window.innerHeight) + 1;"#
    );
    let down = if start == 1 { 45 } else { 45 - start };
    for (key, count, line) in [('\u{e015}', down, 45), ('\u{e013}', 45 - start, start)] {
        let mut navigation = KeyActions::new("file-scroll-cursor".into());
        for _ in 0..count {
            navigation = navigation
                .then(KeyAction::Down { value: key })
                .then(KeyAction::Up { value: key });
        }
        client.perform_actions(navigation).await.unwrap();
        gui_acceptance::wait_for_js(
            client,
            "keyboard cursor is visible inside the file viewport",
            &visible_line,
            vec![json!(viewport_selector), json!(line)],
            Duration::from_secs(5),
        )
        .await;
    }
}

#[when("I discuss unchanged lines in the full file")]
async fn discuss_full_file(world: &mut GuiWorld) {
    extend_fixture_file(world);
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Open selection.ts']"),
        "open selection.ts",
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath(
            "//section[@aria-label='Document selection.ts']//button[normalize-space(.)='File']",
        ),
        "show the full file",
    )
    .await;
    let cursor_focused =
        r#"return document.activeElement?.getAttribute('aria-label')?.startsWith('File lines.');"#;
    gui_acceptance::wait_for_js(
        &client,
        "File view puts focus on the line cursor",
        cursor_focused,
        vec![],
        Duration::from_secs(5),
    )
    .await;
    for tab in [
        Locator::XPath(
            "//nav[@aria-label='Open documents']//button[normalize-space(.)='All changes']",
        ),
        Locator::Css("nav[aria-label='Open documents'] button[title='selection.ts']"),
    ] {
        let button = client.find(tab).await.unwrap();
        button.send_keys("\u{e007}").await.unwrap();
    }
    gui_acceptance::wait_for_js(
        &client,
        "opening the tab immediately restores line-navigation focus",
        cursor_focused,
        vec![],
        Duration::from_secs(5),
    )
    .await;
    verify_file_cursor_scroll(
        &client,
        "[aria-label='Document selection.ts'] .document-file-scroll",
        1,
    )
    .await;
    world.screenshot(&client, "full-file-keyboard-focus").await;
    let discuss = KeyActions::new("file-line-cursor".into())
        .then(KeyAction::Down { value: 'c' })
        .then(KeyAction::Up { value: 'c' });
    client.perform_actions(discuss).await.unwrap();
    submit_full_file_question(&client, "Why the first line?").await;
    gui_acceptance::wait_until(
        "saved first line reached the provider",
        Duration::from_secs(20),
        || async {
            Ok(discussion_prompts().iter().any(|prompt| {
                prompt.contains("\"startLine\":1,\"endLine\":1,\"code\":\"const first = 1;\"")
                    && prompt.contains("Question: Why the first line?")
            }))
        },
    )
    .await
    .unwrap();
}

#[then("the full-file discussion reopens at its saved range")]
async fn reopen_full_file(world: &mut GuiWorld) {
    reopen(world).await;
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "reopened inline thread is under the first full-file line",
        r#"const thread = document.querySelector('[aria-label="Document selection.ts"] [data-testid="selection-mini-thread"]');
           return thread?.textContent.includes("selection.ts:1") &&
                  thread.textContent.includes("Why the first line?");"#,
        vec![],
        Duration::from_secs(10),
    )
    .await;
    world.screenshot(&client, "full-file-live-reopened").await;
}

#[then("I can still type and save edits in the full file")]
async fn edit_full_file(world: &mut GuiWorld) {
    let client = world.webdriver.as_ref().unwrap().lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Close discussion']"),
        "close discussion before editing",
    )
    .await;
    let focus = format!(
        r#"{DEEP}
        const view = document.querySelector('[aria-label="Document selection.ts"]');
        const editor = deep(view, '[contenteditable=true]');
        editor.focus();
        return editor.matches(':focus');"#
    );
    assert_eq!(client.execute(&focus, vec![]).await.unwrap(), json!(true));

    // Send separate input events so React can render between edits. A render
    // that drops the native editor focus loses the later keystrokes.
    for key in ['x', 'y', 'z'] {
        let typing = KeyActions::new("full-file-typing".into())
            .then(KeyAction::Down { value: key })
            .then(KeyAction::Up { value: key });
        client.perform_actions(typing).await.unwrap();
    }
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath(
            "//section[@aria-label='Document selection.ts']//button[normalize-space(.)='Save']",
        ),
        "save edited full file",
    )
    .await;
    let path = world.temp_dir.as_ref().unwrap().join("selection.ts");
    gui_acceptance::wait_until(
        "all three typed characters are saved",
        Duration::from_secs(5),
        || async { Ok(std::fs::read_to_string(&path).is_ok_and(|text| text.contains("xyz"))) },
    )
    .await
    .unwrap();
}

async fn submit_full_file_question(client: &fantoccini::Client, question: &str) {
    let input = client
        .wait()
        .for_element(Locator::Css("[aria-label='New selection discussion']"))
        .await
        .unwrap();
    input.send_keys(question).await.unwrap();
    gui_acceptance::click_when_ready(
        client,
        Locator::XPath("//button[normalize-space(.)='Discuss inline']"),
        "send full-file question",
    )
    .await;
}

// File references take their turn identity from a completed provider item.
fn mock_recorded_reply(item: &str, text: &str) {
    let assistant = json!({
        "type": "assistant", "session_id": "fixture",
        "message": {
            "id": item, "role": "assistant", "model": "claude-sonnet-4",
            "usage": {"input_tokens": 42, "output_tokens": 7},
            "content": [{"type": "text", "text": text}],
        }
    });
    let terminal = json!({
        "type": "result", "subtype": "success", "session_id": "fixture",
        "duration_ms": 25, "total_cost_usd": 0.0, "is_error": false,
        "result": "done", "num_turns": 1,
    });
    std::fs::write(
        gui_acceptance::MOCK_CHAT_TURN_FIXTURE_FILE,
        format!("{assistant}\n{terminal}\n"),
    )
    .unwrap();
}

#[given("two turns link to different recorded versions of the same file")]
async fn full_file_turns(world: &mut GuiWorld) {
    selection_fixture(world, false, "[First recorded source](selection.ts:2)").await;
    let path = world.temp_dir.as_ref().unwrap().join("selection.ts");
    std::fs::write(
        path,
        "const first = 1;\nconst later = 99;\nconst third = 3;\n",
    )
    .unwrap();
    extend_fixture_file(world);
    mock_recorded_reply(
        "msg_recorded_second",
        "[Second recorded source](selection.ts:2)",
    );
    main_send(world).await;
    let client = world.webdriver.as_ref().unwrap().lock().await;
    gui_acceptance::wait_for_js(
        &client,
        "both recorded file links are visible in chat",
        "return document.querySelectorAll('[data-testid=local-file-reference-link]').length === 2;",
        vec![],
        Duration::from_secs(20),
    )
    .await;
    std::fs::remove_file(gui_acceptance::MOCK_CHAT_TURN_FIXTURE_FILE).unwrap();
    std::fs::write(gui_acceptance::MOCK_CHAT_RESPONSE_FILE, "Fixture answer.").unwrap();
}

async fn open_recorded_file(client: &fantoccini::Client, label: &str, code: &str) {
    let xpath = format!("//*[@data-testid='local-file-reference-link' and contains(., '{label}')]");
    gui_acceptance::click_when_ready(client, Locator::XPath(&xpath), label).await;
    gui_acceptance::wait_for_js(
        client,
        label,
        &format!(
            r#"{DEEP}
           const file = document.querySelector('[aria-label="File selection.ts"]');
           const turn = [...document.querySelectorAll('[role="radio"]')]
             .find((radio) => radio.textContent.trim() === "At this turn");
           return !!file && turn?.getAttribute("aria-checked") === "true"
             && deep(file, '[data-line="2"]')?.textContent.includes(arguments[0]);"#
        ),
        vec![json!(code)],
        Duration::from_secs(20),
    )
    .await;
}

#[when("I discuss the first recorded version")]
async fn discuss_recorded_file(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    open_recorded_file(&client, "First recorded source", "const selected = 42;").await;
    let file = client
        .find(Locator::Css("[aria-label^='File lines.']"))
        .await
        .unwrap();
    file.send_keys("\u{e000}").await.unwrap();
    verify_file_cursor_scroll(
        &client,
        "[aria-label='File selection.ts'] .changes-code-view",
        2,
    )
    .await;
    file.send_keys("c").await.unwrap();
    submit_full_file_question(&client, "Why the recorded value?").await;
    gui_acceptance::wait_until(
        "the first snapshot's selected bytes reached the provider",
        Duration::from_secs(20),
        || async {
            Ok(discussion_prompts().iter().any(|prompt| {
                prompt.contains("\"startLine\":2,\"endLine\":2,\"code\":\"const selected = 42;\"")
                    && prompt.contains("Question: Why the recorded value?")
            }))
        },
    )
    .await
    .unwrap();
    world
        .screenshot(&client, "full-file-recorded-discussion")
        .await;
}

#[then("the recorded discussion reopens on its own turn after the live file is deleted")]
async fn recorded_file_isolation(world: &mut GuiWorld) {
    let wd = world.wd();
    let client = wd.lock().await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Close discussion']"),
        "close the recorded discussion",
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::XPath("//*[@role='radio' and normalize-space(.)='Latest file']"),
        "show Latest file",
    )
    .await;
    let snippet = format!(
        r#"{DEEP}
        const file = document.querySelector('[aria-label="File selection.ts"]');
        return !!file && deep(file, '[data-line="2"]')?.textContent.includes("const later = 99;")
          && !file.querySelector('[aria-label="Reopen selection discussion"]');"#
    );
    gui_acceptance::wait_for_js(
        &client,
        "latest file without the historical thread",
        &snippet,
        vec![],
        Duration::from_secs(10),
    )
    .await;
    let file = client
        .find(Locator::Css("[aria-label^='File lines.']"))
        .await
        .unwrap();
    file.send_keys("\u{e000}").await.unwrap();
    verify_file_cursor_scroll(
        &client,
        "[aria-label='File selection.ts'] .changes-code-view",
        2,
    )
    .await;
    file.send_keys("c").await.unwrap();
    submit_full_file_question(&client, "Why the latest value?").await;
    gui_acceptance::wait_until(
        "the Latest file discussion uses the saved working copy",
        Duration::from_secs(20),
        || async {
            Ok(discussion_prompts().iter().any(|prompt| {
                prompt.contains("\"startLine\":2,\"endLine\":2,\"code\":\"const later = 99;\"")
                    && prompt.contains("Question: Why the latest value?")
            }))
        },
    )
    .await
    .unwrap();
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Close discussion']"),
        "close the Latest file discussion",
    )
    .await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Reopen selection discussion']"),
        "reopen the Latest file discussion",
    )
    .await;
    gui_acceptance::wait_for_js(
        &client, "Latest file discussion restored at line 2",
        r#"const thread = document.querySelector('[aria-label="File selection.ts"] [data-testid="selection-mini-thread"]');
           return thread?.textContent.includes("selection.ts:2") &&
                  thread.textContent.includes("Why the latest value?");"#,
        vec![], Duration::from_secs(10),
    ).await;
    world.screenshot(&client, "full-file-latest-reopened").await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Close discussion']"),
        "leave the Latest file discussion",
    )
    .await;
    std::fs::remove_file(world.temp_dir.as_ref().unwrap().join("selection.ts")).unwrap();
    open_recorded_file(&client, "Second recorded source", "const later = 99;").await;
    assert_eq!(client.execute(
        r#"return !document.querySelector('[aria-label="File selection.ts"] [aria-label="Reopen selection discussion"]');"#,
        vec![],
    ).await.unwrap(), json!(true));
    open_recorded_file(&client, "First recorded source", "const selected = 42;").await;
    gui_acceptance::click_when_ready(
        &client,
        Locator::Css("[aria-label='Reopen selection discussion']"),
        "reopen the first snapshot's discussion",
    )
    .await;
    gui_acceptance::wait_for_js(
        &client, "recorded question at the original snapshot",
        r#"const thread = document.querySelector('[aria-label="File selection.ts"] [data-testid="selection-mini-thread"]');
           return thread?.textContent.includes("selection.ts:2") &&
                  thread.textContent.includes("Why the recorded value?");"#,
        vec![], Duration::from_secs(10),
    ).await;
    for theme in ["light", "dark"] {
        let ready = client
            .execute_async(
                r#"const [theme, done] = arguments;
               import('/src/stores/preferencesStore.ts').then(({ usePreferencesStore }) => {
                 usePreferencesStore.getState().setTheme(theme);
                 requestAnimationFrame(() => {
                   document.querySelector('[data-testid=selection-mini-thread]')
                     .scrollIntoView({block: 'start'});
                   done(true);
                 });
               }).catch(error => done(String(error)));"#,
                vec![json!(theme)],
            )
            .await
            .unwrap();
        assert_eq!(ready, json!(true));
        world
            .screenshot(&client, &format!("full-file-recorded-reopened-{theme}"))
            .await;
    }
}
