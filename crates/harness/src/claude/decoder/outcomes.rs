use serde_json::{Map, Value};
use vertebrae_core::session::{
    CompletionStatus, HarnessEventDraftV1, HarnessEventPayloadV1, OutcomeMetrics, RunOutcome,
    SessionUsage, TurnOutcome, TurnUsage, UpdateSemantics, UsageEvent,
};

use super::drafts::string;
use super::{ClaudeStreamDecoder, DraftTarget};

impl ClaudeStreamDecoder {
    pub(super) fn decode_result(
        &self,
        object: &Map<String, Value>,
        target: DraftTarget<'_>,
        drafts: &mut Vec<HarnessEventDraftV1>,
    ) {
        let total_cost_usd = object
            .get("total_cost_usd")
            .or_else(|| object.get("cost_usd"))
            .and_then(Value::as_f64);
        let mut usage = object
            .get("usage")
            .and_then(Value::as_object)
            .map(turn_usage);
        if let Some(usage) = &mut usage {
            usage.cost_microusd = total_cost_usd
                .map(|cost| (cost * 1_000_000.0).round() as u64)
                .unwrap_or(usage.cost_microusd);
            drafts.push(self.draft(
                target,
                UpdateSemantics::Delta,
                HarnessEventPayloadV1::Usage(UsageEvent {
                    turn_delta: Some(usage.clone()),
                    session_snapshot: None,
                }),
            ));
        }

        let payload =
            build_result_payload(object, usage, total_cost_usd, self.context.run_id.is_some());
        drafts.push(self.draft(target, UpdateSemantics::Snapshot, payload));
    }

    pub(super) fn usage_draft(
        &self,
        target: DraftTarget<'_>,
        usage: &Map<String, Value>,
    ) -> HarnessEventDraftV1 {
        let turn = turn_usage(usage);
        let context_tokens = turn
            .tokens
            .input_tokens
            .saturating_add(turn.tokens.cached_input_tokens);
        self.draft(
            target,
            UpdateSemantics::Snapshot,
            HarnessEventPayloadV1::Usage(UsageEvent {
                turn_delta: None,
                session_snapshot: Some(SessionUsage {
                    tokens: turn.tokens,
                    cost_microusd: turn.cost_microusd,
                    context_tokens: Some(context_tokens),
                    context_window: Some(super::DEFAULT_CONTEXT_WINDOW),
                }),
            }),
        )
    }
}

fn build_result_payload(
    object: &Map<String, Value>,
    usage: Option<TurnUsage>,
    total_cost_usd: Option<f64>,
    is_one_shot: bool,
) -> HarnessEventPayloadV1 {
    let failed = object
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || matches!(string(object, "subtype"), Some("error"));
    let status = if failed {
        CompletionStatus::Failed
    } else {
        CompletionStatus::Completed
    };
    let result_text = string(object, "result").map(str::to_owned);
    let structured_output = object.get("structured_output").cloned();
    let metrics = OutcomeMetrics {
        duration_ms: object.get("duration_ms").and_then(Value::as_u64),
        turn_count: object.get("num_turns").and_then(Value::as_u64),
        context_tokens: Some(0),
        context_window: Some(result_context_window(object)),
        total_cost_usd,
    };
    let error = failed.then(|| {
        result_text
            .clone()
            .or_else(|| result_errors(object))
            .unwrap_or_else(|| "Claude run failed".into())
    });

    if is_one_shot {
        HarnessEventPayloadV1::RunFinished(RunOutcome {
            status,
            result_text,
            structured_output,
            usage,
            metrics,
            error,
        })
    } else {
        HarnessEventPayloadV1::TurnFinished(TurnOutcome {
            status,
            result_text,
            structured_output,
            usage,
            metrics,
            error,
        })
    }
}

pub(super) fn result_context_window(object: &Map<String, Value>) -> u64 {
    object
        .get("modelUsage")
        .or_else(|| object.get("model_usage"))
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|usage| usage.values())
        .filter_map(|usage| {
            usage
                .get("contextWindow")
                .or_else(|| usage.get("context_window"))
                .and_then(Value::as_u64)
        })
        .max()
        .unwrap_or(super::DEFAULT_CONTEXT_WINDOW)
}

fn result_errors(object: &Map<String, Value>) -> Option<String> {
    let errors = object
        .get("errors")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    (!errors.is_empty()).then(|| errors.join("; "))
}

fn u64_field(object: &Map<String, Value>, key: &str) -> u64 {
    object.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(super) fn turn_usage(object: &Map<String, Value>) -> TurnUsage {
    let input = u64_field(object, "input_tokens");
    let cache_read = u64_field(object, "cache_read_input_tokens");
    let cache_create = u64_field(object, "cache_creation_input_tokens");
    TurnUsage {
        tokens: vertebrae_core::session::TokenUsage {
            input_tokens: input,
            cached_input_tokens: cache_read.saturating_add(cache_create),
            output_tokens: u64_field(object, "output_tokens"),
            reasoning_tokens: u64_field(object, "thinking_tokens"),
        },
        cost_microusd: object
            .get("cost_usd")
            .and_then(Value::as_f64)
            .map(|cost| (cost * 1_000_000.0).round() as u64)
            .unwrap_or(0),
    }
}
