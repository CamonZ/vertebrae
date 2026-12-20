use tauri::{
    menu::{Menu, MenuBuilder, MenuEvent, MenuItemBuilder, SubmenuBuilder, WINDOW_SUBMENU_ID},
    AppHandle, Emitter, Manager, Window, Wry,
};

const NEW_CONVERSATION: &str = "new-conversation";
const CLOSE_TAB: &str = "close-tab";

pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let about = tauri::menu::AboutMetadata {
        name: Some(
            app.config()
                .product_name
                .clone()
                .unwrap_or_else(|| app.package_info().name.clone()),
        ),
        version: Some(app.package_info().version.to_string()),
        ..Default::default()
    };
    let application = SubmenuBuilder::new(app, "Vertebrae")
        .about(Some(about))
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .separator()
        .quit()
        .build()?;
    let new_conversation = MenuItemBuilder::with_id(NEW_CONVERSATION, "New Conversation")
        .accelerator("Cmd+N")
        .build(app)?;
    let close_tab = MenuItemBuilder::with_id(CLOSE_TAB, "Close Tab")
        .accelerator("Cmd+W")
        .build(app)?;
    let file = SubmenuBuilder::new(app, "File")
        .items(&[&new_conversation, &close_tab])
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let view = SubmenuBuilder::new(app, "View").fullscreen().build()?;
    let window = SubmenuBuilder::with_id(app, WINDOW_SUBMENU_ID, "Window")
        .minimize()
        .maximize()
        .build()?;

    MenuBuilder::new(app)
        .items(&[&application, &file, &edit, &view, &window])
        .build()
}

pub fn handle_menu_event(app: &AppHandle, event: MenuEvent) {
    let action = match event.id().as_ref() {
        NEW_CONVERSATION => "open",
        CLOSE_TAB => "close",
        _ => return,
    };

    if let Err(error) = app.emit_to("main", "conversation-tab-action", action) {
        log::warn!("Failed to deliver conversation tab action: {error}");
    }
}

pub fn hide_window(window: &Window) {
    if let Err(error) = window.hide() {
        log::warn!("Failed to hide the main window: {error}");
    }
}

pub fn reopen(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };

    if let Err(error) = window.show().and_then(|()| window.set_focus()) {
        log::warn!("Failed to reopen the main window: {error}");
    }
}
