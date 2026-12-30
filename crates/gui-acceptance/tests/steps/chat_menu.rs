//! Real webview layout of the title bar's chat menu.

use std::time::Duration;

use cucumber::{given, then, when};
use fantoccini::Client;
use serde_json::{Value, json};

use crate::GuiWorld;

const TIMEOUT: Duration = Duration::from_secs(10);

/// Helpers shared by the scripts below. `reachable` hit-tests an item, which
/// fails when it is clipped, scrolled away or covered by another surface.
const MENU_HELPERS: &str = r#"
    const trigger = document.querySelector('[data-testid=chat-tabs-overflow]');
    const menu = document.querySelector('.hc-tabs [role=menu]');
    const items = menu ? [...menu.querySelectorAll('[role=menuitem]')] : [];
    const reachable = (item) => {
        const box = item.getBoundingClientRect();
        const y = (box.top + box.bottom) / 2;
        return box.top >= 0 && box.bottom <= innerHeight &&
            [box.left + 2, (box.left + box.right) / 2, box.right - 2]
                .every((x) => item.contains(document.elementFromPoint(x, y)));
    };
"#;

async fn wait_for_menu(world: &mut GuiWorld, description: &str, script: &str, args: Vec<Value>) {
    let wd = world.wd();
    let client = wd.lock().await;
    world.screenshot(&client, description).await;
    let script = format!("{MENU_HELPERS}{script}");
    gui_acceptance::wait_for_js(&client, description, &script, args, TIMEOUT).await;
}

#[given(expr = "{int} chats with long titles are open")]
async fn open_chats(world: &mut GuiWorld, count: usize) {
    let titles: Vec<_> = (1..=count)
        .map(|index| {
            format!("Chat {index:02} about a title far too long for one row of a narrow window")
        })
        .collect();
    let project = world.project_path("primary");
    let wd = world.wd();
    let client = wd.lock().await;
    let opened = client
        .execute_async(
            r#"const [titles, project, done] = arguments;
            import("/src/stores/chatStore.ts").then(({ useChatStore }) => {
                const { startFreshSessionInNewTab } = useChatStore.getState();
                for (const title of titles) startFreshSessionInNewTab(title, project);
                useChatStore.getState().setPanelOpen(false);
                done(null);
            }).catch((error) => done(String(error)));"#,
            vec![json!(titles), json!(project)],
        )
        .await
        .expect("open chats");
    assert!(opened.is_null(), "could not open chats: {opened}");

    gui_acceptance::wait_for_js(
        &client,
        "every open chat is behind the title bar's count",
        r#"const trigger = document.querySelector('[data-testid=chat-tabs-overflow]');
        return trigger?.textContent.trim() === `${arguments[0]} chats`;"#,
        vec![json!(count)],
        TIMEOUT,
    )
    .await;
}

async fn resize(client: &Client, width: u32, height: u32) {
    client
        .set_window_size(width, height)
        .await
        .expect("resize the window");
    gui_acceptance::wait_for_js(
        client,
        &format!("the webview to be resized to {width}x{height}"),
        "return Math.abs(innerWidth - arguments[0]) <= 80 && Math.abs(innerHeight - arguments[1]) <= 80;",
        vec![json!(width), json!(height)],
        TIMEOUT,
    )
    .await;
}

#[when(expr = "I resize the window to {int} by {int}")]
async fn resize_window(world: &mut GuiWorld, width: u32, height: u32) {
    let wd = world.wd();
    let client = wd.lock().await;
    resize(&client, width, height).await;
}

#[then("every item in the open chat menu can be reached inside the window")]
async fn menu_fits(world: &mut GuiWorld) {
    wait_for_menu(
        world,
        "chat-menu-fits-window",
        r#"if (items.length < 2) return false;
        const box = menu.getBoundingClientRect();
        const anchor = trigger.getBoundingClientRect();
        const inside = box.left >= 0 && box.top >= 0 &&
            box.right <= innerWidth && box.bottom <= innerHeight;
        const anchored = box.top >= anchor.bottom && box.top - anchor.bottom <= 8 &&
            box.left < anchor.right && box.right > anchor.left;
        if (!inside || !anchored) return false;

        const scrolled = menu.scrollTop;
        const reached = items.every((item) => {
            menu.scrollTop = item.offsetTop - menu.clientHeight / 2;
            return reachable(item);
        });
        menu.scrollTop = scrolled;
        return reached;"#,
        vec![],
    )
    .await;
}

#[then(expr = "the {word} item in the chat menu should have visible keyboard focus")]
async fn item_focused(world: &mut GuiWorld, position: String) {
    let index = match position.as_str() {
        "first" => 0,
        "last" => -1,
        other => panic!("unsupported menu position '{other}'"),
    };
    wait_for_menu(
        world,
        &format!("chat-menu-{position}-item-focused"),
        "const item = items.at(arguments[0]);
        if (!item || document.activeElement !== item || !reachable(item)) return false;
        window.__focusedChatTitle = item.querySelector('.ovf-label').textContent;
        return true;",
        vec![json!(index)],
    )
    .await;
}

#[then("the chat menu should be closed with focus back on its trigger")]
async fn menu_closed(world: &mut GuiWorld) {
    wait_for_menu(
        world,
        "chat-menu-closed",
        "return !menu && !!trigger && document.activeElement === trigger;",
        vec![],
    )
    .await;
}

#[then("the chat I last focused in the menu should be the selected tab")]
async fn focused_chat_selected(world: &mut GuiWorld) {
    wait_for_menu(
        world,
        "chosen-chat-selected",
        r#"const selected = document.querySelector('.hc-tabs [role=tab][aria-selected=true] .hc-tab-title');
        return !menu && !!selected && selected.textContent === window.__focusedChatTitle;"#,
        vec![],
    )
    .await;
}
