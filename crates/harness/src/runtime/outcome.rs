use tokio::sync::watch;
use vertebrae_core::session::{
    CompletionStatus, HarnessError, RunHandle, RunId, RunOutcome, TurnOutcome, TurnUsage,
};

pub(crate) enum RunCancel {
    Signal(watch::Sender<bool>),
    SignalOnDrop(watch::Sender<bool>),
    Command(tokio::sync::mpsc::UnboundedSender<()>, &'static str),
}

pub(crate) struct ChannelRunHandle {
    pub run_id: RunId,
    pub cancel: RunCancel,
    pub outcome: watch::Receiver<OutcomeState<RunOutcome>>,
    pub dropped: &'static str,
}

impl Drop for ChannelRunHandle {
    fn drop(&mut self) {
        if let RunCancel::SignalOnDrop(signal) = &self.cancel {
            signal.send_replace(true);
        }
    }
}

#[async_trait::async_trait]
impl RunHandle for ChannelRunHandle {
    fn run_id(&self) -> &RunId {
        &self.run_id
    }

    async fn cancel(&self) -> Result<(), HarnessError> {
        match &self.cancel {
            RunCancel::Signal(signal) | RunCancel::SignalOnDrop(signal) => {
                signal.send_replace(true);
                Ok(())
            }
            RunCancel::Command(sender, message) => sender
                .send(())
                .map_err(|_| HarnessError::Operation((*message).into())),
        }
    }

    async fn await_outcome(&self) -> Result<RunOutcome, HarnessError> {
        await_state(self.outcome.clone(), self.dropped).await
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) enum OutcomeState<T> {
    #[default]
    Pending,
    Ready(T),
    Failed(HarnessError),
}

impl<T> From<Result<T, HarnessError>> for OutcomeState<T> {
    fn from(result: Result<T, HarnessError>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error),
        }
    }
}

pub(crate) async fn await_state<T: Clone>(
    mut receiver: watch::Receiver<OutcomeState<T>>,
    message: &str,
) -> Result<T, HarnessError> {
    loop {
        match receiver.borrow_and_update().clone() {
            OutcomeState::Ready(value) => return Ok(value),
            OutcomeState::Failed(error) => return Err(error),
            OutcomeState::Pending => {}
        }
        receiver
            .changed()
            .await
            .map_err(|_| HarnessError::Operation(message.into()))?;
    }
}

pub(crate) fn failed_outcome(error: String) -> TurnOutcome {
    TurnOutcome {
        status: CompletionStatus::Failed,
        result_text: None,
        structured_output: None,
        usage: None,
        metrics: Default::default(),
        error: Some(error),
    }
}

pub(crate) fn cancelled_outcome(
    status: CompletionStatus,
    usage: Option<TurnUsage>,
    message: Option<String>,
) -> TurnOutcome {
    TurnOutcome {
        status,
        result_text: None,
        structured_output: None,
        usage,
        metrics: Default::default(),
        error: message,
    }
}
