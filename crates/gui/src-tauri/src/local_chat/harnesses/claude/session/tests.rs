use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use async_trait::async_trait;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_sdk::{
    error::OTelSdkResult,
    trace::{SpanData, SpanExporter},
};
use tracing_subscriber::prelude::*;
use vertebrae_core::session::{
    ApprovalCategory, ApprovalRequest, CompletionStatus, ControlRequest, ControlRequestEnvelope,
    ControlSink, DiagnosticEvent, EventCorrelation, EventId, EventSink, HarnessCapabilities,
    HarnessEventPayloadV1, HarnessEventV1, HarnessRuntime, ItemId, ProviderResumeId, RunHandle,
    RunRequest, SessionCloseOutcome, SessionCloseStatus, SessionHandle, SessionId, SessionStarted,
    SessionUsage, SpeedTier, SpeedTierStatus, StreamId, TextEvent, ThreadId, TokenUsage,
    ToolCallEvent, ToolCallId, ToolOutputEvent, ToolStatus, TurnHandle, TurnId, TurnOutcome,
    TurnUsage, UpdateSemantics, UsageEvent,
};

use super::*;
use vertebrae_core::PermissionMode;

#[derive(Clone, Default, Debug)]
struct MemorySpanExporter(Arc<Mutex<Vec<SpanData>>>);

impl SpanExporter for MemorySpanExporter {
    async fn export(&self, mut batch: Vec<SpanData>) -> OTelSdkResult {
        self.0.lock().unwrap().append(&mut batch);
        Ok(())
    }
}

#[derive(Default)]
struct MockRuntimeState {
    start_requests: Mutex<Vec<StartSessionRequest>>,
    event_sink: Mutex<Option<Arc<dyn EventSink>>>,
    control_sink: Mutex<Option<Arc<dyn ControlSink>>>,
    start_error: Mutex<Option<String>>,
    close_during_start: std::sync::atomic::AtomicBool,
    close_then_start_error: Mutex<Option<String>>,
}

struct MockRuntime {
    state: Arc<MockRuntimeState>,
    handle: Arc<MockSessionHandle>,
}

#[async_trait]
impl HarnessRuntime for MockRuntime {
    async fn capabilities(&self) -> Result<HarnessCapabilities, HarnessError> {
        Err(HarnessError::Unsupported(
            "not needed by GUI adapter tests".into(),
        ))
    }

    async fn start_session(
        &self,
        request: StartSessionRequest,
        event_sink: Arc<dyn EventSink>,
        control_sink: Arc<dyn ControlSink>,
    ) -> Result<Arc<dyn SessionHandle>, HarnessError> {
        self.state
            .start_requests
            .lock()
            .unwrap()
            .push(request.clone());
        *self.state.event_sink.lock().unwrap() = Some(event_sink.clone());
        *self.state.control_sink.lock().unwrap() = Some(control_sink);
        if let Some(error) = self.state.start_error.lock().unwrap().take() {
            return Err(HarnessError::Operation(error));
        }
        if self.state.close_during_start.load(Ordering::SeqCst) {
            event_sink
                .emit(HarnessEventV1 {
                    event_id: EventId::new("closed-during-start"),
                    stream_id: request.stream_id.clone(),
                    sequence: 1,
                    correlation: EventCorrelation {
                        session_id: Some(request.session_id.clone()),
                        ..EventCorrelation::default()
                    },
                    timestamp: chrono::Utc::now(),
                    semantics: UpdateSemantics::Snapshot,
                    provider_sequence: Some(1),
                    payload: HarnessEventPayloadV1::SessionClosed(SessionCloseOutcome {
                        status: SessionCloseStatus::ProcessLost,
                        error: Some("exited during startup".into()),
                    }),
                })
                .await?;
            if let Some(error) = self.state.close_then_start_error.lock().unwrap().take() {
                return Err(HarnessError::Operation(error));
            }
        }
        Ok(self.handle.clone())
    }

    async fn run_once(
        &self,
        _request: RunRequest,
        _event_sink: Arc<dyn EventSink>,
        _control_sink: Arc<dyn ControlSink>,
    ) -> Result<Arc<dyn RunHandle>, HarnessError> {
        Err(HarnessError::Unsupported("not used by GUI sessions".into()))
    }
}

struct MockSessionHandle {
    session_id: SessionId,
    provider_resume_id: Option<ProviderResumeId>,
    sent: Mutex<Vec<SendTurnRequest>>,
    send_error: Mutex<Option<String>>,
    close_count: AtomicUsize,
    close_outcome: Mutex<SessionCloseOutcome>,
    hold_close: std::sync::atomic::AtomicBool,
    close_release: Arc<tokio::sync::Notify>,
    interrupt_count: Arc<AtomicUsize>,
    interrupt_error: Arc<Mutex<Option<String>>>,
    hold_turns: Arc<std::sync::atomic::AtomicBool>,
    turn_release: Arc<tokio::sync::Notify>,
}

impl MockSessionHandle {
    fn new(session_id: &str) -> Self {
        Self {
            session_id: SessionId::new(session_id),
            provider_resume_id: Some(ProviderResumeId::new("provider-handle-resume")),
            sent: Mutex::new(Vec::new()),
            send_error: Mutex::new(None),
            close_count: AtomicUsize::new(0),
            close_outcome: Mutex::new(SessionCloseOutcome {
                status: SessionCloseStatus::Closed,
                error: None,
            }),
            hold_close: std::sync::atomic::AtomicBool::new(false),
            close_release: Arc::new(tokio::sync::Notify::new()),
            interrupt_count: Arc::new(AtomicUsize::new(0)),
            interrupt_error: Arc::new(Mutex::new(None)),
            hold_turns: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            turn_release: Arc::new(tokio::sync::Notify::new()),
        }
    }
}

#[async_trait]
impl SessionHandle for MockSessionHandle {
    fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    fn provider_resume_id(&self) -> Option<&ProviderResumeId> {
        self.provider_resume_id.as_ref()
    }

    async fn send(&self, request: SendTurnRequest) -> Result<Arc<dyn TurnHandle>, HarnessError> {
        if let Some(error) = self.send_error.lock().unwrap().take() {
            return Err(HarnessError::Operation(error));
        }
        let turn_id = request.turn_id.clone();
        self.sent.lock().unwrap().push(request);
        Ok(Arc::new(MockTurnHandle {
            turn_id,
            interrupt_count: self.interrupt_count.clone(),
            interrupt_error: self.interrupt_error.clone(),
            hold: self.hold_turns.clone(),
            release: self.turn_release.clone(),
        }))
    }

    async fn close(&self) -> Result<SessionCloseOutcome, HarnessError> {
        self.close_count.fetch_add(1, Ordering::SeqCst);
        if self.hold_close.load(Ordering::SeqCst) {
            self.close_release.notified().await;
        }
        Ok(self.close_outcome.lock().unwrap().clone())
    }
}

struct MockTurnHandle {
    turn_id: TurnId,
    interrupt_count: Arc<AtomicUsize>,
    interrupt_error: Arc<Mutex<Option<String>>>,
    hold: Arc<std::sync::atomic::AtomicBool>,
    release: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl TurnHandle for MockTurnHandle {
    fn turn_id(&self) -> &TurnId {
        &self.turn_id
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.interrupt_count.fetch_add(1, Ordering::SeqCst);
        self.release.notify_one();
        if let Some(error) = self.interrupt_error.lock().unwrap().take() {
            return Err(HarnessError::Operation(error));
        }
        Ok(())
    }

    async fn await_outcome(&self) -> Result<TurnOutcome, HarnessError> {
        if self.hold.load(Ordering::SeqCst) {
            self.release.notified().await;
        }
        Ok(TurnOutcome {
            status: CompletionStatus::Completed,
            result_text: Some("ok".into()),
            structured_output: None,
            usage: None,
            metrics: vertebrae_core::session::OutcomeMetrics::default(),
            error: None,
        })
    }
}

struct TestAdapter {
    adapter: ClaudeSessionRuntime,
    runtime_state: Arc<MockRuntimeState>,
    handle: Arc<MockSessionHandle>,
    provider_configs: Arc<Mutex<Vec<HarnessFactoryConfig>>>,
    runtime_options: Arc<Mutex<Vec<HarnessRuntimeOptions>>>,
}

fn test_adapter(session_id: &str) -> TestAdapter {
    let runtime_state = Arc::new(MockRuntimeState::default());
    let handle = Arc::new(MockSessionHandle::new(session_id));
    let provider_configs = Arc::new(Mutex::new(Vec::new()));
    let runtime_options = Arc::new(Mutex::new(Vec::new()));
    let adapter = ClaudeSessionRuntime::with_runtime_factory({
        let runtime_state = runtime_state.clone();
        let handle = handle.clone();
        let provider_configs = provider_configs.clone();
        let runtime_options = runtime_options.clone();
        move |config, options: HarnessRuntimeOptions| {
            provider_configs.lock().unwrap().push(config);
            runtime_options.lock().unwrap().push(options.clone());
            Ok(vertebrae_harness::HarnessRuntimeInstance {
                provider: ProviderId::anthropic(),
                harness: vertebrae_core::StepHarness::Claude,
                runtime: Arc::new(MockRuntime {
                    state: runtime_state.clone(),
                    handle: handle.clone(),
                }),
                request_config: options.request_config,
            })
        }
    });
    TestAdapter {
        adapter,
        runtime_state,
        handle,
        provider_configs,
        runtime_options,
    }
}

fn input(session_id: &str, initial_prompt: Option<&str>) -> HarnessCreateSessionInput {
    HarnessCreateSessionInput {
        discussion: false,
        backend_session_id: session_id.into(),
        working_dir: Some("/ignored/by/prepared/session".into()),
        initial_prompt: initial_prompt.map(str::to_owned),
        provider_resume_id: Some("resume-request-1".into()),
        model_id: Some("opus".into()),
        reasoning_effort: Some("high".into()),
        speed_tier: None,
        permission_mode: Some(PermissionMode::Plan),
        personality: None,
        provider_id: None,
        provider: None,
        gate: None,
    }
}

fn prepared(model: Option<&str>) -> PreparedSession {
    let mut factory_config = HarnessFactoryConfig::default();
    factory_config
        .environment
        .insert("ADAPTER_TEST".into(), "present".into());
    PreparedSession {
        working_dir: PathBuf::from("/tmp/gui-claude-adapter-test"),
        model: model.map(str::to_owned),
        model_warning: None,
        personality: None,
        factory_config,
        plugin_resolution: ClaudePluginDirResolution {
            plugin_root: None,
            warning: None,
        },
        style_warning: None,
        #[cfg(unix)]
        permission_socket: None,
    }
}

fn event(
    sequence: u64,
    semantics: UpdateSemantics,
    payload: HarnessEventPayloadV1,
) -> HarnessEventV1 {
    HarnessEventV1 {
        event_id: EventId::new(format!("event-{sequence}")),
        stream_id: StreamId::new("stream-1"),
        sequence,
        correlation: EventCorrelation {
            parent_tool_call_id: Some(ToolCallId::new("parent-tool")),
            ..EventCorrelation::default()
        },
        timestamp: chrono::Utc::now(),
        semantics,
        provider_sequence: Some(sequence),
        payload,
    }
}

fn root_event(
    backend_session_id: &str,
    sequence: u64,
    semantics: UpdateSemantics,
    payload: HarnessEventPayloadV1,
) -> HarnessEventV1 {
    let mut event = event(sequence, semantics, payload);
    event.stream_id = StreamId::new(format!("local-chat:{backend_session_id}"));
    event.correlation.thread_id = Some(vertebrae_core::session::ThreadId::new(backend_session_id));
    event.correlation.turn_id = Some(TurnId::new(format!("{backend_session_id}:turn")));
    event
}

fn captured_event_sink(state: &MockRuntimeState) -> Arc<dyn EventSink> {
    state
        .event_sink
        .lock()
        .unwrap()
        .clone()
        .expect("adapter should pass an event sink to the harness")
}

fn captured_events(events: &Arc<Mutex<Vec<LocalChatEvent>>>) -> Vec<LocalChatEvent> {
    events.lock().unwrap().clone()
}

#[test]
fn permission_modes_map_to_harness_values() {
    assert_eq!(
        core_permission_mode(&PermissionMode::Default),
        vertebrae_core::PermissionMode::Default
    );
    assert_eq!(
        core_permission_mode(&PermissionMode::Plan),
        vertebrae_core::PermissionMode::Plan
    );
}

#[test]
fn provider_config_preserves_every_gui_claude_process_setting() {
    let claude_binary = PathBuf::from("/opt/vertebrae/bin/claude");
    let plugin_root = PathBuf::from("/opt/vertebrae/app-data");
    let gate_binary = PathBuf::from("/opt/vertebrae/bin/vtb-gate");
    let permission_socket = PathBuf::from("/tmp/vertebrae-gate/session.sock");
    let locator_root = PathBuf::from("/tmp/claude-project");
    let augmented_path = "/opt/vertebrae/bin:/usr/bin";
    let config = build_factory_config(
        claude_binary.clone(),
        augmented_path,
        &ClaudePluginDirResolution {
            plugin_root: Some(plugin_root.clone()),
            warning: None,
        },
        gate_binary.clone(),
        "backend-config",
        locator_root.clone(),
        &BTreeMap::new(),
        Some(&permission_socket),
    );

    assert_eq!(config.claude.executable.path(), Some(&claude_binary));
    assert_eq!(
        config.search_path.as_deref(),
        Some(std::ffi::OsStr::new(augmented_path))
    );
    assert_eq!(config.claude.plugin_roots, [plugin_root]);
    assert_eq!(
        config
            .environment
            .get("VTB_CLAUDE_SESSION_ID")
            .map(String::as_str),
        Some("backend-config")
    );
    assert_eq!(
        config
            .environment
            .get("VTB_GATE_SOCKET")
            .map(String::as_str),
        Some(permission_socket.to_string_lossy().as_ref())
    );
    assert_eq!(
        config.claude.permission_prompt_tool.as_deref(),
        Some("mcp__vtb-gate__permission_prompt")
    );
    assert_eq!(
        config.claude.mcp_config,
        Some(serde_json::json!({
            "mcpServers": { "vtb-gate": { "command": gate_binary } }
        }))
    );
    let locator = config
        .claude
        .root_locator_resolver
        .as_ref()
        .expect("GUI config should resolve Claude transcript locators")
        .resolve(&SessionId::new("provider-session"))
        .unwrap()
        .unwrap();
    assert_eq!(
        locator.as_str(),
        locator_root
            .join("provider-session.jsonl")
            .to_string_lossy()
            .as_ref()
    );
}

#[test]
fn root_locator_uses_claude_project_encoding() {
    let path = claude_project_directory(Path::new("/tmp/My Project"));
    assert!(path.ends_with(".claude/projects/-tmp-My-Project"));
}

#[test]
fn compatibility_value_text_preserves_strings_and_serializes_values() {
    assert_eq!(
        crate::local_chat::harnesses::shared::LocalChatHarnessEventSink::value_text(
            &serde_json::json!("done"),
        ),
        "done"
    );
    assert_eq!(
        crate::local_chat::harnesses::shared::LocalChatHarnessEventSink::value_text(
            &serde_json::json!({"ok": true}),
        ),
        r#"{"ok":true}"#
    );
}

#[tokio::test]
async fn tauri_delivery_failure_is_returned_to_the_harness_event_source() {
    let sink = ClaudeGuiEventSink::new(
        "backend-delivery".into(),
        1,
        LocalChatEventSink::failing_for_tests("window closed"),
        None,
        ClaudeGuiEventSinkContext {
            sessions: Arc::new(RwLock::new(SessionRegistry::default())),
            turn_traces: Arc::new(std::sync::Mutex::new(HashMap::new())),
            permission_bridge: crate::local_chat::permissions::PermissionBridge::new(),
            lifecycle_gate: Arc::new(tokio::sync::Mutex::new(())),
            recording: Default::default(),
        },
    );

    let error = EventSink::emit(
        &sink,
        event(
            1,
            UpdateSemantics::Delta,
            HarnessEventPayloadV1::Text(TextEvent {
                text: "lost".into(),
                ..Default::default()
            }),
        ),
    )
    .await
    .unwrap_err();

    assert!(matches!(error, HarnessError::EventSink(message) if message == "window closed"));
}

#[tokio::test]
async fn inference_delta_is_attached_to_the_send_span_for_its_turn_id() {
    let exporter = MemorySpanExporter::default();
    let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry().with(
        tracing_opentelemetry::layer()
            .with_tracer(provider.tracer("claude-session-test"))
            .with_filter(tracing::level_filters::LevelFilter::TRACE),
    );
    let dispatch = tracing::Dispatch::new(Arc::new(subscriber));
    let _default = tracing::dispatcher::set_default(&dispatch);

    let turn_id = TurnId::new("turn-correlated");
    let span = tracing::info_span!(
        "local_chat.send_message",
        turn.id = %turn_id,
        inference.delta_count = tracing::field::Empty,
        inference.delta_events_dropped = tracing::field::Empty,
    );
    let other_turn_id = TurnId::new("turn-other");
    let other_span = tracing::info_span!(
        "local_chat.send_message",
        turn.id = %other_turn_id,
        inference.delta_count = tracing::field::Empty,
        inference.delta_events_dropped = tracing::field::Empty,
    );
    let turn_traces = Arc::new(Mutex::new(HashMap::from([
        (
            turn_id.clone(),
            Arc::new(Mutex::new(telemetry::ClaudeInferenceTrace::new(span))),
        ),
        (
            other_turn_id,
            Arc::new(Mutex::new(telemetry::ClaudeInferenceTrace::new(other_span))),
        ),
    ])));
    let sink = ClaudeGuiEventSink::new(
        "backend-delivery".into(),
        1,
        LocalChatEventSink::failing_for_tests("window closed"),
        None,
        ClaudeGuiEventSinkContext {
            sessions: Arc::new(RwLock::new(SessionRegistry::default())),
            turn_traces: turn_traces.clone(),
            permission_bridge: crate::local_chat::permissions::PermissionBridge::new(),
            lifecycle_gate: Arc::new(tokio::sync::Mutex::new(())),
            recording: Default::default(),
        },
    );
    let mut delta = event(
        17,
        UpdateSemantics::Delta,
        HarnessEventPayloadV1::Text(TextEvent {
            text: "hello from Claude".into(),
            ..Default::default()
        }),
    );
    delta.correlation = EventCorrelation {
        session_id: Some(SessionId::new("session-correlated")),
        thread_id: Some(ThreadId::new("thread-correlated")),
        turn_id: Some(turn_id),
        item_id: Some(ItemId::new("message-1:block:0")),
        parent_tool_call_id: Some(ToolCallId::new("tool-parent")),
        ..EventCorrelation::default()
    };

    let error = EventSink::emit(&sink, delta).await.unwrap_err();
    assert!(matches!(error, HarnessError::EventSink(message) if message == "window closed"));
    drop(sink);
    drop(turn_traces);
    drop(_default);
    drop(dispatch);
    drop(provider);

    let spans = exporter.0.lock().unwrap();
    let span = spans
        .iter()
        .find(|span| {
            span.name == "local_chat.send_message"
                && span.attributes.iter().any(|attribute| {
                    attribute.key.as_str() == "turn.id"
                        && attribute.value.to_string() == "turn-correlated"
                })
        })
        .expect("the correlated turn span is exported");
    assert_eq!(span.events.len(), 1);
    let event = &span.events[0];
    assert_eq!(event.name, "local_chat.inference_delta");
    let attribute = |name: &str| {
        event
            .attributes
            .iter()
            .find(|attribute| attribute.key.as_str() == name)
    };
    assert_eq!(
        attribute("turn.id").map(|attribute| attribute.value.to_string()),
        Some("turn-correlated".into())
    );
    assert_eq!(
        attribute("thread.id").map(|attribute| attribute.value.to_string()),
        Some("thread-correlated".into())
    );
    assert_eq!(
        attribute("message.item_id").map(|attribute| attribute.value.to_string()),
        Some("message-1:block:0".into())
    );
    assert_eq!(
        attribute("tool.parent_call_id").map(|attribute| attribute.value.to_string()),
        Some("tool-parent".into())
    );
    let other_span = spans
        .iter()
        .find(|span| {
            span.name == "local_chat.send_message"
                && span.attributes.iter().any(|attribute| {
                    attribute.key.as_str() == "turn.id"
                        && attribute.value.to_string() == "turn-other"
                })
        })
        .expect("the other turn span is exported");
    assert!(other_span.events.is_empty());
}

#[tokio::test]
async fn start_request_preserves_identity_resume_working_directory_model_and_reasoning() {
    let test = test_adapter("backend-1");
    let (runtime, _events) = LocalChatRuntime::capturing_for_tests();

    test.adapter
        .create_prepared_session(input("backend-1", None), runtime, prepared(Some("opus")))
        .await
        .unwrap();

    let requests = test.runtime_state.start_requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.session_id.as_str(), "backend-1");
    assert_eq!(request.stream_id.as_str(), "local-chat:backend-1");
    assert_eq!(
        request.mode.source_id().unwrap().as_str(),
        "resume-request-1"
    );
    assert_eq!(
        request.config.working_directory.as_deref(),
        Some(Path::new("/tmp/gui-claude-adapter-test"))
    );
    assert_eq!(request.config.model.as_deref(), Some("opus"));
    assert_eq!(request.config.reasoning_effort.as_deref(), Some("high"));
    assert!(request.config.environment.is_empty());
    drop(requests);
    assert!(test.runtime_state.control_sink.lock().unwrap().is_some());

    let configs = test.provider_configs.lock().unwrap();
    assert_eq!(configs.len(), 1);
    assert_eq!(
        configs[0]
            .environment
            .get("ADAPTER_TEST")
            .map(String::as_str),
        Some("present")
    );
}

#[tokio::test]
async fn start_request_carries_reference_instructions_and_agent_context_index() {
    let test = test_adapter("backend-context");
    let (runtime, _events) = LocalChatRuntime::capturing_for_tests();

    test.adapter
        .create_prepared_session(input("backend-context", None), runtime, prepared(None))
        .await
        .unwrap();

    let requests = test.runtime_state.start_requests.lock().unwrap();
    let instructions = requests[0]
        .config
        .developer_instructions
        .as_deref()
        .expect("Claude sessions receive developer instructions");
    assert!(instructions.starts_with(crate::local_chat::CHAT_REFERENCE_INSTRUCTIONS));
    assert!(instructions.contains("# Vertebrae agent context"));
    let docs_root =
        vertebrae_installer::installed_agent_context_dir().expect("home dir resolvable in tests");
    assert!(instructions.contains(&format!(
        "(<{}>)",
        docs_root.join("permissions.md").display()
    )));
}

#[tokio::test]
async fn start_request_appends_the_gate_protocol_for_gate_chats() {
    let test = test_adapter("backend-gate");
    let (runtime, _events) = LocalChatRuntime::capturing_for_tests();
    let gate = crate::local_chat::LocalChatGateBinding {
        task_run_id: "run-1".into(),
        step_name: "approve".into(),
        execution_id: "exec-1".into(),
        artifact: "approval".into(),
        role: None,
        question: Some("Ship it?".into()),
        output_schema: None,
        revision: None,
        draftable: None,
        draft: None,
    };
    let mut input = input("backend-gate", None);
    input.gate = Some(gate.clone());

    test.adapter
        .create_prepared_session(input, runtime, prepared(None))
        .await
        .unwrap();

    let requests = test.runtime_state.start_requests.lock().unwrap();
    assert_eq!(
        requests[0].config.developer_instructions,
        Some(crate::local_chat::session_developer_instructions(Some(
            &gate
        )))
    );
}

#[hegel::test(test_cases = 60)]
fn a_discussion_launches_like_its_parent_chat_apart_from_its_instructions(tc: hegel::TestCase) {
    let chat = crate::local_chat::harness::generated_chat_input(&tc);
    let discussion = HarnessCreateSessionInput {
        discussion: true,
        ..chat.clone()
    };
    let launch = |input: HarnessCreateSessionInput| {
        let test = test_adapter(&input.backend_session_id);
        let tokio = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        tokio
            .block_on(test.adapter.create_prepared_session(
                input,
                LocalChatRuntime::inert_for_tests(),
                prepared(None),
            ))
            .unwrap();

        let mut options = test.runtime_options.lock().unwrap().remove(0);
        let mut request = test.runtime_state.start_requests.lock().unwrap().remove(0);
        let instructions = request.config.developer_instructions.take();
        options.request_config.developer_instructions = None;

        (
            instructions,
            serde_json::to_value(&options.agent_config).unwrap(),
            options.request_config,
            request,
        )
    };

    let (chat_instructions, chat_agent, chat_config, chat_request) = launch(chat);
    let (discussion_instructions, discussion_agent, discussion_config, discussion_request) =
        launch(discussion);

    assert_eq!(
        chat_instructions,
        Some(crate::local_chat::session_developer_instructions(None))
    );
    assert_eq!(
        discussion_instructions,
        Some(crate::local_chat::discussion_developer_instructions())
    );
    assert_eq!(discussion_agent, chat_agent);
    assert_eq!(discussion_config, chat_config);
    assert_eq!(discussion_request, chat_request);
    assert!(!discussion_config.read_only);
}

#[tokio::test]
async fn claude_5_5_selections_reaches_fresh_and_resumed_chat_requests() {
    for model_id in ["claude-haiku-5-5", "claude-sonnet-5-5"] {
        for resume_id in [None, Some("existing-haiku-session".to_string())] {
            let test = test_adapter("backend-haiku");
            let mut input = input("backend-haiku", None);
            input.provider_resume_id = resume_id.clone();
            input.model_id = Some(model_id.into());
            input.reasoning_effort = None;
            let resolved = resolve_requested_claude_model(
                input.model_id.clone(),
                input.provider_resume_id.is_some(),
            );
            assert!(resolved.warning.is_none());
            test.adapter
                .create_prepared_session(
                    input,
                    LocalChatRuntime::inert_for_tests(),
                    prepared(resolved.model_id.as_deref()),
                )
                .await
                .unwrap();

            let requests = test.runtime_state.start_requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].config.model.as_deref(), Some(model_id));
            assert_eq!(
                requests[0].mode.source_id().map(|id| id.as_str()),
                resume_id.as_deref()
            );
        }
    }
}

#[tokio::test]
async fn initial_prompt_and_subsequent_messages_use_the_same_session_handle() {
    let test = test_adapter("backend-turns");
    let (runtime, _events) = LocalChatRuntime::capturing_for_tests();
    test.adapter
        .create_prepared_session(
            input("backend-turns", Some("initial prompt")),
            runtime,
            prepared(Some("opus")),
        )
        .await
        .unwrap();
    test.adapter
        .send_message(
            "backend-turns",
            "follow-up",
            LocalChatTurnSettings::default(),
        )
        .await
        .unwrap();

    let sent = test.handle.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].content, "initial prompt");
    assert_eq!(sent[1].content, "follow-up");
    assert_ne!(sent[0].turn_id, sent[1].turn_id);
    assert!(sent.iter().all(|request| request.output_schema.is_none()));
}

#[tokio::test]
async fn follow_up_turns_delegate_requested_settings_to_the_same_session() {
    let test = test_adapter("backend-settings");
    test.adapter
        .create_prepared_session(
            input("backend-settings", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(Some("opus")),
        )
        .await
        .unwrap();
    let selection = |model: &str, effort: &str, mode| LocalChatTurnSettings {
        speed_tier: None,
        model_id: Some(model.into()),
        reasoning_effort: Some(effort.into()),
        permission_mode: Some(mode),
    };

    for settings in [
        selection("opus", "high", PermissionMode::Plan),
        selection("haiku", "high", PermissionMode::Default),
        selection("haiku", "low", PermissionMode::Default),
        LocalChatTurnSettings::default(),
        selection("not-a-claude-model", "low", PermissionMode::Default),
    ] {
        test.adapter
            .send_message("backend-settings", "turn", settings)
            .await
            .unwrap();
    }

    let sent = test.handle.sent.lock().unwrap();
    let settings: Vec<_> = sent
        .iter()
        .map(|request| request.settings.clone())
        .collect();
    assert_eq!(
        settings,
        vec![
            TurnSettings {
                model: Some("opus".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: Some(vertebrae_core::PermissionMode::Plan),
                ..Default::default()
            },
            TurnSettings {
                model: Some("haiku".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: Some(vertebrae_core::PermissionMode::Default),
                ..Default::default()
            },
            TurnSettings {
                model: Some("haiku".into()),
                reasoning_effort: Some("low".into()),
                permission_mode: Some(vertebrae_core::PermissionMode::Default),
                ..Default::default()
            },
            TurnSettings::default(),
            TurnSettings {
                reasoning_effort: Some("low".into()),
                permission_mode: Some(vertebrae_core::PermissionMode::Default),
                ..Default::default()
            },
        ]
    );
    assert_eq!(test.runtime_state.start_requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn blank_initial_prompt_is_not_sent() {
    let test = test_adapter("backend-blank");
    test.adapter
        .create_prepared_session(
            input("backend-blank", Some(" \n\t")),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();
    assert!(test.handle.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn harness_events_preserve_init_text_tool_usage_terminal_and_diagnostic_semantics() {
    let test = test_adapter("backend-events");
    let (runtime, events) = LocalChatRuntime::capturing_for_tests();
    test.adapter
        .create_prepared_session(
            input("backend-events", None),
            runtime,
            prepared(Some("requested-model")),
        )
        .await
        .unwrap();
    let sink = captured_event_sink(&test.runtime_state);

    sink.emit(event(
        1,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::SessionStarted(SessionStarted {
            provider: "anthropic".into(),
            model: Some("actual-model".into()),
            provider_resume_id: Some(ProviderResumeId::new("provider-resume")),
            speed_tier_status: Some(SpeedTierStatus {
                requested: Some(SpeedTier::Fast),
                active: Some(SpeedTier::Default),
                eligible: true,
                available: false,
                diagnostic: Some("fast mode unavailable".into()),
            }),
            tools: vec!["Read".into(), "Bash".into()],
        }),
    ))
    .await
    .unwrap();
    sink.emit(event(
        2,
        UpdateSemantics::Delta,
        HarnessEventPayloadV1::Text(TextEvent {
            text: "hel".into(),
            ..Default::default()
        }),
    ))
    .await
    .unwrap();
    sink.emit(event(
        3,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::Text(TextEvent {
            text: "hello".into(),
            ..Default::default()
        }),
    ))
    .await
    .unwrap();
    sink.emit(event(
        4,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::ToolCall(ToolCallEvent {
            summary: None,
            tool_call_id: ToolCallId::new("tool-1"),
            name: "Bash".into(),
            input: serde_json::json!({"command": "pwd"}),
            status: ToolStatus::Started,
        }),
    ))
    .await
    .unwrap();
    sink.emit(event(
        41,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::ToolCall(ToolCallEvent {
            summary: None,
            tool_call_id: ToolCallId::new("question-tool"),
            name: crate::local_chat::permissions::ASK_USER_QUESTION_TOOL.into(),
            input: serde_json::json!({"questions": []}),
            status: ToolStatus::Started,
        }),
    ))
    .await
    .unwrap();
    sink.emit(event(
        5,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::ToolOutput(ToolOutputEvent {
            tool_call_id: ToolCallId::new("tool-1"),
            output: serde_json::json!({"exit": 1}),
            status: ToolStatus::Failed,
            content_semantics: UpdateSemantics::Snapshot,
        }),
    ))
    .await
    .unwrap();
    let mut usage_event = event(
        6,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::Usage(UsageEvent {
            turn_delta: None,
            session_snapshot: Some(SessionUsage {
                tokens: TokenUsage::default(),
                cost_microusd: 0,
                context_tokens: Some(u64::from(u32::MAX) + 100),
                context_window: Some(200_000),
            }),
        }),
    );
    usage_event.stream_id = StreamId::new("local-chat:backend-events");
    usage_event.correlation.parent_tool_call_id = None;
    usage_event.stream_id = StreamId::new("local-chat:backend-events");
    sink.emit(usage_event).await.unwrap();
    let mut agent_usage = event(
        61,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::Usage(UsageEvent {
            turn_delta: None,
            session_snapshot: Some(SessionUsage {
                tokens: TokenUsage::default(),
                cost_microusd: 0,
                context_tokens: Some(999),
                context_window: Some(1_000),
            }),
        }),
    );
    agent_usage.stream_id = StreamId::new("local-chat:backend-events/agent/agent-1");
    agent_usage.correlation.parent_tool_call_id = None;
    sink.emit(agent_usage).await.unwrap();
    sink.emit(root_event(
        "backend-events",
        7,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::TurnFinished(TurnOutcome {
            status: CompletionStatus::Completed,
            result_text: Some("finished".into()),
            structured_output: None,
            usage: None,
            metrics: vertebrae_core::session::OutcomeMetrics {
                duration_ms: Some(4321),
                turn_count: Some(7),
                context_tokens: Some(0),
                context_window: Some(180_000),
                total_cost_usd: Some(0.42),
            },
            error: None,
        }),
    ))
    .await
    .unwrap();
    sink.emit(event(
        8,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::Warning(DiagnosticEvent {
            message: "careful".into(),
            code: None,
        }),
    ))
    .await
    .unwrap();
    sink.emit(event(
        9,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::Error(DiagnosticEvent {
            message: "provider error".into(),
            code: Some("provider".into()),
        }),
    ))
    .await
    .unwrap();

    let events = captured_events(&events);
    assert!(!events.iter().any(|event| matches!(event,
        LocalChatEvent::ToolCall(tool)
            if tool.tool_name == crate::local_chat::permissions::ASK_USER_QUESTION_TOOL
    )));
    assert!(matches!(&events[0], LocalChatEvent::Init(init)
        if init.provider_resume_id.as_deref() == Some("provider-resume")
            && init.model == "actual-model"
            && init.tools == ["Read", "Bash"]
            && init.speed_tier_status.as_ref().is_some_and(|status|
                status.requested.as_deref() == Some("fast")
                    && status.active.as_deref() == Some("default")
                    && !status.available
                    && status.diagnostic.as_deref() == Some("fast mode unavailable"))));
    assert!(matches!(&events[1], LocalChatEvent::Text(text)
        if text.text == "hel" && text.is_partial && text.parent_tool_use_id.as_deref() == Some("parent-tool")));
    assert!(matches!(&events[2], LocalChatEvent::Text(text)
        if text.text == "hello" && !text.is_partial));
    assert!(matches!(&events[3], LocalChatEvent::ToolCall(tool)
        if tool.tool_id == "tool-1" && tool.tool_name == "Bash"
            && tool.input == r#"{"command":"pwd"}"#
            && tool.parent_tool_use_id.as_deref() == Some("parent-tool")));
    assert!(matches!(&events[4], LocalChatEvent::ToolResult(tool)
        if tool.tool_id == "tool-1" && tool.result == r#"{"exit":1}"# && tool.is_error));
    assert!(matches!(&events[5], LocalChatEvent::Usage(usage)
        if usage.model == "actual-model" && usage.context_tokens == u32::MAX
            && usage.context_window == 200_000));
    assert!(matches!(&events[6], LocalChatEvent::End(end)
        if end.result == "finished" && !end.is_error && end.num_turns == 7
            && end.duration_ms == 4321 && end.cost_usd == 0.42
            && end.context_tokens == 0 && end.context_window == 180_000));
    assert!(matches!(&events[7], LocalChatEvent::Warning(warning) if warning.warning == "careful"));
    assert!(matches!(&events[8], LocalChatEvent::Error(error) if error.error == "provider error"));
}

#[tokio::test]
async fn missing_terminal_metadata_uses_legacy_defaults_instead_of_usage_state() {
    let test = test_adapter("backend-terminal-defaults");
    let (runtime, events) = LocalChatRuntime::capturing_for_tests();
    test.adapter
        .create_prepared_session(
            input("backend-terminal-defaults", None),
            runtime,
            prepared(Some("opus")),
        )
        .await
        .unwrap();
    let sink = captured_event_sink(&test.runtime_state);
    let mut usage = event(
        1,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::Usage(UsageEvent {
            turn_delta: None,
            session_snapshot: Some(SessionUsage {
                tokens: TokenUsage::default(),
                cost_microusd: 9_000_000,
                context_tokens: Some(123_456),
                context_window: Some(999_999),
            }),
        }),
    );
    usage.stream_id = StreamId::new("local-chat:backend-terminal-defaults");
    sink.emit(usage).await.unwrap();
    sink.emit(root_event(
        "backend-terminal-defaults",
        2,
        UpdateSemantics::Snapshot,
        HarnessEventPayloadV1::TurnFinished(TurnOutcome {
            status: CompletionStatus::Completed,
            result_text: None,
            structured_output: None,
            usage: Some(TurnUsage {
                tokens: TokenUsage::default(),
                cost_microusd: 8_000_000,
            }),
            metrics: vertebrae_core::session::OutcomeMetrics::default(),
            error: None,
        }),
    ))
    .await
    .unwrap();

    let events = captured_events(&events);
    assert!(matches!(&events[1], LocalChatEvent::End(end)
        if end.duration_ms == 0 && end.cost_usd == 0.0 && end.num_turns == 0
            && end.context_tokens == 0
            && end.context_window == DEFAULT_CLAUDE_CONTEXT_WINDOW));
}

#[tokio::test]
async fn explicit_close_removes_registry_entry_and_closes_handle_once() {
    let test = test_adapter("backend-close");
    test.adapter
        .create_prepared_session(
            input("backend-close", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();
    assert!(test.adapter.has_session("backend-close").await);

    test.adapter.close_session("backend-close").await.unwrap();

    assert!(!test.adapter.has_session("backend-close").await);
    assert_eq!(test.handle.close_count.load(Ordering::SeqCst), 1);
    assert!(matches!(
        test.adapter.send_message("backend-close", "late", LocalChatTurnSettings::default()).await,
        Err(LocalChatSessionError::SessionNotFound(id)) if id == "backend-close"
    ));
}

#[tokio::test]
async fn close_interrupts_the_retained_active_turn_before_closing_session() {
    let test = test_adapter("backend-interrupt");
    test.handle.hold_turns.store(true, Ordering::SeqCst);
    test.adapter
        .create_prepared_session(
            input("backend-interrupt", Some("long turn")),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();

    test.adapter
        .close_session("backend-interrupt")
        .await
        .unwrap();

    assert_eq!(test.handle.interrupt_count.load(Ordering::SeqCst), 1);
    assert_eq!(test.handle.close_count.load(Ordering::SeqCst), 1);
    assert!(!test.adapter.has_session("backend-interrupt").await);
}

#[tokio::test]
async fn interrupt_failure_does_not_skip_session_close() {
    let test = test_adapter("backend-interrupt-failure");
    test.handle.hold_turns.store(true, Ordering::SeqCst);
    *test.handle.interrupt_error.lock().unwrap() = Some("interrupt channel closed".into());
    test.adapter
        .create_prepared_session(
            input("backend-interrupt-failure", Some("long turn")),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();

    test.adapter
        .close_session("backend-interrupt-failure")
        .await
        .unwrap();

    assert_eq!(test.handle.interrupt_count.load(Ordering::SeqCst), 1);
    assert_eq!(test.handle.close_count.load(Ordering::SeqCst), 1);
    assert!(!test.adapter.has_session("backend-interrupt-failure").await);
}

#[tokio::test]
async fn session_closed_during_start_is_never_inserted_into_the_registry() {
    let test = test_adapter("backend-start-close-race");
    test.runtime_state
        .close_during_start
        .store(true, Ordering::SeqCst);
    let (runtime, events) = LocalChatRuntime::capturing_for_tests();

    let error = test
        .adapter
        .create_prepared_session(
            input("backend-start-close-race", None),
            runtime,
            prepared(None),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, LocalChatSessionError::StartFailed(message)
        if message.contains("ended during initialization")));
    assert!(!test.adapter.has_session("backend-start-close-race").await);
    test.runtime_state
        .close_during_start
        .store(false, Ordering::SeqCst);
    test.adapter
        .create_prepared_session(
            input("backend-start-close-race", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .expect("startup close must release its reservation after dropping the socket guard");
    assert!(
        matches!(captured_events(&events).as_slice(), [LocalChatEvent::Error(error)]
        if error.error == "exited during startup")
    );
}

#[tokio::test]
async fn startup_error_after_session_closed_releases_the_closing_reservation() {
    let test = test_adapter("backend-start-close-error-race");
    test.runtime_state
        .close_during_start
        .store(true, Ordering::SeqCst);
    *test.runtime_state.close_then_start_error.lock().unwrap() =
        Some("startup reported failure after process exit".into());

    let error = test
        .adapter
        .create_prepared_session(
            input("backend-start-close-error-race", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, LocalChatSessionError::StartFailed(message)
        if message.contains("startup reported failure after process exit")));
    test.runtime_state
        .close_during_start
        .store(false, Ordering::SeqCst);
    test.adapter
        .create_prepared_session(
            input("backend-start-close-error-race", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .expect("the startup error must clear the closing reservation");
}

#[tokio::test]
async fn process_loss_event_removes_registry_and_emits_error() {
    let test = test_adapter("backend-lost");
    let (runtime, events) = LocalChatRuntime::capturing_for_tests();
    test.adapter
        .create_prepared_session(input("backend-lost", None), runtime, prepared(None))
        .await
        .unwrap();
    captured_event_sink(&test.runtime_state)
        .emit(event(
            1,
            UpdateSemantics::Snapshot,
            HarnessEventPayloadV1::SessionClosed(SessionCloseOutcome {
                status: SessionCloseStatus::ProcessLost,
                error: Some("claude exited".into()),
            }),
        ))
        .await
        .unwrap();

    assert!(!test.adapter.has_session("backend-lost").await);
    assert!(
        matches!(captured_events(&events).as_slice(), [LocalChatEvent::Error(error)]
        if error.error == "claude exited")
    );
}

#[tokio::test]
async fn session_closed_racing_registry_insertion_cannot_leave_a_dead_handle() {
    let mut test = test_adapter("backend-race");
    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    test.adapter.registry_insert_hook = Some(RegistryInsertHook {
        reached: reached.clone(),
        release: release.clone(),
    });
    let adapter = test.adapter.clone();
    let create = tokio::spawn(async move {
        adapter
            .create_prepared_session(
                input("backend-race", None),
                LocalChatRuntime::inert_for_tests(),
                prepared(None),
            )
            .await
    });
    reached.notified().await;
    let sink = captured_event_sink(&test.runtime_state);
    let closed = tokio::spawn(async move {
        sink.emit(event(
            1,
            UpdateSemantics::Snapshot,
            HarnessEventPayloadV1::SessionClosed(SessionCloseOutcome {
                status: SessionCloseStatus::Closed,
                error: None,
            }),
        ))
        .await
    });
    tokio::task::yield_now().await;
    release.notify_one();

    create.await.unwrap().unwrap();
    closed.await.unwrap().unwrap();
    assert!(!test.adapter.has_session("backend-race").await);
}

#[tokio::test]
async fn concurrent_creates_reserve_the_backend_id_before_startup() {
    let mut test = test_adapter("backend-duplicate");
    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    test.adapter.registry_insert_hook = Some(RegistryInsertHook {
        reached: reached.clone(),
        release: release.clone(),
    });
    let adapter = test.adapter.clone();
    let first = tokio::spawn(async move {
        adapter
            .create_prepared_session(
                input("backend-duplicate", None),
                LocalChatRuntime::inert_for_tests(),
                prepared(None),
            )
            .await
    });
    reached.notified().await;

    let duplicate = test
        .adapter
        .create_prepared_session(
            input("backend-duplicate", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await;
    assert_eq!(
        duplicate,
        Err(LocalChatSessionError::SessionExists(
            "backend-duplicate".into()
        ))
    );
    assert_eq!(test.runtime_state.start_requests.lock().unwrap().len(), 1);

    release.notify_one();
    first.await.unwrap().unwrap();
    assert!(test.adapter.has_session("backend-duplicate").await);
}

#[tokio::test]
async fn cancelled_startup_releases_its_backend_id_reservation() {
    let mut test = test_adapter("backend-cancelled-startup");
    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    test.adapter.registry_insert_hook = Some(RegistryInsertHook {
        reached: reached.clone(),
        release,
    });
    let adapter = test.adapter.clone();
    let create = tokio::spawn(async move {
        adapter
            .create_prepared_session(
                input("backend-cancelled-startup", None),
                LocalChatRuntime::inert_for_tests(),
                prepared(None),
            )
            .await
    });
    reached.notified().await;
    create.abort();
    let _ = create.await;
    test.adapter.registry_insert_hook = None;

    for _ in 0..100 {
        match test
            .adapter
            .create_prepared_session(
                input("backend-cancelled-startup", None),
                LocalChatRuntime::inert_for_tests(),
                prepared(None),
            )
            .await
        {
            Ok(()) => return,
            Err(LocalChatSessionError::SessionExists(_)) => tokio::task::yield_now().await,
            Err(error) => panic!("cancelled startup should release its reservation: {error}"),
        }
    }
    panic!("cancelled startup kept its reservation");
}

#[tokio::test]
async fn stale_session_closed_event_cannot_remove_a_replacement_generation() {
    let test = test_adapter("backend-replacement");
    test.adapter
        .create_prepared_session(
            input("backend-replacement", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();
    let stale_sink = captured_event_sink(&test.runtime_state);
    test.adapter
        .close_session("backend-replacement")
        .await
        .unwrap();

    test.adapter
        .create_prepared_session(
            input("backend-replacement", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();
    stale_sink
        .emit(event(
            1,
            UpdateSemantics::Snapshot,
            HarnessEventPayloadV1::SessionClosed(SessionCloseOutcome {
                status: SessionCloseStatus::Closed,
                error: None,
            }),
        ))
        .await
        .unwrap();

    assert!(test.adapter.has_session("backend-replacement").await);
}

#[tokio::test]
async fn close_keeps_the_backend_id_reserved_until_the_old_handle_and_socket_drop() {
    let test = test_adapter("backend-closing");
    test.handle.hold_close.store(true, Ordering::SeqCst);
    test.adapter
        .create_prepared_session(
            input("backend-closing", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();

    let adapter = test.adapter.clone();
    let closing = tokio::spawn(async move { adapter.close_session("backend-closing").await });
    while test.handle.close_count.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }

    let duplicate = test
        .adapter
        .create_prepared_session(
            input("backend-closing", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await;
    assert_eq!(
        duplicate,
        Err(LocalChatSessionError::SessionExists(
            "backend-closing".into()
        ))
    );

    test.handle.close_release.notify_one();
    closing.await.unwrap().unwrap();
    test.adapter
        .create_prepared_session(
            input("backend-closing", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn cancelled_close_eventually_releases_its_backend_id_reservation() {
    let test = test_adapter("backend-cancelled-close");
    test.handle.hold_close.store(true, Ordering::SeqCst);
    test.adapter
        .create_prepared_session(
            input("backend-cancelled-close", None),
            LocalChatRuntime::inert_for_tests(),
            prepared(None),
        )
        .await
        .unwrap();

    let adapter = test.adapter.clone();
    let closing =
        tokio::spawn(async move { adapter.close_session("backend-cancelled-close").await });
    while test.handle.close_count.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    closing.abort();
    let _ = closing.await;
    test.handle.hold_close.store(false, Ordering::SeqCst);
    test.handle.close_release.notify_one();

    for _ in 0..100 {
        match test
            .adapter
            .create_prepared_session(
                input("backend-cancelled-close", None),
                LocalChatRuntime::inert_for_tests(),
                prepared(None),
            )
            .await
        {
            Ok(()) => return,
            Err(LocalChatSessionError::SessionExists(_)) => tokio::task::yield_now().await,
            Err(error) => panic!("cancelled close should release its reservation: {error}"),
        }
    }
    panic!("cancelled close kept its reservation");
}

#[tokio::test]
async fn explicit_close_denies_pending_harness_controls() {
    let test = test_adapter("backend-pending-control");
    let runtime = LocalChatRuntime::inert_for_tests();
    let permission_bridge = runtime.permission_bridge();
    test.adapter
        .create_prepared_session(
            input("backend-pending-control", None),
            runtime.clone(),
            prepared(None),
        )
        .await
        .unwrap();

    let control = ControlRequestEnvelope {
        request_id: vertebrae_core::session::ControlRequestId::new("pending-close-control"),
        session_id: None,
        turn_id: None,
        thread_id: None,
        is_root: None,
        request: ControlRequest::Approval(ApprovalRequest {
            category: ApprovalCategory::CommandExecution,
            title: "Run command".into(),
            details: None,
            modification_supported: false,
        }),
        presentation: None,
        timeout_ms: None,
        automatic_resolution: None,
    };
    let pending =
        permission_bridge.queue_harness_control_for_tests("backend-pending-control", control);
    assert_eq!(
        permission_bridge.pending_harness_control_count_for_session("backend-pending-control"),
        1
    );

    test.adapter
        .close_session("backend-pending-control")
        .await
        .unwrap();
    assert_eq!(pending.await.unwrap().behavior, "deny");
}

#[tokio::test]
async fn initial_send_failure_cleans_registry_closes_handle_and_reports_error() {
    let test = test_adapter("backend-send-failure");
    *test.handle.send_error.lock().unwrap() = Some("stdin closed".into());
    let (runtime, events) = LocalChatRuntime::capturing_for_tests();
    let error = test
        .adapter
        .create_prepared_session(
            input("backend-send-failure", Some("first")),
            runtime,
            prepared(None),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(error, LocalChatSessionError::SendFailed(message) if message.contains("stdin closed"))
    );
    assert!(!test.adapter.has_session("backend-send-failure").await);
    assert_eq!(test.handle.close_count.load(Ordering::SeqCst), 1);
    assert!(
        matches!(captured_events(&events).as_slice(), [LocalChatEvent::Error(error)]
        if error.error.contains("stdin closed"))
    );
}

#[tokio::test]
async fn start_failure_is_mapped_and_emitted_without_registering_session() {
    let test = test_adapter("backend-start-failure");
    *test.runtime_state.start_error.lock().unwrap() = Some("bad launch".into());
    let (runtime, events) = LocalChatRuntime::capturing_for_tests();
    let error = test
        .adapter
        .create_prepared_session(
            input("backend-start-failure", None),
            runtime,
            prepared(None),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(error, LocalChatSessionError::StartFailed(message) if message.contains("bad launch"))
    );
    assert!(!test.adapter.has_session("backend-start-failure").await);
    assert!(
        matches!(captured_events(&events).as_slice(), [LocalChatEvent::Error(error)]
        if error.error.contains("bad launch"))
    );
}

#[test]
fn production_gui_claude_adapter_has_no_process_launch_or_stream_json_parser() {
    let production_sources = [
        ("claude/mod.rs", include_str!("../mod.rs")),
        ("claude/args.rs", include_str!("../args.rs")),
        ("claude/session/mod.rs", include_str!("mod.rs")),
    ];
    for (name, source) in production_sources {
        assert!(
            !source.contains("Command::new"),
            "{name} launches a process directly"
        );
        assert!(
            !source.contains("tokio::process"),
            "{name} owns process plumbing"
        );
        assert!(
            !source.contains("serde_json::from_str"),
            "{name} deserializes provider stream-json"
        );
        assert!(
            !source.contains("StreamDeserializer"),
            "{name} contains a provider stream parser"
        );
    }
}
