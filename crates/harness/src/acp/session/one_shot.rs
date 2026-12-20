use super::{PromptMode, Reply, SessionClient, wait_for_signal};
use crate::acp::{AcpRuntime, Launch, Opening, protocol::operation, structured_output::OutputTool};

use crate::runtime::{
    ChannelRunHandle, EventSequencer, OutcomeState, RunCancel, SequencedEventSink,
};
use std::sync::Arc;
use tokio::sync::watch;
use vertebrae_core::session::{
    CompletionStatus, ControlSink, EventCorrelation, EventSink, HarnessError,
    HarnessEventPayloadV1, RunHandle, RunOutcome, RunRequest, ThreadId, TurnInput,
    TurnInputProvenance, UpdateSemantics,
};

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
    let launch = runtime.launch(config)?;

    if launch.instructions.is_some() {
        return Err(HarnessError::Unsupported(
            "ACP one-shot runs do not support developer instructions".into(),
        ));
    }
    if prompt.trim().is_empty() {
        return Err(HarnessError::InvalidRequest("ACP prompt is empty".into()));
    }

    let (cancel, cancelled) = watch::channel(false);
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
    let (sender, result) = watch::channel(OutcomeState::Pending);

    tokio::spawn(async move {
        let execution = execute_one_shot(OneShotRun {
            launch,
            stream_id: stream_id.clone(),
            thread_id,
            prompt,
            correlation: correlation.clone(),
            sequenced: sequenced.clone(),
            controls,
            cancelled,
        })
        .await;
        let outcome = outcome_from_execution(execution);
        let delivered = sequenced
            .emit_snapshot(
                stream_id,
                correlation,
                HarnessEventPayloadV1::RunFinished(outcome.clone()),
            )
            .await
            .map(|_| outcome);
        sender.send_replace(delivered.into());
    });

    Ok(Arc::new(ChannelRunHandle {
        run_id,
        cancel: RunCancel::SignalOnDrop(cancel),
        outcome: result,
        dropped: "ACP run ended without an outcome",
    }))
}

struct OneShotRun {
    launch: Launch,
    stream_id: vertebrae_core::session::StreamId,
    thread_id: ThreadId,
    prompt: String,
    correlation: EventCorrelation,
    sequenced: Arc<SequencedEventSink>,
    controls: Arc<dyn ControlSink>,
    cancelled: watch::Receiver<bool>,
}

async fn execute_one_shot(mut run: OneShotRun) -> Result<Reply, HarnessError> {
    if *run.cancelled.borrow() {
        return Ok(Reply::cancelled());
    }

    let output = match run.launch.output {
        Some(schema) => Some(OutputTool::bind(schema).await?),
        None => None,
    };
    let opening = Opening {
        directory: run.launch.directory,
        cancel: Some(&mut run.cancelled),
        output,
        ..Default::default()
    };
    let (process, session) = match run.launch.runtime.open(opening).await {
        Ok(opened) => opened,
        Err(_) if *run.cancelled.borrow() => return Ok(Reply::cancelled()),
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
        stream: run.stream_id,
        events: run.sequenced,
        output: session.output,
    };
    let prompt = OneShotPrompt {
        thread_id: run.thread_id,
        prompt: &run.prompt,
        correlation: &run.correlation,
        controls: &run.controls,
    };
    let result = run_one_shot_prompt(
        &mut client,
        session.initial_events,
        &run.launch.settings,
        &mut run.cancelled,
        prompt,
    )
    .await;

    let interrupted = *run.cancelled.borrow();
    if !interrupted
        && session.capabilities.close
        && matches!(&result, Ok(reply) if reply.status == CompletionStatus::Completed)
    {
        client.close().await;
    }
    client.release().await;
    if interrupted {
        Ok(Reply::cancelled())
    } else {
        result
    }
}

struct OneShotPrompt<'a> {
    thread_id: ThreadId,
    prompt: &'a str,
    correlation: &'a EventCorrelation,
    controls: &'a Arc<dyn ControlSink>,
}

async fn run_one_shot_prompt(
    client: &mut SessionClient,
    initial_events: Vec<HarnessEventPayloadV1>,
    settings: &vertebrae_core::session::TurnSettings,
    cancelled: &mut watch::Receiver<bool>,
    prompt: OneShotPrompt<'_>,
) -> Result<Reply, HarnessError> {
    for event in initial_events {
        client
            .emit(event, UpdateSemantics::Snapshot, prompt.correlation)
            .await?;
    }
    tokio::select! {
        biased;
        _ = wait_for_signal(cancelled) => return Ok(Reply::cancelled()),
        result = client.apply_settings(settings) => result?,
    };
    client
        .emit(
            HarnessEventPayloadV1::TurnInput(TurnInput {
                thread_id: prompt.thread_id,
                run_id: prompt.correlation.run_id.clone(),
                content: prompt.prompt.to_owned(),
                provenance: TurnInputProvenance::Human,
            }),
            UpdateSemantics::Snapshot,
            prompt.correlation,
        )
        .await?;
    if *cancelled.borrow() {
        return Ok(Reply::cancelled());
    }
    client
        .prompt(
            prompt.prompt,
            cancelled,
            prompt.correlation,
            PromptMode::OneShot(prompt.controls),
        )
        .await
}

fn outcome_from_execution(execution: Result<Reply, HarnessError>) -> RunOutcome {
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
    RunOutcome {
        status,
        result_text,
        structured_output,
        usage: None,
        metrics: Default::default(),
        error,
    }
}
