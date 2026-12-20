//! Manual compaction shares the root operation gate and lossless notification receiver.
use serde_json::json;
use tokio::sync::mpsc;
use vertebrae_core::session::{
    CompactionEvent, CompactionState, CompletionStatus, HarnessError, HarnessEventPayloadV1, TurnId,
};

use super::{
    connection::{CodexConnection, NotificationMessage},
    outcome::TurnAccumulator,
    session::SessionState,
};
use crate::codex::{decode_notification, optional_string};

#[derive(Default)]
struct CompactionProgress {
    provider_turn: Option<String>,
    accumulator: TurnAccumulator,
    compacted: bool,
}

impl SessionState {
    pub(super) async fn compact(&self) -> Result<(), HarnessError> {
        if *self.closed_rx.borrow() {
            return Err(HarnessError::Operation("Codex session is closed".into()));
        }

        let connection = self.connection_for_turn().await?;
        let mut notifications = self.claim_notifications(&connection).await;
        let turn_id = TurnId::new(format!("{}:compact", self.root_session_id.as_str()));
        connection.begin_root_turn(turn_id.clone());

        let result = self
            .run_compaction(&connection, &mut notifications, &turn_id)
            .await;

        if result.is_err()
            && !*self.closed_rx.borrow()
            && let Some(provider_turn) = connection.root_turn_identity.active_provider_turn()
        {
            let _ = connection
                .request_with_timeout(
                    "turn/interrupt",
                    json!({"threadId": self.root_thread_id.as_str(), "turnId": provider_turn}),
                    self.config.cleanup_timeout,
                    None,
                )
                .await;
        }

        connection.finish_root_turn(&turn_id);
        let state = if result.is_ok() {
            CompactionState::Completed
        } else {
            CompactionState::Cleared
        };
        self.emit_compaction(state).await?;
        result
    }

    async fn run_compaction(
        &self,
        connection: &CodexConnection,
        notifications: &mut mpsc::Receiver<NotificationMessage>,
        turn_id: &TurnId,
    ) -> Result<(), HarnessError> {
        connection
            .request_with_timeout(
                "thread/compact/start",
                json!({"threadId": self.root_thread_id.as_str()}),
                self.config.request_timeout,
                None,
            )
            .await?;
        self.emit_compaction(CompactionState::Active).await?;

        let mut closed = self.closed_rx.clone();
        let mut connection_closed = connection.closed.subscribe();
        let mut state = CompactionProgress::default();

        loop {
            let notification = tokio::select! {
                biased;
                _ = closed.changed() => {
                    return Err(HarnessError::Operation("Codex session closed during compaction".into()));
                }
                notification = notifications.recv() => {
                    notification.ok_or_else(|| HarnessError::Operation("Codex notification stream closed".into()))?
                }
                _ = connection_closed.changed() => {
                    return Err(HarnessError::Operation("Codex connection closed during compaction".into()));
                }
            };

            if self
                .handle_compaction_notification(connection, turn_id, notification, &mut state)
                .await?
            {
                return Ok(());
            }
        }
    }

    async fn handle_compaction_notification(
        &self,
        connection: &CodexConnection,
        turn_id: &TurnId,
        notification: NotificationMessage,
        state: &mut CompactionProgress,
    ) -> Result<bool, HarnessError> {
        let params = &notification.params;
        if optional_string(params, &["/threadId"]).as_deref() != Some(self.root_thread_id.as_str())
        {
            return Ok(false);
        }

        let actual_turn = optional_string(params, &["/turnId", "/turn/id"]);
        if notification.method == "turn/started" {
            if let Some(id) = actual_turn {
                connection.bind_root_turn(&id, turn_id.clone());
                state.provider_turn = Some(id);
            }
            return Ok(false);
        }

        if state
            .provider_turn
            .as_ref()
            .zip(actual_turn.as_ref())
            .is_some_and(|(expected, actual)| actual != expected)
        {
            return Ok(false);
        }

        if notification.method == "error" {
            let msg = optional_string(params, &["/error/message", "/message"])
                .unwrap_or_else(|| "Codex compaction failed".into());
            return Err(HarnessError::Operation(msg));
        }

        if state.provider_turn.is_some()
            && actual_turn == state.provider_turn
            && notification.method == "item/completed"
            && params
                .pointer("/item/type")
                .and_then(serde_json::Value::as_str)
                == Some("contextCompaction")
        {
            state.compacted = true;
        }

        let relevant = notification.method == "thread/tokenUsage/updated"
            || (notification.method == "turn/completed" && state.provider_turn.is_some());
        if !relevant {
            return Ok(false);
        }

        self.project_compaction_notification(notification, state)
            .await
    }

    async fn project_compaction_notification(
        &self,
        notification: NotificationMessage,
        state: &mut CompactionProgress,
    ) -> Result<bool, HarnessError> {
        let decoded = decode_notification(notification.method, notification.params)
            .map_err(HarnessError::Operation)?;
        let Some(outcome) = self
            .process_notification(
                decoded,
                state.provider_turn.as_deref(),
                None,
                &mut state.accumulator,
            )
            .await?
        else {
            return Ok(false);
        };

        if outcome.status == CompletionStatus::Completed && state.compacted {
            Ok(true)
        } else {
            Err(HarnessError::Operation(outcome.error.unwrap_or_else(
                || "Codex compaction did not complete".into(),
            )))
        }
    }

    async fn emit_compaction(&self, state: CompactionState) -> Result<(), HarnessError> {
        self.sink
            .emit_snapshot(
                self.root_stream_id.clone(),
                self.root_correlation(None, None),
                HarnessEventPayloadV1::Compaction(CompactionEvent {
                    state,
                    trigger: Some("manual".into()),
                    pre_tokens: None,
                }),
            )
            .await
    }
}
