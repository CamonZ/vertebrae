#![allow(deprecated)]

#[cfg(target_os = "macos")]
mod app_menu;
pub mod commands;
mod comparison_scoring;
mod disk;
pub mod events;
pub mod helpers;
pub mod install;
#[allow(dead_code)]
pub(crate) mod local_chat;
pub use local_chat::{DaemonChatRuntimeClient, DaemonConnectionState};
pub mod local_daemon;
pub mod machine_assets;
mod private_file;
pub mod project_config;
pub mod types;
pub mod update;
pub mod vertebrae_model;
pub mod websocket_client;

/// Thin Tauri wiring over `vertebrae_chat_runtime::worktree_watch`.
pub mod worktree_watch {
    use std::{collections::HashMap, path::Path, sync::Mutex, time::Duration};

    use serde::{Deserialize, Serialize};
    use tauri::{Manager, State};
    use tauri_specta::Event;
    use vertebrae_chat_runtime::worktree_watch::{subscribe_on, Subscription};

    use crate::commands::CommandError;

    #[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
    pub struct WorktreeChangedEvent {
        pub watch_id: String,
    }

    struct Watch {
        window: String,
        subscription: Subscription,
    }

    #[derive(Default)]
    pub struct WorktreeWatches(Mutex<HashMap<String, Watch>>);

    impl WorktreeWatches {
        pub fn close_window(&self, label: &str) {
            if let Ok(mut watches) = self.0.lock() {
                watches.retain(|_, watch| watch.window != label);
            }
        }
    }

    #[tauri::command]
    #[specta::specta]
    pub async fn watch_worktree(
        app: tauri::AppHandle,
        window: tauri::Window,
        watches: State<'_, WorktreeWatches>,
        worktree_path: String,
    ) -> Result<String, CommandError> {
        let id = uuid::Uuid::new_v4().to_string();
        let watch_id = id.clone();
        let event_app = app.clone();
        let handle = tauri::async_runtime::handle();
        let subscription = subscribe_on(
            handle.inner(),
            Path::new(&worktree_path),
            Duration::from_millis(150),
            move || {
                if let Err(error) = (WorktreeChangedEvent {
                    watch_id: watch_id.clone(),
                })
                .emit(&event_app)
                {
                    log::warn!("could not emit worktree change: {error}");
                }
            },
        )
        .await
        .map_err(|message| CommandError { message })?;
        let mut registry = watches.0.lock().map_err(|error| CommandError {
            message: error.to_string(),
        })?;
        // Native destruction can race the blocking registration above. Check
        // while holding the same registry lock used by the destruction handler.
        if app.get_webview_window(window.label()).is_none() {
            return Err(CommandError {
                message: "watch window was closed".to_string(),
            });
        }
        registry.insert(
            id.clone(),
            Watch {
                window: window.label().to_owned(),
                subscription,
            },
        );
        Ok(id)
    }

    #[tauri::command]
    #[specta::specta]
    pub async fn unwatch_worktree(
        watches: State<'_, WorktreeWatches>,
        watch_id: String,
    ) -> Result<(), CommandError> {
        let watch = watches
            .0
            .lock()
            .map_err(|error| CommandError {
                message: error.to_string(),
            })?
            .remove(&watch_id);
        if let Some(watch) = watch {
            watch.subscription.stop().await;
        }
        Ok(())
    }
}

#[cfg(test)]
pub use vertebrae_sacrum_client::test_support as mock;

use tokio::sync::RwLock;

use specta_typescript::Typescript;
use tauri::{Manager, RunEvent};
use tauri_specta::{collect_events, Builder};
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

use commands::AppState;
use events::{
    ArtifactChangedEvent, DaemonChangedEvent, DaemonMetricsEvent, LocalBackendProgressEvent,
    NotificationChangedEvent, PermissionRequestEvent, SectionChangedEvent, SessionLogCreatedEvent,
    SessionLogUpdatedEvent, StepChangedEvent, StepExecutionChangedEvent,
    StepTransitionChangedEvent, TaskChangedEvent, TaskRunChangedEvent, TaskRunStepChangedEvent,
    TaskStepChangedEvent, WorkflowChangedEvent, WorkflowTransitionChangedEvent,
};
use local_chat::{
    ClaudeStartupCapabilities, LocalChatAnnotationEvent, LocalChatAnnotationStore,
    LocalChatBackgroundRosterEvent, LocalChatBackgroundWorkEvent, LocalChatCompactionEvent,
    LocalChatFileChangeEvent, LocalChatSessionEndEvent, LocalChatSessionErrorEvent,
    LocalChatSessionInitEvent, LocalChatSessionManager, LocalChatSessionTitleEvent,
    LocalChatSessionUsageEvent, LocalChatSessionWarningEvent, LocalChatTextEvent,
    LocalChatToolCallEvent, LocalChatToolResultEvent, LocalChatTurnStartedEvent,
};
use project_config::ProjectConfig;

/// Example command that will be exported with type definitions.
/// This serves as a template for future Tauri commands.
#[tauri::command]
#[specta::specta]
fn greet(name: String) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

/// Export TypeScript bindings to the frontend src directory.
/// This function is called by the generate-types binary.
pub fn export_bindings() -> Result<(), Box<dyn std::error::Error>> {
    let builder = create_builder();
    builder.export(
        typescript_exporter()
            .header("/* eslint-disable */\n// @ts-nocheck\n// This file was auto-generated by tauri-specta. Do not edit."),
        "../src/bindings.ts",
    )?;
    std::fs::write(PROBE_CATALOG_MODULE, probe_catalog_module()?)?;
    Ok(())
}

/// TypeScript exporter settings shared by the bindings and their tests. 64-bit
/// integers stay forbidden; each `u64` counter in core opts into `number`
/// with a field-level `specta(type = f64)`.
fn typescript_exporter() -> Typescript {
    Typescript::default()
}

const PROBE_CATALOG_MODULE: &str = "../src/probeCatalog.generated.ts";

/// The probe catalog as a TypeScript constant. It lives beside the bindings,
/// which carry its types, so tests that mock the bindings' commands still
/// read the real catalog.
fn probe_catalog_module() -> serde_json::Result<String> {
    Ok(format!(
        "// Generated from vertebrae_code_scoring::CATALOG by generate-types. Do not edit.\n\
         export const PROBE_CATALOG = {} as const;\n",
        serde_json::to_string_pretty(&vertebrae_code_scoring::CATALOG)?
    ))
}

/// Extracts the leaf identifier of a command path as a string literal, matching
/// the command name generated by `tauri::generate_handler!`.
macro_rules! command_name {
    ($name:ident) => {
        stringify!($name)
    };
    ($head:ident :: $($tail:ident)::+) => {
        command_name!($($tail)::+)
    };
}

#[inline(always)]
fn invoke_with_wry_handler<F>(handler: F, invoke: tauri::ipc::Invoke<tauri::Wry>) -> bool
where
    F: Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool,
{
    handler(invoke)
}

/// Splits Tauri command dispatch across `#[inline(never)]` sub-handlers while
/// keeping a single command list for both runtime dispatch and Specta export.
///
/// Putting all ~195 commands into one `tauri::generate_handler!` closure causes
/// LLVM to lay out every arm's async future and locals non-overlapping on the
/// stack (~8.12 MiB on macOS arm64), overflowing the 8 MiB main-thread stack on
/// the first WebKit IPC `invoke()` at boot.
macro_rules! define_command_groups {
    (
        $(
            $group:ident => [
                $( $b:ident $(:: $p:ident)* ),* $(,)?
            ]
        ),* $(,)?
    ) => {
        $(
            #[inline(never)]
            fn $group(invoke: tauri::ipc::Invoke<tauri::Wry>) -> bool {
                invoke_with_wry_handler(tauri::generate_handler![$( $b $(:: $p)* ),*], invoke)
            }
        )*

        fn dispatch_registered_command(invoke: tauri::ipc::Invoke<tauri::Wry>) -> bool {
            match invoke.message.command() {
                $(
                    $( command_name!($b $(:: $p)*) )|* => $group(invoke),
                )*
                _ => false,
            }
        }

        fn registered_commands() -> tauri_specta::Commands<tauri::Wry> {
            tauri_specta::internal::command(
                dispatch_registered_command,
                specta::function::collect_functions![$( $( $b $(:: $p)* ),* ),*],
            )
        }

        #[cfg(test)]
        const REGISTERED_COMMAND_GROUPS: &[(&str, &[&str])] = &[
            $(
                (stringify!($group), &[ $( command_name!($b $(:: $p)*) ),* ]),
            )*
        ];
    };
}

define_command_groups! {
    handle_project_and_settings_commands => [
        greet,
        commands::get_projects,
        commands::sacrum_config_status,
        commands::get_shared_settings,
        commands::save_shared_settings,
        commands::save_sacrum_settings,
        commands::setup_local_backend,
        commands::local_backend_runtimes,
        commands::adopt_local_backend,
        commands::initialize_project,
        commands::check_project_name,
        commands::list_backend_projects,
        commands::get_project_numbering,
        commands::set_project_key_prefix,
        commands::remove_project,
        commands::get_current_project,
        commands::get_current_project_scope,
        commands::get_current_project_path,
        commands::set_current_project,
        commands::has_project_selected,
    ],
    handle_task_and_artifact_commands => [
        commands::list_tasks,
        commands::list_ready,
        commands::get_task,
        commands::list_project_artifacts,
        commands::create_artifact,
        commands::update_artifact,
        commands::save_statechart_artifact,
        commands::save_flow_artifact,
        commands::list_artifact_presentations,
        commands::find_artifact_presentation,
        commands::list_task_artifacts,
        commands::list_project_notifications,
        commands::mark_notifications_read,
        commands::set_parent,
        commands::remove_parent,
        commands::add_dependency,
        commands::remove_dependency,
        commands::sync_dependencies,
    ],
    handle_task_mutation_commands => [
        commands::create_task,
        commands::update_task,
        commands::assign_workflow,
        commands::delete_task,
        commands::add_section,
        commands::edit_section,
        commands::toggle_section_done,
        commands::swap_sections,
        commands::remove_section,
        commands::add_criterion_ref,
        commands::add_code_ref,
        commands::remove_code_refs,
        commands::replace_code_refs,
    ],
    handle_workflow_commands => [
        commands::list_workflows,
        commands::get_workflow,
        commands::get_workflow_with_tasks,
        commands::get_workflow_with_task_details,
        commands::get_pipeline_summary,
        commands::list_workflow_transitions,
        commands::create_workflow_transition,
        commands::delete_workflow_transition,
        commands::create_workflow,
        commands::update_workflow,
        commands::delete_workflow,
    ],
    handle_execution_and_step_commands => [
        commands::get_task_executions,
        commands::get_execution,
        commands::get_execution_logs,
        commands::get_active_run,
        commands::get_task_runs,
        commands::get_task_subtree_execution_summary,
        commands::get_task_run_history,
        commands::get_run_log_page,
        commands::get_task_run_trace,
        commands::get_human_input_draft,
        commands::set_human_input_draft,
        commands::submit_human_input_draft,
        commands::list_steps_for_workflow,
        commands::get_step,
        commands::create_step,
        commands::update_step,
        commands::delete_step,
        commands::run_workflow,
        commands::stop_run,
        commands::orchestrate_task,
        commands::stop_orchestrator,
    ],
    handle_local_chat_utility_commands => [
        commands::get_daemon_connection_state,
        commands::reconnect_daemon_chat_runtime,
        commands::get_supported_local_chat_harnesses,
        commands::get_local_file_editors,
        commands::get_local_font_families,
        commands::get_local_file_roots,
        commands::read_chat_history_file,
        commands::worktree_file_exists,
        commands::resolve_chat_association,
        commands::resolve_chat_association_entity,
        commands::resolve_chat_checkout,
        commands::get_main_chat_worktree,
        commands::analyze_tool_activities,
        commands::classify_tool_operations,
        commands::classify_chat_turn_attention,
        commands::open_local_file,
    ],
    handle_local_chat_session_commands => [
        commands::create_local_chat_session,
        commands::prewarm_local_chat_session,
        commands::release_local_chat_standby,
        commands::refresh_local_chat_session_gate,
        commands::human_input_gate_fields,
        commands::send_local_chat_message,
        commands::local_chat_delivery_queue,
        commands::compact_local_chat_session,
        commands::interrupt_local_chat_turn,
        commands::steer_local_chat_turn,
        commands::close_local_chat_session,
        commands::set_local_chat_recording_worktree,
        commands::infer_local_chat_session_title,
        commands::load_local_chat_session_index,
        commands::recover_local_chat_session_index,
    ],
    handle_chat_catalog_and_transcript_commands => [
        commands::catalog_adapter::load_local_chat_project_history,
        commands::catalog_adapter::load_cached_local_chat_project_exclusions,
        commands::catalog_adapter::move_local_chat,
        commands::catalog_adapter::export_local_chat_catalog_diagnostic,
        commands::save_local_chat_session_index,
        commands::save_local_chat_queue,
        commands::load_local_chat_queues,
        commands::load_acp_transcript,
        commands::recover_acp_transcript,
    ],
    handle_review_anchor_and_thread_commands => [
        commands::review_catalog::check_review_anchor_worktree,
        commands::review_catalog::capture_review_anchor,
        commands::review_catalog::map_review_threads,
        commands::review_catalog::follow_discussion_edit,
        commands::review_catalog::map_review_selection,
        commands::review_catalog::read_review_anchor,
        commands::review_catalog::list_review_threads,
        commands::review_catalog::put_review_thread,
        commands::review_catalog::tombstone_review_thread,
        commands::load_local_chat_session_replay,
        commands::discover_local_chat_child_sessions,
        commands::load_local_chat_annotations,
        worktree_watch::watch_worktree,
        worktree_watch::unwatch_worktree,
        commands::load_worktree_changes,
        commands::load_change_sides,
        commands::code_intelligence,
    ],
    handle_github_pr_commands => [
        commands::resolve_worktree_github,
        commands::poll_github_prs,
        commands::list_github_open_prs,
        commands::get_github_pr,
        commands::rerun_github_pr_check,
        commands::cancel_github_pr_check,
        commands::get_worktree_published_head,
        commands::get_github_pr_review_threads,
        commands::write_github_pr_review_thread,
        commands::map_worktree_pr_review_threads,
        commands::load_pr_changes,
    ],
    handle_review_story_and_worktree_commands => [
        commands::generate_review_story,
        commands::amend_review_story,
        commands::load_review_story,
        commands::save_review_story,
        commands::load_local_review_story,
        commands::save_local_review_story,
        commands::forget_local_review_stories,
        commands::stop_review_story,
        commands::compare_changed_symbols,
        comparison_scoring::start_comparison_scoring,
        comparison_scoring::stop_comparison_scoring,
        commands::walk_pieces,
        commands::list_comparison_choices,
        commands::list_worktree_directory,
        commands::read_worktree_file,
        commands::read_worktree_baseline_file,
        commands::save_worktree_file,
    ],
    handle_daemon_and_connection_commands => [
        commands::delete_local_chat_annotations,
        commands::resolve_permission_request,
        commands::get_websocket_status,
        commands::get_sacrum_connection_identity,
        commands::list_daemon_fleet,
        commands::get_daemon,
        commands::get_daemon_enrollment_metadata,
        commands::create_daemon,
        commands::rename_daemon,
        commands::set_daemon_max_concurrency,
        commands::clear_daemon_max_concurrency,
        commands::revoke_daemon,
        commands::unregister_daemon,
        commands::rotate_daemon_credentials,
        commands::quit_application,
    ],
    handle_install_update_and_model_commands => [
        commands::check_gui_update_channels,
        commands::check_local_backend_update,
        commands::apply_approved_local_backend_update,
        commands::diagnose_gui_update_check,
        install::installation_status,
        install::install_components,
        machine_assets::machine_assets_status,
        machine_assets::provision_machine_assets,
        local_daemon::local_daemon_status,
        local_daemon::register_local_daemon,
        local_daemon::start_local_daemon_service,
        update::apply_approved_component_update,
        update::relaunch_application,
        vertebrae_model::get_vertebrae_model,
        vertebrae_model::download_vertebrae_model,
        vertebrae_model::cancel_vertebrae_model_download,
        vertebrae_model::delete_vertebrae_model,
        vertebrae_model::set_vertebrae_model_path,
    ],
}

macro_rules! registered_events {
    () => {
        collect_events![
            commands::catalog_adapter::ReviewThreadChanged,
            commands::ReviewStoryProgress,
            commands::catalog_adapter::ReviewThreadCatalogRecovered,
            commands::catalog_adapter::ReviewThreadCatalogRecoveryNeeded,
            worktree_watch::WorktreeChangedEvent,
            ArtifactChangedEvent,
            NotificationChangedEvent,
            DaemonChangedEvent,
            DaemonMetricsEvent,
            LocalBackendProgressEvent,
            TaskChangedEvent,
            TaskRunChangedEvent,
            TaskStepChangedEvent,
            TaskRunStepChangedEvent,
            WorkflowChangedEvent,
            StepChangedEvent,
            StepExecutionChangedEvent,
            StepTransitionChangedEvent,
            WorkflowTransitionChangedEvent,
            SessionLogCreatedEvent,
            SessionLogUpdatedEvent,
            crate::events::TaskRelationsChangedEvent,
            SectionChangedEvent,
            PermissionRequestEvent,
            LocalChatSessionInitEvent,
            LocalChatTurnStartedEvent,
            crate::local_chat::LocalChatSteeringInputEvent,
            LocalChatTextEvent,
            LocalChatToolCallEvent,
            LocalChatToolResultEvent,
            LocalChatFileChangeEvent,
            LocalChatSessionTitleEvent,
            LocalChatSessionUsageEvent,
            LocalChatSessionEndEvent,
            LocalChatSessionErrorEvent,
            LocalChatSessionWarningEvent,
            LocalChatCompactionEvent,
            LocalChatBackgroundWorkEvent,
            LocalChatBackgroundRosterEvent,
            LocalChatAnnotationEvent,
            local_chat::DaemonConnectionStateEvent,
            vertebrae_model::VertebraeModelSnapshot,
        ]
    };
}

fn create_builder() -> Builder {
    Builder::<tauri::Wry>::new()
        .commands(registered_commands())
        .events(registered_events!())
        .typ::<vertebrae_code_scoring::catalog::ProbeCatalog>()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    commands::catalog_adapter::init_transport();
    let builder = create_builder();
    let application = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let application = application
        .menu(app_menu::build)
        .on_menu_event(app_menu::handle_menu_event);

    let app = match application
        .manage(comparison_scoring::Jobs::default())
        .manage(worktree_watch::WorktreeWatches::default())
        .manage(vertebrae_chat_runtime::account_catalog::ReviewThreadObservations::default())
        .manage(commands::ReviewThreadsCache::default())
        .on_window_event(|window, event| {
            #[cfg(target_os = "macos")]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    app_menu::hide_window(window);
                }
            }

            if matches!(event, tauri::WindowEvent::Destroyed) {
                window
                    .state::<worktree_watch::WorktreeWatches>()
                    .close_window(window.label());
            }
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .plugin(
            tauri_plugin_log::Builder::default()
                .level(log::LevelFilter::Info)
                .build(),
        )
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| setup_application(app, builder))
        .build(tauri::generate_context!())
    {
        Ok(app) => app,
        Err(error) => {
            log::error!("error while building Tauri application: {error}");
            std::process::exit(1);
        }
    };

    app.run(handle_run_event);
}

#[allow(clippy::too_many_lines)]
fn setup_application(
    app: &mut tauri::App,
    builder: Builder,
) -> Result<(), Box<dyn std::error::Error>> {
    builder.mount_events(app);
    if let Err(error) = install::install_added_upgrade_components() {
        log::warn!(
            "[STARTUP] Could not install a bundled upgrade component: {}",
            error.message
        );
    }
    if let Err(error) = install::refresh_stale_managed_components() {
        log::warn!(
            "[STARTUP] Could not refresh stale managed components: {}",
            error.message
        );
    }

    let provider_profiles = init_startup_telemetry_and_providers(app);
    app.manage(machine_assets::MachineAssetsState::provisioned());

    let project_config = ProjectConfig::new()
        .map_err(|error| format!("Failed to initialize project config: {error}"))?;
    let current_slug = project_config.get_current_project();
    let claude_startup_capabilities = resolve_claude_capabilities();

    let sacrum_config = load_startup_sacrum_config(current_slug.as_deref());
    let (service, client_arc) = match sacrum_config.as_ref() {
        Some(config) => {
            let client_arc = std::sync::Arc::new(GraphqlClient::new(config.clone()));
            (
                current_slug.as_ref().map(|_| client_arc.clone()),
                Some(client_arc),
            )
        }
        None => (None, None),
    };
    app.manage(AppState {
        services: RwLock::new(service),
        sacrum_client: RwLock::new(client_arc),
        project_config,
    });

    let annotation_sink = local_chat::tauri_event_sink(app.handle().clone());
    let annotation_store = match local_daemon::worktree_directory() {
        Some(worktree_dir) => LocalChatAnnotationStore::new(
            Ok(worktree_dir.join("local-chat-annotations")),
            annotation_sink,
        ),
        None => LocalChatAnnotationStore::in_app_data_dir(annotation_sink),
    };
    let structured_run_manager =
        std::sync::Arc::new(LocalChatSessionManager::with_claude_startup_capabilities(
            claude_startup_capabilities,
            provider_profiles,
        ));
    let chat_runtime_client = local_chat::DaemonChatRuntimeClient::new_default();
    chat_runtime_client.spawn_supervisor(Some(app.handle().clone()));
    app.manage(chat_runtime_client);
    app.manage(local_chat::StructuredRunRuntime::new(
        structured_run_manager,
    ));
    app.manage(annotation_store);
    log::info!("[STARTUP] Local chat daemon UDS runtime client initialized");

    match vertebrae_model::VertebraeModel::for_app(app.handle().clone()) {
        Ok(model) => {
            app.manage(model);
        }
        Err(error) => log::warn!("[STARTUP] Vertebrae model unavailable: {error}"),
    }

    let socket = if let Some(config) = sacrum_config {
        log::info!("[STARTUP] Starting WebSocket connection to Sacrum");
        let mut socket = websocket_client::SacrumSocket::new(config.base_url, config.api_token);
        socket.connect(app.handle());
        socket
    } else {
        log::info!("[STARTUP] No project config available, WebSocket starts disconnected");
        websocket_client::SacrumSocket::disconnected()
    };
    app.manage(tokio::sync::Mutex::new(socket));
    Ok(())
}

fn init_startup_telemetry_and_providers(
    app: &tauri::App,
) -> std::collections::BTreeMap<vertebrae_core::ProviderId, vertebrae_core::ProviderProfile> {
    let (observability_config, provider_profiles) = match vertebrae_sacrum_client::load_config_file(
    ) {
        Ok(config) => (config.observability, config.providers),
        Err(error) => {
            log::warn!("Failed to load config.toml; OpenTelemetry collection and custom providers are disabled: {error}");
            (
                vertebrae_sacrum_client::ObservabilityConfig::default(),
                Default::default(),
            )
        }
    };
    for (id, profile) in &provider_profiles {
        match profile.validate(id) {
            Ok(()) => log::info!(
                "[STARTUP] Custom provider '{id}' configured for the {} harness",
                profile.harness
            ),
            Err(error) => log::warn!("[STARTUP] Ignoring invalid custom provider: {error}"),
        }
    }
    let telemetry_guard = tauri::async_runtime::block_on(async move {
        vertebrae_chat_runtime::telemetry::TelemetryGuard::initialize(observability_config)
    });
    app.manage(telemetry_guard);
    provider_profiles
}

fn resolve_claude_capabilities() -> ClaudeStartupCapabilities {
    let capabilities = ClaudeStartupCapabilities::resolve();
    if let Some(diagnostic) = &capabilities.shell_environment.diagnostic {
        log::warn!("[STARTUP] Using the GUI environment after shell startup failure: {diagnostic}");
    }
    log::info!(
        "[STARTUP] Claude binary discovery cached; plugin and output-style discovery are scoped per project root"
    );
    capabilities
}

fn load_startup_sacrum_config(current_slug: Option<&str>) -> Option<SacrumConfig> {
    if let Err(error) =
        tauri::async_runtime::block_on(vertebrae_local_backend::ensure_for_startup())
    {
        log::warn!("[STARTUP] Failed to ensure the configured local backend: {error}");
        return None;
    }
    let Some(slug) = current_slug else {
        return SacrumConfig::load_account().ok();
    };
    match SacrumConfig::load_for_project(slug) {
        Ok(config) => {
            log::info!(
                "Found Sacrum config for project '{}' with ID: {}",
                slug,
                config.project_id
            );
            Some(config)
        }
        Err(error) => {
            log::info!("Failed to load config for project '{}': {}", slug, error);
            None
        }
    }
}

fn handle_run_event(app_handle: &tauri::AppHandle, event: RunEvent) {
    #[cfg(target_os = "macos")]
    if let RunEvent::Reopen {
        has_visible_windows: false,
        ..
    } = event
    {
        app_menu::reopen(app_handle);
    }

    if !matches!(event, RunEvent::ExitRequested { .. }) {
        return;
    }
    log::info!("[SHUTDOWN] Disconnecting desktop UDS client (active chats continue in vtb-daemon)");

    log::info!("[SHUTDOWN] Closing Sacrum websocket");
    let socket = app_handle.state::<tokio::sync::Mutex<websocket_client::SacrumSocket>>();
    tauri::async_runtime::block_on(async {
        socket.lock().await.shutdown().await;
    });

    if let Some(telemetry) =
        app_handle.try_state::<vertebrae_chat_runtime::telemetry::TelemetryGuard>()
    {
        log::info!("[SHUTDOWN] Flushing configured OpenTelemetry exporters");
        telemetry.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_probe_catalog_module_matches_the_catalog() {
        assert_eq!(
            include_str!("../../src/probeCatalog.generated.ts"),
            probe_catalog_module().expect("serialize catalog"),
            "run `npm run generate:types` in crates/gui"
        );
    }

    #[test]
    fn builder_exports_task_run_command_bindings() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let output = dir.path().join("bindings.ts");

        create_builder()
            .export(typescript_exporter(), &output)
            .expect("export bindings");

        let bindings = std::fs::read_to_string(output).expect("read generated bindings");
        for command in [
            "async getActiveRun(",
            "async getTaskRuns(",
            "async getTaskRunHistory(",
            "async getTaskRunTrace(",
            "async runWorkflow(",
            "async stopRun(",
            "async orchestrateTask(",
            "async stopOrchestrator(",
            "async getSupportedLocalChatHarnesses(",
            "async createLocalChatSession(",
            "async sendLocalChatMessage(",
            "async steerLocalChatTurn(",
            "async closeLocalChatSession(",
            "async inferLocalChatSessionTitle(",
            "async setupLocalBackend(",
            "async adoptLocalBackend(",
            "async checkLocalBackendUpdate(",
            "async applyApprovedLocalBackendUpdate(",
        ] {
            assert!(
                bindings.contains(command),
                "generated bindings should include {command}"
            );
        }

        assert!(
            bindings.contains("taskRunChangedEvent: TaskRunChangedEvent"),
            "generated bindings should include the TaskRun changed event"
        );
        assert!(
            bindings.contains("localChatSessionInitEvent: LocalChatSessionInitEvent"),
            "generated bindings should include the neutral local chat init event"
        );
        assert!(
            bindings.contains("localBackendProgressEvent: LocalBackendProgressEvent"),
            "generated bindings should include local backend progress events"
        );
        assert!(bindings.contains("localChatSteeringInputEvent: LocalChatSteeringInputEvent"));
        assert!(bindings.contains("steeringTurnIds?:"));
        for ty in [
            "export type LocalChatHarnessKind",
            "export type LocalChatHarnessCatalog",
            "export type CreateLocalChatSessionInput",
            "export type InferLocalChatSessionTitleInput",
            "export type InferLocalChatSessionTitleOutput",
            "export type LocalChatSessionError",
            "export type LocalBackendProgressEvent",
            "export type LocalBackendSetupResult",
            "export type LocalBackendAdoptionResult",
            "export type LocalBackendUpdateDiagnostic",
            "export type LocalBackendUpdateStatus",
            "export type LocalBackendUpdateResult",
            "export type Daemon",
            "export type DaemonCredentialMetadata",
            "export type DaemonEnrollmentMetadata",
            "export type DaemonBootstrap",
            "export type DaemonNameUpdate",
            "export type DaemonFleetSnapshot",
            "export type DaemonDetailSnapshot",
            "export type DaemonEnrollmentSnapshot",
            "export type DaemonMutationResult",
            "export type DaemonBootstrapResult",
            "export type DaemonCommandError",
            "export type DaemonErrorKind",
        ] {
            assert!(
                bindings.contains(ty),
                "generated bindings should include {ty}"
            );
        }
        for command in [
            "async getSacrumConnectionIdentity(",
            "async listDaemonFleet(",
            "async getDaemon(",
            "async getDaemonEnrollmentMetadata(",
            "async createDaemon(",
            "async renameDaemon(",
            "async revokeDaemon(",
            "async unregisterDaemon(",
            "async rotateDaemonCredentials(",
        ] {
            assert!(
                bindings.contains(command),
                "generated bindings should include {command}"
            );
        }
    }

    #[test]
    fn managed_gui_skill_bundle_includes_artifact_skill() {
        let dir = tempfile::tempdir().expect("create temp dir");
        vertebrae_skills_assets::install_embedded_skills(dir.path())
            .expect("install embedded GUI skills");

        assert!(
            dir.path().join("vtb-artifact/SKILL.md").is_file(),
            "GUI managed skill bundle should include vtb-artifact"
        );
    }

    #[test]
    fn registered_command_groups_stay_bounded_and_unique() {
        const MAX_COMMANDS_PER_GROUP: usize = 25;
        let mut seen = std::collections::HashSet::new();

        for (group, commands) in REGISTERED_COMMAND_GROUPS {
            assert!(
                !commands.is_empty(),
                "command group {group} should not be empty"
            );
            assert!(
                commands.len() <= MAX_COMMANDS_PER_GROUP,
                "command group {group} has {} commands (limit {MAX_COMMANDS_PER_GROUP}); \
                 split into a new #[inline(never)] group to keep the invoke_handler stack frame small",
                commands.len()
            );
            for &command in *commands {
                assert!(
                    seen.insert(command),
                    "command {command} is registered in more than one command group"
                );
            }
        }

        // Confirm every registered command appears in the generated TypeScript bindings
        // (which invoke each command by its snake_case Rust name via `TAURI_INVOKE("...")`).
        let bindings = create_builder()
            .export_str(typescript_exporter())
            .expect("export TypeScript bindings");
        for &command in &seen {
            let needle = format!("TAURI_INVOKE(\"{command}\"");
            assert!(
                bindings.contains(&needle),
                "exported bindings should invoke {command}"
            );
        }
    }
}
