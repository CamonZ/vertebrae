use super::*;
use serde_json::{json, Value};
use std::sync::mpsc;
use std::time::Duration;
use vertebrae_core::session::{
    ApprovalCategory, ApprovalRequest, ControlPresentation, ControlRequestId,
    QuestionOption as SessionQuestionOption, QuestionPresentation as SessionQuestionPresentation,
    SessionId, ThreadId, ToolCallId, TurnId, UserQuestion,
};

const GATE_SUBMISSION: &str = "vtb artifact add approval.json --subject-type step_execution --subject-id exec-1 --logical-name approval --body '{\"approved\":true}'";

fn allow(updated_input: Option<Value>) -> LocalPermissionDecision {
    LocalPermissionDecision {
        behavior: "allow".into(),
        message: None,
        updated_input,
    }
}

fn deny(message: Option<&str>) -> LocalPermissionDecision {
    LocalPermissionDecision {
        behavior: "deny".into(),
        message: message.map(Into::into),
        updated_input: None,
    }
}

fn harness_approval_request(id: &str) -> ControlRequestEnvelope {
    ControlRequestEnvelope {
        request_id: ControlRequestId::new(id),
        session_id: Some(SessionId::new("provider-session")),
        turn_id: Some(TurnId::new("turn-1")),
        thread_id: Some(ThreadId::new("root-thread")),
        is_root: Some(true),
        request: ControlRequest::Approval(ApprovalRequest {
            category: ApprovalCategory::CommandExecution,
            title: "Run shell command".into(),
            details: Some(json!({
                "tool_name": "Bash",
                "tool_use_id": "tool-control",
                "input": {"command": "pwd"}
            })),
            modification_supported: true,
        }),
        presentation: None,
        timeout_ms: None,
        automatic_resolution: None,
    }
}

fn question_envelope(id: &str, question: UserQuestion) -> ControlRequestEnvelope {
    ControlRequestEnvelope {
        request: ControlRequest::UserQuestion {
            questions: vec![question],
        },
        ..harness_approval_request(id)
    }
}

fn insert_pending(
    bridge: &PermissionBridge,
    id: &str,
    session_id: &str,
    tool_name: &str,
    input: Value,
) -> mpsc::Receiver<LocalPermissionDecision> {
    let (response_tx, response_rx) = mpsc::channel();
    let generation = bridge.current_generation(session_id);
    let event = PermissionRequestEvent {
        scope: None,
        question_presentation: None,
        request_id: id.into(),
        session_id: Some(session_id.into()),
        turn_id: None,
        thread_id: None,
        is_root: true,
        tool_name: tool_name.into(),
        tool_use_id: id.into(),
        input: input.clone(),
        message: None,
        questions: None,
        input_error: None,
    };
    bridge.pending_permissions.lock().unwrap().insert(
        id.into(),
        PendingPermission {
            session_id: session_id.into(),
            conversation_id: bridge.conversation_id_for_session(session_id),
            generation,
            turn_id: None,
            tool_name: tool_name.into(),
            input,
            event,
            created_at: chrono::Utc::now().to_rfc3339(),
            response_tx,
        },
    );
    response_rx
}

fn gate_binding() -> LocalChatGateBinding {
    LocalChatGateBinding {
        project_id: None,
        task_run_id: "run-1".into(),
        step_id: Some(vertebrae_core::Id::fixture("approve")),
        step_name: "approve".into(),
        execution_id: "exec-1".into(),
        artifact: "approval".into(),
        role: None,
        question: None,
        output_schema: None,
        revision: None,
        draftable: None,
        draft: None,
    }
}

fn command_approval(id: &str, details: Value) -> ControlRequestEnvelope {
    let mut request = harness_approval_request(id);
    if let ControlRequest::Approval(approval) = &mut request.request {
        approval.details = Some(details);
    }
    request
}

#[test]
fn harness_control_allow_and_deny_preserve_gui_and_neutral_shapes() {
    let request = harness_approval_request("allow-control");
    let event = harness_permission_event("backend-control", &request).unwrap();
    assert_eq!(event.session_id.as_deref(), Some("backend-control"));
    assert_eq!(event.turn_id.as_deref(), Some("turn-1"));
    assert_eq!(event.thread_id.as_deref(), Some("root-thread"));
    assert!(event.is_root);
    assert_eq!(event.tool_name, "Bash");
    assert_eq!(event.tool_use_id, "tool-control");
    assert_eq!(event.input, json!({"command": "pwd"}));

    let allowed = local_decision_to_control_resolution(&request, allow(None)).unwrap();
    assert_eq!(allowed.decision, Some(ControlDecision::AllowOnce));

    let denied = local_decision_to_control_resolution(
        &harness_approval_request("deny-control"),
        deny(Some("not allowed")),
    )
    .unwrap();
    assert_eq!(denied.decision, Some(ControlDecision::Deny));
    assert_eq!(denied.message.as_deref(), Some("not allowed"));
}

#[test]
fn harness_child_control_preserves_child_turn_and_thread_classification() {
    let mut request = harness_approval_request("child-control");
    request.turn_id = Some(TurnId::new("child-turn"));
    request.thread_id = Some(ThreadId::new("child-thread"));
    request.is_root = Some(false);

    let event = harness_permission_event("backend-control", &request).unwrap();
    assert_eq!(event.turn_id.as_deref(), Some("child-turn"));
    assert_eq!(event.thread_id.as_deref(), Some("child-thread"));
    assert!(!event.is_root);
    assert_eq!(event.tool_name, "Bash");
}

#[test]
fn harness_question_control_preserves_ui_shape_and_returns_exact_answer() {
    let mut request = question_envelope(
        "question-control",
        UserQuestion {
            id: "environment".into(),
            prompt: "Which environment?".into(),
            header: Some("Environment".into()),
            options: vec![SessionQuestionOption {
                id: "staging".into(),
                label: "Staging".into(),
                description: Some("Use staging".into()),
            }],
            multiple: false,
            free_form: true,
        },
    );
    let expected_input = json!({
        "questions": [{
            "question": "Which environment?",
            "header": "Environment",
            "options": [{"label": "Staging", "description": "Use staging"}],
            "multiSelect": false
        }]
    });
    request.presentation = Some(ControlPresentation {
        question_presentation: None,
        tool_name: Some("AskUserQuestion".into()),
        tool_call_id: Some(ToolCallId::new("tool-question")),
        input: Some(expected_input.clone()),
        message: Some("AskUserQuestion needs approval".into()),
    });
    request.timeout_ms = Some(30_000);

    let event = harness_permission_event("backend-control", &request).unwrap();
    assert_eq!(event.tool_name, "AskUserQuestion");
    assert_eq!(event.tool_use_id, "tool-question");
    assert_eq!(event.input, expected_input);
    assert_eq!(
        event.message.as_deref(),
        Some("AskUserQuestion needs approval")
    );
    let questions = event.questions.unwrap();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].question, "Which environment?");
    assert_eq!(questions[0].header, "Environment");
    assert_eq!(questions[0].options[0].label, "Staging");
    assert!(!questions[0].multi_select);

    let resolution = local_decision_to_control_resolution(
        &request,
        allow(Some(json!({"answers": {"Which environment?": "Staging"}}))),
    )
    .unwrap();
    assert!(matches!(
        resolution.decision,
        Some(ControlDecision::QuestionsAnswered(answers))
            if answers.len() == 1
                && answers[0].question_id == "environment"
                && answers[0].free_form.as_deref() == Some("Staging")
    ));
}

#[test]
fn fixed_approval_choices_reject_unknown_labels_and_return_the_option_id() {
    let mut request = question_envelope(
        "fixed-approval",
        UserQuestion {
            id: "permission".into(),
            prompt: "Read file?".into(),
            header: None,
            options: vec![SessionQuestionOption {
                id: "allow-once-v2".into(),
                label: "Allow once".into(),
                description: None,
            }],
            multiple: false,
            free_form: false,
        },
    );
    request.presentation = Some(ControlPresentation {
        question_presentation: Some(SessionQuestionPresentation::Approval),
        ..Default::default()
    });
    assert_eq!(
        harness_permission_event("chat", &request)
            .unwrap()
            .question_presentation,
        Some(crate::events::QuestionPresentation::Approval)
    );

    let answer = |label: &str| allow(Some(json!({"answers": {"Read file?": label}})));
    assert!(validate_harness_question_decision(&request, &answer("other")).is_err());

    let selection = answer("Allow once");
    validate_harness_question_decision(&request, &selection).unwrap();
    let result = local_decision_to_control_resolution(&request, selection).unwrap();
    assert!(matches!(
        result.decision,
        Some(ControlDecision::QuestionsAnswered(answers))
            if answers[0].selected_option_ids == ["allow-once-v2"] && answers[0].free_form.is_none()
    ));
}

#[tokio::test]
async fn invalid_harness_question_answer_remains_pending_for_retry() {
    let bridge = PermissionBridge::new();
    let mut request = question_envelope(
        "retry-question",
        UserQuestion {
            id: "environment".into(),
            prompt: "Which environment?".into(),
            header: Some("Environment".into()),
            options: Vec::new(),
            multiple: false,
            free_form: true,
        },
    );
    request.turn_id = None;
    let (response_tx, response_rx) = tokio::sync::oneshot::channel();
    let event = harness_permission_event("backend-control", &request).unwrap();
    bridge.pending_harness_controls.lock().unwrap().insert(
        "retry-question".into(),
        PendingHarnessControl {
            session_id: "backend-control".into(),
            conversation_id: "backend-control".into(),
            generation: 1,
            turn_id: None,
            request,
            event,
            created_at: chrono::Utc::now().to_rfc3339(),
            response_tx,
        },
    );

    let invalid =
        bridge.resolve_permission_request("retry-question", allow(Some(json!({"answers": {}}))));
    assert!(matches!(invalid, Err(PermissionBridgeError::Invalid(_))));
    assert!(bridge
        .pending_harness_controls
        .lock()
        .unwrap()
        .contains_key("retry-question"));

    bridge
        .resolve_permission_request(
            "retry-question",
            allow(Some(json!({"answers": {"Which environment?": "Staging"}}))),
        )
        .unwrap();
    let decision = response_rx.await.unwrap();
    assert_eq!(
        decision.updated_input.unwrap()["answers"]["Which environment?"],
        "Staging"
    );
}

#[test]
fn test_resolve_permission_request_cases() {
    let bridge = PermissionBridge::new();

    assert_eq!(
        bridge
            .resolve_permission_request("missing", deny(Some("Denied")))
            .unwrap_err(),
        PermissionBridgeError::NotFound("missing".into())
    );

    let rx = insert_pending(
        &bridge,
        "req-1",
        "session-1",
        "Bash",
        json!({"command": "ls"}),
    );
    let result = bridge
        .resolve_permission_request("req-1", allow(Some(json!({"command": "ls"}))))
        .unwrap();
    assert_eq!(result["behavior"], "allow");
    assert!(bridge.pending_permissions.lock().unwrap().is_empty());
    let decision = rx.recv().unwrap();
    assert_eq!(decision.behavior, "allow");
    assert_eq!(decision.updated_input, Some(json!({"command": "ls"})));

    drop(insert_pending(
        &bridge,
        "req-disconnected",
        "session-1",
        "Bash",
        json!({}),
    ));
    assert_eq!(
        bridge
            .resolve_permission_request("req-disconnected", deny(Some("Denied")))
            .unwrap_err(),
        PermissionBridgeError::Unavailable
    );
    assert!(!bridge
        .pending_permissions
        .lock()
        .unwrap()
        .contains_key("req-disconnected"));
}

#[test]
fn test_fail_pending_permissions_for_session_sends_denials() {
    let bridge = PermissionBridge::new();
    let rx_a1 = insert_pending(&bridge, "req-a-1", "session-a", "Bash", json!({}));
    let rx_a2 = insert_pending(&bridge, "req-a-2", "session-a", "Bash", json!({}));
    let rx_b = insert_pending(&bridge, "req-b", "session-b", "Bash", json!({}));

    let reason = "Claude session ended before the permission request was resolved";
    bridge.fail_pending_permissions_for_session("session-a", reason);

    for receiver in [rx_a1, rx_a2] {
        let decision = receiver.recv_timeout(Duration::from_millis(100)).unwrap();
        assert_eq!(decision.behavior, "deny");
        assert_eq!(decision.message.as_deref(), Some(reason));
        assert!(decision.updated_input.is_none());
    }
    assert!(matches!(rx_b.try_recv(), Err(mpsc::TryRecvError::Empty)));

    let pending = bridge.pending_permissions.lock().unwrap();
    assert!(!pending.contains_key("req-a-1"));
    assert!(!pending.contains_key("req-a-2"));
    assert!(pending.contains_key("req-b"));
}

#[test]
fn test_local_permission_decision_serializes_for_provider_schema() {
    assert_eq!(
        serde_json::to_value(allow(Some(json!({"command": "ls"})))).unwrap(),
        json!({"behavior": "allow", "updatedInput": {"command": "ls"}})
    );
    assert_eq!(
        serde_json::to_value(deny(Some("Denied from Vertebrae GUI"))).unwrap(),
        json!({"behavior": "deny", "message": "Denied from Vertebrae GUI"})
    );
}

#[cfg(unix)]
#[test]
fn test_parse_ask_user_question_input_valid_and_invalid() {
    let parsed = parse_ask_user_question_input(&json!({
        "questions": [{
            "question": "Which changes?",
            "header": "Scope",
            "options": [
                {"label": "Backend", "description": "Rust only"},
                {"label": "Frontend", "description": "React only"}
            ],
            "multiSelect": true
        }]
    }))
    .unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].question, "Which changes?");
    assert_eq!(parsed[0].header, "Scope");
    assert!(parsed[0].multi_select);
    assert_eq!(parsed[0].options[1].label, "Frontend");
    assert_eq!(parsed[0].options[1].description, "React only");

    let defaulted = parse_ask_user_question_input(&json!({
        "questions": [{
            "question": "Which target?",
            "header": "Target",
            "options": [{"label": "Staging", "description": "Test environment"}]
        }]
    }))
    .unwrap();
    assert!(!defaulted[0].multi_select);

    for invalid in [
        json!({}),
        json!({"questions": []}),
        json!({"questions": [{"question": "Pick", "header": "Choice", "options": "invalid", "multiSelect": false}]}),
        json!({"questions": [{"question": "Pick", "header": "Choice", "options": [{"label": "A"}], "multiSelect": false}]}),
        json!({"questions": [{"question": "Pick", "header": "Choice", "options": [{"label": "A", "description": "First"}], "multiSelect": "false"}]}),
    ] {
        assert!(parse_ask_user_question_input(&invalid).is_err());
    }
}

#[test]
fn test_ask_user_question_decision_validation() {
    let original = json!({
        "questions": [
            {"question": "Choose targets", "header": "Targets", "options": [], "multiSelect": true},
            {"question": "Anything else?", "header": "Notes", "options": [], "multiSelect": false}
        ]
    });
    let valid = allow(Some(json!({
        "questions": original["questions"].clone(),
        "answers": {"Choose targets": "Backend, Frontend", "Anything else?": "Keep compatibility"}
    })));
    validate_ask_user_question_decision(&original, &valid).unwrap();

    for (updated, expected_err) in [
        (
            json!({"questions": [], "answers": {"Choose targets": "Backend", "Anything else?": "None"}}),
            "preserve",
        ),
        (
            json!({"questions": original["questions"].clone(), "answers": {"Choose targets": ["Backend"], "Anything else?": "None"}}),
            "must be a string",
        ),
    ] {
        assert!(
            validate_ask_user_question_decision(&original, &allow(Some(updated)))
                .unwrap_err()
                .contains(expected_err)
        );
    }
}

#[test]
fn test_ask_user_question_resolution() {
    let bridge = PermissionBridge::new();
    let _rx = insert_pending(
        &bridge,
        "req-invalid",
        "session-1",
        ASK_USER_QUESTION_TOOL,
        json!({"questions": [{"question": "Proceed?"}]}),
    );
    let err = bridge
        .resolve_permission_request(
            "req-invalid",
            allow(Some(
                json!({"questions": [], "answers": {"Proceed?": "Yes"}}),
            )),
        )
        .unwrap_err();
    assert!(matches!(err, PermissionBridgeError::Invalid(msg) if msg.contains("preserve")));
    assert!(bridge
        .pending_permissions
        .lock()
        .unwrap()
        .contains_key("req-invalid"));

    let questions = json!([{"question": "Which layers?", "header": "Scope", "options": [], "multiSelect": true}]);
    let rx = insert_pending(
        &bridge,
        "req-ask",
        "session-1",
        ASK_USER_QUESTION_TOOL,
        json!({"questions": questions}),
    );
    bridge
        .resolve_permission_request(
            "req-ask",
            allow(Some(
                json!({"questions": questions, "answers": {"Which layers?": "Backend, Frontend"}}),
            )),
        )
        .unwrap();
    let decision = rx.recv().unwrap();
    assert_eq!(decision.behavior, "allow");
    assert_eq!(
        decision.updated_input.unwrap()["answers"]["Which layers?"],
        "Backend, Frontend"
    );
    assert!(!bridge
        .pending_permissions
        .lock()
        .unwrap()
        .contains_key("req-ask"));
}

#[tokio::test]
async fn bound_gate_submission_is_approved_without_prompting_either_harness() {
    let bridge = PermissionBridge::new();
    bridge.bind_gate("backend-gate", gate_binding());
    let requests = [
        command_approval("codex", json!({"command": GATE_SUBMISSION})),
        command_approval(
            "claude",
            json!({"tool_name": "Bash", "input": {"command": GATE_SUBMISSION}}),
        ),
    ];

    for request in requests {
        let resolution = bridge
            .request_harness_control("backend-gate", None, request)
            .await
            .expect("bound submission resolves without a prompt");
        assert_eq!(resolution.decision, Some(ControlDecision::AllowOnce));
    }
    assert_eq!(
        bridge.pending_harness_control_count_for_session("backend-gate"),
        0
    );
}

#[tokio::test]
async fn other_commands_and_sessions_still_prompt() {
    let bridge = PermissionBridge::new();
    bridge.bind_gate("backend-gate", gate_binding());
    for (session_id, command) in [
        ("backend-gate", "vtb transition-to run-1 done".to_string()),
        ("backend-gate", GATE_SUBMISSION.replace("exec-1", "exec-2")),
        ("backend-other", GATE_SUBMISSION.to_string()),
    ] {
        let request = command_approval("prompt", json!({"command": command}));
        let error = bridge
            .request_harness_control(session_id, None, request)
            .await
            .expect_err("unbound commands need the user");
        assert!(
            error
                .to_string()
                .contains("Permission event emitter is unavailable"),
            "{error}"
        );
    }

    bridge.unbind_gate("backend-gate");
    let request = command_approval("unbound", json!({"command": GATE_SUBMISSION}));
    assert!(bridge
        .request_harness_control("backend-gate", None, request)
        .await
        .is_err());
}

#[cfg(unix)]
mod unix_socket_tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt, net::UnixStream};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static PARITY_CASES: AtomicUsize = AtomicUsize::new(0);

    fn unique_tag(prefix: &str) -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("{prefix}-{}-{nanos}", std::process::id())
    }

    fn socket_emitter() -> (
        crate::harness::PermissionEventEmitter,
        mpsc::Receiver<String>,
    ) {
        let (event_tx, event_rx) = mpsc::channel();
        let emitter: crate::harness::PermissionEventEmitter = Arc::new(move |event| {
            let payload = serde_json::to_string(&event).map_err(|e| e.to_string())?;
            event_tx.send(payload).map_err(|e| e.to_string())
        });
        (emitter, event_rx)
    }

    fn send_socket_request(socket: &Path, request: &Value) -> LocalPermissionDecision {
        let mut stream = UnixStream::connect(socket).unwrap();
        writeln!(stream, "{request}").unwrap();
        let mut response = String::new();
        std::io::BufReader::new(stream)
            .read_line(&mut response)
            .unwrap();
        serde_json::from_str(response.trim()).unwrap()
    }

    fn spawn_socket_request(
        socket: &Path,
        request: Value,
    ) -> std::thread::JoinHandle<LocalPermissionDecision> {
        let socket = socket.to_path_buf();
        std::thread::spawn(move || send_socket_request(&socket, &request))
    }

    #[test]
    fn test_prepare_permission_socket_directory_sets_private_mode() {
        let directory = std::env::temp_dir().join(unique_tag("vtbg-dir-test"));
        let _ = std::fs::remove_dir_all(&directory);

        PermissionBridge::prepare_permission_socket_directory(&directory).unwrap();
        let mode = std::fs::metadata(&directory).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        std::fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn test_permission_socket_path_stays_under_unix_limit_for_long_session_ids() {
        let session_id =
            "scoped-chat-1781971607649-bijgbrn-1781971734050-extra-long-session-suffix";
        let path = PermissionBridge::permission_socket_path(session_id);
        let path_len = path.as_os_str().as_bytes().len();

        assert!(
            path_len < MAX_UNIX_SOCKET_PATH_BYTES,
            "socket path should fit Unix sockaddr limits: {:?} ({path_len} bytes)",
            path
        );
        assert!(
            !path.to_string_lossy().contains(session_id),
            "socket path should not embed the raw session id"
        );
    }

    #[test]
    fn test_ask_user_question_round_trips_from_socket_event_to_same_connection() {
        let bridge = PermissionBridge::new();
        let manager =
            crate::LocalChatSessionManager::with_permission_bridge_for_tests(bridge.clone());
        let (emitter, event_rx) = socket_emitter();
        let session_id = unique_tag("round-trip");
        let socket_guard = bridge.start_socket(&session_id, emitter.clone()).unwrap();

        let questions = json!([{
            "question": "Which layers?",
            "header": "Scope",
            "options": [
                {"label": "Backend", "description": "Rust"},
                {"label": "Frontend", "description": "React"}
            ],
            "multiSelect": true
        }]);
        let client = spawn_socket_request(
            socket_guard.path(),
            json!({
                "request_id": "req-round-trip",
                "tool_name": ASK_USER_QUESTION_TOOL,
                "tool_use_id": "tool-round-trip",
                "input": {"questions": questions}
            }),
        );

        let event: PermissionRequestEvent =
            serde_json::from_str(&event_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
        assert_eq!(event.request_id, "req-round-trip");
        assert_eq!(event.session_id.as_deref(), Some(session_id.as_str()));
        assert_eq!(event.tool_use_id, "tool-round-trip");
        assert_eq!(event.questions.as_ref().unwrap()[0].header, "Scope");
        assert!(event.input_error.is_none());

        let expected_updated = json!({
            "questions": questions,
            "answers": {"Which layers?": "Backend, Frontend"}
        });
        manager
            .resolve_permission_request(
                &event.request_id,
                allow_decision(Some(expected_updated.clone())),
            )
            .unwrap();

        let response = client.join().unwrap();
        assert_eq!(response.behavior, "allow");
        assert_eq!(response.updated_input.unwrap(), expected_updated);
        assert!(bridge.pending_permissions.lock().unwrap().is_empty());
        drop(socket_guard);
    }

    #[test]
    fn bound_gate_submission_over_the_socket_is_approved_without_an_event() {
        let bridge = PermissionBridge::new();
        let (emitter, event_rx) = socket_emitter();
        let session_id = format!("gate-{}", std::process::id());
        bridge.bind_gate(&session_id, gate_binding());
        let socket_guard = bridge.start_socket(&session_id, emitter.clone()).unwrap();

        let input = json!({"command": GATE_SUBMISSION});
        let decision = send_socket_request(
            socket_guard.path(),
            &json!({
                "request_id": "req-gate",
                "tool_name": "Bash",
                "tool_use_id": "tool-gate",
                "input": input
            }),
        );

        assert_eq!(decision.behavior, "allow", "{:?}", decision.message);
        assert_eq!(decision.updated_input, Some(input));
        assert!(event_rx.recv_timeout(Duration::from_millis(200)).is_err());
        assert!(bridge.pending_permissions.lock().unwrap().is_empty());
        drop(socket_guard);
    }

    #[hegel::test(test_cases = 25)]
    fn a_discussion_is_asked_and_answered_exactly_like_its_parent_chat(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let tools = [
            "Read",
            "Grep",
            "Edit",
            "Write",
            "MultiEdit",
            "Bash",
            "WebFetch",
            "mcp__vtb__list",
            "mcp__filesystem__read_file",
        ];
        let calls = tc.draw(
            gs::vecs(gs::sampled_from(&tools[..]))
                .min_size(1)
                .max_size(4),
        );

        let bridge = PermissionBridge::new();
        let (emitter, event_rx) = socket_emitter();
        let case = PARITY_CASES.fetch_add(1, Ordering::Relaxed);
        let sessions =
            ["chat", "discussion"].map(|role| format!("{role}-{}-{case}", std::process::id()));
        let sockets = sessions
            .clone()
            .map(|session| bridge.start_socket(&session, emitter.clone()).unwrap());

        for (index, tool) in calls.iter().enumerate() {
            let expected = if tc.draw(gs::booleans()) {
                "allow"
            } else {
                "deny"
            };
            let decisions = sessions.iter().zip(&sockets).map(|(session, socket)| {
                let request_id = format!("{session}-{index}");
                let client = spawn_socket_request(
                    socket.path(),
                    json!({
                        "request_id": request_id,
                        "tool_name": tool,
                        "tool_use_id": format!("tool-{request_id}"),
                        "input": {"command": "git log -L :resolve:src/lib.rs", "file_path": "src/lib.rs"}
                    }),
                );

                let payload = event_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("every tool call is put to the user");
                let event: PermissionRequestEvent = serde_json::from_str(&payload).unwrap();
                assert_eq!(event.request_id, request_id);
                assert_eq!(event.session_id.as_deref(), Some(session.as_str()));
                assert_eq!(event.tool_name, *tool);

                bridge
                    .resolve_permission_request(
                        &request_id,
                        LocalPermissionDecision {
                            behavior: expected.into(),
                            message: None,
                            updated_input: None,
                        },
                    )
                    .unwrap();
                client.join().unwrap().behavior
            });

            assert!(
                decisions.into_iter().all(|behavior| behavior == expected),
                "{tool}"
            );
        }

        assert!(bridge.pending_permissions.lock().unwrap().is_empty());
    }

    #[test]
    fn socket_peer_disconnect_removes_pending_permission_and_exits_thread() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        use std::sync::mpsc;

        let (emitter, event_rx) = socket_emitter();

        let bridge = PermissionBridge::new();
        let (mut client, server) = UnixStream::pair().expect("unix stream pair");
        let request = serde_json::json!({
            "request_id": "eof-req-1",
            "tool_name": "Bash",
            "tool_use_id": "toolu_eof",
            "input": { "command": "echo hi" }
        });
        writeln!(client, "{request}").expect("write request");
        client.flush().expect("flush request");

        let handler_bridge = bridge.clone();
        let handle = emitter.clone();
        let handler = std::thread::spawn(move || {
            handler_bridge.handle_permission_socket_connection(
                server,
                "session-eof".to_string(),
                handle,
            );
        });

        let payload = event_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("permission event emitted");
        let event: PermissionRequestEvent = serde_json::from_str(&payload).unwrap();
        assert_eq!(event.request_id, "eof-req-1");
        assert!(bridge
            .pending_permissions
            .lock()
            .unwrap()
            .contains_key("eof-req-1"));

        // Disconnect peer without resolving the permission.
        drop(client);

        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = handler.join();
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("handler thread must exit promptly on peer EOF");
        assert!(
            !bridge
                .pending_permissions
                .lock()
                .unwrap()
                .contains_key("eof-req-1"),
            "pending permission entry must be removed on peer disconnect"
        );
    }

    #[test]
    fn vtb_gate_socket_unblocks_promptly_on_interrupt() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;

        let bridge = PermissionBridge::new();
        bridge.bind_session_conversation("backend-gate-int", "conv-gate-int");
        let mut dismissals = bridge.subscribe_dismissals();

        let (event_tx, event_rx) = mpsc::channel();
        let emitter: crate::harness::PermissionEventEmitter = Arc::new(move |ev| {
            let _ = event_tx.send(ev);
            Ok(())
        });

        let (mut client, server) = UnixStream::pair().expect("unix stream pair");
        let request = json!({
            "request_id": "gate-int-1",
            "tool_name": "Bash",
            "tool_use_id": "tu-gate-int",
            "input": {"command": "echo hi"}
        });
        writeln!(client, "{request}").expect("write gate request");
        client.flush().expect("flush gate request");

        let handler_bridge = bridge.clone();
        let handler = std::thread::spawn(move || {
            handler_bridge.handle_permission_socket_connection(
                server,
                "backend-gate-int".to_string(),
                emitter,
            );
        });

        let emitted = event_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("permission event emitted");
        assert_eq!(emitted.request_id, "gate-int-1");
        assert_eq!(bridge.list_pending_permissions("conv-gate-int").len(), 1);

        // Simulate InteractiveSession::interrupt failing pending permissions with Interrupted.
        bridge.fail_pending_permissions_for_session_with_cause(
            "backend-gate-int",
            FailClosedCause::Interrupted,
            "Turn interrupted",
        );

        let mut response_line = String::new();
        BufReader::new(&client)
            .read_line(&mut response_line)
            .expect("read fail-closed response from vtb-gate socket");
        let decision: LocalPermissionDecision =
            serde_json::from_str(&response_line).expect("parse socket decision");
        assert_eq!(decision.behavior, "deny");
        assert_eq!(decision.message.as_deref(), Some("Turn interrupted"));

        handler.join().expect("socket handler exits cleanly");
        let dismissed = dismissals.try_recv().expect("dismissal broadcast");
        assert_eq!(dismissed.request_id, "gate-int-1");
        assert_eq!(dismissed.conversation_id, "conv-gate-int");
        assert_eq!(
            dismissed.resolution,
            PermissionResolution::FailedClosed {
                cause: FailClosedCause::Interrupted
            }
        );
    }

    #[test]
    fn vtb_gate_socket_timeout_persists_under_conversation_id_and_broadcasts_conversation_id() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("local-chat.db");
        let store = Arc::new(crate::store::LocalChatStore::open(&db_path).expect("open store"));
        let now = chrono::Utc::now().to_rfc3339();
        store
            .ensure_conversation("conv-gate-timeout", "claude", &now)
            .expect("ensure conversation");

        let bridge = PermissionBridge::with_store(store.clone())
            .with_request_timeout(Duration::from_millis(60));
        bridge.bind_session_conversation("backend-gate-timeout", "conv-gate-timeout");
        let mut dismissals = bridge.subscribe_dismissals();

        let (event_tx, event_rx) = mpsc::channel();
        let emitter: crate::harness::PermissionEventEmitter = Arc::new(move |ev| {
            let _ = event_tx.send(ev);
            Ok(())
        });

        let (mut client, server) = UnixStream::pair().expect("unix stream pair");
        let request = json!({
            "request_id": "gate-timeout-1",
            "tool_name": "Bash",
            "tool_use_id": "tu-gate-timeout",
            "input": {"command": "echo hi"}
        });
        writeln!(client, "{request}").expect("write gate request");
        client.flush().expect("flush gate request");

        let handler_bridge = bridge.clone();
        let handler = std::thread::spawn(move || {
            handler_bridge.handle_permission_socket_connection(
                server,
                "backend-gate-timeout".to_string(),
                emitter,
            );
        });

        let emitted = event_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("permission event emitted");
        assert_eq!(emitted.request_id, "gate-timeout-1");

        let mut response_line = String::new();
        BufReader::new(&client)
            .read_line(&mut response_line)
            .expect("read timeout response from vtb-gate socket");
        let decision: LocalPermissionDecision =
            serde_json::from_str(&response_line).expect("parse socket decision");
        assert_eq!(decision.behavior, "deny");

        handler.join().expect("socket handler exits cleanly");

        let dismissed = dismissals.try_recv().expect("dismissal broadcast");
        assert_eq!(dismissed.request_id, "gate-timeout-1");
        assert_eq!(dismissed.conversation_id, "conv-gate-timeout");
        assert_eq!(
            dismissed.resolution,
            PermissionResolution::FailedClosed {
                cause: FailClosedCause::Timeout
            }
        );

        assert!(
            bridge
                .list_pending_permissions("conv-gate-timeout")
                .is_empty(),
            "timed-out permission must not remain pending in memory"
        );

        let rows = store
            .list_pending_permissions("conv-gate-timeout")
            .expect("list permissions from SQLite");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].permission_id, "gate-timeout-1");
        assert_eq!(rows[0].conversation_id, "conv-gate-timeout");
        assert_eq!(rows[0].status, "failed_closed_timeout");
    }
}
