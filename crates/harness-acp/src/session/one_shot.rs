use super::{PromptMode, Reply, SessionClient, wait_for_signal};
use crate::{AcpRuntime, Launch, Opening, protocol::operation, structured_output::OutputTool};
use async_trait::async_trait;
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::sync::Arc;
use tokio::sync::watch;
use vertebrae_core::session::{
    CompletionStatus, ControlSink, EventCorrelation, EventSink, HarnessError, HarnessEventDraftV1,
    HarnessEventPayloadV1, RunHandle, RunId, RunOutcome, RunRequest, ThreadId, TurnInput,
    TurnInputProvenance, UpdateSemantics,
};
use vertebrae_harness_runtime::{EventSequencer, SequencedEventSink};

struct Run {
    id: RunId,
    cancel: watch::Sender<bool>,
    result: Shared<BoxFuture<'static, Result<RunOutcome, String>>>,
}

#[async_trait]
impl RunHandle for Run {
    fn run_id(&self) -> &RunId {
        &self.id
    }

    async fn cancel(&self) -> Result<(), HarnessError> {
        self.cancel.send_replace(true);
        Ok(())
    }

    async fn await_outcome(&self) -> Result<RunOutcome, HarnessError> {
        self.result.clone().await.map_err(operation)
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.cancel.send_replace(true);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(crate) fn run_once(
    runtime: &AcpRuntime,
    request: RunRequest,
    events: Arc<dyn EventSink>,
    controls: Arc<dyn ControlSink>,
) -> Result<Arc<dyn RunHandle>, HarnessError> {
    let RunRequest {
        run_id,
        stream_id,
        prompt,
        config,
    } = request;
    let Launch {
        runtime,
        directory,
        settings,
        instructions,
        output,
    } = runtime.launch(config)?;

    if instructions.is_some() {
        return Err(HarnessError::Unsupported(
            "ACP one-shot runs do not support developer instructions".into(),
        ));
    }
    if prompt.trim().is_empty() {
        return Err(HarnessError::InvalidRequest("ACP prompt is empty".into()));
    }
    let (cancel, mut cancelled) = watch::channel(false);
    let thread_id = ThreadId::new(run_id.as_str());
    let correlation = EventCorrelation {
        run_id: Some(run_id.clone()),
        thread_id: Some(thread_id.clone()),
        ..Default::default()
    };
    let sequenced = Arc::new(SequencedEventSink::new(
        Arc::new(EventSequencer::default()),
        events,
    ));
    let task = tokio::spawn(async move {
        let execution = async {
            if *cancelled.borrow() {
                return Ok(Reply::cancelled());
            }
            let output = match output {
                Some(schema) => Some(OutputTool::bind(schema).await?),
                None => None,
            };
            let opened = runtime
                .open(Opening {
                    directory,
                    cancel: Some(&mut cancelled),
                    output,
                    ..Default::default()
                })
                .await;
            let (process, session) = match opened {
                Ok(opened) => opened,
                Err(_) if *cancelled.borrow() => return Ok(Reply::cancelled()),
                Err(error) => {
                    return Err(operation(format!(
                        "Could not start ACP workflow agent: {error}"
                    )));
                }
            };
            let mut client = SessionClient {
                process,
                agent_session: session.id,
                config: session.config,
                next_id: 2,
                stream: stream_id.clone(),
                events: sequenced.clone(),
                output: session.output,
            };
            let result = async {
                for event in session.initial_events {
                    client
                        .emit(event, UpdateSemantics::Snapshot, &correlation)
                        .await?;
                }
                tokio::select! {
                    biased;
                    _ = wait_for_signal(&mut cancelled) => return Ok(Reply::cancelled()),
                    result = client.apply_settings(&settings) => result?,
                };
                client
                    .emit(
                        HarnessEventPayloadV1::TurnInput(TurnInput {
                            thread_id,
                            run_id: correlation.run_id.clone(),
                            content: prompt.clone(),
                            provenance: TurnInputProvenance::Human,
                        }),
                        UpdateSemantics::Snapshot,
                        &correlation,
                    )
                    .await?;
                if *cancelled.borrow() {
                    return Ok(Reply::cancelled());
                }
                client
                    .prompt(
                        &prompt,
                        &mut cancelled,
                        &correlation,
                        PromptMode::OneShot(&controls),
                    )
                    .await
            }
            .await;
            let interrupted = *cancelled.borrow();
            let completed =
                matches!(&result, Ok(reply) if reply.status == CompletionStatus::Completed);
            if !interrupted && session.capabilities.close && completed {
                client.close().await;
            }
            client.release().await;
            if interrupted {
                Ok(Reply::cancelled())
            } else {
                result
            }
        }
        .await;
        let (status, result_text, structured_output, error) = match execution {
            Ok(Reply {
                status: CompletionStatus::Cancelled,
                ..
            }) => (CompletionStatus::Cancelled, None, None, None),
            Ok(Reply {
                failure: Some(error),
                ..
            })
            | Err(error) => (
                CompletionStatus::Failed,
                None,
                None,
                Some(error.to_string()),
            ),
            Ok(reply) => (
                reply.status,
                Some(reply.text),
                reply.structured_output,
                None,
            ),
        };
        let outcome = RunOutcome {
            status,
            result_text,
            structured_output,
            usage: None,
            metrics: Default::default(),
            error,
        };
        let mut terminal = HarnessEventDraftV1::new(
            stream_id,
            UpdateSemantics::Snapshot,
            HarnessEventPayloadV1::RunFinished(outcome.clone()),
        );
        terminal.correlation = correlation;
        let delivered = sequenced.emit(terminal).await.map(|_| outcome);
        delivered.map_err(|error| error.to_string())
    });
    Ok(Arc::new(Run {
        id: run_id,
        cancel,
        result: async move { task.await.map_err(|error| error.to_string())? }
            .boxed()
            .shared(),
    }))
}
