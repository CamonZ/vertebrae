use serde_json::Value;
use vertebrae_core::session::{
    CompletionStatus, ItemId, OutcomeMetrics, SessionUsage, TokenUsage, TurnOutcome, TurnUsage,
};

use crate::codex::{number, optional_string};

#[derive(Debug, Clone)]
pub(super) struct OpenAgentMessage {
    canonical_id: ItemId,
    provider_id: Option<String>,
}

#[derive(Default)]
pub(crate) struct TurnAccumulator {
    pub(super) text: String,
    pub(super) steering_inputs: std::collections::HashSet<String>,
    pub(super) usage: Option<TurnUsage>,
    pub(super) last_usage: Option<TurnUsage>,
    pub(super) context_tokens: Option<u64>,
    pub(super) context_window: Option<u64>,
    /// Active agent messages per stream, tracking the canonical identity chosen
    /// on the first notification alongside any provider item id for matching
    /// until completion.
    pub(super) open_messages: std::collections::HashMap<String, Vec<OpenAgentMessage>>,
    pub(super) generated_messages: u64,
}

impl TurnAccumulator {
    /// Identity of an agent message notification. Keeps the canonical identity
    /// chosen on the first notification (generated or provider-backed) across
    /// deltas and completion even when provider-ID availability changes mid-
    /// message, isolates distinct explicit provider IDs and streams, and clears
    /// the open entry on completion.
    pub(super) fn message_id(
        &mut self,
        provider_id: Option<String>,
        stream: &str,
        turn: &str,
        completes: bool,
    ) -> ItemId {
        let id = match provider_id {
            Some(pid) => self.resolve_provider_message_id(pid, stream, completes),
            None => self.resolve_unidentified_message_id(stream, turn, completes),
        };
        if self
            .open_messages
            .get(stream)
            .is_some_and(std::vec::Vec::is_empty)
        {
            self.open_messages.remove(stream);
        }
        id
    }

    fn resolve_provider_message_id(
        &mut self,
        pid: String,
        stream: &str,
        completes: bool,
    ) -> ItemId {
        let entries = self.open_messages.entry(stream.to_owned()).or_default();
        if let Some(index) = entries
            .iter()
            .position(|entry| entry.provider_id.as_deref() == Some(pid.as_str()))
        {
            return if completes {
                entries.remove(index).canonical_id
            } else {
                entries[index].canonical_id.clone()
            };
        }
        if let Some(index) = entries.iter().position(|entry| entry.provider_id.is_none()) {
            return if completes {
                entries.remove(index).canonical_id
            } else {
                entries[index].provider_id = Some(pid);
                entries[index].canonical_id.clone()
            };
        }
        let canonical_id = ItemId::new(pid.clone());
        if !completes {
            entries.push(OpenAgentMessage {
                canonical_id: canonical_id.clone(),
                provider_id: Some(pid),
            });
        }
        canonical_id
    }

    fn resolve_unidentified_message_id(
        &mut self,
        stream: &str,
        turn: &str,
        completes: bool,
    ) -> ItemId {
        let entries = self.open_messages.entry(stream.to_owned()).or_default();
        let matched_index = entries
            .iter()
            .rposition(|entry| entry.provider_id.is_none())
            .or_else(|| (!entries.is_empty()).then(|| entries.len() - 1));
        if let Some(index) = matched_index {
            return if completes {
                entries.remove(index).canonical_id
            } else {
                entries[index].canonical_id.clone()
            };
        }
        self.generated_messages += 1;
        let canonical_id = ItemId::new(format!("codex-message:{turn}:{}", self.generated_messages));
        if !completes {
            entries.push(OpenAgentMessage {
                canonical_id: canonical_id.clone(),
                provider_id: None,
            });
        }
        canonical_id
    }
}

pub(crate) fn validate_structured_output(
    mut outcome: TurnOutcome,
    schema: Option<&Value>,
) -> TurnOutcome {
    if let Some(schema) = schema
        && outcome.status == CompletionStatus::Completed
        && let Err(error) = check_output(&mut outcome, schema)
    {
        outcome.status = CompletionStatus::Failed;
        outcome.error = Some(error);
    }
    outcome
}

fn check_output(outcome: &mut TurnOutcome, schema: &Value) -> Result<(), String> {
    let output = match &mut outcome.structured_output {
        Some(output) => output,
        None => {
            let text = outcome
                .result_text
                .as_deref()
                .ok_or("Codex structured output was empty")?;
            let value = serde_json::from_str(text)
                .map_err(|error| format!("Codex structured output was not valid JSON: {error}"))?;
            outcome.structured_output.insert(value)
        }
    };
    crate::runtime::SchemaValidator::compile(schema)
        .map_err(|error| format!("Codex output schema could not be compiled: {error}"))?
        .validate(output)
        .map_err(|error| {
            format!("Codex structured output did not match the requested schema: {error}")
        })
}

pub(crate) fn cancelled_outcome(status: CompletionStatus, usage: Option<TurnUsage>) -> TurnOutcome {
    let message = if status == CompletionStatus::Interrupted {
        "Codex turn interrupted"
    } else {
        "Codex turn cancelled"
    };
    crate::runtime::outcome::cancelled_outcome(status, usage, Some(message.into()))
}

pub(crate) fn parse_usage(params: &Value) -> (Option<TurnUsage>, Option<SessionUsage>) {
    let total = |field: &str| number(params, &[&format!("/tokenUsage/total/{field}")]);
    let last = |field: &str| number(params, &[&format!("/tokenUsage/last/{field}")]);
    let fallback =
        |field: &str| total(field).or_else(|| number(params, &[&format!("/tokenUsage/{field}")]));
    let turn_tokens = TokenUsage {
        input_tokens: last("inputTokens")
            .or_else(|| fallback("inputTokens"))
            .unwrap_or(0),
        cached_input_tokens: last("cachedInputTokens")
            .or_else(|| fallback("cachedInputTokens"))
            .unwrap_or(0),
        output_tokens: last("outputTokens")
            .or_else(|| fallback("outputTokens"))
            .unwrap_or(0),
        reasoning_tokens: last("reasoningOutputTokens")
            .or_else(|| last("reasoningTokens"))
            .or_else(|| fallback("reasoningOutputTokens"))
            .or_else(|| fallback("reasoningTokens"))
            .unwrap_or(0),
    };
    let thread_tokens = TokenUsage {
        input_tokens: fallback("inputTokens").unwrap_or(0),
        cached_input_tokens: fallback("cachedInputTokens").unwrap_or(0),
        output_tokens: fallback("outputTokens").unwrap_or(0),
        reasoning_tokens: fallback("reasoningOutputTokens")
            .or_else(|| fallback("reasoningTokens"))
            .unwrap_or(0),
    };
    let turn =
        (turn_tokens.input_tokens > 0 || turn_tokens.output_tokens > 0).then_some(TurnUsage {
            tokens: turn_tokens,
            cost_microusd: 0,
        });
    let snapshot =
        (thread_tokens.input_tokens > 0 || thread_tokens.output_tokens > 0).then(|| SessionUsage {
            tokens: thread_tokens,
            cost_microusd: 0,
            context_tokens: last("totalTokens").or_else(|| fallback("totalTokens")),
            context_window: number(params, &["/tokenUsage/modelContextWindow"]),
        });
    (turn, snapshot)
}

pub(crate) fn usage_delta(previous: Option<&TurnUsage>, current: &TurnUsage) -> TurnUsage {
    let previous = previous.cloned().unwrap_or_default();
    TurnUsage {
        tokens: TokenUsage {
            input_tokens: current
                .tokens
                .input_tokens
                .saturating_sub(previous.tokens.input_tokens),
            cached_input_tokens: current
                .tokens
                .cached_input_tokens
                .saturating_sub(previous.tokens.cached_input_tokens),
            output_tokens: current
                .tokens
                .output_tokens
                .saturating_sub(previous.tokens.output_tokens),
            reasoning_tokens: current
                .tokens
                .reasoning_tokens
                .saturating_sub(previous.tokens.reasoning_tokens),
        },
        cost_microusd: current.cost_microusd.saturating_sub(previous.cost_microusd),
    }
}

pub(crate) fn completion_status(status: &str) -> CompletionStatus {
    match status {
        "completed" => CompletionStatus::Completed,
        "cancelled" | "canceled" => CompletionStatus::Cancelled,
        "interrupted" => CompletionStatus::Interrupted,
        _ => CompletionStatus::Failed,
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(crate) fn outcome_from_completion(
    params: &Value,
    status: String,
    accumulator: &TurnAccumulator,
) -> TurnOutcome {
    let status = completion_status(&status);
    let error = (status != CompletionStatus::Completed).then(|| {
        optional_string(
            params,
            &["/error/message", "/turn/error/message", "/message"],
        )
        .unwrap_or_else(|| "Codex turn failed".into())
    });
    let structured_output = ["/turn/structuredOutput", "/structuredOutput"]
        .iter()
        .find_map(|pointer| params.pointer(pointer))
        .cloned()
        .or_else(|| {
            ["/turn/result", "/result"]
                .iter()
                .find_map(|pointer| params.pointer(pointer))
                .and_then(|value| match value {
                    Value::String(value) => serde_json::from_str(value).ok(),
                    value => Some(value.clone()),
                })
        });
    TurnOutcome {
        status,
        result_text: (!accumulator.text.is_empty())
            .then(|| accumulator.text.clone())
            .or_else(|| optional_string(params, &["/turn/result", "/result"])),
        structured_output,
        usage: accumulator.usage.clone(),
        metrics: OutcomeMetrics {
            duration_ms: number(params, &["/turn/durationMs"]),
            turn_count: None,
            context_tokens: accumulator.context_tokens,
            context_window: accumulator.context_window,
            total_cost_usd: None,
        },
        error,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn keeps_thread_totals_separate_from_last_turn_context_usage() {
        let params = json!({
            "tokenUsage": {
                "total": {
                    "totalTokens": 979558,
                    "inputTokens": 969766,
                    "cachedInputTokens": 841984,
                    "outputTokens": 9792,
                    "reasoningOutputTokens": 3276,
                },
                "last": {
                    "totalTokens": 98480,
                    "inputTokens": 96621,
                    "cachedInputTokens": 94976,
                    "outputTokens": 1859,
                    "reasoningOutputTokens": 516,
                },
                "modelContextWindow": 258400,
            }
        });

        let (turn, snapshot) = parse_usage(&params);
        let turn = turn.expect("last usage should populate the turn delta");
        let snapshot = snapshot.expect("total usage should populate the thread snapshot");
        assert_eq!(turn.tokens.input_tokens, 96621);
        assert_eq!(turn.tokens.output_tokens, 1859);
        assert_eq!(snapshot.tokens.input_tokens, 969766);
        assert_eq!(snapshot.tokens.output_tokens, 9792);
        assert_eq!(snapshot.context_tokens, Some(98480));
        assert_eq!(snapshot.context_window, Some(258400));
    }

    #[test]
    fn reconciles_mixed_provider_and_generated_message_ids_without_leaking_open_state() {
        // ID-less delta -> P1 completion -> ID-less delta -> P2 completion
        let mut acc = TurnAccumulator::default();
        let g1_delta = acc.message_id(None, "root", "t1", false);
        let g1_done = acc.message_id(Some("p1".into()), "root", "t1", true);
        assert_eq!(g1_delta, g1_done);
        assert!(acc.open_messages.is_empty());

        let g2_delta = acc.message_id(None, "root", "t1", false);
        let g2_done = acc.message_id(Some("p2".into()), "root", "t1", true);
        assert_eq!(g2_delta, g2_done);
        assert_ne!(g1_delta, g2_delta);
        assert!(acc.open_messages.is_empty());

        // P1 delta -> ID-less completion
        let p1_delta = acc.message_id(Some("p1".into()), "root", "t1", false);
        let p1_done = acc.message_id(None, "root", "t1", true);
        assert_eq!(p1_delta.as_str(), "p1");
        assert_eq!(p1_done, p1_delta);
        assert!(acc.open_messages.is_empty());

        // ID-less delta -> P1 delta -> P1 completion
        let canon = acc.message_id(None, "root", "t1", false);
        let mid = acc.message_id(Some("p1".into()), "root", "t1", false);
        let done = acc.message_id(Some("p1".into()), "root", "t1", true);
        assert_eq!(mid, canon);
        assert_eq!(done, canon);
        assert!(acc.open_messages.is_empty());

        // P1 delta -> P1 completion -> P2 delta -> P2 completion
        let a1 = acc.message_id(Some("p1".into()), "root", "t1", false);
        let a2 = acc.message_id(Some("p1".into()), "root", "t1", true);
        let b1 = acc.message_id(Some("p2".into()), "root", "t1", false);
        let b2 = acc.message_id(Some("p2".into()), "root", "t1", true);
        assert_eq!((a1.as_str(), a2.as_str()), ("p1", "p1"));
        assert_eq!((b1.as_str(), b2.as_str()), ("p2", "p2"));
        assert!(acc.open_messages.is_empty());

        // Interleaved streams, distinct explicit IDs, and standalone completion
        let s1_p1 = acc.message_id(Some("p1".into()), "stream-a", "t1", false);
        let s2_gen = acc.message_id(None, "stream-b", "t1", false);
        let s1_p2 = acc.message_id(Some("p2".into()), "stream-a", "t1", false);
        let standalone = acc.message_id(Some("p9".into()), "stream-a", "t1", true);
        assert_eq!(standalone.as_str(), "p9");
        assert_eq!(
            acc.message_id(Some("p2".into()), "stream-a", "t1", true),
            s1_p2
        );
        assert_eq!(
            acc.message_id(Some("p1".into()), "stream-a", "t1", true),
            s1_p1
        );
        assert_eq!(
            acc.message_id(Some("p3".into()), "stream-b", "t1", true),
            s2_gen
        );
        assert!(acc.open_messages.is_empty());
    }
}
