//! One read-only run outside any chat, for answers the app reads as data
//! (a PR's review story). Each harness builds its provider as it does for a
//! chat; this owns the run itself: read-only, no approvals, its events told
//! to the caller only as progress, bounded in time, stopped on request, and
//! only a completed run with a structured answer counts.

use super::Error;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use vertebrae_core::session::{
    CompletionStatus, ControlRequestEnvelope, ControlResolution, ControlSink, EventSink,
    HarnessError, HarnessEventPayloadV1, HarnessEventV1, RequestConfig, RunId, RunRequest,
    StreamId, ToolStatus,
};
use vertebrae_core::AgentConfig;
use vertebrae_harness::{HarnessFactoryConfig, HarnessRuntimeFactory, HarnessRuntimeOptions};

use crate::local_chat::{RunActivity, RunProgress, RunProgressSink, StructuredRunInput};

/// Folds the run's events into progress: tools called and what the model is
/// doing now, told only when either changes (text streams in many pieces).
struct ProgressEvents {
    sink: RunProgressSink,
    last: Mutex<RunProgress>,
}

impl ProgressEvents {
    fn new(sink: RunProgressSink) -> Self {
        let last = RunProgress {
            tools: 0,
            activity: RunActivity::Starting,
        };
        sink.report(last.clone());
        Self {
            sink,
            last: Mutex::new(last),
        }
    }

    fn observe(&self, payload: &HarnessEventPayloadV1) {
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());

        if let Some(next) = progressed(&last, payload) {
            *last = next.clone();
            drop(last);
            self.sink.report(next);
        }
    }
}

/// The progress after `payload`, when it changes any.
fn progressed(last: &RunProgress, payload: &HarnessEventPayloadV1) -> Option<RunProgress> {
    let mut next = last.clone();
    next.activity = if let HarnessEventPayloadV1::ToolCall(call) = payload {
        if call.status != ToolStatus::Started {
            return None;
        }

        next.tools += 1;
        RunActivity::Tool {
            summary: call.summary.clone().unwrap_or_else(|| call.name.clone()),
        }
    } else if matches!(payload, HarnessEventPayloadV1::Reasoning(_)) {
        RunActivity::Thinking
    } else if matches!(payload, HarnessEventPayloadV1::Text(_)) {
        RunActivity::Writing
    } else {
        return None;
    };

    (next != *last).then_some(next)
}

#[async_trait]
impl EventSink for ProgressEvents {
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        self.observe(&event.payload);
        Ok(())
    }
}

/// A read-only run has nothing to approve.
struct NoApprovals;

#[async_trait]
impl ControlSink for NoApprovals {
    async fn request(
        &self,
        _request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        Err(HarnessError::Operation(
            "A read-only run cannot ask for approval".into(),
        ))
    }
}

/// The request a structured run makes: read-only in its working directory,
/// with the caller's instructions and answer shape.
pub(crate) fn request_config(input: &StructuredRunInput, model: Option<String>) -> RequestConfig {
    RequestConfig {
        read_only: true,
        working_directory: Some(input.working_dir.clone()),
        model,
        reasoning_effort: input.reasoning_effort.clone(),
        output_schema: Some(input.output_schema.clone()),
        developer_instructions: Some(input.instructions.clone()),
        ..RequestConfig::default()
    }
}

/// The harness a run builds: as given, with Claude's root thread named for
/// its session as the daemon names it. Without a name Claude's events wait
/// undecoded, and a run past the buffer's bound fails.
fn run_factory(mut config: HarnessFactoryConfig) -> HarnessFactoryConfig {
    config
        .claude
        .root_locator_resolver
        .get_or_insert_with(|| Arc::new(vertebrae_harness::daemon_opaque_claude_locator));
    config
}

/// Build the provider through the harness and run `input` once.
pub(crate) async fn run_structured(
    mut factory_config: HarnessFactoryConfig,
    mut agent_config: AgentConfig,
    input: StructuredRunInput,
) -> Result<Value, Error> {
    if let Some(provider) = &input.provider {
        provider.apply(&mut factory_config, &mut agent_config);
    }

    let request_config = request_config(&input, agent_config.model.clone());
    let stop = input.stop.clone();
    let created = HarnessRuntimeFactory::new(run_factory(factory_config)).create_async(
        HarnessRuntimeOptions {
            agent_config,
            request_config,
        },
    );
    let instance = tokio::select! {
        created = created => created
            .map_err(|error| Error::StartFailed(error.to_string()))?,
        () = stop.stopped() => return Err(Error::RunStopped {}),
    };

    let id = uuid::Uuid::new_v4().to_string();
    let run = instance
        .runtime
        .run_once(
            RunRequest {
                run_id: RunId::new(id.clone()),
                stream_id: StreamId::new(format!("structured-run:{id}")),
                prompt: input.prompt,
                config: instance.request_config,
            },
            Arc::new(ProgressEvents::new(input.progress.clone())),
            Arc::new(NoApprovals),
        )
        .await
        .map_err(|error| Error::StartFailed(error.to_string()))?;

    let cancel = || tokio::time::timeout(std::time::Duration::from_secs(5), run.cancel());
    let outcome = tokio::select! {
        outcome = tokio::time::timeout(input.timeout, run.await_outcome()) => outcome,
        () = stop.stopped() => {
            let _ = cancel().await;
            return Err(Error::RunStopped {});
        }
    };

    let outcome = match outcome {
        Ok(outcome) => outcome.map_err(|error| Error::RunFailed(error.to_string()))?,
        Err(_) => {
            let _ = cancel().await;
            return Err(Error::RunFailed(format!(
                "no answer within {} seconds",
                input.timeout.as_secs()
            )));
        }
    };

    answer(outcome.status, outcome.structured_output, outcome.error)
}

/// Only a completed run's structured answer counts.
fn answer(
    status: CompletionStatus,
    structured: Option<Value>,
    error: Option<String>,
) -> Result<Value, Error> {
    match (status, structured) {
        (CompletionStatus::Completed, Some(value)) => Ok(value),
        (CompletionStatus::Completed, None) => Err(Error::RunFailed(
            "the model finished without a structured answer".into(),
        )),
        (status, _) => Err(Error::RunFailed(error.unwrap_or_else(|| {
            format!("the run ended {}", format!("{status:?}").to_lowercase())
        }))),
    }
}
