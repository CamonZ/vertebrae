//! Thin Tauri command wrappers delegating tool activity analysis and
//! classification to the Tauri-free `vertebrae-chat-intelligence` crate.

use super::{AppState, CommandError};
use vertebrae_syntax::{ActivityAnalysis, ActivityInput};

fn invalid(message: &str) -> CommandError {
    CommandError {
        message: message.into(),
    }
}

/// Publish syntax independently of optional decision inference.
#[tauri::command]
#[specta::specta]
pub async fn analyze_tool_activities(
    calls: Vec<ActivityInput>,
) -> Result<Vec<Option<ActivityAnalysis>>, CommandError> {
    vertebrae_chat_intelligence::tool_activity::analyze_tool_activities(calls)
        .await
        .map_err(Into::into)
}

/// Classify syntax-separated invocations using the configured decision role.
#[tauri::command]
#[specta::specta]
pub async fn classify_tool_operations(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    commands: Vec<String>,
    project_path: Option<String>,
    session_id: Option<String>,
) -> Result<Vec<Vec<String>>, CommandError> {
    let result = classify_scoped(&app, &state, commands, project_path, session_id).await;
    if let Err(error) = &result {
        tracing::debug!(reason = %error.message, "Tool activity classification unavailable");
    }
    result
}

async fn classify_scoped(
    app: &tauri::AppHandle,
    state: &AppState,
    commands: Vec<String>,
    project_path: Option<String>,
    session_id: Option<String>,
) -> Result<Vec<Vec<String>>, CommandError> {
    vertebrae_chat_intelligence::tool_activity::validate_commands(&commands)?;
    let _admission = vertebrae_chat_intelligence::tool_activity::try_acquire_admission()?;
    let config = tokio::task::spawn_blocking(vertebrae_sacrum_client::load_config_file)
        .await
        .map_err(|_| invalid("Could not load decision settings."))?
        .map_err(|_| invalid("Could not load decision settings."))?;
    let (Some(project_path), Some(session_id)) = (project_path, session_id) else {
        return vertebrae_chat_intelligence::tool_activity::classify_cached(config, commands)
            .await
            .map_err(Into::into);
    };
    let (target, persisted) =
        super::catalog_adapter::load_classifications(state, &project_path, &session_id).await?;
    let (output, additions) =
        vertebrae_chat_intelligence::tool_activity::classify_durable(config, commands, persisted)
            .await?;
    if !additions.is_empty() {
        let fx = target
            .store(&super::catalog_adapter::ctx(state), additions)
            .await
            .map_err(|e| CommandError { message: e.message })?;
        super::catalog_adapter::emit(app, fx);
    }
    Ok(output)
}
