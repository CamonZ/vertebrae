//! One read-only run outside any chat, for answers the app reads as data
//! (a PR's review story). Each harness builds its provider as it does for a
//! chat; this owns the run itself: read-only, no approvals, its events told
//! to the caller only as progress, bounded in time, stopped on request, and
//! only a completed run with a structured answer counts.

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

use crate::local_chat::{
    LocalChatSessionError, RunActivity, RunProgress, RunProgressSink, StructuredRunInput,
};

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
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn progressed(last: &RunProgress, payload: &HarnessEventPayloadV1) -> Option<RunProgress> {
    let next = match payload {
        HarnessEventPayloadV1::ToolCall(call) if call.status == ToolStatus::Started => {
            RunProgress {
                tools: last.tools + 1,
                activity: RunActivity::Tool {
                    summary: call.summary.clone().unwrap_or_else(|| call.name.clone()),
                },
            }
        }
        HarnessEventPayloadV1::Reasoning(_) => RunProgress {
            activity: RunActivity::Thinking,
            ..last.clone()
        },
        HarnessEventPayloadV1::Text(_) => RunProgress {
            activity: RunActivity::Writing,
            ..last.clone()
        },
        _ => return None,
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
    factory_config: HarnessFactoryConfig,
    agent_config: AgentConfig,
    input: StructuredRunInput,
) -> Result<Value, LocalChatSessionError> {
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
            .map_err(|error| LocalChatSessionError::StartFailed(error.to_string()))?,
        () = stop.stopped() => return Err(LocalChatSessionError::RunStopped {}),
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
        .map_err(|error| LocalChatSessionError::StartFailed(error.to_string()))?;
    let cancel = || tokio::time::timeout(std::time::Duration::from_secs(5), run.cancel());
    let outcome = tokio::select! {
        outcome = tokio::time::timeout(input.timeout, run.await_outcome()) => outcome,
        () = stop.stopped() => {
            let _ = cancel().await;
            return Err(LocalChatSessionError::RunStopped {});
        }
    };
    let outcome = match outcome {
        Ok(outcome) => {
            outcome.map_err(|error| LocalChatSessionError::RunFailed(error.to_string()))?
        }
        Err(_) => {
            let _ = cancel().await;
            return Err(LocalChatSessionError::RunFailed(format!(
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
) -> Result<Value, LocalChatSessionError> {
    match (status, structured) {
        (CompletionStatus::Completed, Some(value)) => Ok(value),
        (CompletionStatus::Completed, None) => Err(LocalChatSessionError::RunFailed(
            "the model finished without a structured answer".into(),
        )),
        (status, _) => Err(LocalChatSessionError::RunFailed(error.unwrap_or_else(
            || format!("the run ended {}", format!("{status:?}").to_lowercase()),
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_chat::RunStop;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn a_runs_claude_root_thread_is_named_for_its_session_unless_given() {
        let session = vertebrae_core::session::SessionId::new("s-1");
        let resolver = run_factory(HarnessFactoryConfig::default())
            .claude
            .root_locator_resolver
            .expect("a run names Claude's root thread");
        assert!(resolver.resolve(&session).unwrap().is_some());

        // One given is kept, not replaced.
        let given = resolver;
        let kept = run_factory(HarnessFactoryConfig {
            claude: vertebrae_harness::ClaudeSettings {
                root_locator_resolver: Some(given.clone()),
                ..Default::default()
            },
            ..HarnessFactoryConfig::default()
        })
        .claude
        .root_locator_resolver
        .unwrap();
        assert!(Arc::ptr_eq(&kept, &given));
    }

    fn input() -> StructuredRunInput {
        StructuredRunInput {
            working_dir: "/tmp/checkout".into(),
            provider: None,
            model_id: Some("model-a".into()),
            reasoning_effort: Some("high".into()),
            instructions: "Read the diff.".into(),
            prompt: "Explain it.".into(),
            output_schema: json!({ "type": "object" }),
            timeout: Duration::from_secs(60),
            progress: RunProgressSink::default(),
            stop: RunStop::default(),
        }
    }

    #[test]
    fn the_request_is_read_only_in_the_checkout_with_the_callers_shape() {
        let config = request_config(&input(), Some("model-a".into()));

        assert!(config.read_only);
        assert_eq!(config.working_directory, Some("/tmp/checkout".into()));
        assert_eq!(config.model.as_deref(), Some("model-a"));
        assert_eq!(config.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(config.output_schema, Some(json!({ "type": "object" })));
        assert_eq!(
            config.developer_instructions.as_deref(),
            Some("Read the diff.")
        );
    }

    #[test]
    fn only_a_completed_run_with_an_answer_counts() {
        let value = json!({ "chapters": [] });
        assert_eq!(
            answer(CompletionStatus::Completed, Some(value.clone()), None),
            Ok(value.clone())
        );
        assert!(matches!(
            answer(CompletionStatus::Completed, None, None),
            Err(LocalChatSessionError::RunFailed(_))
        ));
        for status in [
            CompletionStatus::Failed,
            CompletionStatus::Interrupted,
            CompletionStatus::Cancelled,
        ] {
            assert!(matches!(
                answer(status, Some(value.clone()), None),
                Err(LocalChatSessionError::RunFailed(_))
            ));
        }
        assert_eq!(
            answer(CompletionStatus::Failed, None, Some("quota".into())),
            Err(LocalChatSessionError::RunFailed("quota".into()))
        );
    }

    /*
     * The progress a run's events fold into, against a model: generated
     * streams of tool calls (in every status), reasoning, text and other
     * events must report
     * - a start before any event;
     * - tools = the tool calls started so far, never the same call's later
     *   statuses;
     * - the activity of the last tool start, reasoning or text, the
     *   summary when a tool has one, else its name;
     * - nothing twice in a row (text streams in many deltas).
     */
    #[hegel::test(test_cases = 200)]
    fn a_runs_events_fold_into_progress_told_once_per_change(tc: hegel::TestCase) {
        use hegel::generators as gs;
        use vertebrae_core::session::{ReasoningEvent, TextEvent, ToolCallEvent, ToolCallId};

        let told = Arc::new(Mutex::new(Vec::<RunProgress>::new()));
        let sink = {
            let told = told.clone();
            RunProgressSink::new(move |progress| told.lock().unwrap().push(progress))
        };
        let events = ProgressEvents::new(sink);
        let mut model = RunProgress {
            tools: 0,
            activity: RunActivity::Starting,
        };
        let mut expected = vec![model.clone()];
        let statuses = [
            ToolStatus::Started,
            ToolStatus::Running,
            ToolStatus::Completed,
            ToolStatus::Failed,
        ];
        let count = tc.draw(gs::integers::<usize>().max_value(40));
        for n in 0..count {
            let kind = tc.draw(gs::integers::<u8>().max_value(4));
            let (payload, next) = match kind {
                0 => {
                    let status = statuses[tc.draw(gs::integers::<usize>().max_value(3))];
                    let summary = tc
                        .draw(gs::booleans())
                        .then(|| format!("Read file {}", n % 3));
                    let name = format!("tool{}", n % 2);
                    let next = (status == ToolStatus::Started).then(|| RunProgress {
                        tools: model.tools + 1,
                        activity: RunActivity::Tool {
                            summary: summary.clone().unwrap_or_else(|| name.clone()),
                        },
                    });
                    (
                        HarnessEventPayloadV1::ToolCall(ToolCallEvent {
                            summary,
                            tool_call_id: ToolCallId::new(format!("call-{n}")),
                            name,
                            input: json!({}),
                            status,
                        }),
                        next,
                    )
                }
                1 => (
                    HarnessEventPayloadV1::Reasoning(ReasoningEvent { text: "hm".into() }),
                    Some(RunProgress {
                        activity: RunActivity::Thinking,
                        ..model.clone()
                    }),
                ),
                2 | 3 => (
                    HarnessEventPayloadV1::Text(TextEvent {
                        text: "word".into(),
                        completion_status: None,
                    }),
                    Some(RunProgress {
                        activity: RunActivity::Writing,
                        ..model.clone()
                    }),
                ),
                _ => (
                    HarnessEventPayloadV1::Unknown {
                        event_type: "other".into(),
                        data: json!(null),
                    },
                    None,
                ),
            };
            events.observe(&payload);
            if let Some(next) = next.filter(|next| *next != model) {
                model = next;
                expected.push(model.clone());
            }
        }
        let told = told.lock().unwrap();
        assert_eq!(*told, expected);
        assert!(told.windows(2).all(|pair| pair[0] != pair[1]));
    }
}
