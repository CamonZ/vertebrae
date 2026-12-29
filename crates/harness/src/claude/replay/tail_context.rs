//! Decides which records of a bounded tail decode exactly as they would in a
//! full replay.
//!
//! The shared decoder carries state between records. A tail starts without the
//! state left by the records before it, so a record that reads such state may
//! decode differently. [`TailContext`] tracks which state the tail has itself
//! established. A tail may be shown from after its last dependent record.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::claude::decoder::{is_background_subtype, is_spawn_tool};

/// How one tail record relates to the records before the read window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TailRecord {
    /// Decodes the same with or without the earlier records.
    SelfContained,
    /// May decode differently, but later records can still be self-contained.
    NeedsEarlierRecords,
    /// Live stream events leave state that no later record reliably clears.
    NeedsWholeTranscript,
}

/// What the tail knows about the root message an assistant block may continue.
#[derive(Default)]
enum RootMessage {
    /// A message or background continuation may be open from before the window.
    #[default]
    Unknown,
    /// This message was open first, so its block positions are unknown.
    Leading(Option<String>),
    Known,
}

#[derive(Default)]
pub(super) struct TailContext {
    message: RootMessage,
    /// Tool calls whose pending file change is known.
    tools: HashSet<String>,
    compaction_known: bool,
    /// A result is compared with the replies since the last turn boundary.
    turn_boundary_known: bool,
}

impl TailContext {
    /// Classify the next record in order. `human_input` marks a record that
    /// replay turns into a human turn.
    pub(super) fn observe(&mut self, value: &Value, human_input: bool) -> TailRecord {
        let Some(object) = value.as_object() else {
            return TailRecord::SelfContained;
        };
        let kind = string(object, "type").unwrap_or_default();
        if matches!(kind, "stream_event" | "content_block_delta") {
            return TailRecord::NeedsWholeTranscript;
        }

        let agent = string(object, "agent_id").or_else(|| string(object, "agentId"));
        let subtype = string(object, "subtype").unwrap_or_default();
        if agent.is_some()
            || (kind == "system" && subtype == "init")
            || (kind == "assistant" && spawns_agent(object))
        {
            // These can release buffered agent records that change any state.
            *self = Self::default();
            return TailRecord::NeedsEarlierRecords;
        }

        let known = match kind {
            "assistant" => self.observe_assistant(object),
            "user" => self.observe_tool_results(object),
            "result" => self.observe_result(object),
            "system" => self.observe_system(subtype, object),
            "control_request" | "control_cancel_request" | "control_response" => false,
            _ => true,
        };
        self.turn_boundary_known |= human_input;

        if known && string(object, "parent_tool_use_id").is_none() {
            TailRecord::SelfContained
        } else {
            TailRecord::NeedsEarlierRecords
        }
    }

    fn observe_assistant(&mut self, object: &Map<String, Value>) -> bool {
        let Some(blocks) = content_blocks(object) else {
            return false;
        };
        self.tools.extend(
            blocks
                .iter()
                .filter(|block| is_tool_use(block))
                .filter_map(|block| block.get("id").and_then(Value::as_str))
                .map(str::to_owned),
        );

        let id = object
            .get("message")
            .and_then(|message| message.get("id"))
            .and_then(Value::as_str)
            .or_else(|| string(object, "uuid"))
            .or_else(|| string(object, "id"));
        match &self.message {
            RootMessage::Unknown => {
                self.message = RootMessage::Leading(id.map(str::to_owned));
                // It may also open a background continuation turn.
                self.turn_boundary_known = false;
                false
            }
            RootMessage::Leading(leading)
                if blocks.len() == 1 && id.is_some() && leading.as_deref() == id =>
            {
                false
            }
            RootMessage::Leading(_) | RootMessage::Known => {
                self.message = RootMessage::Known;
                true
            }
        }
    }

    fn observe_tool_results(&mut self, object: &Map<String, Value>) -> bool {
        let mut known = true;
        for id in content_blocks(object)
            .into_iter()
            .flatten()
            .filter_map(|block| block.get("tool_use_id").and_then(Value::as_str))
        {
            known &= !self.tools.insert(id.to_owned());
        }
        known
    }

    fn observe_result(&mut self, object: &Map<String, Value>) -> bool {
        if matches!(self.message, RootMessage::Leading(_)) {
            self.message = RootMessage::Known;
        }
        let known = self.turn_boundary_known || string(object, "result").is_none();
        self.turn_boundary_known = true;
        known
    }

    fn observe_system(&mut self, subtype: &str, object: &Map<String, Value>) -> bool {
        match subtype {
            "compact_boundary" => std::mem::replace(&mut self.compaction_known, true),
            "status" => {
                let known = self.compaction_known;
                self.compaction_known |= string(object, "status") == Some("compacting");
                known
            }
            _ if is_background_subtype(subtype) => {
                if subtype == "task_notification" {
                    self.message = RootMessage::Unknown;
                }
                false
            }
            _ => true,
        }
    }
}

fn spawns_agent(object: &Map<String, Value>) -> bool {
    content_blocks(object).into_iter().flatten().any(|block| {
        is_tool_use(block)
            && block
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(is_spawn_tool)
    })
}

fn is_tool_use(block: &Value) -> bool {
    matches!(
        block.get("type").and_then(Value::as_str),
        Some("tool_use" | "server_tool_use")
    )
}

fn content_blocks(object: &Map<String, Value>) -> Option<&Vec<Value>> {
    object.get("message")?.get("content")?.as_array()
}

fn string<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}
