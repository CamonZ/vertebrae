use super::{AutomaticControl, TestLauncher, start_test_session};
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::codex::{CodexCustomModelProvider, CodexProviderConfig, CodexRuntime};
use crate::lifecycle::{LifecycleProbeSink, assert_balanced_turn};
use crate::test_support::{WATCHDOG, pass, until};
use async_trait::async_trait;
use futures::{FutureExt, SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, mpsc, oneshot},
    task::JoinHandle,
};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};
use vertebrae_core::session::{
    BackgroundWorkStatus, CompactionState, CompletionStatus, ControlDecision,
    ControlRequestEnvelope, ControlResolution, ControlSink, EventSink, HarnessError,
    HarnessEventPayloadV1 as P, HarnessEventV1, HarnessRuntime, PermissionMode, RequestConfig,
    ResolutionSource, RunRequest, SendTurnRequest, SessionCloseStatus, SessionHandle, SessionId,
    SessionMode, SpeedTier, StartSessionRequest, StreamId, ThreadId, ToolStatus, TurnHandle,
    TurnId, TurnInputProvenance, TurnOutcome, TurnSettings,
};

pub(super) type WsStream = WebSocketStream<TcpStream>;

#[derive(Default)]
pub(super) struct CapturingSink {
    events: Mutex<Vec<HarnessEventV1>>,
}

impl CapturingSink {
    pub(super) fn snapshot(&self) -> Vec<HarnessEventV1> {
        self.events.lock().unwrap().clone()
    }
}

#[async_trait]
impl EventSink for CapturingSink {
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        self.events.lock().unwrap().push(event);
        Ok(())
    }
}

#[derive(Default)]
struct CapturingControl {
    requests: Mutex<Vec<ControlRequestEnvelope>>,
}

#[async_trait]
impl ControlSink for CapturingControl {
    async fn request(
        &self,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        self.requests.lock().unwrap().push(request.clone());
        Ok(ControlResolution {
            request_id: request.request_id,
            source: ResolutionSource::Consumer,
            decision: Some(ControlDecision::AllowOnce),
            message: None,
        })
    }
}

pub(super) fn turn_done_msg(thread: &str, turn: Value) -> Value {
    json!({"method": "turn/completed", "params": {"threadId": thread, "turn": turn}})
}

pub(super) fn item_msg(method: &str, thread: &str, turn: &str, item: Value) -> Value {
    json!({"method": method, "params": {"threadId": thread, "turnId": turn, "item": item}})
}

pub(super) async fn send_json(socket: &mut WsStream, value: Value) {
    socket.send(Message::Text(value.to_string())).await.unwrap();
}

pub(super) async fn send_result(socket: &mut WsStream, id: &Value, result: Value) {
    send_json(socket, json!({"id": id, "result": result})).await;
}

pub(super) async fn send_turn_completed(
    socket: &mut WsStream,
    thread: &str,
    turn: &str,
    status: &str,
) {
    send_json(
        socket,
        turn_done_msg(thread, json!({"id": turn, "status": status})),
    )
    .await;
}

pub(super) async fn next_request(socket: &mut WsStream) -> Option<Value> {
    match socket.next().await? {
        Ok(Message::Text(text)) => Some(serde_json::from_str(&text).unwrap()),
        _ => None,
    }
}

pub(super) async fn spawn_ws_server<F, Fut>(handler: F) -> (String, JoinHandle<()>)
where
    F: FnOnce(WsStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        handler(accept_async(stream).await.unwrap()).await;
    });
    (format!("ws://{address}"), task)
}

async fn spawn_turn_server(
    turn_id: &'static str,
    notifications: Vec<Value>,
) -> (String, JoinHandle<()>, Arc<Mutex<Vec<String>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let (url, task) = spawn_ws_server(move |mut socket| async move {
        while let Some(request) = next_request(&mut socket).await {
            let Some(method) = request.get("method").and_then(Value::as_str) else {
                continue;
            };
            captured.lock().unwrap().push(method.to_string());
            let Some(id) = request.get("id") else {
                continue;
            };
            match method {
                "initialize" => send_result(&mut socket, id, json!({"capabilities": {}})).await,
                "thread/start" => {
                    send_result(
                        &mut socket,
                        id,
                        json!({"thread": {"id": "root-thread"}, "model": "gpt-test"}),
                    )
                    .await;
                }
                "turn/start" => {
                    send_result(&mut socket, id, json!({"turn": {"id": turn_id}})).await;
                    for n in &notifications {
                        send_json(&mut socket, n.clone()).await;
                    }
                }
                _ => send_result(&mut socket, id, json!({})).await,
            }
        }
    })
    .await;
    (url, task, requests)
}

async fn mock_server() -> (String, JoinHandle<()>, Arc<Mutex<Vec<String>>>) {
    spawn_turn_server(
        "turn-1",
        vec![
            json!({"method":"turn/started","params":{"threadId":"root-thread","turn":{"id":"turn-1","status":"inProgress"}}}),
            json!({"method":"mcpServer/startupStatus/updated","params":{"threadId":"root-thread","name":"node_repl","status":"ready"}}),
            json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":21}}}}),
            json!({"method":"thread/name/updated","params":{"threadId":"root-thread","threadName":"Native Codex Title"}}),
            json!({"id":"approval-1","method":"item/commandExecution/requestApproval","params":{"requestId":"approval-1","threadId":"root-thread","turnId":"turn-1","command":"pwd"}}),
            json!({"id":"child-approval","method":"item/commandExecution/requestApproval","params":{"requestId":"child-approval","threadId":"child-thread","turnId":"child-turn","command":"pwd"}}),
            json!({"method":"item/agentMessage/delta","params":{"threadId":"root-thread","turnId":"turn-1","delta":"hello"}}),
            item_msg("item/started", "root-thread", "turn-1", json!({"id":"tool-1","type":"commandExecution","command":"pwd"})),
            item_msg("item/completed", "root-thread", "turn-1", json!({"id":"tool-1","type":"commandExecution","command":"pwd","aggregatedOutput":"/tmp","exitCode":0})),
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":"root-thread","turnId":"turn-1","tokenUsage":{"last":{"inputTokens":2,"outputTokens":3,"totalTokens":5},"total":{"inputTokens":2,"outputTokens":3,"totalTokens":5},"modelContextWindow":100}}}),
            json!({"method":"error","params":{"threadId":"root-thread","turnId":"turn-1","message":"recoverable diagnostic"}}),
            item_msg("item/completed", "root-thread", "turn-1", json!({"type":"agentMessage","text":"hello"})),
            turn_done_msg("root-thread", json!({"id":"turn-1","status":"completed","durationMs":12})),
        ],
    )
    .await
}

pub(super) fn runtime(url: String) -> CodexRuntime {
    CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        ..Default::default()
    })
}

pub(super) fn turn_req(id: &str, content: &str) -> SendTurnRequest {
    SendTurnRequest {
        turn_id: TurnId::from(id),
        content: content.into(),
        output_schema: None,
        settings: Default::default(),
    }
}

pub(super) fn start_req(mode: SessionMode, config: RequestConfig) -> StartSessionRequest {
    StartSessionRequest {
        session_id: SessionId::new("execution-1"),
        stream_id: StreamId::new("stream"),
        mode,
        config,
    }
}

async fn start_configured(
    url: String,
    mode: SessionMode,
    config: RequestConfig,
    sink: Arc<dyn EventSink>,
) -> Arc<dyn SessionHandle> {
    runtime(url)
        .start_session(start_req(mode, config), sink, Arc::new(AutomaticControl))
        .await
        .unwrap()
}

pub(super) async fn await_outcome(turn: &dyn TurnHandle) -> TurnOutcome {
    tokio::time::timeout(Duration::from_secs(2), turn.await_outcome())
        .await
        .unwrap()
        .unwrap()
}

async fn wait_for_method(requests: &Mutex<Vec<String>>, method: &str) {
    until(method, || {
        requests.lock().unwrap().iter().any(|seen| seen == method)
    })
    .await;
}

async fn finish_server(server: JoinHandle<()>) {
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
}

async fn captured_params(
    params: &mut mpsc::UnboundedReceiver<(String, Value)>,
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
    TurnDone(&'static str),
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
/// How long an interrupted turn waits for the provider to end it.
const TERMINAL_EXIT_TIMEOUT: Duration = Duration::from_secs(20);

/// Limits that only a silent provider reaches. Tests of the limits themselves
/// use `pass`.
fn lifecycle_runtime(url: String) -> CodexRuntime {
    CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        request_timeout: REQUEST_TIMEOUT,
        terminal_exit_timeout: TERMINAL_EXIT_TIMEOUT,
        launch_attempts: 1,
        ..Default::default()
    })
}

struct LifecycleFixture {
    session: Arc<dyn SessionHandle>,
    events: Arc<CapturingSink>,
    requests: Arc<Mutex<Vec<String>>>,
    notify: Arc<Notify>,
    server: JoinHandle<()>,
}

impl LifecycleFixture {
    async fn start(scenario: LifecycleScenario) -> Self {
        let (url, server, requests, notify) = lifecycle_server(scenario).await;
        let events = Arc::new(CapturingSink::default());
        let session = start_test_session(&lifecycle_runtime(url), events.clone()).await;
        Self {
            session,
            events,
            requests,
            notify,
            server,
        }
    }

    async fn outcome(&self, turn: &Arc<dyn TurnHandle>) -> TurnOutcome {
        tokio::time::timeout(WATCHDOG, turn.await_outcome())
            .await
            .expect("the turn never ended")
            .unwrap()
    }

    async fn wait_for_event(&self, what: &str, expected: impl Fn(&HarnessEventV1) -> bool) {
        until(what, || {
            self.events.events.lock().unwrap().iter().any(&expected)
        })
        .await;
    }

    async fn close(self) {
        self.session.close().await.unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.server).await;
    }
}

async fn emit_child_then_root(socket: &mut WsStream, root_completion: &Notify) {
    for (method, thread, item) in [
        (
            "item/completed",
            "root-thread",
            json!({"type":"subAgentActivity","id":"spawn-real","kind":"started","agentThreadId":"child-thread"}),
        ),
        (
            "item/started",
            "root-thread",
            json!({"type":"collabAgentToolCall","id":"wait-call","tool":"wait","status":"inProgress","agentsStates":{}}),
        ),
        (
            "item/completed",
            "root-thread",
            json!({"type":"collabAgentToolCall","id":"wait-call","tool":"wait","status":"completed","agentsStates":{}}),
        ),
        (
            "item/completed",
            "root-thread",
            json!({"type":"subAgentActivity","id":"synthetic-completed","kind":"completed","agentThreadId":"child-thread"}),
        ),
        (
            "item/started",
            "child-thread",
            json!({"type":"commandExecution","id":"child-call","command":"echo child","status":"inProgress"}),
        ),
        (
            "item/completed",
            "child-thread",
            json!({"type":"commandExecution","id":"child-call","command":"echo child","status":"completed","aggregatedOutput":"child","exitCode":0}),
        ),
    ] {
        let turn = if thread == "root-thread" {
            "provider-turn"
        } else {
            "child-turn"
        };
        send_json(socket, item_msg(method, thread, turn, item)).await;
    }
    send_turn_completed(socket, "child-thread", "child-turn", "completed").await;
    send_json(
        socket,
        json!({"method": "item/agentMessage/delta", "params": {"threadId": "root-thread", "turnId": "provider-turn", "delta": "still working"}}),
    )
    .await;
    root_completion.notified().await;
    send_turn_completed(socket, "root-thread", "provider-turn", "completed").await;
}

async fn emit_lifecycle_turn_events(
    socket: &mut WsStream,
    scenario: LifecycleScenario,
    root_completion: &Notify,
) -> bool {
    match scenario {
        LifecycleScenario::WebSocketLoss => {
            socket.close(None).await.unwrap();
            return true;
        }
        LifecycleScenario::DecodeFailure => {
            send_json(
                socket,
                json!({"method": "item/agentMessage/delta", "params": null}),
            )
            .await;
        }
        LifecycleScenario::DuplicateTerminal => {
            // The command outlives the turn, so its end is reported after both.
            let command = |status: &str| json!({"type":"commandExecution","id":"background","command":"sleep","status":status,"exitCode":0});
            let started = item_msg(
                "item/started",
                "root-thread",
                "provider-turn",
                command("inProgress"),
            );
            let completed = item_msg(
                "item/completed",
                "root-thread",
                "provider-turn",
                command("completed"),
            );

            send_json(socket, started).await;
            for status in ["completed", "failed"] {
                send_turn_completed(socket, "root-thread", "provider-turn", status).await;
            }
            send_json(socket, completed).await;
        }
        LifecycleScenario::ChildThenRootTerminal => {
            emit_child_then_root(socket, root_completion).await;
        }
        LifecycleScenario::TurnDone(turn_json) => {
            let turn: Value = serde_json::from_str(turn_json).unwrap();
            send_json(socket, turn_done_msg("root-thread", turn)).await;
        }
        LifecycleScenario::ControlledSuccess => {
            root_completion.notified().await;
            let msg = turn_done_msg(
                "root-thread",
                json!({"id":"provider-turn","status":"completed"}),
            );
            let _ = socket.send(Message::Text(msg.to_string())).await;
        }
        LifecycleScenario::InterruptCompleted
        | LifecycleScenario::InterruptFallback
        | LifecycleScenario::InterruptNoAck
        | LifecycleScenario::TurnStartRejected
        | LifecycleScenario::TurnStartTimeout => {}
    }
    false
}

async fn lifecycle_server(
    scenario: LifecycleScenario,
) -> (String, JoinHandle<()>, Arc<Mutex<Vec<String>>>, Arc<Notify>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let root_completion = Arc::new(Notify::new());
    let server_notify = Arc::clone(&root_completion);
    let (url, task) = spawn_ws_server(move |mut socket| async move {
        while let Some(request) = next_request(&mut socket).await {
            let Some(method) = request.get("method").and_then(Value::as_str) else {
                continue;
            };
            captured.lock().unwrap().push(method.to_string());
            let Some(id) = request.get("id") else {
                continue;
            };
            match method {
                "initialize" => send_result(&mut socket, id, json!({"capabilities": {}})).await,
                "thread/start" => send_result(&mut socket, id, json!({"thread": {"id": "root-thread"}})).await,
                "turn/start" => match scenario {
                    LifecycleScenario::TurnStartRejected => {
                        send_json(&mut socket, json!({"id": id, "error": {"code": -32000, "message": "turn rejected"}})).await;
                    }
                    LifecycleScenario::TurnStartTimeout => {}
                    LifecycleScenario::WebSocketLoss
                    | LifecycleScenario::DecodeFailure
                    | LifecycleScenario::DuplicateTerminal
                    | LifecycleScenario::ChildThenRootTerminal
                    | LifecycleScenario::InterruptCompleted
                    | LifecycleScenario::InterruptFallback
                    | LifecycleScenario::InterruptNoAck
                    | LifecycleScenario::ControlledSuccess
                    | LifecycleScenario::TurnDone(_) => {
                        send_result(&mut socket, id, json!({"turn": {"id": "provider-turn"}})).await;
                        if emit_lifecycle_turn_events(&mut socket, scenario, &server_notify).await {
                            break;
                        }
                    }
                },
                "turn/interrupt" => {
                    if matches!(scenario, LifecycleScenario::InterruptNoAck) {
                        continue;
                    }
                    send_result(&mut socket, id, json!({})).await;
                    if matches!(scenario, LifecycleScenario::InterruptCompleted) {
                        send_turn_completed(&mut socket, "root-thread", "provider-turn", "interrupted").await;
                    }
                }
                _ => send_result(&mut socket, id, json!({})).await,
            }
        }
    })
    .await;
    (url, task, requests, root_completion)
}

async fn settings_server(
    missing_thread: bool,
    reject_first: bool,
    service_tier: Option<&'static str>,
) -> (
    String,
    JoinHandle<()>,
    mpsc::UnboundedReceiver<(String, Value)>,
) {
    let (params_tx, params_rx) = mpsc::unbounded_channel();
    let (url, server) = spawn_ws_server(move |mut socket| async move {
        let mut turn_number = 0;
        while let Some(request) = next_request(&mut socket).await {
            let (Some(method), Some(id)) = (request.get("method").and_then(Value::as_str), request.get("id")) else {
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
                "thread/resume" | "thread/fork" if missing_thread => json!({
                    "id": id,
                    "error": {"code": -32600, "message": "no rollout found for thread id root-thread"},
                }),
                "thread/start" | "thread/resume" => {
                    json!({"id": id, "result": {"thread": {"id": "root-thread"}, "serviceTier": service_tier}})
                }
                "thread/fork" => json!({"id": id, "result": {"thread": {"id": "forked-thread"}}}),
                "turn/start" => json!({"id": id, "result": {"turn": {"id": "provider-turn"}}}),
                _ => json!({"id": id, "result": {}}),
            };
            send_json(&mut socket, response).await;
            if reject_first && method == "turn/start" && turn_number > 1 {
                send_turn_completed(&mut socket, "root-thread", "provider-turn", "completed").await;
            }
        }
    })
    .await;
    (url, server, params_rx)
}

fn assert_persistent_session_events(events: &[HarnessEventV1]) {
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.payload, P::SessionStarted(s) if s.provider == "openai"))
    );
    assert!(events.iter().any(|e| matches!(&e.payload, P::SessionTitle(t) if t.title == "Native Codex Title" && e.correlation.thread_id.as_ref() == Some(&ThreadId::from("root-thread")))));
    assert!(events.iter().any(|e| matches!(&e.payload, P::TurnInput(i) if i.content == "hello" && i.provenance == TurnInputProvenance::Human)));
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.payload, P::Text(t) if t.text == "hello"))
    );
    assert!(events.iter().any(
        |e| matches!(&e.payload, P::TurnFinished(o) if o.status == CompletionStatus::Completed)
    ));
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.payload, P::ToolCall(t) if t.tool_call_id.as_str() == "tool-1"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.payload, P::ToolOutput(t) if t.tool_call_id.as_str() == "tool-1"))
    );
    assert!(events.iter().any(|e| matches!(&e.payload, P::Usage(u) if u.turn_delta.as_ref().is_some_and(|d| d.tokens.input_tokens == 2))));
    assert!(
        events.iter().any(
            |e| matches!(&e.payload, P::Error(err) if err.message == "recoverable diagnostic")
        )
    );
    assert!(!events.iter().any(|e| matches!(&e.payload, P::Warning(_))));
    assert!(
        !events
            .iter()
            .any(|e| e.correlation.turn_id.as_ref() == Some(&TurnId::from("turn-1")))
    );

    let ids: Vec<_> = events
        .iter()
        .filter(|e| matches!(&e.payload, P::Text(_)))
        .map(|e| &e.correlation.item_id)
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(ids[0].is_some() && ids[0] == ids[1]);
    assert_root_turn_correlation(events);
}

fn assert_root_turn_correlation(events: &[HarnessEventV1]) {
    let root_events: Vec<_> = events
        .iter()
        .filter(|e| {
            matches!(
                e.payload,
                P::TurnStarted(_)
                    | P::TurnInput(_)
                    | P::Text(_)
                    | P::ToolCall(_)
                    | P::ToolOutput(_)
                    | P::Usage(_)
                    | P::Error(_)
                    | P::TurnFinished(_)
            )
        })
        .collect();
    assert_eq!(root_events.len(), 9);
    assert!(root_events.iter().all(|e| {
        e.correlation.turn_id.as_ref() == Some(&TurnId::from("turn"))
            && e.correlation.thread_id.as_ref() == Some(&ThreadId::from("root-thread"))
    }));
}

fn assert_captured_controls(controls: &[ControlRequestEnvelope]) {
    assert_eq!(controls.len(), 2);
    let root = controls
        .iter()
        .find(|c| c.request_id.as_str() == "approval-1")
        .unwrap();
    assert_eq!(
        root.session_id.as_ref(),
        Some(&SessionId::from("root-thread"))
    );
    assert_eq!(root.turn_id.as_ref(), Some(&TurnId::from("turn")));
    assert_eq!(
        root.thread_id.as_ref(),
        Some(&ThreadId::from("root-thread"))
    );
    assert_eq!(root.is_root, Some(true));
    let child = controls
        .iter()
        .find(|c| c.request_id.as_str() == "child-approval")
        .unwrap();
    assert_eq!(child.turn_id.as_ref(), Some(&TurnId::from("child-turn")));
    assert_eq!(
        child.thread_id.as_ref(),
        Some(&ThreadId::from("child-thread"))
    );
    assert_eq!(child.is_root, Some(false));
}

#[tokio::test]
async fn persistent_session_emits_normalized_turn_and_human_input() {
    let (url, server, requests) = mock_server().await;
    let events = Arc::new(CapturingSink::default());
    let controls = Arc::new(CapturingControl::default());
    let session = runtime(url)
        .start_session(
            start_req(SessionMode::New, Default::default()),
            events.clone(),
            controls.clone(),
        )
        .await
        .unwrap();
    let turn = session.send(turn_req("turn", "hello")).await.unwrap();
    assert_eq!(
        await_outcome(turn.as_ref()).await.status,
        CompletionStatus::Completed
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while controls.requests.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    assert_persistent_session_events(&events.snapshot());
    assert_captured_controls(&controls.requests.lock().unwrap());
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
    finish_server(server).await;
}

#[tokio::test]
async fn persistent_session_satisfies_shared_lifecycle_ordering() {
    let (url, server, _) = mock_server().await;
    let sink = Arc::new(LifecycleProbeSink::default());
    let session = start_test_session(&runtime(url), sink.clone()).await;
    let turn = session
        .send(turn_req("shared-ordering", "hello"))
        .await
        .unwrap();
    let outcome = sink
        .await_ordered_outcome(&turn, CompletionStatus::Completed)
        .await;
    assert_eq!(outcome.result_text.as_deref(), Some("hello"));
    session.close().await.unwrap();
    finish_server(server).await;
}

#[tokio::test]
async fn custom_model_provider_is_selected_on_thread_start() {
    let (url, server, mut params) = settings_server(false, false, None).await;
    let rt = CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        model_provider: Some("ignored-upstream".into()),
        custom_model_provider: Some(CodexCustomModelProvider {
            id: "openrouter".into(),
            base_url: Some("https://openrouter.ai/api/v1".into()),
            ..Default::default()
        }),
        ..Default::default()
    });
    let session = start_test_session(&rt, Arc::new(CapturingSink::default())).await;
    assert_eq!(
        captured_params(&mut params, "thread/start").await["modelProvider"],
        "openrouter"
    );
    let _ = session.close().await;
    server.abort();
}

#[tokio::test]
async fn reopened_threads_preserve_identity_and_send_effort_per_turn() {
    for (mode, open_method, expected_thread, absent_fields) in [
        (
            SessionMode::Resume("root-thread".into()),
            "thread/resume",
            "root-thread",
            &["effort", "developerInstructions"][..],
        ),
        (
            SessionMode::Fork("root-thread".into()),
            "thread/fork",
            "forked-thread",
            &[
                "lastTurnId",
                "effort",
                "developerInstructions",
                "personality",
            ][..],
        ),
    ] {
        let (url, server, mut params) = settings_server(false, false, None).await;
        let session = start_configured(
            url,
            mode,
            RequestConfig {
                model: Some("gpt-test".into()),
                reasoning_effort: Some("high".into()),
                personality: Some("pragmatic".into()),
                developer_instructions: Some("standing rules".into()),
                ..Default::default()
            },
            Arc::new(CapturingSink::default()),
        )
        .await;
        assert_eq!(
            session.provider_resume_id().unwrap().as_str(),
            expected_thread
        );

        let open = captured_params(&mut params, open_method).await;
        assert_eq!(open["threadId"], "root-thread");
        assert_eq!(open["model"], "gpt-test");
        for field in absent_fields {
            assert!(open.get(*field).is_none(), "{open}");
        }

        let _turn = session.send(turn_req("turn", "continue")).await.unwrap();
        let turn = captured_params(&mut params, "turn/start").await;
        assert_eq!(turn["threadId"], expected_thread);
        assert_eq!(turn["effort"], "high");
        let _ = session.close().await;
        server.abort();
    }
}

#[tokio::test]
async fn turn_settings_switch_model_effort_and_permissions_in_the_same_thread() {
    let (url, server, mut params) = settings_server(false, false, None).await;
    let session = start_configured(
        url,
        SessionMode::Resume("root-thread".into()),
        RequestConfig {
            model: Some("gpt-test".into()),
            reasoning_effort: Some("high".into()),
            ..Default::default()
        },
        Arc::new(CapturingSink::default()),
    )
    .await;
    let _resume = captured_params(&mut params, "thread/resume").await;

    let _turn = session
        .send(SendTurnRequest {
            settings: TurnSettings {
                speed_tier: None,
                model: Some("gpt-other".into()),
                reasoning_effort: Some("low".into()),
                permission_mode: Some(PermissionMode::BypassPermissions),
            },
            ..turn_req("turn", "continue")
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
    let (url, server, mut params) = settings_server(false, false, None).await;
    let session = start_configured(
        url,
        SessionMode::New,
        RequestConfig {
            reasoning_effort: Some("high".into()),
            ..Default::default()
        },
        Arc::new(CapturingSink::default()),
    )
    .await;
    assert_eq!(
        captured_params(&mut params, "thread/start").await["effort"],
        "high"
    );
    let _turn = session.send(turn_req("turn", "work")).await.unwrap();
    assert!(
        captured_params(&mut params, "turn/start")
            .await
            .get("effort")
            .is_none()
    );
    let _ = session.close().await;
    server.abort();
}

#[tokio::test]
async fn missing_rollout_resume_and_fork_report_session_not_found() {
    for mode in [
        SessionMode::Resume("root-thread".into()),
        SessionMode::Fork("root-thread".into()),
    ] {
        let (url, server, _params) = settings_server(true, false, None).await;
        let rt = CodexRuntime::new(CodexProviderConfig {
            launcher: Some(Arc::new(TestLauncher { url })),
            launch_attempts: 1,
            ..Default::default()
        });
        let err = rt
            .start_session(
                start_req(mode, Default::default()),
                Arc::new(CapturingSink::default()),
                Arc::new(AutomaticControl),
            )
            .await
            .err()
            .expect("an unknown thread must not start a session");
        assert!(matches!(&err, HarnessError::SessionNotFound(msg) if msg.contains("root-thread")));
        server.abort();
    }
}

#[tokio::test]
async fn one_shot_emits_run_finished_and_cleans_up() {
    let (url, server, _) = mock_server().await;
    let events = Arc::new(CapturingSink::default());
    let run = runtime(url)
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
    let captured = events.snapshot();
    assert!(captured.iter().any(
        |e| matches!(&e.payload, P::RunFinished(o) if o.status == CompletionStatus::Completed)
    ));
    assert!(
        captured
            .iter()
            .any(|e| matches!(&e.payload, P::SessionClosed(_)))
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
        let fixture = LifecycleFixture::start(scenario).await;
        let turn = fixture
            .session
            .send(turn_req("failed-turn", "hello"))
            .await
            .unwrap();
        if matches!(scenario, LifecycleScenario::TurnStartTimeout) {
            wait_for_method(&fixture.requests, "turn/start").await;
            pass(REQUEST_TIMEOUT).await;
        }
        let outcome = fixture.outcome(&turn).await;
        assert_eq!(outcome.status, CompletionStatus::Failed);
        assert!(outcome.error.as_deref().unwrap().contains(expected_error));
        assert_balanced_turn(&fixture.events.snapshot(), "failed-turn", &outcome);
        fixture.close().await;
    }
}

#[tokio::test]
async fn queued_cancellation_is_balanced_without_starting_provider_work() {
    let fixture = LifecycleFixture::start(LifecycleScenario::ControlledSuccess).await;
    let first = fixture
        .session
        .send(turn_req("first", "first"))
        .await
        .unwrap();
    wait_for_method(&fixture.requests, "turn/start").await;
    let queued = fixture
        .session
        .send(turn_req("queued", "queued"))
        .await
        .unwrap();
    queued.interrupt().await.unwrap();
    fixture.notify.notify_one();

    assert_eq!(
        fixture.outcome(&first).await.status,
        CompletionStatus::Completed
    );
    let queued_outcome = fixture.outcome(&queued).await;
    assert_eq!(queued_outcome.status, CompletionStatus::Cancelled);
    assert_balanced_turn(&fixture.events.snapshot(), "queued", &queued_outcome);
    assert_eq!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.as_str() == "turn/start")
            .count(),
        1
    );
    fixture.close().await;
}

#[tokio::test]
async fn explicit_session_close_preserves_terminal_before_outcome_ordering() {
    let (url, server, requests, notify) =
        lifecycle_server(LifecycleScenario::ControlledSuccess).await;
    let sink = Arc::new(LifecycleProbeSink::default());
    let session = start_test_session(&lifecycle_runtime(url), sink.clone()).await;
    let turn = session.send(turn_req("closed", "hello")).await.unwrap();
    wait_for_method(&requests, "turn/start").await;
    let close = tokio::spawn({
        let session = session.clone();
        async move { session.close().await }
    });

    let outcome = sink
        .await_ordered_outcome(&turn, CompletionStatus::Interrupted)
        .await;
    assert_eq!(outcome.error.as_deref(), Some("Codex turn interrupted"));
    notify.notify_one();
    let closed = tokio::time::timeout(WATCHDOG, close).await.unwrap();
    assert_eq!(closed.unwrap().unwrap().status, SessionCloseStatus::Closed);
    finish_server(server).await;
}

#[tokio::test]
async fn in_flight_interrupt_waits_for_provider_terminal_outcome() {
    let fixture = LifecycleFixture::start(LifecycleScenario::InterruptCompleted).await;
    let turn = fixture
        .session
        .send(turn_req("interrupt", "hello"))
        .await
        .unwrap();
    wait_for_method(&fixture.requests, "turn/start").await;
    turn.interrupt().await.unwrap();
    assert!(
        fixture
            .session
            .steer(turn.turn_id(), "after stop".into())
            .await
            .is_err()
    );
    assert!(
        !fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "turn/steer")
    );

    let outcome = fixture.outcome(&turn).await;
    assert_eq!(outcome.status, CompletionStatus::Interrupted);
    assert!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "turn/interrupt")
    );
    assert_balanced_turn(&fixture.events.snapshot(), "interrupt", &outcome);
    fixture.close().await;
}

#[tokio::test]
async fn in_flight_interrupt_uses_bounded_interrupted_fallback() {
    for scenario in [
        LifecycleScenario::InterruptFallback,
        LifecycleScenario::InterruptNoAck,
    ] {
        let fixture = LifecycleFixture::start(scenario).await;
        let turn = fixture
            .session
            .send(turn_req("fallback", "hello"))
            .await
            .unwrap();
        wait_for_method(&fixture.requests, "turn/start").await;
        turn.interrupt().await.unwrap();
        wait_for_method(&fixture.requests, "turn/interrupt").await;
        assert!(turn.await_outcome().now_or_never().is_none());

        pass(TERMINAL_EXIT_TIMEOUT).await;
        let outcome = turn
            .await_outcome()
            .now_or_never()
            .expect("the fallback is due")
            .unwrap();
        assert_eq!(outcome.status, CompletionStatus::Interrupted);
        assert_balanced_turn(&fixture.events.snapshot(), "fallback", &outcome);
        fixture.close().await;
    }
}

#[tokio::test]
async fn duplicate_provider_terminal_notifications_settle_root_once() {
    let fixture = LifecycleFixture::start(LifecycleScenario::DuplicateTerminal).await;
    let turn = fixture
        .session
        .send(turn_req("duplicate", "hello"))
        .await
        .unwrap();
    let outcome = fixture.outcome(&turn).await;
    assert_eq!(outcome.status, CompletionStatus::Completed);
    fixture
        .wait_for_event("the command that ends after the second terminal", |event| {
            matches!(&event.payload, P::BackgroundWork(work) if work.status == BackgroundWorkStatus::Completed)
        })
        .await;
    assert_balanced_turn(&fixture.events.snapshot(), "duplicate", &outcome);
    fixture.close().await;
}

#[tokio::test]
async fn child_terminal_does_not_settle_the_root_turn_handle() {
    let fixture = LifecycleFixture::start(LifecycleScenario::ChildThenRootTerminal).await;
    let turn = fixture
        .session
        .send(turn_req("root", "hello"))
        .await
        .unwrap();

    // The provider says this after the child has ended.
    fixture
        .wait_for_event(
            "more output from the root",
            |event| matches!(&event.payload, P::Text(text) if text.text == "still working"),
        )
        .await;
    assert!(turn.await_outcome().now_or_never().is_none());
    fixture.notify.notify_one();

    let outcome = fixture.outcome(&turn).await;
    assert_eq!(outcome.status, CompletionStatus::Completed);
    let captured = fixture.events.snapshot();
    assert_balanced_turn(&captured, "root", &outcome);
    assert!(captured.iter().any(|e| {
        e.correlation.turn_id.as_ref() == Some(&TurnId::from("child-turn"))
            && matches!(&e.payload, P::TurnFinished(c) if c.status == CompletionStatus::Completed)
    }));
    assert!(captured.iter().any(|e| {
        matches!(&e.payload, P::ToolCall(c) if c.tool_call_id.as_str() == "child-call")
            && e.correlation
                .parent_tool_call_id
                .as_ref()
                .is_some_and(|id| id.as_str() == "spawn-real")
    }));
    assert!(captured.iter().any(|e| {
        matches!(&e.payload, P::ToolOutput(o) if o.tool_call_id.as_str() == "wait-call" && o.status == ToolStatus::Completed)
    }));
    fixture.close().await;
}

#[tokio::test]
async fn structured_output_is_validated_before_terminal_settlement() {
    let count_schema = json!({"type":"object","properties":{"count":{"type":"integer"}},"required":["count"],"additionalProperties":false});
    for (turn_json, schema, expected_status, expected_error, expected_output) in [
        (
            r#"{"id":"provider-turn","status":"completed","structuredOutput":{"count":1}}"#,
            count_schema.clone(),
            CompletionStatus::Completed,
            None,
            Some(json!({"count": 1})),
        ),
        (
            r#"{"id":"provider-turn","status":"completed","result":"not json"}"#,
            count_schema.clone(),
            CompletionStatus::Failed,
            Some("not valid JSON"),
            None,
        ),
        (
            r#"{"id":"provider-turn","status":"completed","structuredOutput":"ok"}"#,
            json!({"type": "string"}),
            CompletionStatus::Completed,
            None,
            Some(json!("ok")),
        ),
        (
            r#"{"id":"provider-turn","status":"completed","structuredOutput":{"count":"wrong"}}"#,
            count_schema,
            CompletionStatus::Failed,
            Some("did not match the requested schema"),
            Some(json!({"count": "wrong"})),
        ),
        (
            r#"{"id":"provider-turn","status":"completed","structuredOutput":{"count":1}}"#,
            json!({"type": 7}),
            CompletionStatus::Failed,
            Some("schema could not be compiled"),
            Some(json!({"count": 1})),
        ),
    ] {
        let fixture = LifecycleFixture::start(LifecycleScenario::TurnDone(turn_json)).await;
        let turn = fixture
            .session
            .send(SendTurnRequest {
                output_schema: Some(schema),
                ..turn_req("structured", "return structured output")
            })
            .await
            .unwrap();
        let outcome = fixture.outcome(&turn).await;
        assert_eq!(outcome.status, expected_status);
        assert_eq!(outcome.structured_output, expected_output);
        match expected_error {
            Some(expected) => assert!(outcome.error.as_deref().unwrap().contains(expected)),
            None => assert!(outcome.error.is_none()),
        }
        assert_balanced_turn(&fixture.events.snapshot(), "structured", &outcome);
        fixture.close().await;
    }
}

async fn spawn_compaction_server(
    scenario: &'static str,
) -> (
    String,
    JoinHandle<()>,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
) {
    let (ack_tx, ack_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let (url, server) = spawn_ws_server(move |mut socket| async move {
        let (mut ack, mut finish) = (Some(ack_tx), Some(finish_rx));
        while let Some(request) = next_request(&mut socket).await {
            let method = request["method"].as_str().unwrap_or_default();
            let Some(id) = request.get("id") else {
                continue;
            };
            assert_ne!(method, "turn/start", "compaction must never submit prompt text");
            match method {
                "thread/start" => send_result(&mut socket, id, json!({"thread":{"id":"root-thread"}})).await,
                "thread/compact/start" => {
                    assert_eq!(request["params"], json!({"threadId":"root-thread"}));
                    if scenario == "reject" {
                        send_json(&mut socket, json!({"id":id,"error":{"code":-1,"message":"rejected"}})).await;
                        continue;
                    }
                    send_result(&mut socket, id, json!({})).await;
                    send_json(&mut socket, json!({"method":"turn/started","params":{"threadId":"root-thread","turn":{"id":"compact-turn"}}})).await;
                    ack.take().unwrap().send(()).unwrap();
                    finish.take().unwrap().await.unwrap();
                    if scenario == "disconnect" {
                        break;
                    }
                    if scenario == "error" {
                        send_json(&mut socket, json!({"method":"error","params":{"threadId":"root-thread","turnId":"compact-turn","error":{"message":"compaction failed"}}})).await;
                    } else if scenario == "success" {
                        send_json(&mut socket, item_msg("item/completed", "root-thread", "compact-turn", json!({"type":"contextCompaction","id":"compact-item"}))).await;
                        for (thread, turn) in [("child", "child-turn"), ("root-thread", "stale-turn"), ("root-thread", "compact-turn")] {
                            send_turn_completed(&mut socket, thread, turn, "completed").await;
                        }
                    }
                }
                _ => {
                    if socket.send(Message::Text(json!({"id": id, "result": {}}).to_string())).await.is_err() {
                        break;
                    }
                }
            }
        }
    })
    .await;
    (url, server, ack_rx, finish_tx)
}

#[tokio::test]
async fn manual_compaction_waits_for_terminal_and_handles_failures_and_close() {
    for scenario in ["success", "reject", "error", "disconnect", "close"] {
        let (url, server, ack_rx, finish_tx) = spawn_compaction_server(scenario).await;
        let sink = Arc::new(CapturingSink::default());
        let session = start_test_session(&runtime(url), sink.clone()).await;
        let compact = tokio::spawn({
            let session = session.clone();
            async move { session.compact().await }
        });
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
            .snapshot()
            .into_iter()
            .filter_map(|e| {
                if let P::Compaction(c) = e.payload {
                    Some(c.state)
                } else {
                    None
                }
            })
            .collect();
        let expected = if scenario == "success" {
            CompactionState::Completed
        } else {
            CompactionState::Cleared
        };
        assert_eq!(states.last(), Some(&expected));
        assert_eq!(
            session.provider_resume_id().unwrap().as_str(),
            "root-thread"
        );
        session.close().await.unwrap();
        server.abort();
    }
}

fn assert_turn_settings_wire(out: &Value, unchanged: bool) {
    let (m, e, t, s) = if unchanged {
        ("original", "high", "default", None)
    } else {
        (
            "replacement",
            "low",
            "priority",
            Some(json!({"type": "dangerFullAccess"})),
        )
    };
    assert_eq!(out["model"], m);
    assert_eq!(out["effort"], e);
    assert_eq!(out["serviceTier"], t);
    assert_eq!(out.get("sandboxPolicy"), s.as_ref());
}

#[tokio::test]
async fn rejected_turn_settings_do_not_become_the_defaults_for_later_turns() {
    let (url, server, mut params) = settings_server(false, true, None).await;
    let events = Arc::new(CapturingSink::default());
    let session = start_configured(
        url,
        SessionMode::Resume("root-thread".into()),
        RequestConfig {
            model: Some("original".into()),
            reasoning_effort: Some("high".into()),
            speed_tier: Some(SpeedTier::Default),
            ..Default::default()
        },
        events.clone(),
    )
    .await;
    let selection = TurnSettings {
        model: Some("replacement".into()),
        reasoning_effort: Some("low".into()),
        permission_mode: Some(PermissionMode::BypassPermissions),
        speed_tier: Some(SpeedTier::Fast),
    };
    for (id, settings, failed) in [
        ("rejected", selection.clone(), true),
        ("unchanged", TurnSettings::default(), false),
        ("retry", selection, false),
        ("keep", TurnSettings::default(), false),
    ] {
        let turn = session
            .send(SendTurnRequest {
                settings,
                ..turn_req(id, "hello")
            })
            .await
            .unwrap();
        let out = captured_params(&mut params, "turn/start").await;
        assert_eq!(
            await_outcome(turn.as_ref()).await.status == CompletionStatus::Failed,
            failed
        );
        assert_turn_settings_wire(&out, id == "unchanged");
    }
    let models: Vec<_> = events
        .snapshot()
        .into_iter()
        .filter_map(|e| {
            if let P::SessionStarted(s) = e.payload {
                s.model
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
    let (url, server) = spawn_ws_server(|mut socket| async move {
        while let Some(request) = next_request(&mut socket).await {
            let Some(id) = request.get("id") else {
                continue;
            };
            let result = match request["method"].as_str().unwrap() {
                "initialize" => json!({"capabilities": {}}),
                "model/list" => {
                    let later = request["params"]["cursor"] == "second";
                    let models = if later {
                        vec![
                            json!({"id":"new-sol","model":"gpt-6.10-sol","displayName":"Sol 6.10","supportsPersonality":false,"supportedReasoningEfforts":[{"reasoningEffort":"high"}],"serviceTiers":[{"id":"priority"}]}),
                            json!({"id":"hidden","model":"gpt-99-sol","displayName":"Hidden","hidden":true}),
                        ]
                    } else {
                        vec![json!({"id":"old-sol","model":"gpt-6.9-sol","displayName":"Sol 6.9","isDefault":true})]
                    };
                    json!({"data": models, "nextCursor": if later { Value::Null } else { json!("second") }})
                }
                method => panic!("unexpected discovery request: {method}"),
            };
            send_result(&mut socket, id, result).await;
        }
    })
    .await;
    let caps = runtime(url).capabilities().await.unwrap();
    assert!(caps.available);
    let ids: Vec<_> = caps.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["default", "gpt-6.9-sol", "gpt-6.10-sol"]);
    let later = caps.models.last().unwrap();
    assert_eq!(later.supports_personality, Some(false));
    assert!(later.supported_speed_tiers.contains(&SpeedTier::Fast));
    assert!(later.reasoning_efforts.contains("high"));
    server.await.unwrap();
}

#[tokio::test]
async fn resumed_provider_tier_is_requested_metadata_and_is_retained_for_turns() {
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
        let (url, server, mut params) = settings_server(false, false, wire).await;
        let events = Arc::new(CapturingSink::default());
        let session = start_configured(
            url,
            SessionMode::Resume("root-thread".into()),
            RequestConfig {
                speed_tier: selected,
                ..Default::default()
            },
            events.clone(),
        )
        .await;
        let statuses: Vec<_> = events
            .snapshot()
            .into_iter()
            .filter_map(|e| {
                if let P::SessionStarted(s) = e.payload {
                    s.speed_tier_status
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(statuses.first().and_then(|s| s.requested), expected);
        assert!(statuses.iter().all(|s| s.active.is_none()));
        let _turn = session.send(turn_req("turn", "hello")).await.unwrap();
        let outgoing = captured_params(&mut params, "turn/start").await;
        assert_eq!(
            outgoing.get("serviceTier").and_then(Value::as_str),
            expected.map(|t| match t {
                SpeedTier::Default => "default",
                SpeedTier::Fast => "priority",
            })
        );
        session.close().await.unwrap();
        server.abort();
    }
}

async fn spawn_steering_server(stop: bool) -> (String, JoinHandle<()>, oneshot::Receiver<()>) {
    let (ready_tx, ready_rx) = oneshot::channel();
    let (url, server) = spawn_ws_server(move |mut socket| async move {
        let (mut ready_tx, mut accepted) = (Some(ready_tx), Vec::new());
        while let Some(request) = next_request(&mut socket).await {
            let id = &request["id"];
            let result = match request["method"].as_str().unwrap() {
                "initialize" => json!({"capabilities": {}}),
                "initialized" => continue,
                "thread/start" => json!({"thread": {"id": "root-thread"}}),
                "turn/start" => json!({"turn": {"id": "provider-turn"}}),
                "turn/steer" => {
                    let input_id = request["params"]["clientUserMessageId"].as_str().unwrap();
                    assert!(input_id.starts_with("steer:") && !accepted.iter().any(|p| p == input_id));
                    assert_eq!(
                        request["params"],
                        json!({"threadId":"root-thread","expectedTurnId":"provider-turn","clientUserMessageId":input_id,"input":[{"type":"text","text":"same","text_elements":[]}]})
                    );
                    accepted.push(input_id.to_owned());
                    let event = item_msg(
                        "item/completed",
                        "root-thread",
                        "provider-turn",
                        json!({"id":format!("item-{input_id}"),"clientId":input_id,"type":"userMessage","content":[{"type":"text","text":"same","text_elements":[]}]}),
                    );
                    for _ in 0..2 {
                        send_json(&mut socket, event.clone()).await;
                    }
                    json!({"turnId": "provider-turn"})
                }
                "turn/interrupt" if stop => {
                    send_turn_completed(&mut socket, "root-thread", "provider-turn", "interrupted").await;
                    break;
                }
                method => panic!("unexpected request {method}"),
            };
            send_result(&mut socket, id, result).await;
            if request["method"] == "turn/start" {
                send_json(&mut socket, json!({"method":"item/agentMessage/delta","params":{"threadId":"root-thread","turnId":"provider-turn","delta":"ready","itemId":"answer"}})).await;
                ready_tx.take().unwrap().send(()).unwrap();
            }
            if accepted.len() == 2 && !stop {
                send_turn_completed(&mut socket, "root-thread", "provider-turn", "completed").await;
                break;
            }
        }
        assert_eq!(accepted.len(), 2);
    })
    .await;
    (url, server, ready_rx)
}

#[tokio::test]
async fn steering_uses_the_active_provider_turn_and_projects_each_consumed_input_once() {
    for stop in [false, true] {
        let (url, server, ready_rx) = spawn_steering_server(stop).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            let events = Arc::new(CapturingSink::default());
            let session = start_test_session(&runtime(url), events.clone()).await;
            let turn_id = TurnId::new("local-turn");
            let turn = session.send(turn_req("local-turn", "root")).await.unwrap();
            ready_rx.await.unwrap();
            while !events
                .snapshot()
                .iter()
                .any(|e| matches!(&e.payload, P::Text(t) if t.text == "ready"))
            {
                tokio::task::yield_now().await;
            }
            assert!(
                session
                    .steer(&TurnId::new("stale"), "wrong".into())
                    .await
                    .is_err()
            );
            for _ in 0..2 {
                assert_eq!(
                    session.steer(&turn_id, "same".into()).await.unwrap(),
                    turn_id
                );
            }
            if stop {
                turn.interrupt().await.unwrap();
                assert!(session.steer(&turn_id, "after stop".into()).await.is_err());
            }
            let outcome = turn.await_outcome().await.unwrap();
            assert_eq!(
                outcome.status,
                if stop {
                    CompletionStatus::Interrupted
                } else {
                    CompletionStatus::Completed
                }
            );
            assert!(session.steer(&turn_id, "too late".into()).await.is_err());
            let _ = session.close().await;
            server.await.unwrap();

            let captured = events.snapshot();
            let inputs: Vec<_> = captured
                .iter()
                .filter(|e| matches!(&e.payload, P::TurnInput(i) if i.content == "same"))
                .collect();
            assert_eq!(inputs.len(), 2);
            assert_ne!(inputs[0].correlation.item_id, inputs[1].correlation.item_id);
            assert!(
                inputs
                    .iter()
                    .all(|e| e.correlation.turn_id.as_ref() == Some(&turn_id))
            );
            assert_balanced_turn(&captured, turn_id.as_str(), &outcome);
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn installed_skill_roots_are_registered_in_one_request() {
    let registrations = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = Arc::clone(&registrations);
    let (url, server) = spawn_ws_server(move |mut socket| async move {
        while let Some(request) = next_request(&mut socket).await {
            if request["method"] == "skills/extraRoots/set" {
                captured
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
            send_result(&mut socket, id, result).await;
        }
    })
    .await;
    let directory = tempfile::tempdir().unwrap();
    let usable: Vec<_> = ["first", "second", "third"]
        .iter()
        .map(|n| directory.path().join(n))
        .collect();
    for root in &usable {
        std::fs::create_dir(root).unwrap();
    }
    let rt = CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        installed_skills_roots: vec![
            usable[0].clone(),
            directory.path().join("missing"),
            usable[1].clone(),
            usable[2].clone(),
        ],
        ..Default::default()
    });
    let session = start_test_session(&rt, Arc::new(CapturingSink::default())).await;
    assert_eq!(registrations.lock().unwrap().as_slice(), [json!(usable)]);
    session.close().await.unwrap();
    finish_server(server).await;
}

#[tokio::test]
async fn projected_agent_messages_keep_canonical_ids_across_mixed_provider_id_availability() {
    let (url, server, _) = spawn_turn_server(
        "provider-turn",
        vec![
            json!({"method":"item/agentMessage/delta","params":{"threadId":"root-thread","turnId":"provider-turn","delta":"first "}}),
            item_msg("item/completed", "root-thread", "provider-turn", json!({"type":"agentMessage","id":"p1","text":"first done"})),
            json!({"method":"item/agentMessage/delta","params":{"threadId":"root-thread","turnId":"provider-turn","delta":"second "}}),
            item_msg("item/completed", "root-thread", "provider-turn", json!({"type":"agentMessage","id":"p2","text":"second done"})),
            json!({"method":"item/agentMessage/delta","params":{"threadId":"root-thread","turnId":"provider-turn","itemId":"p3","delta":"third "}}),
            item_msg("item/completed", "root-thread", "provider-turn", json!({"type":"agentMessage","text":"third done"})),
            turn_done_msg("root-thread", json!({"id":"provider-turn","status":"completed"})),
        ],
    )
    .await;
    let sink = Arc::new(CapturingSink::default());
    let session = start_test_session(&runtime(url), sink.clone()).await;
    let turn = session
        .send(turn_req("turn-mixed-ids", "test mixed ids"))
        .await
        .unwrap();
    assert_eq!(
        await_outcome(turn.as_ref()).await.status,
        CompletionStatus::Completed
    );

    let text_ids: Vec<_> = sink
        .snapshot()
        .into_iter()
        .filter_map(|e| {
            if let P::Text(_) = e.payload {
                Some(e.correlation.item_id.map(|id| id.as_str().to_owned()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(text_ids.len(), 6, "{text_ids:?}");
    let (g1, g2) = (
        text_ids[0].clone().expect("first delta id"),
        text_ids[2].clone().expect("second delta id"),
    );
    assert_ne!(g1, g2);
    assert_eq!(text_ids[1].as_deref(), Some(g1.as_str()));
    assert_eq!(text_ids[3].as_deref(), Some(g2.as_str()));
    assert_eq!(text_ids[4].as_deref(), Some("p3"));
    assert_eq!(text_ids[5].as_deref(), Some("p3"));
    session.close().await.unwrap();
    finish_server(server).await;
}
