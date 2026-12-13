use super::{AutomaticControl, TestLauncher, runtime_with_timeouts, start_test_session};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::codex::{CodexCustomModelProvider, CodexProviderConfig, CodexRuntime};
use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message};
use vertebrae_core::session::{
    CompletionStatus, ControlResolution, ControlSink, EventSink, HarnessError,
    HarnessEventPayloadV1, HarnessRuntime, PermissionMode, RunRequest, SendTurnRequest, SessionId,
    SessionMode, StartSessionRequest, StreamId, TurnId, TurnInputProvenance, TurnSettings,
};

use crate::lifecycle::{LifecycleProbeSink, assert_balanced_turn};

#[derive(Default)]
struct CapturingSink {
    events: Mutex<Vec<vertebrae_core::session::HarnessEventV1>>,
}

#[async_trait]
impl EventSink for CapturingSink {
    async fn emit(
        &self,
        event: vertebrae_core::session::HarnessEventV1,
    ) -> Result<(), HarnessError> {
        self.events.lock().unwrap().push(event);
        Ok(())
    }
}

#[derive(Default)]
struct CapturingControl {
    requests: Mutex<Vec<vertebrae_core::session::ControlRequestEnvelope>>,
}

#[async_trait]
impl ControlSink for CapturingControl {
    async fn request(
        &self,
        request: vertebrae_core::session::ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        self.requests.lock().unwrap().push(request.clone());
        Ok(ControlResolution {
            request_id: request.request_id,
            source: vertebrae_core::session::ResolutionSource::Consumer,
            decision: Some(vertebrae_core::session::ControlDecision::AllowOnce),
            message: None,
        })
    }
}

async fn mock_server() -> (String, tokio::task::JoinHandle<()>, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured_requests = Arc::clone(&requests);
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        while let Some(frame) = socket.next().await {
            let Ok(Message::Text(text)) = frame else {
                break;
            };
            let request: Value = serde_json::from_str(&text).unwrap();
            let Some(method) = request.get("method").and_then(Value::as_str) else {
                continue;
            };
            captured_requests.lock().unwrap().push(method.to_string());
            let Some(id) = request.get("id") else {
                continue;
            };
            match method {
                "initialize" => socket.send(Message::Text(json!({"id": id, "result": {"capabilities": {}}}).to_string())).await.unwrap(),
                "thread/start" => socket.send(Message::Text(json!({"id": id, "result": {"thread": {"id": "root-thread"}, "model": "gpt-test"}}).to_string())).await.unwrap(),
                "turn/start" => {
                    socket.send(Message::Text(json!({"id": id, "result": {"turn": {"id": "turn-1"}}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"turn/started","params":{"threadId":"root-thread","turn":{"id":"turn-1","status":"inProgress"}}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"mcpServer/startupStatus/updated","params":{"threadId":"root-thread","name":"node_repl","status":"ready"}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":21}}}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"thread/name/updated","params":{"threadId":"root-thread","threadName":"Native Codex Title"}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"id":"approval-1","method":"item/commandExecution/requestApproval","params":{"requestId":"approval-1","threadId":"root-thread","turnId":"turn-1","command":"pwd"}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"id":"child-approval","method":"item/commandExecution/requestApproval","params":{"requestId":"child-approval","threadId":"child-thread","turnId":"child-turn","command":"pwd"}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"item/agentMessage/delta","params":{"threadId":"root-thread","turnId":"turn-1","delta":"hello"}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"item/started","params":{"threadId":"root-thread","turnId":"turn-1","item":{"id":"tool-1","type":"commandExecution","command":"pwd"}}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"item/completed","params":{"threadId":"root-thread","turnId":"turn-1","item":{"id":"tool-1","type":"commandExecution","command":"pwd","aggregatedOutput":"/tmp","exitCode":0}}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"thread/tokenUsage/updated","params":{"threadId":"root-thread","turnId":"turn-1","tokenUsage":{"last":{"inputTokens":2,"outputTokens":3,"totalTokens":5},"total":{"inputTokens":2,"outputTokens":3,"totalTokens":5},"modelContextWindow":100}}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"error","params":{"threadId":"root-thread","turnId":"turn-1","message":"recoverable diagnostic"}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"item/completed","params":{"threadId":"root-thread","turnId":"turn-1","item":{"type":"agentMessage","text":"hello"}}}).to_string())).await.unwrap();
                    socket.send(Message::Text(json!({"method":"turn/completed","params":{"threadId":"root-thread","turn":{"id":"turn-1","status":"completed","durationMs":12}}}).to_string())).await.unwrap();
                }
                "skills/extraRoots/set" => socket.send(Message::Text(json!({"id": id, "result": {}}).to_string())).await.unwrap(),
                _ => socket.send(Message::Text(json!({"id": id, "result": {}}).to_string())).await.unwrap(),
            }
        }
    });
    (format!("ws://{address}"), task, requests)
}

fn runtime(url: String) -> CodexRuntime {
    CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        ..Default::default()
    })
}

#[derive(Clone, Copy)]
enum LifecycleScenario {
    TurnStartRejected,
    TurnStartTimeout,
    WebSocketLoss,
    DecodeFailure,
    DuplicateTerminal,
    ChildThenRootTerminal,
    InterruptCompleted,
    InterruptFallback,
    InterruptNoAck,
    ControlledSuccess,
    StructuredValid,
    StructuredScalar,
    StructuredInvalidJson,
    StructuredSchemaViolation,
}

async fn lifecycle_server(
    scenario: LifecycleScenario,
) -> (
    String,
    tokio::task::JoinHandle<()>,
    Arc<Mutex<Vec<String>>>,
    Arc<tokio::sync::Notify>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured_requests = Arc::clone(&requests);
    let root_completion = Arc::new(tokio::sync::Notify::new());
    let server_root_completion = Arc::clone(&root_completion);
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        while let Some(frame) = socket.next().await {
            let Ok(Message::Text(text)) = frame else {
                break;
            };
            let request: Value = serde_json::from_str(&text).unwrap();
            let Some(method) = request.get("method").and_then(Value::as_str) else {
                continue;
            };
            captured_requests.lock().unwrap().push(method.to_string());
            let Some(id) = request.get("id") else {
                continue;
            };
            match method {
                "initialize" => {
                    socket
                        .send(Message::Text(
                            json!({"id": id, "result": {"capabilities": {}}}).to_string(),
                        ))
                        .await
                        .unwrap();
                }
                "thread/start" => {
                    socket
                        .send(Message::Text(
                            json!({"id": id, "result": {"thread": {"id": "root-thread"}}})
                                .to_string(),
                        ))
                        .await
                        .unwrap();
                }
                "turn/start" => match scenario {
                    LifecycleScenario::TurnStartRejected => {
                        socket
                            .send(Message::Text(
                                json!({"id": id, "error": {"code": -32000, "message": "turn rejected"}})
                                    .to_string(),
                            ))
                            .await
                            .unwrap();
                    }
                    LifecycleScenario::TurnStartTimeout => {}
                    _ => {
                        socket
                            .send(Message::Text(
                                json!({"id": id, "result": {"turn": {"id": "provider-turn"}}})
                                    .to_string(),
                            ))
                            .await
                            .unwrap();
                        match scenario {
                            LifecycleScenario::WebSocketLoss => {
                                socket.close(None).await.unwrap();
                                break;
                            }
                            LifecycleScenario::DecodeFailure => {
                                socket
                                    .send(Message::Text(
                                        json!({"method": "item/agentMessage/delta", "params": null})
                                            .to_string(),
                                    ))
                                    .await
                                    .unwrap();
                            }
                            LifecycleScenario::DuplicateTerminal => {
                                for status in ["completed", "failed"] {
                                    socket
                                        .send(Message::Text(
                                            json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": status}}})
                                                .to_string(),
                                        ))
                                        .await
                                        .unwrap();
                                }
                            }
                            LifecycleScenario::ChildThenRootTerminal => {
                                // Real App Server code-mode shapes: spawn lineage
                                // comes from subAgentActivity; waits have no output.
                                for (method, thread, item) in [
                                    (
                                        "item/completed",
                                        "root-thread",
                                        json!({"type":"subAgentActivity", "id":"spawn-real", "kind":"started", "agentThreadId":"child-thread"}),
                                    ),
                                    (
                                        "item/started",
                                        "root-thread",
                                        json!({"type":"collabAgentToolCall", "id":"wait-call", "tool":"wait", "status":"inProgress", "agentsStates":{}}),
                                    ),
                                    (
                                        "item/completed",
                                        "root-thread",
                                        json!({"type":"collabAgentToolCall", "id":"wait-call", "tool":"wait", "status":"completed", "agentsStates":{}}),
                                    ),
                                    (
                                        "item/completed",
                                        "root-thread",
                                        json!({"type":"subAgentActivity", "id":"synthetic-completed", "kind":"completed", "agentThreadId":"child-thread"}),
                                    ),
                                    (
                                        "item/started",
                                        "child-thread",
                                        json!({"type":"commandExecution", "id":"child-call", "command":"echo child", "status":"inProgress"}),
                                    ),
                                    (
                                        "item/completed",
                                        "child-thread",
                                        json!({"type":"commandExecution", "id":"child-call", "command":"echo child", "status":"completed", "aggregatedOutput":"child", "exitCode":0}),
                                    ),
                                ] {
                                    let turn = if thread == "root-thread" {
                                        "provider-turn"
                                    } else {
                                        "child-turn"
                                    };
                                    socket.send(Message::Text(json!({"method":method,"params":{"threadId":thread,"turnId":turn,"item":item}}).to_string())).await.unwrap();
                                }
                                socket
                                    .send(Message::Text(
                                        json!({"method": "turn/completed", "params": {"threadId": "child-thread", "turn": {"id": "child-turn", "status": "completed"}}})
                                            .to_string(),
                                    ))
                                    .await
                                    .unwrap();
                                server_root_completion.notified().await;
                                socket
                                    .send(Message::Text(
                                        json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": "completed"}}})
                                            .to_string(),
                                    ))
                                    .await
                                    .unwrap();
                            }
                            LifecycleScenario::StructuredValid => {
                                socket
                                    .send(Message::Text(
                                        json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": "completed", "structuredOutput": {"count": 1}}}})
                                            .to_string(),
                                    ))
                                    .await
                                    .unwrap();
                            }
                            LifecycleScenario::StructuredScalar => {
                                socket
                                    .send(Message::Text(
                                        json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": "completed", "structuredOutput": "ok"}}})
                                            .to_string(),
                                    ))
                                    .await
                                    .unwrap();
                            }
                            LifecycleScenario::StructuredInvalidJson => {
                                socket
                                    .send(Message::Text(
                                        json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": "completed", "result": "not json"}}})
                                            .to_string(),
                                    ))
                                    .await
                                    .unwrap();
                            }
                            LifecycleScenario::StructuredSchemaViolation => {
                                socket
                                    .send(Message::Text(
                                        json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": "completed", "structuredOutput": {"count": "wrong"}}}})
                                            .to_string(),
                                    ))
                                    .await
                                    .unwrap();
                            }
                            LifecycleScenario::ControlledSuccess => {
                                server_root_completion.notified().await;
                                let _ = socket
                                    .send(Message::Text(
                                        json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": "completed"}}})
                                            .to_string(),
                                    ))
                                    .await;
                            }
                            LifecycleScenario::InterruptCompleted
                            | LifecycleScenario::InterruptFallback
                            | LifecycleScenario::InterruptNoAck
                            | LifecycleScenario::TurnStartRejected
                            | LifecycleScenario::TurnStartTimeout => {}
                        }
                    }
                },
                "turn/interrupt" => {
                    if matches!(scenario, LifecycleScenario::InterruptNoAck) {
                        continue;
                    }
                    socket
                        .send(Message::Text(json!({"id": id, "result": {}}).to_string()))
                        .await
                        .unwrap();
                    if matches!(scenario, LifecycleScenario::InterruptCompleted) {
                        socket
                            .send(Message::Text(
                                json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": "interrupted"}}})
                                    .to_string(),
                            ))
                            .await
                            .unwrap();
                    }
                }
                _ => {
                    socket
                        .send(Message::Text(json!({"id": id, "result": {}}).to_string()))
                        .await
                        .unwrap();
                }
            }
        }
    });
    (format!("ws://{address}"), task, requests, root_completion)
}

#[tokio::test]
async fn persistent_session_emits_normalized_turn_and_human_input() {
    let (url, server, requests) = mock_server().await;
    let runtime = runtime(url);
    let events = Arc::new(CapturingSink::default());
    let controls = Arc::new(CapturingControl::default());
    let session = runtime
        .start_session(
            StartSessionRequest {
                session_id: SessionId::new("surface-session"),
                stream_id: StreamId::new("stream"),
                mode: SessionMode::New,
                config: Default::default(),
            },
            events.clone(),
            controls.clone(),
        )
        .await
        .unwrap();
    let turn = session
        .send(vertebrae_core::session::SendTurnRequest {
            turn_id: "turn".into(),
            content: "hello".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(2), turn.await_outcome())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    tokio::time::timeout(Duration::from_secs(2), async {
        while controls.requests.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let events = events.events.lock().unwrap().clone();
    assert!(events.iter().any(|event| matches!(&event.payload, HarnessEventPayloadV1::SessionStarted(started) if started.provider == "openai")));
    assert!(events.iter().any(|event| matches!(&event.payload, HarnessEventPayloadV1::SessionTitle(title) if title.title == "Native Codex Title" && event.correlation.thread_id.as_ref() == Some(&vertebrae_core::session::ThreadId::from("root-thread")))));
    assert!(events.iter().any(|event| matches!(&event.payload, HarnessEventPayloadV1::TurnInput(input) if input.content == "hello" && input.provenance == TurnInputProvenance::Human)));
    assert!(events.iter().any(
        |event| matches!(&event.payload, HarnessEventPayloadV1::Text(text) if text.text == "hello")
    ));
    // The provider sent neither the delta nor the completed message an item
    // id; both carry one generated identity so the snapshot replaces the delta.
    let message_ids: Vec<_> = events
        .iter()
        .filter(|event| matches!(&event.payload, HarnessEventPayloadV1::Text(_)))
        .map(|event| event.correlation.item_id.clone())
        .collect();
    assert_eq!(message_ids.len(), 2);
    assert!(message_ids[0].is_some());
    assert_eq!(message_ids[0], message_ids[1]);
    assert!(events.iter().any(|event| matches!(&event.payload, HarnessEventPayloadV1::TurnFinished(outcome) if outcome.status == CompletionStatus::Completed)));
    let correlated_root_events = events
        .iter()
        .filter(|event| {
            matches!(
                event.payload,
                HarnessEventPayloadV1::TurnStarted(_)
                    | HarnessEventPayloadV1::TurnInput(_)
                    | HarnessEventPayloadV1::Text(_)
                    | HarnessEventPayloadV1::ToolCall(_)
                    | HarnessEventPayloadV1::ToolOutput(_)
                    | HarnessEventPayloadV1::Usage(_)
                    | HarnessEventPayloadV1::Error(_)
                    | HarnessEventPayloadV1::TurnFinished(_)
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(correlated_root_events.len(), 9);
    assert!(correlated_root_events.iter().all(|event| {
        event.correlation.turn_id.as_ref() == Some(&TurnId::from("turn"))
            && event.correlation.thread_id.as_ref()
                == Some(&vertebrae_core::session::ThreadId::from("root-thread"))
    }));
    assert!(
        !events
            .iter()
            .any(|event| { event.correlation.turn_id.as_ref() == Some(&TurnId::from("turn-1")) })
    );
    assert!(events.iter().any(|event| matches!(
        &event.payload,
        HarnessEventPayloadV1::ToolCall(tool) if tool.tool_call_id.as_str() == "tool-1"
    )));
    assert!(events.iter().any(|event| matches!(
        &event.payload,
        HarnessEventPayloadV1::ToolOutput(tool) if tool.tool_call_id.as_str() == "tool-1"
    )));
    assert!(events.iter().any(|event| matches!(
        &event.payload,
        HarnessEventPayloadV1::Usage(usage)
            if usage.turn_delta.as_ref().is_some_and(|usage| usage.tokens.input_tokens == 2)
    )));
    assert!(events.iter().any(|event| matches!(
        &event.payload,
        HarnessEventPayloadV1::Error(error) if error.message == "recoverable diagnostic"
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(&event.payload, HarnessEventPayloadV1::Warning(_)))
    );
    let controls = controls.requests.lock().unwrap().clone();
    assert_eq!(controls.len(), 2);
    let root_control = controls
        .iter()
        .find(|control| control.request_id.as_str() == "approval-1")
        .expect("root control");
    assert_eq!(
        root_control.session_id.as_ref(),
        Some(&SessionId::from("root-thread"))
    );
    assert_eq!(root_control.turn_id.as_ref(), Some(&TurnId::from("turn")));
    assert_eq!(
        root_control.thread_id.as_ref(),
        Some(&vertebrae_core::session::ThreadId::from("root-thread"))
    );
    assert_eq!(root_control.is_root, Some(true));
    let child_control = controls
        .iter()
        .find(|control| control.request_id.as_str() == "child-approval")
        .expect("child control");
    assert_eq!(
        child_control.turn_id.as_ref(),
        Some(&TurnId::from("child-turn"))
    );
    assert_eq!(
        child_control.thread_id.as_ref(),
        Some(&vertebrae_core::session::ThreadId::from("child-thread"))
    );
    assert_eq!(child_control.is_root, Some(false));
    session.close().await.unwrap();
    assert_eq!(
        requests.lock().unwrap().as_slice(),
        [
            "initialize",
            "initialized",
            "thread/start",
            "turn/start",
            "thread/unsubscribe"
        ]
    );
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn persistent_session_satisfies_shared_lifecycle_ordering() {
    let (url, server, _) = mock_server().await;
    let runtime = runtime(url);
    let sink = Arc::new(LifecycleProbeSink::default());
    let session = start_test_session(&runtime, sink.clone()).await;
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("shared-ordering"),
            content: "hello".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();

    let outcome = sink
        .await_ordered_outcome(&turn, CompletionStatus::Completed)
        .await;
    assert_eq!(outcome.result_text.as_deref(), Some("hello"));

    session.close().await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn custom_model_provider_is_selected_on_thread_start() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (thread_start_tx, thread_start_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        let mut thread_start_tx = Some(thread_start_tx);
        while let Some(frame) = socket.next().await {
            let Ok(Message::Text(text)) = frame else {
                break;
            };
            let request: Value = serde_json::from_str(&text).unwrap();
            let (Some(method), Some(id)) = (
                request.get("method").and_then(Value::as_str),
                request.get("id"),
            ) else {
                continue;
            };
            let result = match method {
                "initialize" => json!({"capabilities": {}}),
                "thread/start" => {
                    if let Some(sender) = thread_start_tx.take() {
                        let _ = sender.send(request["params"].clone());
                    }
                    json!({"thread": {"id": "root-thread"}})
                }
                _ => json!({}),
            };
            socket
                .send(Message::Text(
                    json!({"id": id, "result": result}).to_string(),
                ))
                .await
                .unwrap();
        }
    });
    let runtime = CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher {
            url: format!("ws://{address}"),
        })),
        model_provider: Some("ignored-upstream".into()),
        custom_model_provider: Some(CodexCustomModelProvider {
            id: "openrouter".into(),
            base_url: Some("https://openrouter.ai/api/v1".into()),
            ..Default::default()
        }),
        ..Default::default()
    });

    let session = start_test_session(&runtime, Arc::new(CapturingSink::default())).await;
    let params = thread_start_rx.await.unwrap();
    assert_eq!(params["modelProvider"], "openrouter");
    let _ = session.close().await;
    server.abort();
}

/// Serves `thread/start` and `thread/resume` for `root-thread` (or rejects
/// the resume like Codex does for a thread without a rollout) and captures
/// thread and turn params.
async fn resume_server(
    missing_thread: bool,
) -> (
    String,
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<(String, Value)>,
) {
    settings_server(missing_thread, false).await
}

async fn settings_server(
    missing_thread: bool,
    reject_first: bool,
) -> (
    String,
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<(String, Value)>,
) {
    settings_server_with_tier(missing_thread, reject_first, None).await
}

async fn settings_server_with_tier(
    missing_thread: bool,
    reject_first: bool,
    service_tier: Option<&'static str>,
) -> (
    String,
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<(String, Value)>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (params_tx, params_rx) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        let mut turn_number = 0;
        while let Some(frame) = socket.next().await {
            let Ok(Message::Text(text)) = frame else {
                break;
            };
            let request: Value = serde_json::from_str(&text).unwrap();
            let (Some(method), Some(id)) = (
                request.get("method").and_then(Value::as_str),
                request.get("id"),
            ) else {
                continue;
            };
            let _ = params_tx.send((method.to_string(), request["params"].clone()));
            if method == "turn/start" {
                turn_number += 1;
            }
            let response = match method {
                "turn/start" if reject_first && turn_number == 1 => {
                    json!({"id": id, "error": {"code": -32602, "message": "settings rejected"}})
                }
                "initialize" => json!({"id": id, "result": {"capabilities": {}}}),
                "thread/resume" | "thread/fork" if missing_thread => json!({"id": id, "error": {
                    "code": -32600,
                    "message": "no rollout found for thread id root-thread",
                }}),
                "thread/start" | "thread/resume" => {
                    json!({"id": id, "result": {"thread": {"id": "root-thread"}, "serviceTier": service_tier}})
                }
                "thread/fork" => json!({"id": id, "result": {"thread": {"id": "forked-thread"}}}),
                "turn/start" => json!({"id": id, "result": {"turn": {"id": "provider-turn"}}}),
                _ => json!({"id": id, "result": {}}),
            };
            socket
                .send(Message::Text(response.to_string()))
                .await
                .unwrap();
            if reject_first && method == "turn/start" && turn_number > 1 {
                socket.send(Message::Text(json!({"method":"turn/completed", "params":{"threadId":"root-thread", "turn":{"id":"provider-turn", "status":"completed"}}}).to_string())).await.unwrap();
            }
        }
    });
    (format!("ws://{address}"), server, params_rx)
}

async fn captured_params(
    params: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Value)>,
    method: &str,
) -> Value {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let (captured, value) = params.recv().await.unwrap();
            if captured == method {
                return value;
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn resume_keeps_the_thread_and_sends_effort_per_turn() {
    let (url, server, mut params) = resume_server(false).await;
    let session = runtime(url)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::new("execution-1"),
                stream_id: StreamId::new("stream"),
                mode: SessionMode::Resume("root-thread".into()),
                config: vertebrae_core::session::RequestConfig {
                    model: Some("gpt-test".into()),
                    reasoning_effort: Some("high".into()),
                    developer_instructions: Some("standing rules".into()),
                    ..Default::default()
                },
            },
            Arc::new(CapturingSink::default()),
            Arc::new(AutomaticControl),
        )
        .await
        .unwrap();
    assert_eq!(
        session.provider_resume_id().unwrap().as_str(),
        "root-thread"
    );

    let resume = captured_params(&mut params, "thread/resume").await;
    assert_eq!(resume["threadId"], "root-thread");
    assert_eq!(resume["model"], "gpt-test");
    assert!(resume.get("effort").is_none(), "{resume}");
    assert!(resume.get("developerInstructions").is_none(), "{resume}");

    let _turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::new("turn"),
            content: "continue".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    let turn = captured_params(&mut params, "turn/start").await;
    assert_eq!(turn["threadId"], "root-thread");
    assert_eq!(turn["effort"], "high");
    let _ = session.close().await;
    server.abort();
}

#[tokio::test]
async fn turn_settings_switch_model_effort_and_permissions_in_the_same_thread() {
    let (url, server, mut params) = resume_server(false).await;
    let session = runtime(url)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::new("execution-1"),
                stream_id: StreamId::new("stream"),
                mode: SessionMode::Resume("root-thread".into()),
                config: vertebrae_core::session::RequestConfig {
                    model: Some("gpt-test".into()),
                    reasoning_effort: Some("high".into()),
                    ..Default::default()
                },
            },
            Arc::new(CapturingSink::default()),
            Arc::new(AutomaticControl),
        )
        .await
        .unwrap();
    let _resume = captured_params(&mut params, "thread/resume").await;

    let _turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::new("turn"),
            content: "continue".into(),
            output_schema: None,
            settings: TurnSettings {
                speed_tier: None,
                model: Some("gpt-other".into()),
                reasoning_effort: Some("low".into()),
                permission_mode: Some(PermissionMode::BypassPermissions),
            },
        })
        .await
        .unwrap();
    let turn = captured_params(&mut params, "turn/start").await;
    assert_eq!(turn["threadId"], "root-thread");
    assert_eq!(turn["model"], "gpt-other");
    assert_eq!(turn["effort"], "low");
    assert_eq!(turn["approvalPolicy"], "never");
    assert_eq!(turn["approvalsReviewer"], "user");
    assert_eq!(turn["sandboxPolicy"], json!({"type": "dangerFullAccess"}));
    assert_eq!(
        session.provider_resume_id().unwrap().as_str(),
        "root-thread"
    );
    let _ = session.close().await;
    server.abort();
}

#[tokio::test]
async fn new_thread_sends_effort_only_with_thread_start() {
    let (url, server, mut params) = resume_server(false).await;
    let session = runtime(url)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::new("execution-1"),
                stream_id: StreamId::new("stream"),
                mode: SessionMode::New,
                config: vertebrae_core::session::RequestConfig {
                    reasoning_effort: Some("high".into()),
                    ..Default::default()
                },
            },
            Arc::new(CapturingSink::default()),
            Arc::new(AutomaticControl),
        )
        .await
        .unwrap();
    let start = captured_params(&mut params, "thread/start").await;
    assert_eq!(start["effort"], "high", "{start}");

    let _turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::new("turn"),
            content: "work".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    let turn = captured_params(&mut params, "turn/start").await;
    assert!(turn.get("effort").is_none(), "{turn}");
    let _ = session.close().await;
    server.abort();
}

#[tokio::test]
async fn fork_reports_the_new_thread_and_sends_effort_per_turn() {
    let (url, server, mut params) = resume_server(false).await;
    let session = runtime(url)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::new("execution-3"),
                stream_id: StreamId::new("stream"),
                mode: SessionMode::Fork("root-thread".into()),
                config: vertebrae_core::session::RequestConfig {
                    model: Some("gpt-test".into()),
                    reasoning_effort: Some("high".into()),
                    personality: Some("pragmatic".into()),
                    developer_instructions: Some("standing rules".into()),
                    ..Default::default()
                },
            },
            Arc::new(CapturingSink::default()),
            Arc::new(AutomaticControl),
        )
        .await
        .unwrap();
    assert_eq!(
        session.provider_resume_id().unwrap().as_str(),
        "forked-thread"
    );

    let fork = captured_params(&mut params, "thread/fork").await;
    assert_eq!(fork["threadId"], "root-thread");
    assert_eq!(fork["model"], "gpt-test");
    assert!(fork.get("lastTurnId").is_none(), "{fork}");
    for creation_only in ["effort", "developerInstructions", "personality"] {
        assert!(fork.get(creation_only).is_none(), "{fork}");
    }

    let _turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::new("turn"),
            content: "branch".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    let turn = captured_params(&mut params, "turn/start").await;
    assert_eq!(turn["threadId"], "forked-thread");
    assert_eq!(turn["effort"], "high");
    let _ = session.close().await;
    server.abort();
}

#[tokio::test]
async fn resume_of_a_thread_without_a_rollout_is_session_not_found() {
    assert_missing_source_is_session_not_found(SessionMode::Resume("root-thread".into())).await;
}

#[tokio::test]
async fn fork_of_a_thread_without_a_rollout_is_session_not_found() {
    assert_missing_source_is_session_not_found(SessionMode::Fork("root-thread".into())).await;
}

async fn assert_missing_source_is_session_not_found(mode: SessionMode) {
    let (url, server, _params) = resume_server(true).await;
    let runtime = CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        launch_attempts: 1,
        ..Default::default()
    });
    let error = match runtime
        .start_session(
            StartSessionRequest {
                session_id: SessionId::new("execution-2"),
                stream_id: StreamId::new("stream"),
                mode,
                config: Default::default(),
            },
            Arc::new(CapturingSink::default()),
            Arc::new(AutomaticControl),
        )
        .await
    {
        Ok(_) => panic!("an unknown thread must not start a session"),
        Err(error) => error,
    };
    assert!(
        matches!(&error, HarnessError::SessionNotFound(message) if message.contains("root-thread")),
        "unexpected error: {error:?}"
    );
    server.abort();
}

#[tokio::test]
async fn one_shot_emits_run_finished_and_cleans_up() {
    let (url, server, _) = mock_server().await;
    let runtime = runtime(url);
    let events = Arc::new(CapturingSink::default());
    let run = runtime
        .run_once(
            RunRequest {
                run_id: "run-1".into(),
                stream_id: "stream".into(),
                prompt: "hello".into(),
                config: Default::default(),
            },
            events.clone(),
            Arc::new(AutomaticControl),
        )
        .await
        .unwrap();
    assert_eq!(
        run.await_outcome().await.unwrap().status,
        CompletionStatus::Completed
    );
    let events = events.events.lock().unwrap().clone();
    assert!(events.iter().any(|event| matches!(&event.payload, HarnessEventPayloadV1::RunFinished(outcome) if outcome.status == CompletionStatus::Completed)));
    assert!(
        events
            .iter()
            .any(|event| matches!(&event.payload, HarnessEventPayloadV1::SessionClosed(_)))
    );
    let _ = server.await;
}

#[tokio::test]
async fn interactive_runtime_failures_emit_one_matching_failed_terminal() {
    for (scenario, expected_error) in [
        (LifecycleScenario::TurnStartRejected, "turn rejected"),
        (LifecycleScenario::TurnStartTimeout, "request timed out"),
        (LifecycleScenario::WebSocketLoss, "websocket"),
        (LifecycleScenario::DecodeFailure, "requires object params"),
    ] {
        let (url, server, _, _) = lifecycle_server(scenario).await;
        let runtime = runtime_with_timeouts(url);
        let events = Arc::new(CapturingSink::default());
        let session = start_test_session(&runtime, events.clone()).await;
        let turn = session
            .send(SendTurnRequest {
                turn_id: TurnId::from("failed-turn"),
                content: "hello".into(),
                output_schema: None,
                settings: Default::default(),
            })
            .await
            .unwrap();

        let outcome = tokio::time::timeout(Duration::from_secs(2), turn.await_outcome())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.status, CompletionStatus::Failed);
        assert!(
            outcome.error.as_deref().unwrap().contains(expected_error),
            "expected error containing {expected_error:?}, got {:?}",
            outcome.error
        );
        assert_balanced_turn(&events.events.lock().unwrap(), "failed-turn", &outcome);

        session.close().await.unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), server).await;
    }
}

#[tokio::test]
async fn queued_cancellation_is_balanced_without_starting_provider_work() {
    let (url, server, requests, root_completion) =
        lifecycle_server(LifecycleScenario::ControlledSuccess).await;
    let runtime = runtime_with_timeouts(url);
    let events = Arc::new(CapturingSink::default());
    let session = start_test_session(&runtime, events.clone()).await;
    let first = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("first"),
            content: "first".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    while !requests
        .lock()
        .unwrap()
        .iter()
        .any(|method| method == "turn/start")
    {
        tokio::task::yield_now().await;
    }
    let queued = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("queued"),
            content: "queued".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    queued.interrupt().await.unwrap();
    root_completion.notify_one();

    assert_eq!(
        first.await_outcome().await.unwrap().status,
        CompletionStatus::Completed
    );
    let queued_outcome = queued.await_outcome().await.unwrap();
    assert_eq!(queued_outcome.status, CompletionStatus::Cancelled);
    assert_balanced_turn(&events.events.lock().unwrap(), "queued", &queued_outcome);
    assert_eq!(
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|method| method.as_str() == "turn/start")
            .count(),
        1
    );

    session.close().await.unwrap();
    let _ = server.await;
}

#[tokio::test]
async fn explicit_session_close_preserves_terminal_before_outcome_ordering() {
    let (url, server, requests, root_completion) =
        lifecycle_server(LifecycleScenario::ControlledSuccess).await;
    let runtime = runtime_with_timeouts(url);
    let sink = Arc::new(LifecycleProbeSink::default());
    let session = start_test_session(&runtime, sink.clone()).await;
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("closed"),
            content: "hello".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    while !requests
        .lock()
        .unwrap()
        .iter()
        .any(|method| method == "turn/start")
    {
        tokio::task::yield_now().await;
    }
    let session_to_close = session.clone();
    let close = tokio::spawn(async move { session_to_close.close().await });

    let outcome = sink
        .await_ordered_outcome(&turn, CompletionStatus::Interrupted)
        .await;
    assert_eq!(outcome.error.as_deref(), Some("Codex turn interrupted"));
    assert_eq!(
        close.await.unwrap().unwrap().status,
        vertebrae_core::session::SessionCloseStatus::Closed
    );
    root_completion.notify_one();
    let _ = tokio::time::timeout(Duration::from_secs(2), server).await;
}

#[tokio::test]
async fn in_flight_interrupt_waits_for_provider_terminal_outcome() {
    let (url, server, requests, _) = lifecycle_server(LifecycleScenario::InterruptCompleted).await;
    let runtime = runtime_with_timeouts(url);
    let events = Arc::new(CapturingSink::default());
    let session = start_test_session(&runtime, events.clone()).await;
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("interrupt"),
            content: "hello".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    while !requests
        .lock()
        .unwrap()
        .iter()
        .any(|method| method == "turn/start")
    {
        tokio::task::yield_now().await;
    }
    turn.interrupt().await.unwrap();
    assert!(
        session
            .steer(turn.turn_id(), "after stop".into())
            .await
            .is_err()
    );
    assert!(
        !requests
            .lock()
            .unwrap()
            .iter()
            .any(|method| method == "turn/steer")
    );

    let outcome = turn.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Interrupted);
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .any(|method| method == "turn/interrupt")
    );
    assert_balanced_turn(&events.events.lock().unwrap(), "interrupt", &outcome);

    session.close().await.unwrap();
    let _ = server.await;
}

#[tokio::test]
async fn in_flight_interrupt_uses_bounded_interrupted_fallback() {
    for scenario in [
        LifecycleScenario::InterruptFallback,
        LifecycleScenario::InterruptNoAck,
    ] {
        let (url, server, requests, _) = lifecycle_server(scenario).await;
        let runtime = runtime_with_timeouts(url);
        let events = Arc::new(CapturingSink::default());
        let session = start_test_session(&runtime, events.clone()).await;
        let turn = session
            .send(SendTurnRequest {
                turn_id: TurnId::from("fallback"),
                content: "hello".into(),
                output_schema: None,
                settings: Default::default(),
            })
            .await
            .unwrap();
        while !requests
            .lock()
            .unwrap()
            .iter()
            .any(|method| method == "turn/start")
        {
            tokio::task::yield_now().await;
        }
        turn.interrupt().await.unwrap();

        let outcome = tokio::time::timeout(Duration::from_millis(200), turn.await_outcome())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.status, CompletionStatus::Interrupted);
        assert_balanced_turn(&events.events.lock().unwrap(), "fallback", &outcome);

        session.close().await.unwrap();
        let _ = server.await;
    }
}

#[tokio::test]
async fn duplicate_provider_terminal_notifications_settle_root_once() {
    let (url, server, _, _) = lifecycle_server(LifecycleScenario::DuplicateTerminal).await;
    let runtime = runtime_with_timeouts(url);
    let events = Arc::new(CapturingSink::default());
    let session = start_test_session(&runtime, events.clone()).await;
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("duplicate"),
            content: "hello".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();

    let outcome = turn.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    tokio::task::yield_now().await;
    assert_balanced_turn(&events.events.lock().unwrap(), "duplicate", &outcome);

    session.close().await.unwrap();
    let _ = server.await;
}

#[tokio::test]
async fn child_terminal_does_not_settle_the_root_turn_handle() {
    let (url, server, _, root_completion) =
        lifecycle_server(LifecycleScenario::ChildThenRootTerminal).await;
    let runtime = runtime_with_timeouts(url);
    let events = Arc::new(CapturingSink::default());
    let session = start_test_session(&runtime, events.clone()).await;
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("root"),
            content: "hello".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();

    loop {
        let child_finished = events.events.lock().unwrap().iter().any(|event| {
            event.correlation.turn_id.as_ref() == Some(&TurnId::from("child-turn"))
                && matches!(event.payload, HarnessEventPayloadV1::TurnFinished(_))
        });
        if child_finished {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(20), turn.await_outcome())
            .await
            .is_err(),
        "child completion must not make the root handle ready"
    );
    root_completion.notify_one();
    let outcome = turn.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);
    let captured = events.events.lock().unwrap().clone();
    assert_balanced_turn(&captured, "root", &outcome);
    assert!(captured.iter().any(|event| {
        event.correlation.turn_id.as_ref() == Some(&TurnId::from("child-turn"))
            && matches!(
                &event.payload,
                HarnessEventPayloadV1::TurnFinished(child)
                    if child.status == CompletionStatus::Completed
            )
    }));

    assert!(captured.iter().any(|event| {
        matches!(&event.payload, HarnessEventPayloadV1::ToolCall(call) if call.tool_call_id.as_str() == "child-call")
            && event.correlation.parent_tool_call_id.as_ref().is_some_and(|id| id.as_str() == "spawn-real")
    }), "code-mode child calls must retain the actual spawn ID");
    assert!(captured.iter().any(|event| {
        matches!(&event.payload, HarnessEventPayloadV1::ToolOutput(output) if output.tool_call_id.as_str() == "wait-call" && output.status == vertebrae_core::session::ToolStatus::Completed)
    }), "completed waits without output must settle their tool call");

    session.close().await.unwrap();
    let _ = server.await;
}

#[tokio::test]
async fn structured_output_is_validated_before_terminal_settlement() {
    let count_schema = json!({
        "type": "object",
        "properties": {"count": {"type": "integer"}},
        "required": ["count"],
        "additionalProperties": false
    });
    for (scenario, schema, expected_status, expected_error, expected_output) in [
        (
            LifecycleScenario::StructuredValid,
            count_schema.clone(),
            CompletionStatus::Completed,
            None,
            Some(json!({"count": 1})),
        ),
        (
            LifecycleScenario::StructuredInvalidJson,
            count_schema.clone(),
            CompletionStatus::Failed,
            Some("not valid JSON"),
            None,
        ),
        (
            LifecycleScenario::StructuredScalar,
            json!({"type": "string"}),
            CompletionStatus::Completed,
            None,
            Some(json!("ok")),
        ),
        (
            LifecycleScenario::StructuredSchemaViolation,
            count_schema,
            CompletionStatus::Failed,
            Some("did not match the requested schema"),
            Some(json!({"count": "wrong"})),
        ),
        (
            LifecycleScenario::StructuredValid,
            json!({"type": 7}),
            CompletionStatus::Failed,
            Some("schema could not be compiled"),
            Some(json!({"count": 1})),
        ),
    ] {
        let (url, server, _, _) = lifecycle_server(scenario).await;
        let runtime = runtime_with_timeouts(url);
        let events = Arc::new(CapturingSink::default());
        let session = start_test_session(&runtime, events.clone()).await;
        let turn = session
            .send(SendTurnRequest {
                turn_id: TurnId::from("structured"),
                content: "return structured output".into(),
                output_schema: Some(schema),
                settings: Default::default(),
            })
            .await
            .unwrap();

        let outcome = turn.await_outcome().await.unwrap();
        assert_eq!(outcome.status, expected_status);
        assert_eq!(outcome.structured_output, expected_output);
        match expected_error {
            Some(expected) => assert!(outcome.error.as_deref().unwrap().contains(expected)),
            None => assert!(outcome.error.is_none()),
        }
        assert_balanced_turn(&events.events.lock().unwrap(), "structured", &outcome);

        session.close().await.unwrap();
        let _ = server.await;
    }
}

#[tokio::test]
async fn manual_compaction_waits_for_terminal_and_handles_failures_and_close() {
    use vertebrae_core::session::CompactionState;
    for scenario in ["success", "reject", "error", "disconnect", "close"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            let mut ack = Some(ack_tx);
            let mut finish = Some(finish_rx);
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                let method = request["method"].as_str().unwrap_or_default();
                let Some(id) = request.get("id") else {
                    continue;
                };
                assert_ne!(
                    method, "turn/start",
                    "compaction must never submit prompt text"
                );
                let response = match method {
                    "thread/start" => json!({"thread":{"id":"root-thread"}}),
                    "thread/compact/start" => {
                        assert_eq!(request["params"], json!({"threadId":"root-thread"}));
                        if scenario == "reject" {
                            socket
                                .send(Message::Text(
                                    json!({"id":id,"error":{"code":-1,"message":"rejected"}})
                                        .to_string(),
                                ))
                                .await
                                .unwrap();
                            continue;
                        }
                        socket
                            .send(Message::Text(json!({"id":id,"result":{}}).to_string()))
                            .await
                            .unwrap();
                        socket.send(Message::Text(json!({"method":"turn/started","params":{"threadId":"root-thread","turn":{"id":"compact-turn"}}}).to_string())).await.unwrap();
                        ack.take().unwrap().send(()).unwrap();
                        finish.take().unwrap().await.unwrap();
                        if scenario == "disconnect" {
                            break;
                        }
                        if scenario == "error" {
                            socket.send(Message::Text(json!({"method":"error","params":{"threadId":"root-thread","turnId":"compact-turn","error":{"message":"compaction failed"}}}).to_string())).await.unwrap();
                        } else if scenario == "success" {
                            socket.send(Message::Text(json!({"method":"item/completed","params":{"threadId":"root-thread","turnId":"compact-turn","item":{"type":"contextCompaction","id":"compact-item"}}}).to_string())).await.unwrap();
                            // An unrelated terminal must not settle the root operation.
                            for (thread, turn, status) in [
                                ("child", "child-turn", "completed"),
                                ("root-thread", "stale-turn", "completed"),
                                ("root-thread", "compact-turn", "completed"),
                            ] {
                                socket.send(Message::Text(json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"status":status}}}).to_string())).await.unwrap();
                            }
                        }
                        continue;
                    }
                    _ => json!({}),
                };
                if socket
                    .send(Message::Text(
                        json!({"id":id,"result":response}).to_string(),
                    ))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let sink = Arc::new(CapturingSink::default());
        let session = start_test_session(&runtime(url), sink.clone()).await;
        let compact_session = session.clone();
        let compact = tokio::spawn(async move { compact_session.compact().await });
        if scenario != "reject" {
            ack_rx.await.unwrap();
            assert!(
                !compact.is_finished(),
                "RPC acknowledgement is not completion"
            );
            assert!(
                session.compact().await.is_err(),
                "overlapping compact must reject"
            );
            finish_tx.send(()).unwrap();
            if scenario == "close" {
                session.close().await.unwrap();
            }
        }
        let outcome = tokio::time::timeout(Duration::from_secs(2), compact)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            outcome.is_ok(),
            scenario == "success",
            "{scenario}: {outcome:?}"
        );
        let states: Vec<_> = sink
            .events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match &event.payload {
                HarnessEventPayloadV1::Compaction(event) => Some(event.state),
                _ => None,
            })
            .collect();
        assert_eq!(
            states.last(),
            Some(&if scenario == "success" {
                CompactionState::Completed
            } else {
                CompactionState::Cleared
            })
        );
        assert_eq!(
            session.provider_resume_id().unwrap().as_str(),
            "root-thread"
        );
        session.close().await.unwrap();
        server.abort();
    }
}

#[tokio::test]
async fn rejected_turn_settings_do_not_become_the_defaults_for_later_turns() {
    let (url, server, mut params) = settings_server(false, true).await;
    let events = Arc::new(CapturingSink::default());
    let session = runtime(url)
        .start_session(
            StartSessionRequest {
                session_id: SessionId::new("settings-session"),
                stream_id: StreamId::new("stream"),
                mode: SessionMode::Resume("root-thread".into()),
                config: vertebrae_core::session::RequestConfig {
                    model: Some("original".into()),
                    reasoning_effort: Some("high".into()),
                    speed_tier: Some(vertebrae_core::session::SpeedTier::Default),
                    ..Default::default()
                },
            },
            events.clone(),
            Arc::new(AutomaticControl),
        )
        .await
        .unwrap();
    let selection = TurnSettings {
        model: Some("replacement".into()),
        reasoning_effort: Some("low".into()),
        permission_mode: Some(PermissionMode::BypassPermissions),
        speed_tier: Some(vertebrae_core::session::SpeedTier::Fast),
    };
    for (id, settings, failed) in [
        ("rejected", selection.clone(), true),
        ("unchanged", TurnSettings::default(), false),
        ("retry", selection, false),
        ("keep", TurnSettings::default(), false),
    ] {
        let outcome = session
            .send(SendTurnRequest {
                turn_id: TurnId::new(id),
                content: "hello".into(),
                output_schema: None,
                settings,
            })
            .await
            .unwrap();
        let outgoing = captured_params(&mut params, "turn/start").await;
        let outcome = tokio::time::timeout(Duration::from_secs(2), outcome.await_outcome())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.status == CompletionStatus::Failed, failed);
        if id == "unchanged" {
            assert_eq!(outgoing["model"], "original");
            assert_eq!(outgoing["effort"], "high");
            assert_eq!(outgoing["serviceTier"], "default");
            assert!(outgoing.get("sandboxPolicy").is_none());
        } else {
            assert_eq!(outgoing["model"], "replacement");
            assert_eq!(outgoing["effort"], "low");
            assert_eq!(outgoing["serviceTier"], "priority");
            assert_eq!(
                outgoing["sandboxPolicy"],
                json!({"type":"dangerFullAccess"})
            );
        }
    }
    let models: Vec<_> = events
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| {
            if let HarnessEventPayloadV1::SessionStarted(started) = &event.payload {
                started.model.clone()
            } else {
                None
            }
        })
        .collect();
    assert_eq!(models, ["original", "replacement"]);
    session.close().await.unwrap();
    server.abort();
}

#[tokio::test]
async fn model_discovery_collects_later_pages_before_excluding_hidden_models() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let request: Value = serde_json::from_str(&text).unwrap();
            let Some(id) = request.get("id") else {
                continue;
            };
            let result = match request["method"].as_str().unwrap() {
                "initialize" => json!({"capabilities": {}}),
                "model/list" => {
                    let later_page = request["params"]["cursor"] == "second";
                    let models = if later_page {
                        vec![
                            json!({"id":"new-sol", "model":"gpt-6.10-sol", "displayName":"Sol 6.10", "supportsPersonality":false, "supportedReasoningEfforts":[{"reasoningEffort":"high"}], "serviceTiers":[{"id":"priority"}]}),
                            json!({"id":"hidden", "model":"gpt-99-sol", "displayName":"Hidden", "hidden":true}),
                        ]
                    } else {
                        vec![
                            json!({"id":"old-sol", "model":"gpt-6.9-sol", "displayName":"Sol 6.9", "isDefault":true}),
                        ]
                    };
                    json!({"data":models, "nextCursor": if later_page { Value::Null } else { json!("second") }})
                }
                method => panic!("unexpected discovery request: {method}"),
            };
            socket
                .send(Message::Text(json!({"id":id, "result":result}).to_string()))
                .await
                .unwrap();
        }
    });
    let runtime = CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher {
            url: format!("ws://{address}"),
        })),
        ..CodexProviderConfig::default()
    });
    let capabilities = runtime.capabilities().await.unwrap();
    assert!(capabilities.available);
    assert_eq!(
        capabilities
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["default", "gpt-6.9-sol", "gpt-6.10-sol"]
    );
    let later = capabilities.models.last().unwrap();
    assert_eq!(later.supports_personality, Some(false));
    assert!(
        later
            .supported_speed_tiers
            .contains(&vertebrae_core::session::SpeedTier::Fast)
    );
    assert!(later.reasoning_efforts.contains("high"));
    server.await.unwrap();
}

#[tokio::test]
async fn resumed_provider_tier_is_requested_metadata_and_is_retained_for_turns() {
    use vertebrae_core::session::SpeedTier;
    for (wire, selected, expected) in [
        (Some("priority"), None, Some(SpeedTier::Fast)),
        (Some("default"), None, Some(SpeedTier::Default)),
        (
            Some("priority"),
            Some(SpeedTier::Default),
            Some(SpeedTier::Default),
        ),
        (Some("future"), None, None),
        (None, None, None),
    ] {
        let (url, server, mut params) = settings_server_with_tier(false, false, wire).await;
        let events = Arc::new(CapturingSink::default());
        let session = runtime(url)
            .start_session(
                StartSessionRequest {
                    session_id: SessionId::new("tier-session"),
                    stream_id: StreamId::new("tier-stream"),
                    mode: SessionMode::Resume("root-thread".into()),
                    config: vertebrae_core::session::RequestConfig {
                        speed_tier: selected,
                        ..Default::default()
                    },
                },
                events.clone(),
                Arc::new(AutomaticControl),
            )
            .await
            .unwrap();
        let statuses: Vec<_> = events
            .events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| {
                if let HarnessEventPayloadV1::SessionStarted(start) = &event.payload {
                    start.speed_tier_status.clone()
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            statuses.first().and_then(|status| status.requested),
            expected
        );
        assert!(statuses.iter().all(|status| status.active.is_none()));
        let _turn = session
            .send(SendTurnRequest {
                turn_id: TurnId::new("turn"),
                content: "hello".into(),
                output_schema: None,
                settings: Default::default(),
            })
            .await
            .unwrap();
        let outgoing = captured_params(&mut params, "turn/start").await;
        assert_eq!(
            outgoing.get("serviceTier").and_then(Value::as_str),
            expected.map(|tier| match tier {
                SpeedTier::Default => "default",
                SpeedTier::Fast => "priority",
            })
        );
        session.close().await.unwrap();
        server.abort();
    }
}

#[tokio::test]
async fn steering_uses_the_active_provider_turn_and_projects_each_consumed_input_once() {
    for stop in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            let mut ready_tx = Some(ready_tx);
            let mut accepted = Vec::new();
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                let id = &request["id"];
                let result = match request["method"].as_str().unwrap() {
                    "initialize" => json!({"capabilities":{}}),
                    "initialized" => continue,
                    "thread/start" => json!({"thread":{"id":"root-thread"}}),
                    "turn/start" => json!({"turn":{"id":"provider-turn"}}),
                    "turn/steer" => {
                        let input_id = request["params"]["clientUserMessageId"].as_str().unwrap();
                        assert!(input_id.starts_with("steer:"));
                        assert!(!accepted.iter().any(|previous| previous == input_id));
                        assert_eq!(
                            request["params"],
                            json!({
                                "threadId":"root-thread", "expectedTurnId":"provider-turn",
                                "clientUserMessageId":input_id,
                                "input":[{"type":"text","text":"same","text_elements":[]}]
                            })
                        );
                        accepted.push(input_id.to_owned());
                        let event = json!({"method":"item/completed","params":{
                            "threadId":"root-thread","turnId":"provider-turn","item":{
                                "id":format!("item-{input_id}"),"clientId":input_id,"type":"userMessage",
                                "content":[{"type":"text","text":"same","text_elements":[]}]
                            }
                        }});
                        for _ in 0..2 {
                            socket.send(Message::Text(event.to_string())).await.unwrap();
                        }
                        json!({"turnId":"provider-turn"})
                    }
                    "turn/interrupt" if stop => {
                        socket.send(Message::Text(json!({"method":"turn/completed","params":{
                        "threadId":"root-thread","turn":{"id":"provider-turn","status":"interrupted"}
                    }}).to_string())).await.unwrap();
                        break;
                    }
                    method => panic!("unexpected request {method}"),
                };
                socket
                    .send(Message::Text(json!({"id":id,"result":result}).to_string()))
                    .await
                    .unwrap();
                if request["method"] == "turn/start" {
                    socket.send(Message::Text(json!({"method":"item/agentMessage/delta","params":{
                    "threadId":"root-thread","turnId":"provider-turn","delta":"ready","itemId":"answer"
                }}).to_string())).await.unwrap();
                    ready_tx.take().unwrap().send(()).unwrap();
                }
                if accepted.len() == 2 && !stop {
                    socket.send(Message::Text(json!({"method":"turn/completed","params":{
                    "threadId":"root-thread","turn":{"id":"provider-turn","status":"completed"}
                }}).to_string())).await.unwrap();
                    break;
                }
            }
            assert_eq!(accepted.len(), 2);
        });
        tokio::time::timeout(Duration::from_secs(5), async {
        let events = Arc::new(CapturingSink::default());
        let session = start_test_session(&runtime(format!("ws://{address}")), events.clone()).await;
        let turn_id = TurnId::new("local-turn");
        let turn = session.send(SendTurnRequest {
            turn_id: turn_id.clone(),
            content: "root".into(),
            output_schema: None,
            settings: Default::default(),
        }).await.unwrap();
        ready_rx.await.unwrap();
        // The reader has bound the provider turn once its delta reaches the sink.
        loop {
            if events.events.lock().unwrap().iter().any(|event| matches!(&event.payload,
                HarnessEventPayloadV1::Text(text) if text.text == "ready")) {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(session.steer(&TurnId::new("stale"), "wrong".into()).await.is_err());
        for _ in 0..2 {
            assert_eq!(session.steer(&turn_id, "same".into()).await.unwrap(), turn_id);
        }
        if stop {
            turn.interrupt().await.unwrap();
            assert!(session.steer(&turn_id, "after stop".into()).await.is_err());
        }
        let outcome = turn.await_outcome().await.unwrap();
        assert_eq!(outcome.status, if stop { CompletionStatus::Interrupted } else { CompletionStatus::Completed });
        assert!(session.steer(&turn_id, "too late".into()).await.is_err());
        let _ = session.close().await;
        server.await.unwrap();
        let captured = events.events.lock().unwrap();
        let inputs: Vec<_> = captured.iter().filter(|event|
            matches!(&event.payload, HarnessEventPayloadV1::TurnInput(input) if input.content == "same")
        ).collect();
        assert_eq!(inputs.len(), 2);
        assert_ne!(inputs[0].correlation.item_id, inputs[1].correlation.item_id);
        assert!(inputs.iter().all(|event| event.correlation.turn_id.as_ref() == Some(&turn_id)));
        assert_balanced_turn(&captured, turn_id.as_str(), &outcome);
    }).await.unwrap();
    }
}

/// Oracle: the server records the roots of every registration it receives.
/// However many installed skill roots a session has, the usable ones arrive
/// in a single request and the unusable ones are reported, not sent.
#[tokio::test]
async fn installed_skill_roots_are_registered_in_one_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let registrations = Arc::new(Mutex::new(Vec::<Value>::new()));
    let server = tokio::spawn({
        let registrations = Arc::clone(&registrations);
        async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                if request["method"] == "skills/extraRoots/set" {
                    registrations
                        .lock()
                        .unwrap()
                        .push(request["params"]["extraRoots"].clone());
                }
                let Some(id) = request.get("id") else {
                    continue;
                };
                let result = match request["method"].as_str() {
                    Some("thread/start") => json!({"thread": {"id": "root-thread"}}),
                    _ => json!({}),
                };
                socket
                    .send(Message::Text(
                        json!({"id": id, "result": result}).to_string(),
                    ))
                    .await
                    .unwrap();
            }
        }
    });
    let directory = tempfile::tempdir().unwrap();
    let usable: Vec<_> = ["first", "second", "third"]
        .iter()
        .map(|name| directory.path().join(name))
        .collect();
    for root in &usable {
        std::fs::create_dir(root).unwrap();
    }
    let missing = directory.path().join("missing");
    let runtime = CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        installed_skills_roots: vec![
            usable[0].clone(),
            missing,
            usable[1].clone(),
            usable[2].clone(),
        ],
        ..Default::default()
    });

    let session = start_test_session(&runtime, Arc::new(CapturingSink::default())).await;

    assert_eq!(registrations.lock().unwrap().as_slice(), [json!(usable)]);
    session.close().await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn projected_agent_messages_keep_canonical_ids_across_mixed_provider_id_availability() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let request: Value = serde_json::from_str(&text).unwrap();
            let Some(id) = request.get("id") else {
                continue;
            };
            match request["method"].as_str() {
                Some("initialize") => {
                    socket
                        .send(Message::Text(
                            json!({"id": id, "result": {"capabilities": {}}}).to_string(),
                        ))
                        .await
                        .unwrap();
                }
                Some("thread/start") => {
                    socket
                        .send(Message::Text(
                            json!({"id": id, "result": {"thread": {"id": "root-thread"}}})
                                .to_string(),
                        ))
                        .await
                        .unwrap();
                }
                Some("turn/start") => {
                    socket
                        .send(Message::Text(
                            json!({"id": id, "result": {"turn": {"id": "provider-turn"}}})
                                .to_string(),
                        ))
                        .await
                        .unwrap();
                    for notification in [
                        json!({"method": "item/agentMessage/delta", "params": {"threadId": "root-thread", "turnId": "provider-turn", "delta": "first "}}),
                        json!({"method": "item/completed", "params": {"threadId": "root-thread", "turnId": "provider-turn", "item": {"type": "agentMessage", "id": "p1", "text": "first done"}}}),
                        json!({"method": "item/agentMessage/delta", "params": {"threadId": "root-thread", "turnId": "provider-turn", "delta": "second "}}),
                        json!({"method": "item/completed", "params": {"threadId": "root-thread", "turnId": "provider-turn", "item": {"type": "agentMessage", "id": "p2", "text": "second done"}}}),
                        json!({"method": "item/agentMessage/delta", "params": {"threadId": "root-thread", "turnId": "provider-turn", "itemId": "p3", "delta": "third "}}),
                        json!({"method": "item/completed", "params": {"threadId": "root-thread", "turnId": "provider-turn", "item": {"type": "agentMessage", "text": "third done"}}}),
                        json!({"method": "turn/completed", "params": {"threadId": "root-thread", "turn": {"id": "provider-turn", "status": "completed"}}}),
                    ] {
                        socket
                            .send(Message::Text(notification.to_string()))
                            .await
                            .unwrap();
                    }
                }
                _ => {
                    socket
                        .send(Message::Text(json!({"id": id, "result": {}}).to_string()))
                        .await
                        .unwrap();
                }
            }
        }
    });

    let runtime = CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        ..Default::default()
    });
    let sink = Arc::new(CapturingSink::default());
    let session = start_test_session(&runtime, sink.clone()).await;
    let turn = session
        .send(SendTurnRequest {
            turn_id: TurnId::from("turn-mixed-ids"),
            content: "test mixed ids".into(),
            output_schema: None,
            settings: Default::default(),
        })
        .await
        .unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(2), turn.await_outcome())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed);

    let text_events: Vec<_> = sink
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match &event.payload {
            HarnessEventPayloadV1::Text(text) => Some((
                event.semantics,
                event
                    .correlation
                    .item_id
                    .as_ref()
                    .map(|id| id.as_str().to_owned()),
                text.text.clone(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(text_events.len(), 6, "{text_events:?}");
    let g1 = text_events[0].1.clone().expect("first delta id");
    let g2 = text_events[2].1.clone().expect("second delta id");
    assert_ne!(g1, g2);
    assert_eq!(text_events[1].1.as_deref(), Some(g1.as_str()));
    assert_eq!(text_events[3].1.as_deref(), Some(g2.as_str()));
    assert_eq!(text_events[4].1.as_deref(), Some("p3"));
    assert_eq!(text_events[5].1.as_deref(), Some("p3"));

    session.close().await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
}
