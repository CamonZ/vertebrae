//! Thin Tauri command wrapper delegating turn-end attention classification to
//! the Tauri-free `vertebrae-chat-intelligence` crate.

use super::{AppState, CommandError};
use vertebrae_chat_intelligence::attention::{self, TurnJudge};
pub use vertebrae_chat_intelligence::attention::{TurnAttention, TurnAttentionInput};

/// Judge a completed root turn, reusing the chat catalog's stored answer for
/// it. Model problems never fail the command: they fall back to your-turn
/// with a diagnostic under the `chat_attention` log target.
#[tauri::command]
#[specta::specta]
pub async fn classify_chat_turn_attention(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    input: TurnAttentionInput,
) -> Result<TurnAttention, CommandError> {
    attention::validate_turn_key(&input.turn_key)?;
    let config = tokio::task::spawn_blocking(vertebrae_sacrum_client::load_config_file)
        .await
        .ok()
        .and_then(Result::ok);
    let Some(config) = config else {
        tracing::warn!(target: attention::LOG_TARGET, event = "fallback", reason = "settings_unavailable");
        return Ok(if input.allow_inference {
            TurnAttention::YourTurn
        } else {
            TurnAttention::Undecided
        });
    };
    let fingerprint = attention::fingerprint(&config)?;

    // The durable record is optional: without a catalog the answer still counts.
    let persisted = match &input.project_path {
        Some(project_path) => {
            super::catalog_adapter::load_classifications(&state, project_path, &input.session_id)
                .await
                .ok()
        }
        None => None,
    };

    let judge = match attention::decision_judge(&config) {
        Ok(judge) => judge,
        Err(error) => {
            tracing::warn!(target: attention::LOG_TARGET, event = "fallback", reason = %attention::failure(&error));
            None
        }
    };
    let judgement = attention::judge_turn(
        judge.as_ref().map(|j| j as &dyn TurnJudge),
        &fingerprint,
        (&input.turn_key, &input.message),
        persisted
            .as_ref()
            .map_or(&[], |(_, entries)| entries.as_slice()),
        input.allow_inference,
    )
    .await;

    if let (Some(record), Some((target, _))) = (judgement.store, persisted) {
        match target
            .store(&super::catalog_adapter::ctx(&state), vec![record])
            .await
        {
            Ok(fx) => super::catalog_adapter::emit(&app, fx),
            Err(_) => {
                tracing::warn!(target: attention::LOG_TARGET, event = "store_failed", chat_id = %input.session_id);
            }
        }
    }
    Ok(judgement.attention)
}
