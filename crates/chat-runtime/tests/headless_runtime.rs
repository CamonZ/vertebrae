//! Headless integration tests for `vertebrae-chat-runtime` (zero Tauri deps).
//!
//! Verifies starting, sending, interrupting, resuming, closing, permission
//! resolution, gate refresh, spontaneous exit cleanup, and recorded event
//! replay across Claude, Codex, and ACP harnesses through `ChatRuntimeClient`.

#![allow(clippy::expect_used, clippy::panic, clippy::too_many_lines)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use vertebrae_chat_runtime::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeEvent, ChatRuntimeSnapshot,
    ChatRuntimeSnapshotQuery, ConversationPhase, CreateLocalChatSessionInput,
    HarnessCreateSessionInput, InProcessChatRuntimeClient, LocalChatEvent, LocalChatGateBinding,
    LocalChatHarness, LocalChatHarnessInfo, LocalChatHarnessKind, LocalChatRuntime,
    LocalChatSessionEndEvent, LocalChatSessionError, LocalChatSessionInitEvent,
    LocalChatSessionManager, LocalChatTextEvent, LocalChatToolCallEvent, LocalChatToolResultEvent,
    LocalChatTurnSettings, LocalChatTurnStartedEvent,
};

#[derive(Default)]
struct FakeSession {
    runtime: Option<LocalChatRuntime>,
    sent_messages: Vec<String>,
    interrupted: usize,
    resumed_from: Option<String>,
}

struct FakeHarness {
    kind: LocalChatHarnessKind,
    sessions: Mutex<HashMap<String, FakeSession>>,
    recorded_script: Vec<LocalChatEvent>,
    close_fails: bool,
}

impl FakeHarness {
    fn new(kind: LocalChatHarnessKind) -> Self {
        Self {
            kind,
            sessions: Mutex::new(HashMap::new()),
            recorded_script: Vec::new(),
            close_fails: false,
        }
    }

    fn with_recorded_script(
        kind: LocalChatHarnessKind,
        recorded_script: Vec<LocalChatEvent>,
    ) -> Self {
        Self {
            kind,
            sessions: Mutex::new(HashMap::new()),
            recorded_script,
            close_fails: false,
        }
    }

    fn resumed_from(&self, backend_session_id: &str) -> Option<String> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(backend_session_id)
            .and_then(|session| session.resumed_from.clone())
    }

    fn trigger_spontaneous_exit(&self, backend_session_id: &str) {
        let runtime = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(backend_session_id)
            .and_then(|session| session.runtime);
        if let Some(runtime) = runtime {
            runtime.notify_exit();
        }
    }
}

#[async_trait]
impl LocalChatHarness for FakeHarness {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: format!("Fake {:?}", self.kind),
            available: true,
            unavailable_reason: None,
            default_model_id: None,
            models: Vec::new(),
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            speed_tiers: Vec::new(),
            permission_modes: None,
            personality_options: None,
            supports_resume: true,
        }
    }

    async fn create_session(
        &self,
        input: HarnessCreateSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if sessions.contains_key(&input.backend_session_id) {
            return Err(LocalChatSessionError::SessionExists(
                input.backend_session_id,
            ));
        }
        runtime
            .event_sink()
            .emit(LocalChatEvent::Init(LocalChatSessionInitEvent {
                backend_session_id: input.backend_session_id.clone(),
                harness: self.kind,
                provider_resume_id: input.provider_resume_id.clone(),
                model: "fake-model".into(),
                tools: Vec::new(),
                speed_tier_status: None,
            }));
        sessions.insert(
            input.backend_session_id,
            FakeSession {
                runtime: Some(runtime),
                sent_messages: Vec::new(),
                interrupted: 0,
                resumed_from: input.provider_resume_id,
            },
        );
        Ok(())
    }

    async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let session = sessions
            .get_mut(backend_session_id)
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        session.sent_messages.push(content.to_string());
        if let Some(runtime) = &session.runtime {
            if self.recorded_script.is_empty() {
                runtime
                    .event_sink()
                    .emit(LocalChatEvent::Text(LocalChatTextEvent {
                        backend_session_id: backend_session_id.to_string(),
                        harness: self.kind,
                        turn_id: Some("turn-1".into()),
                        thread_id: None,
                        is_root: true,
                        text: format!("echo:{content}"),
                        is_partial: false,
                        completion_status: None,
                        parent_tool_use_id: None,
                        item_id: None,
                    }));
            } else {
                for event in &self.recorded_script {
                    runtime.event_sink().emit(event.clone());
                }
            }
        }
        Ok(())
    }

    async fn interrupt_turn(
        &self,
        backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let session = sessions
            .get_mut(backend_session_id)
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        session.interrupted += 1;
        Ok(())
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = sessions
            .remove(backend_session_id)
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        if self.close_fails {
            return Err(LocalChatSessionError::SendFailed("stuck".into()));
        }
        Ok(())
    }

    async fn has_session(&self, backend_session_id: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(backend_session_id)
    }
}

fn create_input(
    kind: LocalChatHarnessKind,
    backend_id: &str,
    chat_id: &str,
    resume_id: Option<&str>,
) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        backend_session_id: backend_id.to_string(),
        chat_session_id: chat_id.to_string(),
        harness: kind,
        provider_id: None,
        project_id: None,
        working_dir: None,
        recording_worktree: None,
        recording_branch: None,
        provider_resume_id: resume_id.map(str::to_owned),
        model_id: None,
        permission_mode: None,
        reasoning_effort: None,
        personality: None,
        speed_tier: None,
        initial_prompt: None,
        gate: None,
        review: None,
        edit: false,
        discussion: false,
    }
}

async fn exercise_harness_lifecycle(
    client: &InProcessChatRuntimeClient,
    harness: &FakeHarness,
    kind: LocalChatHarnessKind,
    idx: usize,
) {
    let backend_id = format!("backend-{idx}");
    let chat_id = format!("chat-{idx}");

    client
        .send_command(ChatRuntimeCommand::CreateSession(create_input(
            kind,
            &backend_id,
            &chat_id,
            None,
        )))
        .await
        .expect("create session");

    let ChatRuntimeSnapshot::Conversation(Some(snap)) = client
        .query_snapshot(ChatRuntimeSnapshotQuery::Conversation {
            backend_session_id: backend_id.clone(),
        })
        .await
        .expect("query snapshot")
    else {
        panic!("expected active conversation snapshot");
    };
    assert_eq!(snap.phase, ConversationPhase::Active);
    assert_eq!(snap.harness_kind, kind);

    client
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id: backend_id.clone(),
            content: "hello headless".into(),
            settings: LocalChatTurnSettings::default(),
        })
        .await
        .expect("send message");

    client
        .send_command(ChatRuntimeCommand::InterruptTurn {
            backend_session_id: backend_id.clone(),
            expected_turn_id: Some("turn-1".into()),
        })
        .await
        .expect("interrupt turn");

    client
        .send_command(ChatRuntimeCommand::CloseSession {
            backend_session_id: backend_id,
        })
        .await
        .expect("close session");

    let resumed_id = format!("backend-resumed-{idx}");
    client
        .send_command(ChatRuntimeCommand::CreateSession(create_input(
            kind,
            &resumed_id,
            &chat_id,
            Some("resume-token-123"),
        )))
        .await
        .expect("resume session");
    assert_eq!(
        harness.resumed_from(&resumed_id).as_deref(),
        Some("resume-token-123")
    );

    client
        .send_command(ChatRuntimeCommand::CloseSession {
            backend_session_id: resumed_id,
        })
        .await
        .expect("close resumed session");
}

#[tokio::test]
async fn headless_lifecycle_across_claude_codex_and_acp() {
    let claude = Arc::new(FakeHarness::new(LocalChatHarnessKind::Claude));
    let codex = Arc::new(FakeHarness::new(LocalChatHarnessKind::Codex));
    let acp = Arc::new(FakeHarness::new(LocalChatHarnessKind::Acp));

    let manager = Arc::new(LocalChatSessionManager::with_harnesses(vec![
        claude.clone(),
        codex.clone(),
        acp.clone(),
    ]));
    let client = InProcessChatRuntimeClient::new(manager);
    let mut events = client.subscribe_events();

    for (idx, (kind, harness)) in [
        (LocalChatHarnessKind::Claude, claude.as_ref()),
        (LocalChatHarnessKind::Codex, codex.as_ref()),
        (LocalChatHarnessKind::Acp, acp.as_ref()),
    ]
    .into_iter()
    .enumerate()
    {
        exercise_harness_lifecycle(&client, harness, kind, idx).await;
    }

    let mut saw_init = 0;
    let mut saw_text = 0;
    while let Ok(event) = events.try_recv() {
        if let ChatRuntimeEvent::LocalChat(local_event) = event {
            if matches!(local_event, LocalChatEvent::Init(_)) {
                saw_init += 1;
            } else if let LocalChatEvent::Text(text) = local_event {
                if text.text == "echo:hello headless" {
                    saw_text += 1;
                }
            }
        }
    }
    assert_eq!(saw_init, 6);
    assert_eq!(saw_text, 3);
}

#[tokio::test]
async fn spontaneous_exit_clears_active_conversations_and_stops_actor() {
    let claude = Arc::new(FakeHarness::new(LocalChatHarnessKind::Claude));
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(
        vec![claude.clone()],
    ));
    let client = InProcessChatRuntimeClient::new(manager);

    client
        .send_command(ChatRuntimeCommand::CreateSession(create_input(
            LocalChatHarnessKind::Claude,
            "backend-spontaneous",
            "chat-spontaneous",
            None,
        )))
        .await
        .expect("create session");

    let ChatRuntimeSnapshot::ActiveConversations(active) = client
        .query_snapshot(ChatRuntimeSnapshotQuery::ActiveConversations)
        .await
        .expect("query active")
    else {
        panic!("expected active conversations snapshot");
    };
    assert_eq!(active.len(), 1);

    claude.trigger_spontaneous_exit("backend-spontaneous");

    let ChatRuntimeSnapshot::ActiveConversations(after_exit) = client
        .query_snapshot(ChatRuntimeSnapshotQuery::ActiveConversations)
        .await
        .expect("query active after exit")
    else {
        panic!("expected active conversations snapshot");
    };
    assert!(after_exit.is_empty());

    let ChatRuntimeSnapshot::Conversation(snap) = client
        .query_snapshot(ChatRuntimeSnapshotQuery::Conversation {
            backend_session_id: "backend-spontaneous".into(),
        })
        .await
        .expect("query conversation after exit")
    else {
        panic!("expected conversation snapshot");
    };
    assert!(snap.is_none());

    let send_err = client
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id: "backend-spontaneous".into(),
            content: "after exit".into(),
            settings: LocalChatTurnSettings::default(),
        })
        .await;
    assert!(matches!(
        send_err,
        Err(LocalChatSessionError::SessionNotFound(_))
    ));
}

#[tokio::test]
async fn gate_refresh_updates_actor_snapshot() {
    let claude = Arc::new(FakeHarness::new(LocalChatHarnessKind::Claude));
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(
        vec![claude.clone()],
    ));
    let client = InProcessChatRuntimeClient::new(manager);

    let mut input = create_input(
        LocalChatHarnessKind::Claude,
        "backend-gate",
        "chat-gate",
        None,
    );
    input.gate = Some(LocalChatGateBinding {
        project_id: Some("proj-1".into()),
        task_run_id: "run-1".into(),
        step_id: None,
        step_name: "Review".into(),
        execution_id: "exec-1".into(),
        artifact: "review-decision".into(),
        role: None,
        question: Some("Approve?".into()),
        output_schema: None,
        revision: None,
        draftable: Some(false),
        draft: None,
    });

    client
        .send_command(ChatRuntimeCommand::CreateSession(input))
        .await
        .expect("create gated session");

    let updated_gate = LocalChatGateBinding {
        project_id: Some("proj-1".into()),
        task_run_id: "run-1".into(),
        step_id: None,
        step_name: "Review".into(),
        execution_id: "exec-2".into(),
        artifact: "review-decision".into(),
        role: None,
        question: Some("Approve v2?".into()),
        output_schema: None,
        revision: None,
        draftable: Some(false),
        draft: None,
    };

    client
        .send_command(ChatRuntimeCommand::RefreshGate {
            backend_session_id: "backend-gate".into(),
            gate: updated_gate.clone(),
        })
        .await
        .expect("refresh gate");

    let ChatRuntimeSnapshot::Conversation(Some(snap)) = client
        .query_snapshot(ChatRuntimeSnapshotQuery::Conversation {
            backend_session_id: "backend-gate".into(),
        })
        .await
        .expect("query snapshot")
    else {
        panic!("expected conversation snapshot");
    };
    assert_eq!(snap.gate, Some(updated_gate));
}

fn recorded_fixture_events(kind: LocalChatHarnessKind, backend_id: &str) -> Vec<LocalChatEvent> {
    vec![
        LocalChatEvent::TurnStarted(LocalChatTurnStartedEvent {
            backend_session_id: backend_id.to_string(),
            harness: kind,
            turn_id: "recorded-turn-1".into(),
            thread_id: None,
            is_root: true,
        }),
        LocalChatEvent::ToolCall(LocalChatToolCallEvent {
            backend_session_id: backend_id.to_string(),
            harness: kind,
            turn_id: Some("recorded-turn-1".into()),
            thread_id: None,
            is_root: true,
            tool_id: "tool-1".into(),
            tool_name: "Read".into(),
            summary: Some("Read README.md".into()),
            input: r#"{"path":"README.md"}"#.into(),
            parent_tool_use_id: None,
        }),
        LocalChatEvent::ToolResult(LocalChatToolResultEvent {
            backend_session_id: backend_id.to_string(),
            harness: kind,
            turn_id: Some("recorded-turn-1".into()),
            thread_id: None,
            is_root: true,
            tool_id: "tool-1".into(),
            result: "ok".into(),
            is_error: false,
            parent_tool_use_id: None,
        }),
        LocalChatEvent::Text(LocalChatTextEvent {
            backend_session_id: backend_id.to_string(),
            harness: kind,
            turn_id: Some("recorded-turn-1".into()),
            thread_id: None,
            is_root: true,
            text: format!("recorded-reply-{kind:?}"),
            is_partial: false,
            completion_status: None,
            parent_tool_use_id: None,
            item_id: None,
        }),
        LocalChatEvent::End(LocalChatSessionEndEvent {
            backend_session_id: backend_id.to_string(),
            harness: kind,
            turn_id: "recorded-turn-1".into(),
            thread_id: None,
            is_root: true,
            result: "done".into(),
            is_error: false,
            duration_ms: 12,
            num_turns: 1,
            cost_usd: 0.0,
            context_tokens: 100,
            context_window: 200_000,
            item_id: None,
            completion_status: None,
        }),
    ]
}

#[tokio::test]
async fn recorded_claude_codex_and_acp_fixtures_replay_headless() {
    let claude = Arc::new(FakeHarness::with_recorded_script(
        LocalChatHarnessKind::Claude,
        recorded_fixture_events(LocalChatHarnessKind::Claude, "rec-claude"),
    ));
    let codex = Arc::new(FakeHarness::with_recorded_script(
        LocalChatHarnessKind::Codex,
        recorded_fixture_events(LocalChatHarnessKind::Codex, "rec-codex"),
    ));
    let acp = Arc::new(FakeHarness::with_recorded_script(
        LocalChatHarnessKind::Acp,
        recorded_fixture_events(LocalChatHarnessKind::Acp, "rec-acp"),
    ));

    let manager = Arc::new(LocalChatSessionManager::with_harnesses(vec![
        claude, codex, acp,
    ]));
    let client = InProcessChatRuntimeClient::new(manager);
    let mut events = client.subscribe_events();

    for (kind, backend_id) in [
        (LocalChatHarnessKind::Claude, "rec-claude"),
        (LocalChatHarnessKind::Codex, "rec-codex"),
        (LocalChatHarnessKind::Acp, "rec-acp"),
    ] {
        client
            .send_command(ChatRuntimeCommand::CreateSession(create_input(
                kind, backend_id, backend_id, None,
            )))
            .await
            .expect("create recorded session");
        client
            .send_command(ChatRuntimeCommand::SendMessage {
                backend_session_id: backend_id.into(),
                content: "replay fixture".into(),
                settings: LocalChatTurnSettings::default(),
            })
            .await
            .expect("send recorded turn");
        client
            .send_command(ChatRuntimeCommand::CloseSession {
                backend_session_id: backend_id.into(),
            })
            .await
            .expect("close recorded session");
    }

    let mut tool_calls = 0;
    let mut tool_results = 0;
    let mut session_ends = 0;
    while let Ok(event) = events.try_recv() {
        if let ChatRuntimeEvent::LocalChat(local_event) = event {
            if matches!(local_event, LocalChatEvent::ToolCall(_)) {
                tool_calls += 1;
            } else if matches!(local_event, LocalChatEvent::ToolResult(_)) {
                tool_results += 1;
            } else if matches!(local_event, LocalChatEvent::End(_)) {
                session_ends += 1;
            }
        }
    }
    assert_eq!(tool_calls, 3);
    assert_eq!(tool_results, 3);
    assert_eq!(session_ends, 3);
}

#[tokio::test]
async fn a_close_that_fails_keeps_nothing_of_the_session() {
    for (kind, id) in [
        (LocalChatHarnessKind::Claude, "rec-claude"),
        (LocalChatHarnessKind::Codex, "rec-codex"),
        (LocalChatHarnessKind::Acp, "rec-acp"),
    ] {
        let mut harness =
            FakeHarness::with_recorded_script(kind, recorded_fixture_events(kind, id));
        harness.close_fails = true;
        let manager = Arc::new(LocalChatSessionManager::with_harnesses(vec![Arc::new(
            harness,
        )]));
        let client = InProcessChatRuntimeClient::new(manager);
        client
            .send_command(ChatRuntimeCommand::CreateSession(create_input(
                kind, id, id, None,
            )))
            .await
            .expect("create session");
        client
            .send_command(ChatRuntimeCommand::SendMessage {
                backend_session_id: id.into(),
                content: "hello".into(),
                settings: LocalChatTurnSettings::default(),
            })
            .await
            .expect("send message");
        assert_ne!(client.stream_hub().cursor(id).seq, 0);

        let close = || {
            client.send_command(ChatRuntimeCommand::CloseSession {
                backend_session_id: id.into(),
            })
        };
        assert!(close().await.is_err());
        assert_eq!(client.stream_hub().cursor(id).seq, 0);
        assert!(matches!(
            close().await,
            Err(LocalChatSessionError::SessionNotFound(_))
        ));
    }
}
