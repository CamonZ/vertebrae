//! Thin Tauri IPC forwarding layer delegating chat catalog operations to
//! `vertebrae_chat_runtime::account_catalog` backed by `vtb-daemon` UDS RPC.

use super::{AppState, CommandError};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;
use vertebrae_chat_runtime::account_catalog::{
    self as ac, CatalogContext, CatalogProject, CatalogSideEffects, Classification,
    ClassificationTarget, LocalChatProjectHistory, LocalChatSessionIndexEntry, ReviewThread,
};

#[derive(Clone, Debug, Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadChanged {
    pub project_id: String,
    pub thread_id: Uuid,
    pub thread: Option<ReviewThread>,
}

#[derive(Clone, Debug, Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadCatalogRecovered {
    pub project_id: String,
}

#[derive(Clone, Debug, Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadCatalogRecoveryNeeded {
    pub project_id: String,
}

pub(crate) fn init_transport() {
    ac::register_socket_resolver(|| {
        crate::local_chat::uds_bridge::resolve_daemon_socket_path().ok()
    });
}

pub(super) fn err(e: ac::CommandError) -> CommandError {
    CommandError { message: e.message }
}

pub(crate) fn root_dir() -> Option<std::path::PathBuf> {
    crate::local_daemon::worktree_directory()
}

pub(crate) fn projects(s: &AppState) -> Vec<CatalogProject> {
    s.project_config
        .get_projects()
        .into_iter()
        .map(|p| CatalogProject {
            project_id: p.project_id,
            slug: p.slug,
            path: p.path,
        })
        .collect()
}

pub(crate) fn ctx(s: &AppState) -> CatalogContext<'_> {
    CatalogContext {
        client: &s.sacrum_client,
        projects: projects(s),
        root: root_dir(),
    }
}

pub(crate) fn emit<R: tauri::Runtime>(app: &AppHandle<R>, fx: CatalogSideEffects) {
    for c in fx.thread_changes {
        let _ = app.emit(
            "review-thread-changed",
            ReviewThreadChanged {
                project_id: c.project_id,
                thread_id: c.thread_id,
                thread: c.thread,
            },
        );
    }
    for project_id in fx.recovered_projects {
        let _ = app.emit(
            "review-thread-catalog-recovered",
            ReviewThreadCatalogRecovered { project_id },
        );
    }
}

pub(crate) async fn load_classifications(
    s: &AppState,
    path: &str,
    id: &str,
) -> Result<(ClassificationTarget, Vec<Classification>), CommandError> {
    ctx(s).load_classifications(path, id).await.map_err(err)
}

#[tauri::command]
#[specta::specta]
pub async fn export_local_chat_catalog_diagnostic(
    state: State<'_, AppState>,
) -> Result<String, CommandError> {
    ctx(&state).export_diagnostic().await.map_err(err)
}

#[tauri::command]
#[specta::specta]
pub async fn load_local_chat_project_history(
    state: State<'_, AppState>,
    project_id: String,
    include_completed: bool,
) -> Result<LocalChatProjectHistory, CommandError> {
    ctx(&state)
        .load_history(project_id, include_completed)
        .await
        .map_err(err)
}

#[tauri::command]
#[specta::specta]
pub async fn load_cached_local_chat_project_exclusions(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<String>, CommandError> {
    ctx(&state).load_exclusions(project_id).await.map_err(err)
}

#[tauri::command]
#[specta::specta]
pub async fn move_local_chat(
    state: State<'_, AppState>,
    chat_id: String,
    source_path: String,
    destination_id: String,
    mutation_id: String,
) -> Result<Vec<LocalChatSessionIndexEntry>, CommandError> {
    ctx(&state)
        .move_chat(chat_id, source_path, destination_id, mutation_id)
        .await
        .map_err(err)
}
