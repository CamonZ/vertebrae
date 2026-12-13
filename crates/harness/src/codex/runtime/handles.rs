use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::watch;
use vertebrae_core::session::{
    CompletionStatus, HarnessError, ProviderResumeId, SendTurnRequest, SessionCloseOutcome,
    SessionCloseStatus, SessionHandle, SessionId, TurnHandle, TurnId, TurnInputProvenance,
    TurnOutcome,
};

use super::outcome::cancelled_outcome;
use super::session::SessionState;
use crate::runtime::{OutcomeState, await_state};

pub(crate) struct CodexSessionHandle {
    pub(super) state: Arc<SessionState>,
    pub(super) session_id: SessionId,
    pub(super) provider_resume_id: ProviderResumeId,
}

pub(crate) struct CodexTurnHandle {
    pub(super) turn_id: TurnId,
    state: Arc<SessionState>,
    pub(super) cancel: watch::Sender<bool>,
    pub(super) outcome: watch::Receiver<OutcomeState<TurnOutcome>>,
}

#[async_trait]
impl SessionHandle for CodexSessionHandle {
    fn session_id(&self) -> &SessionId {
        &self.session_id
    }
    fn provider_resume_id(&self) -> Option<&ProviderResumeId> {
        Some(&self.provider_resume_id)
    }
    async fn send(&self, request: SendTurnRequest) -> Result<Arc<dyn TurnHandle>, HarnessError> {
        if *self.state.closed_rx.borrow() {
            return Err(HarnessError::Operation(
                "cannot send a turn on a closed Codex session".into(),
            ));
        }
        let (tx, rx) = watch::channel(OutcomeState::Pending);
        let (cancel, cancel_rx) = watch::channel(false);
        let state = Arc::clone(&self.state);
        let turn_id = request.turn_id.clone();
        let task_state = Arc::clone(&state);
        tokio::spawn(async move {
            let _gate = task_state.root_turn_gate.lock().await;
            let result = if *task_state.closed_rx.borrow() {
                Ok(cancelled_outcome(CompletionStatus::Interrupted, None))
            } else {
                task_state
                    .execute_turn(request, None, TurnInputProvenance::Human, cancel_rx)
                    .await
            };
            let _ = tx.send(result.into());
        });
        Ok(Arc::new(CodexTurnHandle {
            turn_id,
            state,
            cancel,
            outcome: rx,
        }))
    }
    async fn steer(
        &self,
        expected_turn_id: &TurnId,
        content: String,
    ) -> Result<TurnId, HarnessError> {
        self.state.steer_turn(expected_turn_id, content).await
    }
    async fn compact(&self) -> Result<(), HarnessError> {
        let _gate = self
            .state
            .root_turn_gate
            .try_lock()
            .map_err(|_| HarnessError::InvalidRequest("Codex session is busy".into()))?;
        self.state.compact().await
    }
    async fn close(&self) -> Result<SessionCloseOutcome, HarnessError> {
        self.state.close(SessionCloseStatus::Closed, None).await
    }
}

#[async_trait]
impl TurnHandle for CodexTurnHandle {
    fn turn_id(&self) -> &TurnId {
        &self.turn_id
    }
    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.state
            .connection()
            .root_turn_identity
            .disable_steering(&self.turn_id);
        let _ = self.cancel.send(true);
        Ok(())
    }
    async fn await_outcome(&self) -> Result<TurnOutcome, HarnessError> {
        await_state(self.outcome.clone(), "Codex turn ended without an outcome").await
    }
}
