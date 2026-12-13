use crate::runtime::{TraceRecord, TraceSource, trace};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use vertebrae_core::session::{
    CompletionStatus, HarnessError, HarnessEventPayloadV1, RunId, TurnId, TurnInput,
    TurnInputProvenance, TurnOutcome, TurnStarted,
};

use super::connection::{NotificationMessage, is_draining};
use super::outcome::{TurnAccumulator, cancelled_outcome, validate_structured_output};
use super::projection::summary;
use super::session::{RecoveredTurn, SessionState};

use crate::codex::{decode_notification, required_string};

impl SessionState {
    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(super) async fn execute_turn(
        &self,
        request: vertebrae_core::session::SendTurnRequest,
        run_id: Option<RunId>,
        provenance: TurnInputProvenance,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<TurnOutcome, HarnessError> {
        let vertebrae_core::session::SendTurnRequest {
            turn_id,
            content,
            output_schema,
            settings,
        } = request;
        let content_len = content.len();
        trace(
            TraceSource::Codex,
            TraceRecord {
                session_id: Some(self.root_session_id.as_str()),
                kind: "turn.requested",
                direction: "internal",
                turn_id: Some(turn_id.as_str()),
                state: "starting",
                detail: Some(&format!("content_len={content_len}")),
                payload: Some(&content),
            },
        );
        let mut session_closed = self.closed_rx.clone();
        let correlation = self.root_correlation(Some(turn_id.clone()), run_id.clone());
        self.sink
            .emit_snapshot(
                self.root_stream_id.clone(),
                correlation.clone(),
                HarnessEventPayloadV1::TurnStarted(TurnStarted {
                    input_summary: summary(&content),
                }),
            )
            .await?;
        let validation_schema = output_schema.clone();
        let result = async {
            self.sink.emit_snapshot(self.root_stream_id.clone(),correlation,HarnessEventPayloadV1::TurnInput(TurnInput {
                    thread_id: self.root_thread_id.clone(),
                    run_id: run_id.clone(),
                    content: content.clone(),
                    provenance,
                }))
            .await?;
            if *cancel_rx.borrow() {
                return Ok(cancelled_outcome(CompletionStatus::Cancelled, None));
            }

            let mut params = json!({"threadId": self.root_thread_id.as_str(), "input": [{"type":"text", "text": content}]});
            if let Some(schema) = output_schema {
                params["outputSchema"] = schema;
            }
            let mut candidate = self.turn_overrides
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let previous_model = candidate.model.clone();
            candidate.record(settings);
            candidate.write_params(&mut params);
            let mut connection = self.connection_for_turn().await?;
            let mut retried_drain = false;
            let (response, mut notifications, mut connection_closed) = loop {
                // There is one lossless receiver per connection. Holding it
                // for the duration of a root turn also makes the single
                // root-turn gate explicit: every notification is consumed
                // exactly once, while the websocket reader applies
                // backpressure to the provider instead of dropping messages
                // from a broadcast ring.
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
                        connection.finish_root_turn(&turn_id);
                        drop(notifications);
                        connection.close().await;
                        connection = self.reconnect().await?;
                    }
                    response => break (response, notifications, connection_closed),
                }
            };
            let response = match response {
                Ok(response) => response,
                Err(_error) if *session_closed.borrow() => {
                    return Ok(cancelled_outcome(
                        if run_id.is_none() {
                            CompletionStatus::Interrupted
                        } else {
                            CompletionStatus::Cancelled
                        },
                        None,
                    ));
                }
                Err(error) => return Err(error),
            };
            let provider_turn = required_string(
                response.get("turn").unwrap_or(&response),
                &["/id", "/turn/id"],
                "turn/start response turn id",
            )
            .map_err(HarnessError::Operation)?;
            let confirmed_model = candidate.model.clone();
            *self.turn_overrides
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = candidate;
            // Refresh session metadata only after provider acceptance, using
            // the same snapshot event used by Claude's repeated system/init.
            if confirmed_model != previous_model {
                self.sink.emit_snapshot(self.root_stream_id.clone(),self.root_correlation(None, None),HarnessEventPayloadV1::SessionStarted(vertebrae_core::session::SessionStarted {
                        provider: "openai".into(),
                        model: confirmed_model,
                        provider_resume_id: Some(vertebrae_core::session::ProviderResumeId::new(self.root_thread_id.as_str())),
                        speed_tier_status: None,
                        tools: Vec::new(),
                    }))
                .await?;
            }
            log::info!(
                "[Codex] turn/start accepted requested_turn_id={} provider_turn_id={provider_turn}",
                turn_id
            );
            trace(TraceSource::Codex,TraceRecord{session_id: Some(self.root_session_id.as_str()),kind: "turn.accepted",direction: "provider_to_harness",turn_id: Some(turn_id.as_str()),state: "awaiting_provider",detail: Some(&format!("provider_turn_id={provider_turn}")),payload: None});
            let mut accumulator = TurnAccumulator::default();
            let outcome = loop {
                if *session_closed.borrow() {
                    break cancelled_outcome(
                        if run_id.is_none() {
                            CompletionStatus::Interrupted
                        } else {
                            CompletionStatus::Cancelled
                        },
                        accumulator.usage,
                    );
                }
                tokio::select! {
                    changed = session_closed.changed() => {
                        if changed.is_ok() && *session_closed.borrow() {
                            break cancelled_outcome(
                                if run_id.is_none() {
                                    CompletionStatus::Interrupted
                                } else {
                                    CompletionStatus::Cancelled
                                },
                                accumulator.usage,
                            );
                        }
                    }
                    changed = cancel_rx.changed() => {
                        if changed.is_ok() && *cancel_rx.borrow() {
                            let provider_terminal = tokio::time::timeout(
                                self.config.terminal_exit_timeout,
                                async {
                                    tokio::select! {
                                        outcome = self.wait_for_provider_terminal(
                                            &provider_turn,
                                            &turn_id,
                                            &mut notifications,
                                            &mut connection_closed,
                                            &mut accumulator,
                                        ) => outcome,
                                        _ = connection.request_no_wait(
                                            "turn/interrupt",
                                            json!({"threadId": self.root_thread_id.as_str(), "turnId": provider_turn}),
                                        ) => self.wait_for_provider_terminal(
                                            &provider_turn,
                                            &turn_id,
                                            &mut notifications,
                                            &mut connection_closed,
                                            &mut accumulator,
                                        ).await,
                                    }
                                },
                            )
                            .await;
                            break match provider_terminal {
                                Ok(result) => result?,
                                Err(_) => cancelled_outcome(
                                    if run_id.is_none() {
                                        CompletionStatus::Interrupted
                                    } else {
                                        CompletionStatus::Cancelled
                                    },
                                    accumulator.usage,
                                ),
                            };
                        }
                    }
                    outcome = self.next_provider_notification(
                        &provider_turn,
                        &turn_id,
                        &mut notifications,
                        &mut connection_closed,
                        &mut accumulator,
                    ) => {
                        match outcome {
                            Ok(Some(outcome)) => break outcome,
                            Ok(None) => {}
                            Err(error) if connection.is_closed() && !*session_closed.borrow() => {
                                let lost = connection
                                    .closed
                                    .borrow()
                                    .clone()
                                    .unwrap_or_else(|| error.to_string());
                                match self
                                    .recover_turn(&provider_turn, &turn_id, &mut accumulator)
                                    .await
                                    .map_err(|recovery| {
                                        HarnessError::Operation(format!(
                                            "{lost}; reconciling the turn after reattaching failed: {recovery}"
                                        ))
                                    })?
                                {
                                    RecoveredTurn::Finished(outcome) => break *outcome,
                                    RecoveredTurn::Running(reattached) => {
                                        notifications = self.claim_notifications(&reattached).await;
                                        connection_closed = reattached.closed.subscribe();
                                        connection = reattached;
                                    }
                                }
                            }
                            Err(error) => return Err(error),
                        }
                    }
                }
            };
            Ok::<_, HarnessError>(outcome)
        }
        .await;
        self.connection().finish_root_turn(&turn_id);
        let result = match result {
            Ok(outcome) => outcome,
            // Session shutdown closes the connection after publishing the
            // closed signal. Both notifications can therefore become ready
            // in the same select, and the connection error may win even
            // though shutdown is the cause of the interruption.
            Err(_error) if *self.closed_rx.borrow() => cancelled_outcome(
                if run_id.is_none() {
                    CompletionStatus::Interrupted
                } else {
                    CompletionStatus::Cancelled
                },
                None,
            ),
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
        log::info!(
            "[Codex] turn finished turn_id={} status={:?} result_text_len={}",
            turn_id,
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
        Ok(result)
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

    #[expect(
        clippy::too_many_arguments,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(super) async fn next_provider_notification(
        &self,
        provider_turn: &str,
        normalized_turn: &TurnId,
        notifications: &mut mpsc::Receiver<NotificationMessage>,
        connection_closed: &mut watch::Receiver<Option<String>>,
        accumulator: &mut TurnAccumulator,
    ) -> Result<Option<TurnOutcome>, HarnessError> {
        tokio::select! {
            // Prefer a terminal notification already buffered ahead of a
            // connection close observed in the same poll.
            biased;
            notification = notifications.recv() => match notification {
                Some(notification) => {
                    let notification = decode_notification(notification.method, notification.params)
                        .map_err(HarnessError::Operation)?;
                    self.process_notification(
                        notification,
                        Some(provider_turn),
                        Some(normalized_turn),
                        accumulator,
                    ).await
                }
                None => Err(HarnessError::Operation(
                    "Codex notification stream closed".into(),
                )),
            },
            closed = connection_closed.changed() => {
                if closed.is_ok()
                    && let Some(error) = connection_closed.borrow().clone()
                {
                    return Err(HarnessError::Operation(error));
                }
                Err(HarnessError::Operation("Codex connection closed without a reason".into()))
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(super) async fn wait_for_provider_terminal(
        &self,
        provider_turn: &str,
        normalized_turn: &TurnId,
        notifications: &mut mpsc::Receiver<NotificationMessage>,
        connection_closed: &mut watch::Receiver<Option<String>>,
        accumulator: &mut TurnAccumulator,
    ) -> Result<TurnOutcome, HarnessError> {
        loop {
            if let Some(outcome) = self
                .next_provider_notification(
                    provider_turn,
                    normalized_turn,
                    notifications,
                    connection_closed,
                    accumulator,
                )
                .await?
            {
                return Ok(outcome);
            }
        }
    }
}
