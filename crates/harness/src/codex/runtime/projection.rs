use serde_json::{Value, json};
use vertebrae_core::session::{
    DiagnosticEvent, FileChange, FileChangeEvent, FileChangeKind, HarnessError,
    HarnessEventPayloadV1, ItemId, SessionTitle, TextEvent, ThreadId, ToolCallEvent, ToolCallId,
    ToolOutputEvent, ToolStatus, TurnId, TurnInput, TurnInputProvenance, TurnOutcome,
    UpdateSemantics, UsageEvent,
};

use super::outcome::{TurnAccumulator, outcome_from_completion, parse_usage, usage_delta};
use super::session::SessionState;
use crate::codex::{CodexNotification, optional_string, required_string};

impl SessionState {
    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(super) async fn process_notification(
        &self,
        notification: CodexNotification,
        expected_provider_turn: Option<&str>,
        normalized_root_turn: Option<&TurnId>,
        root_turn: &mut TurnAccumulator,
    ) -> Result<Option<TurnOutcome>, HarnessError> {
        let params = notification.params().clone();
        self.emit_background(notification.method(), &params, normalized_root_turn)
            .await?;

        let thread_id = optional_string(&params, &["/threadId", "/thread/id"]);
        let is_child = thread_id
            .as_deref()
            .is_some_and(|id| id != self.root_thread_id.as_str());
        let (stream, mut correlation) = if is_child {
            let Some((_, stream, correlation)) = self.declare_child(&params).await? else {
                return Ok(None);
            };
            (stream, correlation)
        } else {
            if let Some(expected) = expected_provider_turn {
                let actual = optional_string(&params, &["/turnId", "/turn/id"]);
                if actual.as_deref().is_some_and(|actual| actual != expected) {
                    log::warn!(
                        "[Codex] dropping {} for mismatched turn_id actual={actual:?} expected={expected}",
                        notification.method()
                    );
                    return Ok(None);
                }
            }
            (
                self.root_stream_id.clone(),
                self.root_correlation(normalized_root_turn.cloned(), None),
            )
        };
        if let Some(item) = params.get("item")
            && item.get("type").and_then(Value::as_str) == Some("subAgentActivity")
            && item.get("kind").and_then(Value::as_str) == Some("started")
            && let Some(id) = item.get("id").and_then(Value::as_str)
        {
            let parent_thread = thread_id
                .as_deref()
                .map(ThreadId::new)
                .unwrap_or_else(|| self.root_thread_id.clone());
            self.remember_spawn(item, id, parent_thread).await;
        }

        match notification {
            CodexNotification::AgentMessageDelta(params) => {
                correlation.item_id = Some(root_turn.message_id(
                    optional_string(&params, &["/itemId", "/item_id", "/item/id"]),
                    stream.as_str(),
                    turn_key(&correlation),
                    false,
                ));
                let text = required_string(&params, &["/delta"], "agent message delta")
                    .map_err(HarnessError::Operation)?;
                if !is_child {
                    root_turn.text.push_str(&text);
                }
                self.sink
                    .emit_payload(
                        stream,
                        correlation,
                        HarnessEventPayloadV1::Text(TextEvent {
                            text,
                            ..Default::default()
                        }),
                        UpdateSemantics::Delta,
                    )
                    .await?;
            }
            CodexNotification::ItemStarted(params) => {
                let Some(item) = params.get("item") else {
                    return Err(HarnessError::Operation(
                        "Codex item/started is missing item".into(),
                    ));
                };
                let item_id =
                    optional_string(item, &["/id", "/itemId", "/item_id"]).map(ItemId::new);
                correlation.item_id = item_id;
                if let Some(file_change) = file_change_event(item) {
                    correlation.tool_call_id = file_change.tool_call_id.clone();
                    self.sink
                        .emit_snapshot(
                            stream,
                            correlation,
                            HarnessEventPayloadV1::FileChange(file_change),
                        )
                        .await?;
                } else if let Some((tool_id, name, input, is_spawn)) = tool_call(item) {
                    correlation.tool_call_id = Some(ToolCallId::new(tool_id.clone()));
                    if is_spawn {
                        let parent_thread = thread_id
                            .as_deref()
                            .map(ThreadId::new)
                            .unwrap_or_else(|| self.root_thread_id.clone());
                        self.remember_spawn(item, &tool_id, parent_thread).await;
                    }
                    self.sink
                        .emit_snapshot(
                            stream,
                            correlation,
                            HarnessEventPayloadV1::ToolCall(ToolCallEvent {
                                summary: None,
                                tool_call_id: ToolCallId::new(tool_id),
                                name,
                                input,
                                status: ToolStatus::Started,
                            }),
                        )
                        .await?;
                }
            }
            CodexNotification::ItemCompleted(params) => {
                let Some(item) = params.get("item") else {
                    return Err(HarnessError::Operation(
                        "Codex item/completed is missing item".into(),
                    ));
                };
                let item_id =
                    optional_string(item, &["/id", "/itemId", "/item_id"]).map(ItemId::new);
                correlation.item_id = item_id;
                if let Some(file_change) = file_change_event(item) {
                    correlation.tool_call_id = file_change.tool_call_id.clone();
                    self.sink
                        .emit_snapshot(
                            stream,
                            correlation,
                            HarnessEventPayloadV1::FileChange(file_change),
                        )
                        .await?;
                } else {
                    match item.get("type").and_then(Value::as_str) {
                        Some("userMessage") if !is_child => {
                            if let Some(id) = item["clientId"]
                                .as_str()
                                .filter(|id| id.starts_with("steer:"))
                                && root_turn.steering_inputs.insert(id.to_owned())
                            {
                                correlation.item_id = Some(ItemId::new(id));
                                self.sink
                                    .emit_snapshot(
                                        stream,
                                        correlation,
                                        HarnessEventPayloadV1::TurnInput(TurnInput {
                                            thread_id: self.root_thread_id.clone(),
                                            run_id: None,
                                            content: crate::codex::rollout::content_text(
                                                item.get("content"),
                                            ),
                                            provenance: TurnInputProvenance::Human,
                                        }),
                                    )
                                    .await?;
                            }
                        }
                        Some("agentMessage") => {
                            correlation.item_id = Some(root_turn.message_id(
                                optional_string(item, &["/id", "/itemId", "/item_id"]),
                                stream.as_str(),
                                turn_key(&correlation),
                                true,
                            ));
                            if let Some(text) = item.get("text").and_then(Value::as_str) {
                                if !is_child {
                                    root_turn.text = text.to_string();
                                }
                                self.sink.emit_snapshot(stream,correlation,HarnessEventPayloadV1::Text(TextEvent {
                                        text: text.into(),
                                        completion_status: Some(
                                            vertebrae_core::session::CompletionStatus::Completed,
                                        ),
                                    }))
                                .await?;
                            }
                        }
                        _ => {
                            if let Some((tool_id, output, failed)) = tool_output(item) {
                                correlation.tool_call_id = Some(ToolCallId::new(tool_id.clone()));
                                self.sink
                                    .emit_snapshot(
                                        stream,
                                        correlation,
                                        HarnessEventPayloadV1::ToolOutput(ToolOutputEvent {
                                            tool_call_id: ToolCallId::new(tool_id),
                                            output,
                                            status: if failed {
                                                ToolStatus::Failed
                                            } else {
                                                ToolStatus::Completed
                                            },
                                            content_semantics: UpdateSemantics::Snapshot,
                                        }),
                                    )
                                    .await?;
                            }
                        }
                    }
                }
            }
            CodexNotification::TokenUsageUpdated(params) => {
                let usage = parse_usage(&params);
                let turn_delta = if !is_child {
                    let turn_delta = usage.0.as_ref().map(|current| {
                        let delta = usage_delta(root_turn.last_usage.as_ref(), current);
                        root_turn.last_usage = Some(current.clone());
                        root_turn.usage = Some(current.clone());
                        delta
                    });
                    root_turn.context_tokens = usage
                        .1
                        .as_ref()
                        .and_then(|snapshot| snapshot.context_tokens);
                    root_turn.context_window = usage
                        .1
                        .as_ref()
                        .and_then(|snapshot| snapshot.context_window);
                    turn_delta
                } else {
                    usage.0.clone()
                };
                self.sink
                    .emit_snapshot(
                        stream,
                        correlation,
                        HarnessEventPayloadV1::Usage(UsageEvent {
                            turn_delta,
                            session_snapshot: usage.1,
                        }),
                    )
                    .await?;
            }
            CodexNotification::TurnCompleted(params) => {
                let status = optional_string(&params, &["/turn/status", "/status"])
                    .unwrap_or_else(|| "completed".into());
                let actual_turn = optional_string(&params, &["/turnId", "/turn/id"]);
                log::info!(
                    "[Codex] turn/completed received thread_id={thread_id:?} turn_id={actual_turn:?} expected_turn={expected_provider_turn:?} status={status}"
                );
                let outcome = outcome_from_completion(&params, status, root_turn);
                if is_child {
                    self.sink
                        .emit_snapshot(
                            stream,
                            correlation,
                            HarnessEventPayloadV1::TurnFinished(outcome),
                        )
                        .await?;
                } else {
                    return Ok(Some(outcome));
                }
            }
            CodexNotification::Error(params) => {
                let payload = error_payload(&params);
                self.sink
                    .emit_snapshot(stream, correlation, payload)
                    .await?;
            }
            CodexNotification::ThreadStarted(_)
            | CodexNotification::ThreadStatusChanged(_)
            | CodexNotification::ThreadNameUpdated(_)
            | CodexNotification::ThreadUpdated(_) => {
                if !is_child {
                    if let Some(title) =
                        optional_string(&params, &["/threadName", "/thread/name", "/name"])
                            .filter(|title| !title.trim().is_empty())
                    {
                        self.sink
                            .emit_snapshot(
                                stream,
                                correlation,
                                HarnessEventPayloadV1::SessionTitle(SessionTitle { title }),
                            )
                            .await?;
                    }
                } else {
                    let _ = self.declare_child(&params).await?;
                }
            }
            CodexNotification::Unknown { .. } => {
                // App Server notifications are an extensible provider
                // protocol. Routine lifecycle and capability notifications
                // are not chat content, and surfacing them as warnings makes
                // the local chat transcript provider-version dependent. Keep
                // the unknown value observable at the protocol boundary, but
                // let the provider-neutral stream ignore notifications it does
                // not project into V1 events.
            }
        }
        Ok(None)
    }
}

pub(crate) fn tool_call(item: &Value) -> Option<(String, String, Value, bool)> {
    let kind = item.get("type").and_then(Value::as_str)?;
    if kind == "fileChange" {
        return None;
    }
    let is_tool = kind.contains("tool") || kind.contains("Tool") || kind == "commandExecution";
    if !is_tool {
        return None;
    }
    let id = optional_string(item, &["/id", "/toolCallId", "/tool_call_id"])?;
    if kind == "commandExecution" {
        let command = optional_string(item, &["/command"])?;
        let mut input = json!({"command": command});
        if let Some(cwd) = optional_string(item, &["/cwd"]) {
            input["cwd"] = json!(cwd);
        }
        return Some((id, "Bash".into(), input, false));
    }
    let name = optional_string(item, &["/tool", "/name", "/type"]).unwrap_or_else(|| kind.into());
    let input = item
        .get("input")
        .cloned()
        .or_else(|| item.get("arguments").cloned())
        .unwrap_or_else(|| json!({"item":item}));
    Some((id, name, input, kind == "collabAgentToolCall"))
}

pub(crate) fn file_change_event(item: &Value) -> Option<FileChangeEvent> {
    if item.get("type").and_then(Value::as_str) != Some("fileChange") {
        return None;
    }
    let tool_call_id = optional_string(item, &["/id", "/itemId", "/toolCallId"])?;
    let changes = item
        .get("changes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|change| {
            let path = optional_string(change, &["/path"])?;
            let kind = match optional_string(change, &["/kind/type", "/kind", "/type"])?.as_str() {
                "add" | "added" => FileChangeKind::Added,
                "delete" | "deleted" => FileChangeKind::Deleted,
                "rename" | "renamed" => FileChangeKind::Renamed,
                "update" | "updated" | "modify" | "modified" => FileChangeKind::Modified,
                _ => return None,
            };
            Some(FileChange {
                path,
                kind,
                previous_path: optional_string(change, &["/previousPath", "/previous_path"]),
                patch: optional_string(change, &["/diff", "/patch", "/unifiedDiff"]),
            })
        })
        .collect::<Vec<_>>();
    if changes.is_empty() {
        return None;
    }
    let status = match optional_string(item, &["/status"]).as_deref() {
        Some("inProgress") | Some("started") | Some("running") => ToolStatus::Started,
        Some("failed") | Some("error") => ToolStatus::Failed,
        Some("declined") => ToolStatus::Declined,
        Some("cancelled") | Some("canceled") => ToolStatus::Cancelled,
        _ => ToolStatus::Completed,
    };
    Some(FileChangeEvent {
        tool_call_id: Some(ToolCallId::new(tool_call_id)),
        changes,
        status,
    })
}

pub(crate) fn tool_output(item: &Value) -> Option<(String, Value, bool)> {
    let id = optional_string(item, &["/id", "/toolCallId", "/tool_call_id"])?;
    let output = item
        .get("output")
        .cloned()
        .or_else(|| item.get("result").cloned())
        .or_else(|| item.get("aggregatedOutput").cloned())
        .or_else(|| item.get("aggregated_output").cloned())
        .or_else(|| item.get("text").cloned())
        .or_else(|| {
            // Collaboration actions (including wait) finish with a status and
            // agent states, rather than an output field. Their action is done
            // even when a returned agent is still running or a wait timed out.
            let status = item.get("status").and_then(Value::as_str)?;
            (item.get("type").and_then(Value::as_str) == Some("collabAgentToolCall")
                && matches!(status, "completed" | "failed" | "cancelled" | "interrupted"))
                .then(|| json!({ "status": status, "agentsStates": item.get("agentsStates").cloned().unwrap_or_else(|| json!({})) }))
        })?;
    let failed = item
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "failed" | "error"))
        || item
            .get("exitCode")
            .or_else(|| item.get("exit_code"))
            .and_then(Value::as_i64)
            .is_some_and(|exit_code| exit_code != 0);
    Some((id, output, failed))
}

pub(crate) fn summary(content: &str) -> Option<String> {
    let mut chars = content.chars();
    let value: String = chars.by_ref().take(160).collect();
    if value.is_empty() {
        None
    } else if chars.next().is_some() {
        Some(format!("{value}…"))
    } else {
        Some(value)
    }
}

/// Projects a Codex `error` notification. Retryable provider errors are
/// nonterminal diagnostics; only an error the provider will not retry is a
/// terminal `Error`.
fn error_payload(params: &Value) -> HarnessEventPayloadV1 {
    let message = optional_string(
        params,
        &["/message", "/error/message", "/turn/error/message"],
    )
    .unwrap_or_else(|| params.to_string());
    let details = optional_string(
        params,
        &[
            "/additionalDetails",
            "/error/additionalDetails",
            "/turn/error/additionalDetails",
        ],
    )
    .filter(|details| !details.trim().is_empty() && *details != message);
    let message = match details {
        Some(details) => format!("{message}: {details}"),
        None => message,
    };
    let will_retry = ["/willRetry", "/will_retry"]
        .iter()
        .find_map(|pointer| params.pointer(pointer).and_then(Value::as_bool))
        .unwrap_or(false);
    if will_retry {
        HarnessEventPayloadV1::Warning(DiagnosticEvent {
            message,
            code: Some("codex_retrying".into()),
        })
    } else {
        HarnessEventPayloadV1::Error(DiagnosticEvent {
            message,
            code: Some("codex_error".into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionState, error_payload, file_change_event, tool_call, tool_output};
    use serde_json::json;
    use vertebrae_core::session::{
        FileChangeKind, HarnessEventPayloadV1, SessionId, ThreadId, ToolCallId, ToolStatus, TurnId,
    };

    #[test]
    fn completed_collaboration_wait_without_output_settles_the_original_call() {
        // Shape from the real 0.164 App Server thread/read capture.
        let item = json!({ "type":"collabAgentToolCall", "id":"call_ef3527d38c554ffca8bae501718af76d", "tool":"wait", "status":"completed", "receiverThreadIds":[], "agentsStates":{} });
        let (id, output, failed) = tool_output(&item).expect("completed wait output");
        assert_eq!(id, "call_ef3527d38c554ffca8bae501718af76d");
        assert_eq!(output["status"], "completed");
        assert_eq!(output["agentsStates"], json!({}));
        assert!(!failed);
        let mut running = item;
        running["status"] = json!("inProgress");
        assert!(tool_output(&running).is_none());
    }

    #[test]
    fn retryable_errors_are_warnings_and_final_error_is_terminal() {
        for attempt in 1..=5 {
            let payload = error_payload(&json!({
                "message": format!("Reconnecting... {attempt}/5"),
                "willRetry": true,
                "additionalDetails": "stream disconnected",
            }));
            assert!(matches!(
                payload,
                HarnessEventPayloadV1::Warning(ref w)
                    if w.message == format!("Reconnecting... {attempt}/5: stream disconnected")
                        && w.code.as_deref() == Some("codex_retrying")
            ));
        }
        let terminal = error_payload(&json!({
            "error": {
                "message": "stream closed before response.completed",
                "additionalDetails": "provider zai_glm53"
            },
            "willRetry": false,
        }));
        assert!(matches!(
            terminal,
            HarnessEventPayloadV1::Error(ref e)
                if e.message == "stream closed before response.completed: provider zai_glm53"
        ));
    }

    #[test]
    fn error_without_retry_flag_is_terminal() {
        assert!(matches!(
            error_payload(&json!({"message": "boom"})),
            HarnessEventPayloadV1::Error(ref e) if e.message == "boom"
        ));
    }

    #[test]
    fn child_correlation_preserves_parent_tool_call() {
        let correlation = SessionState::child_correlation(
            &SessionId::new("root-session"),
            ThreadId::new("child-thread"),
            Some(TurnId::new("child-turn")),
            Some(ToolCallId::new("spawn-tool")),
        );

        assert_eq!(
            correlation.parent_tool_call_id,
            Some(ToolCallId::new("spawn-tool"))
        );
    }

    #[test]
    fn maps_command_execution_start_and_completion_to_one_tool_lifecycle() {
        let started = json!({
            "type": "commandExecution",
            "id": "exec-1",
            "command": "/bin/zsh -lc \"pwd\"",
            "cwd": "/repo",
            "status": "inProgress",
        });
        let completed = json!({
            "type": "commandExecution",
            "id": "exec-1",
            "command": "/bin/zsh -lc \"pwd\"",
            "status": "completed",
            "exitCode": 0,
            "aggregatedOutput": "/repo",
        });

        assert_eq!(
            tool_call(&started),
            Some((
                "exec-1".into(),
                "Bash".into(),
                json!({"command":"/bin/zsh -lc \"pwd\"", "cwd":"/repo"}),
                false,
            ))
        );
        assert_eq!(
            tool_output(&completed),
            Some(("exec-1".into(), "/repo".into(), false))
        );
    }

    #[test]
    fn maps_nonzero_command_exit_code_to_failed_tool_output() {
        let completed = json!({
            "type": "commandExecution",
            "id": "exec-2",
            "status": "completed",
            "exitCode": 1,
            "aggregatedOutput": "boom",
        });

        assert_eq!(
            tool_output(&completed),
            Some(("exec-2".into(), "boom".into(), true))
        );
    }

    #[test]
    fn maps_file_change_items_to_structured_lifecycle_events() {
        let started = json!({
            "type": "fileChange",
            "id": "file-1",
            "status": "inProgress",
            "changes": [{"path": "src/new.rs", "kind": "add", "diff": "+fn main() {}"}]
        });
        let completed = json!({
            "type": "fileChange",
            "id": "file-1",
            "status": "completed",
            "changes": [{"path": "src/new.rs", "kind": "add", "diff": "+fn main() {}"}]
        });

        let started = file_change_event(&started).expect("started file change");
        assert_eq!(started.tool_call_id.as_ref().unwrap().as_str(), "file-1");
        assert_eq!(started.status, ToolStatus::Started);
        assert_eq!(started.changes[0].kind, FileChangeKind::Added);

        let completed = file_change_event(&completed).expect("completed file change");
        assert_eq!(completed.status, ToolStatus::Completed);
        assert_eq!(completed.changes[0].path, "src/new.rs");
    }
}

fn turn_key(correlation: &vertebrae_core::session::EventCorrelation) -> &str {
    correlation
        .turn_id
        .as_ref()
        .map_or("turn", |turn| turn.as_str())
}
