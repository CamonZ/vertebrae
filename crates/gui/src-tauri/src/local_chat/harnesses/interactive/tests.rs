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
    }
}
#[tokio::test]
async fn lifecycle_is_exclusive_and_late_termination_cannot_remove_replacement() {
    let sessions = Sessions::default();
    let runtime = Runtime::inert_with_permission_bridge_for_tests(PermissionBridge::new());
    let reserve = || sessions.reserve(&input(), &runtime, Kind::Acp);
    let session = reserve().unwrap();
    assert!(reserve().is_err());
    assert!(sessions.get("id").is_err());
    let fake = Arc::new(Fake {
        id: "id".into(),
        turn: Arc::new(Turn {
            id: TurnId::new("turn"),
            interrupted: AtomicBool::default(),
        }),
        closed: AtomicBool::default(),
    });
    session.publish(fake.clone()).await.unwrap();
    sessions
        .get("id")
        .unwrap()
        .send("hello".into(), Settings::default())
        .await
        .unwrap();
    session.interrupt(Some("old")).await.unwrap();
    assert!(!fake.turn.interrupted.load(Ordering::SeqCst));
    session.interrupt(Some("turn")).await.unwrap();
    assert!(fake.turn.interrupted.load(Ordering::SeqCst));
    session.clone().close().await.unwrap();
    assert!(fake.closed.load(Ordering::SeqCst));
    let replacement = reserve().unwrap();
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
    let input = crate::local_chat::harness::generated_chat_input(&tc);
    let runtime = Runtime::inert_with_permission_bridge_for_tests(PermissionBridge::new());
    for kind in [Kind::Codex, Kind::Claude, Kind::Acp] {
        let session = Sessions::default().reserve(&input, &runtime, kind).unwrap();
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
        assert_eq!(settings.model.is_some(), kind == Kind::Acp);
    }
}
