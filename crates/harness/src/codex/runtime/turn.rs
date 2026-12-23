use std::sync::Arc;

use crate::runtime::{TraceRecord, TraceSource, trace};
use serde_json::{Value, json};
use tokio::sync::{OwnedMutexGuard, mpsc, watch};
use vertebrae_core::session::{
    CompletionStatus, HarnessError, HarnessEventPayloadV1, RunId, SendTurnRequest, TurnId,
    TurnInput, TurnInputProvenance, TurnOutcome, TurnStarted,
};

use super::connection::{CodexConnection, NotificationMessage, is_draining};
use super::outcome::{TurnAccumulator, cancelled_outcome, validate_structured_output};
use super::projection::summary;
use super::session::{RecoveredTurn, SessionState};

use crate::codex::{decode_notification, required_string};

struct ActiveTurn {
    connection: Arc<CodexConnection>,
    provider_turn: String,
    normalized_turn: TurnId,
    notifications: OwnedMutexGuard<mpsc::Receiver<NotificationMessage>>,
    connection_closed: watch::Receiver<Option<String>>,
    accumulator: TurnAccumulator,
}

impl ActiveTurn {
    async fn next_notification(
        &mut self,
        session: &SessionState,
    ) -> Result<Option<TurnOutcome>, HarnessError> {
        tokio::select! {
            biased;
            notification = self.notifications.recv() => match notification {
                Some(notification) => {
                    let notification = decode_notification(notification.method, notification.params)
                        .map_err(HarnessError::Operation)?;
                    session
                        .process_notification(
                            notification,
                            Some(&self.provider_turn),
                            Some(&self.normalized_turn),
                            &mut self.accumulator,
                        )
                        .await
                }
                None => Err(HarnessError::Operation(
                    "Codex notification stream closed".into(),
                )),
            },
            closed = self.connection_closed.changed() => {
                if closed.is_ok()
                    && let Some(error) = self.connection_closed.borrow().clone()
                {
                    return Err(HarnessError::Operation(error));
                }
                Err(HarnessError::Operation(
                    "Codex connection closed without a reason".into(),
                ))
            }
        }
    }

    async fn wait_for_terminal(
        &mut self,
        session: &SessionState,
    ) -> Result<TurnOutcome, HarnessError> {
        loop {
            if let Some(outcome) = self.next_notification(session).await? {
                return Ok(outcome);
            }
        }
    }
}

impl SessionState {
    pub(super) async fn execute_turn(
        &self,
        request: SendTurnRequest,
        run_id: Option<RunId>,
        provenance: TurnInputProvenance,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<TurnOutcome, HarnessError> {
        let turn_id = request.turn_id.clone();
        let validation_schema = request.output_schema.clone();
        let cancel_status = if run_id.is_none() {
            CompletionStatus::Interrupted
        } else {
            CompletionStatus::Cancelled
        };

        self.trace_turn_requested(&turn_id, &request.content);
        let correlation = self.root_correlation(Some(turn_id.clone()), run_id.clone());
        self.sink
            .emit_snapshot(
                self.root_stream_id.clone(),
                correlation.clone(),
                HarnessEventPayloadV1::TurnStarted(TurnStarted {
                    input_summary: summary(&request.content),
                }),
            )
            .await?;

        let result = self
            .run_turn_body(request, run_id.clone(), provenance, cancel_rx)
            .await;

        self.connection().finish_root_turn(&turn_id);
        let result = match result {
            Ok(outcome) => outcome,
            Err(_error) if *self.closed_rx.borrow() => cancelled_outcome(cancel_status, None),
            Err(error) => crate::runtime::outcome::failed_outcome(error.to_string()),
        };
        let result = validate_structured_output(result, validation_schema.as_ref());

        if run_id.is_none() {
            self.sink
                .emit_snapshot(
                    self.root_stream_id.clone(),
                    self.root_correlation(Some(turn_id.clone()), None),
                    HarnessEventPayloadV1::TurnFinished(result.clone()),
                )
                .await?;
        }
        self.trace_turn_finished(&turn_id, &result);
        Ok(result)
    }

    async fn run_turn_body(
        &self,
        request: SendTurnRequest,
        run_id: Option<RunId>,
        provenance: TurnInputProvenance,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<TurnOutcome, HarnessError> {
        let SendTurnRequest {
            turn_id,
            content,
            output_schema,
            settings,
        } = request;
        let cancel_status = if run_id.is_none() {
            CompletionStatus::Interrupted
        } else {
            CompletionStatus::Cancelled
        };

        let correlation = self.root_correlation(Some(turn_id.clone()), run_id.clone());
        self.sink
            .emit_snapshot(
                self.root_stream_id.clone(),
                correlation,
                HarnessEventPayloadV1::TurnInput(TurnInput {
                    thread_id: self.root_thread_id.clone(),
                    run_id,
                    content: content.clone(),
                    provenance,
                }),
            )
            .await?;

        if *cancel_rx.borrow() {
            return Ok(cancelled_outcome(CompletionStatus::Cancelled, None));
        }

        let Some(active) = self
            .start_provider_turn(&turn_id, &content, output_schema, settings)
            .await?
        else {
            return Ok(cancelled_outcome(cancel_status, None));
        };

        self.drive_active_turn(active, cancel_status, cancel_rx)
            .await
    }

    async fn start_provider_turn(
        &self,
        turn_id: &TurnId,
        content: &str,
        output_schema: Option<Value>,
        settings: vertebrae_core::session::TurnSettings,
    ) -> Result<Option<ActiveTurn>, HarnessError> {
        let mut params = json!({
            "threadId": self.root_thread_id.as_str(),
            "input": [{"type": "text", "text": content}],
        });
        if let Some(schema) = output_schema {
            params["outputSchema"] = schema;
        }

        let mut candidate = self
            .turn_overrides
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let previous_model = candidate.model.clone();
        candidate.record(settings);
        candidate.write_params(&mut params);

        let (connection, response, notifications, connection_closed) =
            self.send_turn_start(turn_id, &params).await?;
        let response = match response {
            Ok(response) => response,
            Err(_) if *self.closed_rx.borrow() => return Ok(None),
            Err(error) => {
                if let Some(reconciled) = self.reconcile_unacked_turn_start(turn_id).await {
                    reconciled
                } else {
                    return Err(error);
                }
            }
        };

        let provider_turn = required_string(
            response.get("turn").unwrap_or(&response),
            &["/id", "/turn/id"],
            "turn/start response turn id",
        )
        .map_err(HarnessError::Operation)?;
        let confirmed_model = candidate.model.clone();
        *self
            .turn_overrides
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = candidate;

        self.record_turn_accepted(turn_id, &provider_turn, previous_model, confirmed_model)
            .await?;

        Ok(Some(ActiveTurn {
            connection,
            provider_turn,
            normalized_turn: turn_id.clone(),
            notifications,
            connection_closed,
            accumulator: TurnAccumulator::default(),
        }))
    }

    async fn record_turn_accepted(
        &self,
        turn_id: &TurnId,
        provider_turn: &str,
        previous_model: Option<String>,
        confirmed_model: Option<String>,
    ) -> Result<(), HarnessError> {
        self.accepted_provider_turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(provider_turn.to_string());
        if confirmed_model != previous_model {
            self.sink
                .emit_snapshot(
                    self.root_stream_id.clone(),
                    self.root_correlation(None, None),
                    HarnessEventPayloadV1::SessionStarted(
                        vertebrae_core::session::SessionStarted {
                            provider: "openai".into(),
                            model: confirmed_model,
                            provider_resume_id: Some(
                                vertebrae_core::session::ProviderResumeId::new(
                                    self.root_thread_id.as_str(),
                                ),
                            ),
                            speed_tier_status: None,
                            tools: Vec::new(),
                        },
                    ),
                )
                .await?;
        }

        log::info!(
            "[Codex] turn/start accepted requested_turn_id={turn_id} provider_turn_id={provider_turn}"
        );
        trace(
            TraceSource::Codex,
            TraceRecord {
                session_id: Some(self.root_session_id.as_str()),
                kind: "turn.accepted",
                direction: "provider_to_harness",
                turn_id: Some(turn_id.as_str()),
                state: "awaiting_provider",
                detail: Some(&format!("provider_turn_id={provider_turn}")),
                payload: None,
            },
        );
        Ok(())
    }

    async fn send_turn_start(
        &self,
        turn_id: &TurnId,
        params: &Value,
    ) -> Result<
        (
            Arc<CodexConnection>,
            Result<Value, HarnessError>,
            OwnedMutexGuard<mpsc::Receiver<NotificationMessage>>,
            watch::Receiver<Option<String>>,
        ),
        HarnessError,
    > {
        let mut connection = self.connection_for_turn().await?;
        let mut retried_drain = false;
        loop {
            let notifications = self.claim_notifications(&connection).await;
            let connection_closed = connection.closed.subscribe();
            connection.begin_root_turn(turn_id.clone());
            let response = connection
                .request_with_timeout(
                    "turn/start",
                    params.clone(),
                    self.config.request_timeout,
                    Some(turn_id.clone()),
                )
                .await;
            match response {
                Err(error) if is_draining(&error) && !retried_drain => {
                    retried_drain = true;
                    connection.finish_root_turn(turn_id);
                    drop(notifications);
                    connection.close().await;
                    connection = self.reconnect().await?;
                }
                response => return Ok((connection, response, notifications, connection_closed)),
            }
        }
    }

    /// Reconcile an unacknowledged `turn/start` via `thread/read(includeTurns: true)`
    /// without ever re-sending `turn/start`.
    async fn reconcile_unacked_turn_start(&self, turn_id: &TurnId) -> Option<Value> {
        let seen_turns = self
            .accepted_provider_turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let connection = self.reconnect().await.ok()?;
        let snapshot = connection
            .request_with_timeout(
                "thread/read",
                json!({
                    "threadId": self.root_thread_id.as_str(),
                    "includeTurns": true,
                }),
                self.config.request_timeout,
                Some(turn_id.clone()),
            )
            .await
            .ok()?;
        extract_unseen_provider_turn(&snapshot, &seen_turns)
    }

    async fn drive_active_turn(
        &self,
        mut active: ActiveTurn,
        cancel_status: CompletionStatus,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<TurnOutcome, HarnessError> {
        let mut session_closed = self.closed_rx.clone();
        loop {
            if *session_closed.borrow() {
                return Ok(cancelled_outcome(cancel_status, active.accumulator.usage));
            }
            tokio::select! {
                changed = session_closed.changed() => {
                    if changed.is_ok() && *session_closed.borrow() {
                        return Ok(cancelled_outcome(cancel_status, active.accumulator.usage));
                    }
                }
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && *cancel_rx.borrow() {
                        return self.interrupt_active_turn(&mut active, cancel_status).await;
                    }
                }
                outcome = active.next_notification(self) => match outcome {
                    Ok(Some(outcome)) => return Ok(outcome),
                    Ok(None) => {}
                    Err(error) if active.connection.is_closed() && !*session_closed.borrow() => {
                        if let Some(outcome) = self.recover_active_turn(&mut active, error).await? {
                            return Ok(outcome);
                        }
                    }
                    Err(error) => return Err(error),
                },
            }
        }
    }

    async fn interrupt_active_turn(
        &self,
        active: &mut ActiveTurn,
        cancel_status: CompletionStatus,
    ) -> Result<TurnOutcome, HarnessError> {
        let connection = Arc::clone(&active.connection);
        let interrupt_params = json!({
            "threadId": self.root_thread_id.as_str(),
            "turnId": active.provider_turn,
        });
        let provider_terminal = tokio::time::timeout(self.config.terminal_exit_timeout, async {
            tokio::select! {
                outcome = active.wait_for_terminal(self) => outcome,
                _ = connection.request_no_wait("turn/interrupt", interrupt_params) => {
                    active.wait_for_terminal(self).await
                }
            }
        })
        .await;

        match provider_terminal {
            Ok(result) => result,
            Err(_) => Ok(cancelled_outcome(
                cancel_status,
                active.accumulator.usage.clone(),
            )),
        }
    }

    async fn recover_active_turn(
        &self,
        active: &mut ActiveTurn,
        error: HarnessError,
    ) -> Result<Option<TurnOutcome>, HarnessError> {
        let lost = active
            .connection
            .closed
            .borrow()
            .clone()
            .unwrap_or_else(|| error.to_string());
        match self
            .recover_turn(
                &active.provider_turn,
                &active.normalized_turn,
                &mut active.accumulator,
            )
            .await
            .map_err(|recovery| {
                HarnessError::Operation(format!(
                    "{lost}; reconciling the turn after reattaching failed: {recovery}"
                ))
            })? {
            RecoveredTurn::Finished(outcome) => Ok(Some(*outcome)),
            RecoveredTurn::Running(reattached) => {
                active.notifications = self.claim_notifications(&reattached).await;
                active.connection_closed = reattached.closed.subscribe();
                active.connection = reattached;
                Ok(None)
            }
        }
    }

    fn trace_turn_requested(&self, turn_id: &TurnId, content: &str) {
        trace(
            TraceSource::Codex,
            TraceRecord {
                session_id: Some(self.root_session_id.as_str()),
                kind: "turn.requested",
                direction: "internal",
                turn_id: Some(turn_id.as_str()),
                state: "starting",
                detail: Some(&format!("content_len={}", content.len())),
                payload: Some(content),
            },
        );
    }

    fn trace_turn_finished(&self, turn_id: &TurnId, result: &TurnOutcome) {
        log::info!(
            "[Codex] turn finished turn_id={turn_id} status={:?} result_text_len={}",
            result.status,
            result.result_text.as_deref().map_or(0, str::len)
        );
        trace(
            TraceSource::Codex,
            TraceRecord {
                session_id: Some(self.root_session_id.as_str()),
                kind: "turn.finished",
                direction: "provider_to_harness",
                turn_id: Some(turn_id.as_str()),
                state: "idle",
                detail: Some(&format!(
                    "status={:?}; error={:?}",
                    result.status, result.error
                )),
                payload: result.result_text.as_deref(),
            },
        );
    }

    pub(super) async fn steer_turn(
        &self,
        turn_id: &TurnId,
        content: String,
    ) -> Result<TurnId, HarnessError> {
        if content.trim().is_empty() {
            return Err(HarnessError::InvalidRequest(
                "Steering requires a message".into(),
            ));
        }
        if *self.closed_rx.borrow() {
            return Err(HarnessError::InvalidRequest(
                "Codex session has ended".into(),
            ));
        }
        let connection = self.connection();
        let provider_turn = connection
            .root_turn_identity
            .provider_turn_for(turn_id)
            .ok_or_else(|| {
                HarnessError::InvalidRequest(
                    "The requested turn is no longer active or is still starting".into(),
                )
            })?;
        let input_id = format!("steer:{}", uuid::Uuid::new_v4());
        let response = connection
            .request_with_timeout(
                "turn/steer",
                json!({
                    "threadId": self.root_thread_id.as_str(),
                    "expectedTurnId": provider_turn,
                    "clientUserMessageId": input_id,
                    "input": [{"type": "text", "text": content, "text_elements": []}],
                }),
                self.config.request_timeout,
                None,
            )
            .await?;
        if response["turnId"].as_str() != Some(&provider_turn) {
            return Err(HarnessError::Operation(
                "Codex did not confirm the requested turn".into(),
            ));
        }
        Ok(turn_id.clone())
    }
}

fn extract_unseen_provider_turn(
    snapshot: &Value,
    seen_turns: &std::collections::HashSet<String>,
) -> Option<Value> {
    let turns = snapshot
        .pointer("/thread/turns")
        .or_else(|| snapshot.pointer("/turns"))
        .and_then(Value::as_array)?;
    let latest = turns.last()?;
    let provider_turn_id = latest.get("id").and_then(Value::as_str)?;
    if seen_turns.contains(provider_turn_id) {
        return None;
    }
    Some(json!({ "turn": { "id": provider_turn_id } }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn reconcile_accepts_strictly_new_provider_turn() {
        let seen = HashSet::from(["turn-1".to_string()]);
        let snapshot = json!({
            "thread": {
                "turns": [
                    { "id": "turn-1" },
                    { "id": "turn-2" }
                ]
            }
        });
        let reconciled = extract_unseen_provider_turn(&snapshot, &seen);
        assert_eq!(reconciled, Some(json!({ "turn": { "id": "turn-2" } })));
    }

    #[test]
    fn reconcile_rejects_already_seen_prior_turn() {
        let seen = HashSet::from(["turn-1".to_string()]);
        let snapshot = json!({
            "thread": {
                "turns": [
                    { "id": "turn-1" }
                ]
            }
        });
        assert_eq!(extract_unseen_provider_turn(&snapshot, &seen), None);
    }
}
