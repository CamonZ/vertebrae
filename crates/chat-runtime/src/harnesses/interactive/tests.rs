use super::super::{
    acp::AcpLocalChatHarness, claude::ClaudeLocalChatHarness, codex::CodexLocalChatHarness, Kind,
};
use super::*;
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use vertebrae_core::session::{
    CompletionStatus, ProviderResumeId, SessionCloseOutcome, SessionCloseStatus, SessionId,
    TurnOutcome,
};

struct Fake {
    id: SessionId,
    turn: Arc<Turn>,
    closed: AtomicBool,
}

struct Turn {
    id: TurnId,
    interrupted: AtomicBool,
}

#[async_trait]
impl SessionHandle for Fake {
    fn session_id(&self) -> &SessionId {
        &self.id
    }

    fn provider_resume_id(&self) -> Option<&ProviderResumeId> {
        None
    }

    async fn send(&self, r: SendTurnRequest) -> Result<Arc<dyn TurnHandle>, HarnessError> {
        assert_eq!(r.content, "hello");
        Ok(self.turn.clone())
    }

    async fn close(&self) -> Result<SessionCloseOutcome, HarnessError> {
        self.closed.store(true, Ordering::SeqCst);
        Ok(SessionCloseOutcome {
            status: SessionCloseStatus::Closed,
            error: None,
        })
    }
}

#[async_trait]
impl TurnHandle for Turn {
    fn turn_id(&self) -> &TurnId {
        &self.id
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.interrupted.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn await_outcome(&self) -> Result<TurnOutcome, HarnessError> {
        while !self.interrupted.load(Ordering::SeqCst) {
            tokio::task::yield_now().await
        }
        Ok(TurnOutcome {
            status: CompletionStatus::Interrupted,
            result_text: None,
            structured_output: None,
            usage: None,
            metrics: Default::default(),
            error: None,
        })
    }
}

fn input() -> Input {
    Input {
        discussion: false,
        backend_session_id: "id".into(),
        working_dir: None,
        initial_prompt: None,
        provider_resume_id: Some("resume-request-1".into()),
        model_id: Some("opus".into()),
        reasoning_effort: Some("high".into()),
        speed_tier: None,
        permission_mode: None,
        personality: None,
        provider_id: None,
        provider: None,
        gate: None,
        review: None,
        ask: None,
    }
}

fn fake_handle() -> Arc<Fake> {
    Arc::new(Fake {
        id: "id".into(),
        turn: Arc::new(Turn {
            id: TurnId::new("turn"),
            interrupted: AtomicBool::default(),
        }),
        closed: AtomicBool::default(),
    })
}

#[tokio::test]
async fn lifecycle_is_exclusive_and_late_termination_cannot_remove_replacement() {
    let sessions = Sessions::default();
    let runtime = Runtime::inert_with_permission_bridge_for_tests(PermissionBridge::new());
    let reserve = || sessions.reserve(&input(), &runtime, &AcpLocalChatHarness::POLICY);

    let session = reserve().unwrap();
    assert!(reserve().is_err());
    assert!(sessions.get("id").is_err());

    let fake = fake_handle();
    session.publish(fake.clone()).await.unwrap();

    sessions
        .get("id")
        .unwrap()
        .send("hello".into(), Settings::default())
        .await
        .unwrap();

    let overlapping = session
        .clone()
        .send("hello".into(), Settings::default())
        .await;
    assert!(matches!(overlapping, Err(Error::SendFailed(_))));

    session.interrupt(Some("old")).await.unwrap();
    assert!(!fake.turn.interrupted.load(Ordering::SeqCst));

    session.interrupt(Some("turn")).await.unwrap();
    assert!(fake.turn.interrupted.load(Ordering::SeqCst));

    session.clone().close().await.unwrap();
    assert!(fake.closed.load(Ordering::SeqCst));

    let replacement = reserve().unwrap();
    replacement.publish(fake_handle()).await.unwrap();
    session.terminal();
    assert!(reserve().is_err());

    drop(Pending {
        session: replacement,
        armed: true,
    });

    let cancelled = reserve().unwrap();
    cancelled.terminal();
    assert!(cancelled.publish(fake).await.is_err());
    assert!(reserve().is_ok());
}

#[hegel::test(test_cases = 25)]
fn settings_respect_provider_defaults(tc: hegel::TestCase) {
    let input = crate::harness::generated_chat_input(&tc);
    let runtime = Runtime::inert_with_permission_bridge_for_tests(PermissionBridge::new());

    for policy in [
        &CodexLocalChatHarness::POLICY,
        &ClaudeLocalChatHarness::POLICY,
        &AcpLocalChatHarness::POLICY,
    ] {
        let session = Sessions::default()
            .reserve(&input, &runtime, policy)
            .unwrap();

        let settings = session
            .turn_settings(Settings {
                model_id: Some("default".into()),
                speed_tier: Some("fast".into()),
                permission_mode: input.permission_mode.clone(),
                reasoning_effort: input.reasoning_effort.clone(),
            })
            .unwrap();

        assert_eq!(settings.permission_mode, input.permission_mode);
        assert_eq!(settings.reasoning_effort, input.reasoning_effort);
        assert_eq!(settings.speed_tier, Some(SpeedTier::Fast));
        assert_eq!(settings.model.is_some(), policy.kind == Kind::Acp);
    }
}

/// Whatever the chat's settings ask, a review's agent is launched to read
/// only, or for an edit to change files and nothing else, and no turn chooses a permission mode afterwards.
#[hegel::test(test_cases = 25)]
fn a_reviews_agent_is_held_to_what_it_is_for(tc: hegel::TestCase) {
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("agent");
    std::fs::write(&executable, "").unwrap();
    let resolved = || vertebrae_harness::ExecutableState::Resolved(executable.clone());
    let factory = || HarnessFactoryConfig {
        claude: vertebrae_harness::ClaudeSettings {
            executable: resolved(),
            ..Default::default()
        },
        codex: vertebrae_harness::CodexSettings {
            executable: resolved(),
            ..Default::default()
        },
        ..Default::default()
    };
    let edit = tc.draw(hegel::generators::booleans());
    let input = Input {
        ask: Some(crate::review::ReviewAsk {
            edit,
            ..crate::review::ask_for_tests()
        }),
        working_dir: Some(dir.path().to_string_lossy().into_owned()),
        personality: None,
        ..crate::harness::generated_chat_input(&tc)
    };
    let runtime = Runtime::inert_with_permission_bridge_for_tests(PermissionBridge::new());
    let build = |provider| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(Launch::build(
                factory(),
                &input,
                provider,
                RequestConfig::default(),
            ))
            .unwrap()
    };

    for (provider, policy) in [
        (ProviderId::openai(), &CodexLocalChatHarness::POLICY),
        (ProviderId::anthropic(), &ClaudeLocalChatHarness::POLICY),
    ] {
        let launch = build(provider);
        assert_eq!(launch.request.config.read_only, !edit);
        assert_eq!(launch.request.config.files_only, edit);
        let told = launch.request.config.developer_instructions.unwrap();
        assert!(told.contains("you can only read here"), "{told}");

        let session = Sessions::default()
            .reserve(&input, &runtime, policy)
            .unwrap();
        let settings = Settings {
            permission_mode: input.permission_mode.clone(),
            ..Settings::default()
        };
        assert_eq!(
            session.turn_settings(settings).unwrap().permission_mode,
            None
        );
    }
}

#[tokio::test]
async fn an_agent_that_cannot_be_held_to_reading_is_not_asked() {
    let provider = AcpLocalChatHarness::new(None);
    let input = Input {
        ask: Some(crate::review::ask_for_tests()),
        ..input()
    };

    let refused = start(&provider, input, Runtime::inert_for_tests()).await;

    let Err(Error::StartFailed(reason)) = refused else {
        panic!("{refused:?}");
    };
    assert!(reason.contains("cannot be kept from changing code"));
}

#[test]
fn cancelled_start_releases_published_session_outside_runtime() {
    let sessions = Sessions::default();
    let runtime = Runtime::inert_for_tests();
    let reserve = || sessions.reserve(&input(), &runtime, &AcpLocalChatHarness::POLICY);
    let session = reserve().unwrap();

    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(session.publish(fake_handle()))
        .unwrap();

    drop(Pending {
        session,
        armed: true,
    });

    assert!(reserve().is_ok());
}

#[tokio::test]
async fn failed_start_emits_error_and_releases_id() {
    let (runtime, events) = Runtime::capturing_for_tests();
    let provider = AcpLocalChatHarness::new(None);

    let result = start(&provider, input(), runtime.clone()).await;

    assert!(matches!(result, Err(Error::StartFailed(_))));
    assert!(
        matches!(lock(&events).as_slice(), [crate::LocalChatEvent::Error(e)] if e.backend_session_id == "id")
    );
    assert!(provider
        .sessions()
        .reserve(&input(), &runtime, &AcpLocalChatHarness::POLICY)
        .is_ok());
}

#[tokio::test]
async fn process_loss_reports_error_and_releases_session() {
    use vertebrae_core::session::{
        EventId, EventSink, HarnessEventPayloadV1, HarnessEventV1, StreamId, UpdateSemantics,
    };

    let sessions = Sessions::default();
    let (runtime, events) = Runtime::capturing_for_tests();
    let session = sessions
        .reserve(&input(), &runtime, &AcpLocalChatHarness::POLICY)
        .unwrap();
    session.publish(fake_handle()).await.unwrap();

    session
        .events
        .emit(HarnessEventV1 {
            event_id: EventId::new("lost"),
            stream_id: StreamId::new("local-chat:id"),
            sequence: 1,
            correlation: Default::default(),
            timestamp: chrono::Utc::now(),
            semantics: UpdateSemantics::Snapshot,
            provider_sequence: None,
            payload: HarnessEventPayloadV1::SessionClosed(SessionCloseOutcome {
                status: SessionCloseStatus::ProcessLost,
                error: Some("lost".into()),
            }),
        })
        .await
        .unwrap();

    assert!(session.closed());
    assert!(lock(&sessions.0).is_empty());
    assert!(
        matches!(lock(&events).as_slice(), [crate::LocalChatEvent::Error(e)] if e.error == "lost")
    );
}

fn approval() -> vertebrae_core::session::ControlRequestEnvelope {
    use vertebrae_core::session::{
        ApprovalCategory, ApprovalRequest, ControlRequest, ControlRequestEnvelope, ControlRequestId,
    };

    ControlRequestEnvelope {
        request_id: ControlRequestId::new("approval"),
        session_id: Some(SessionId::new("id")),
        turn_id: None,
        thread_id: None,
        is_root: Some(true),
        request: ControlRequest::Approval(ApprovalRequest {
            category: ApprovalCategory::CommandExecution,
            title: "Run command".into(),
            details: None,
            modification_supported: false,
        }),
        presentation: None,
        timeout_ms: None,
        automatic_resolution: None,
    }
}

#[tokio::test]
async fn closed_session_rejects_controls_even_if_still_referenced() {
    use vertebrae_core::session::ControlSink;

    let runtime = Runtime::inert_for_tests();
    let session = InteractiveSession::for_tests(&runtime, "id");
    let sink = LocalChatControlSink(Arc::downgrade(&session), runtime);
    session.terminal();

    assert!(
        matches!(sink.request(approval()).await, Err(HarnessError::Control(msg)) if msg == "Session closed")
    );
}

#[tokio::test]
async fn unsupported_compaction_preserves_session() {
    let runtime = Runtime::inert_for_tests();
    let session = Sessions::default()
        .reserve(&input(), &runtime, &AcpLocalChatHarness::POLICY)
        .unwrap();
    session.publish(fake_handle()).await.unwrap();

    assert!(matches!(
        session.clone().compact().await,
        Err(Error::SendFailed(_))
    ));
    assert!(session.handle().is_ok());
}

#[tokio::test]
async fn compaction_waits_for_controls_and_closes_on_adapter_failure() {
    let runtime = Runtime::inert_for_tests();
    let sessions = Sessions::default();
    let session = sessions
        .reserve(&input(), &runtime, &CodexLocalChatHarness::POLICY)
        .unwrap();
    let fake = fake_handle();
    session.publish(fake.clone()).await.unwrap();

    let _response = session
        .bridge
        .queue_harness_control_for_tests("id", approval());
    assert!(matches!(
        session.clone().compact().await,
        Err(Error::SendFailed(_))
    ));
    assert!(session.handle().is_ok());

    session.deny();
    assert!(matches!(
        session.compact().await,
        Err(Error::CompactionFailed(_))
    ));
    assert!(fake.closed.load(Ordering::SeqCst));
    assert!(lock(&sessions.0).is_empty());
}

#[tokio::test]
async fn send_returns_send_failed_when_session_terminates_in_flight() {
    struct HangingSendHandle {
        id: SessionId,
        dispatched: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl SessionHandle for HangingSendHandle {
        fn session_id(&self) -> &SessionId {
            &self.id
        }

        fn provider_resume_id(&self) -> Option<&ProviderResumeId> {
            None
        }

        async fn send(&self, _r: SendTurnRequest) -> Result<Arc<dyn TurnHandle>, HarnessError> {
            self.dispatched.notify_one();
            std::future::pending().await
        }

        async fn close(&self) -> Result<SessionCloseOutcome, HarnessError> {
            Ok(SessionCloseOutcome {
                status: SessionCloseStatus::Closed,
                error: None,
            })
        }
    }

    let runtime = Runtime::inert_for_tests();
    let sessions = Sessions::default();
    let session = sessions
        .reserve(&input(), &runtime, &ClaudeLocalChatHarness::POLICY)
        .unwrap();
    let dispatched = Arc::new(tokio::sync::Notify::new());
    let handle = Arc::new(HangingSendHandle {
        id: "id".into(),
        dispatched: Arc::clone(&dispatched),
    });
    session.publish(handle).await.unwrap();

    let send_session = Arc::clone(&session);
    let send_task = tokio::spawn(async move {
        send_session
            .send("edit file once".into(), Settings::default())
            .await
    });

    dispatched.notified().await;
    session.terminal();

    let result = send_task.await.unwrap();
    assert!(
        matches!(result, Err(Error::SendFailed(_))),
        "expected SendFailed after in-flight termination, got {result:?}"
    );
}

mod turns;
