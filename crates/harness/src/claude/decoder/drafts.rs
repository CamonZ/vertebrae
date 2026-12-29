use std::collections::{HashMap, HashSet};

use chrono::Utc;
use serde_json::{Map, Value};
use vertebrae_core::session::{
    AgentMetadata, EventCorrelation, HarnessEventDraftV1, HarnessEventPayloadV1, ItemId,
    ProviderThreadRef, StreamId, ThreadId, ToolCallId, UpdateSemantics,
};

use super::{ClaudeStreamDecoder, SnapshotBlockState, StreamMessageState};

impl ClaudeStreamDecoder {
    pub(super) fn stream_message_mut(&mut self, stream_id: &StreamId) -> &mut StreamMessageState {
        self.stream_messages.entry(stream_id.clone()).or_default()
    }

    /// Borrow an assistant record's message identity for the duration of
    /// `decode_message`, returning the stream's active streamed identity to
    /// restore afterwards.
    pub(super) fn borrow_assistant_item_id(
        &mut self,
        stream_id: &StreamId,
        object: &Map<String, Value>,
    ) -> Option<ItemId> {
        let state = self.stream_message_mut(stream_id);
        let streamed_item_id = state.current_item_id.clone();
        let provider_id = object
            .get("message")
            .and_then(Value::as_object)
            .and_then(|message| string(message, "id"))
            .map(ItemId::new);
        state.current_item_id = provider_id
            .or_else(|| state.current_item_id.clone())
            .or_else(|| {
                string(object, "uuid")
                    .or_else(|| string(object, "id"))
                    .map(ItemId::new)
            });
        streamed_item_id
    }

    /// Stable identity of one content block, shared by its deltas and its
    /// completed snapshot. A message without a provider id gets one generated
    /// from the record that opened it, kept until the message stops.
    pub(super) fn content_block_item_id(
        &mut self,
        stream_id: &StreamId,
        block_index: u64,
    ) -> ItemId {
        let sequence = self.provider_sequence;
        let message_id = self
            .stream_message_mut(stream_id)
            .current_item_id
            .get_or_insert_with(|| ItemId::new(format!("claude-message:{sequence}")));
        ItemId::new(format!("{}:block:{block_index}", message_id.as_str()))
    }

    /// Index of a completed snapshot's first block within its message, along
    /// with the streamed block indices already consumed by earlier single-block
    /// snapshots of the same message. A multi-block record is the whole message
    /// and resets both offset and consumed indices so repeated whole-message
    /// snapshots map back to the original block IDs.
    pub(super) fn begin_assistant_snapshot(
        &mut self,
        stream_id: &StreamId,
        blocks: u64,
    ) -> (u64, HashSet<u64>) {
        let state = self.stream_message_mut(stream_id);
        let Some(message_id) = state.current_item_id.clone() else {
            state.snapshot_state = None;
            return (0, HashSet::new());
        };
        match state.snapshot_state.take() {
            Some(snapshot) if snapshot.message_id == message_id && blocks == 1 => {
                let offset = snapshot.seen_blocks;
                state.snapshot_state = Some(SnapshotBlockState {
                    message_id,
                    seen_blocks: offset + 1,
                    matched_streamed_blocks: HashSet::new(),
                });
                (offset, snapshot.matched_streamed_blocks)
            }
            _ => {
                state.snapshot_state = Some(SnapshotBlockState {
                    message_id,
                    seen_blocks: blocks,
                    matched_streamed_blocks: HashSet::new(),
                });
                (0, HashSet::new())
            }
        }
    }

    pub(super) fn finish_assistant_snapshot(
        &mut self,
        stream_id: &StreamId,
        matched: HashSet<u64>,
    ) {
        if let Some(snapshot) = self
            .stream_messages
            .get_mut(stream_id)
            .and_then(|state| state.snapshot_state.as_mut())
        {
            snapshot.matched_streamed_blocks = matched;
        }
    }

    pub(super) fn streamed_blocks(
        &self,
        stream_id: &StreamId,
        reasoning: bool,
    ) -> Option<&HashMap<u64, String>> {
        self.stream_messages.get(stream_id).map(|state| {
            if reasoning {
                &state.streamed_reasoning_blocks
            } else {
                &state.streamed_text_blocks
            }
        })
    }

    /// Streamed block a completed snapshot block continues. Claude's
    /// snapshot can omit blocks that streamed before it (e.g. thinking), so
    /// its content index may differ from the streamed block index; reuse the
    /// first unmatched streamed block with the same text, and advance
    /// positional fallback past any already-consumed index.
    pub(super) fn snapshot_block_index(
        streamed: Option<&HashMap<u64, String>>,
        matched: &mut HashSet<u64>,
        text: &str,
        content_index: u64,
    ) -> u64 {
        let block_index = streamed
            .into_iter()
            .flat_map(HashMap::iter)
            .filter(|(block_index, streamed_text)| {
                streamed_text.as_str() == text && !matched.contains(*block_index)
            })
            .map(|(block_index, _)| *block_index)
            .min()
            .unwrap_or_else(|| {
                let mut candidate = content_index;
                while matched.contains(&candidate) {
                    candidate += 1;
                }
                candidate
            });
        matched.insert(block_index);
        block_index
    }

    pub(super) fn draft(
        &self,
        target: DraftTarget<'_>,
        semantics: UpdateSemantics,
        payload: HarnessEventPayloadV1,
    ) -> HarnessEventDraftV1 {
        HarnessEventDraftV1 {
            stream_id: target.stream_id.clone(),
            correlation: EventCorrelation {
                session_id: if self.root_declared {
                    self.context.session_id.clone()
                } else {
                    None
                },
                thread_id: self.root_declared.then(|| target.thread_id.clone()),
                turn_id: self.context.turn_id.clone(),
                run_id: self.context.run_id.clone(),
                parent_tool_call_id: target.parent.cloned(),
                provider_resume_id: if self.root_declared {
                    self.context.provider_resume_id.clone()
                } else {
                    None
                },
                ..EventCorrelation::default()
            },
            timestamp: self.event_timestamp.unwrap_or_else(Utc::now),
            semantics,
            provider_sequence: Some(self.provider_sequence),
            payload,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct DraftTarget<'a> {
    pub(super) stream_id: &'a StreamId,
    pub(super) thread_id: &'a ThreadId,
    pub(super) parent: Option<&'a ToolCallId>,
}

pub(super) fn string<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}

pub(super) fn required_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<&'a str, super::ClaudeDecodeError> {
    object
        .get(key)
        .ok_or_else(|| super::ClaudeDecodeError::Malformed(format!("{context} has no {key}")))?
        .as_str()
        .ok_or_else(|| {
            super::ClaudeDecodeError::Malformed(format!("{context} {key} is not a string"))
        })
}

pub(super) fn required_nonempty_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<&'a str, super::ClaudeDecodeError> {
    let value = required_string(object, key, context)?;
    if value.trim().is_empty() {
        Err(super::ClaudeDecodeError::Malformed(format!(
            "{context} {key} is empty"
        )))
    } else {
        Ok(value)
    }
}

pub(super) fn optional_bool(
    object: &Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<Option<bool>, super::ClaudeDecodeError> {
    object
        .get(key)
        .map(|value| {
            value.as_bool().ok_or_else(|| {
                super::ClaudeDecodeError::Malformed(format!("{context} {key} is not a boolean"))
            })
        })
        .transpose()
}

pub(super) fn provider_thread_ref(object: &Map<String, Value>) -> Option<ProviderThreadRef> {
    ["provider_thread_ref", "transcript_path", "transcriptPath"]
        .iter()
        .find_map(|key| string(object, key))
        .map(ProviderThreadRef::new)
}

pub(super) fn agent_metadata(object: &Map<String, Value>) -> AgentMetadata {
    AgentMetadata {
        name: string(object, "agent_name").map(str::to_owned),
        role: string(object, "agent_role").map(str::to_owned),
        model: string(object, "model").map(str::to_owned),
    }
}

pub(in crate::claude) fn is_spawn_tool(name: &str) -> bool {
    matches!(name, "Task" | "Agent" | "TaskCreate")
}

pub(super) fn claude_init_tools(object: &Map<String, Value>) -> Vec<String> {
    object
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| {
            tool.as_str()
                .or_else(|| tool.get("name").and_then(Value::as_str))
                .map(str::to_owned)
        })
        .collect()
}

pub(super) enum RateLimitClassification {
    Advisory(String),
    Fatal(String),
}

pub(super) fn classify_rate_limit_event(
    object: &Map<String, Value>,
) -> Option<RateLimitClassification> {
    let info = object.get("rate_limit_info").and_then(Value::as_object);
    let status = info
        .and_then(|info| string(info, "status"))
        .or_else(|| string(object, "status"));
    let message = string(object, "message")
        .or_else(|| string(object, "reason"))
        .or_else(|| {
            object
                .get("error")
                .and_then(Value::as_object)
                .and_then(|error| string(error, "message"))
        })
        .or_else(|| info.and_then(|info| string(info, "message")));
    let message_is_rate_limit = message.is_some_and(|message| {
        let message = message.to_ascii_lowercase();
        message.contains("rate limit")
            || message.contains("rate_limit")
            || message.contains("too many requests")
    });
    let status = status.map(str::to_ascii_lowercase);
    let status_is_allowed = status
        .as_deref()
        .is_some_and(|status| matches!(status, "allowed" | "ok" | "available" | "active"));
    if !message_is_rate_limit && (status.is_none() || status_is_allowed) {
        return None;
    }
    let is_advisory = status.as_deref() == Some("allowed_warning");
    let message = message
        .map(str::to_owned)
        .or_else(|| {
            status
                .as_deref()
                .map(|status| format!("Claude rate limit status: {status}"))
        })
        .unwrap_or_else(|| "Claude rate limit reached".into());
    Some(if is_advisory {
        RateLimitClassification::Advisory(message)
    } else {
        RateLimitClassification::Fatal(message)
    })
}
