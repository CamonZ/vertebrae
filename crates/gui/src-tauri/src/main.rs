// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    vertebrae_harness::run_acp_mcp_bridge_if_requested();
    gui_lib::run();
}
