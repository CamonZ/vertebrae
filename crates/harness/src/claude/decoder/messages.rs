use std::collections::HashSet;

use serde_json::{Map, Value};
use vertebrae_core::session::{
    AgentMetadata, CompletionStatus, FileChange, FileChangeEvent, FileChangeKind,
    HarnessEventDraftV1, HarnessEventPayloadV1, PlanEntry, PlanEvent, TextEvent, ToolCallEvent,
    ToolCallId, ToolOutputEvent, ToolStatus, UpdateSemantics,
};

use super::drafts::{is_spawn_tool, optional_bool, required_nonempty_string, required_string};
use super::{ClaudeDecodeError, ClaudeStreamDecoder, DraftTarget, SpawnInfo};

impl ClaudeStreamDecoder {
    pub(super) fn decode_message(
        &mut self,
        record: &Map<String, Value>,
        assistant: bool,
        target: DraftTarget<'_>,
        drafts: &mut Vec<HarnessEventDraftV1>,
    ) -> Result<(), ClaudeDecodeError> {
        let message = record
            .get("message")
            .ok_or_else(|| ClaudeDecodeError::Malformed("message record has no message".into()))?
            .as_object()
            .ok_or_else(|| {
                ClaudeDecodeError::Malformed("message record message is not an object".into())
            })?;
        if assistant && let Some(usage) = message.get("usage") {
            let usage = usage.as_object().ok_or_else(|| {
                ClaudeDecodeError::Malformed("assistant message usage is not an object".into())
            })?;
            drafts.push(self.usage_draft(target, usage));
        }

        let content = message
            .get("content")
            .ok_or_else(|| ClaudeDecodeError::Malformed("message has no content".into()))?;
        let Some(content) = content.as_array() else {
            if !assistant && content.is_string() {
                return Ok(());
            }
            return Err(ClaudeDecodeError::Malformed(
                "message content is not an array".into(),
            ));
        };

        let (offset, mut matched) = if assistant {
            self.begin_assistant_snapshot(target.stream_id, content.len() as u64)
        } else {
            (0, HashSet::new())
        };
        for (index, item) in content.iter().enumerate() {
            let item = item.as_object().ok_or_else(|| {
                ClaudeDecodeError::Malformed(format!(
                    "message content block {} is not an object",
                    index + 1
                ))
            })?;
            self.decode_content_block(
                item,
                (assistant, offset + index as u64, &mut matched),
                target,
                drafts,
            )?;
        }
        if assistant {
            self.finish_assistant_snapshot(target.stream_id, matched);
        }
        Ok(())
    }

    fn decode_content_block(
        &mut self,
        item: &Map<String, Value>,
        (assistant, content_index, matched): (bool, u64, &mut HashSet<u64>),
        target: DraftTarget<'_>,
        drafts: &mut Vec<HarnessEventDraftV1>,
    ) -> Result<(), ClaudeDecodeError> {
        let block_type = required_nonempty_string(item, "type", "message content block")?;
        match block_type {
            "text" => {
                let text = required_string(item, "text", "text content block")?;
                if assistant {
                    self.push_assistant_text_block(
                        (text, false),
                        (content_index, matched),
                        target,
                        drafts,
                    );
                }
            }
            "thinking" => {
                let text = required_string(item, "thinking", "thinking content block")?;
                if assistant {
                    self.push_assistant_text_block(
                        (text, true),
                        (content_index, matched),
                        target,
                        drafts,
                    );
                }
            }
            "tool_use" | "server_tool_use" => {
                self.decode_tool_use_block(item, assistant, target, drafts)?;
            }
            "tool_result"
            | "web_search_tool_result"
            | "web_fetch_tool_result"
            | "code_execution_tool_result"
            | "bash_code_execution_tool_result"
            | "text_editor_code_execution_tool_result"
            | "tool_search_tool_result" => {
                self.decode_tool_result_block(item, assistant, target, drafts)?;
            }
            "redacted_thinking" => {
                required_string(item, "data", "redacted_thinking content block")?;
            }
            "image" | "document" => {
                item.get("source")
                    .and_then(Value::as_object)
                    .ok_or_else(|| {
                        ClaudeDecodeError::Malformed(format!(
                            "{block_type} content block has no source object"
                        ))
                    })?;
            }
            unknown => drafts.push(self.draft(
                target,
                UpdateSemantics::Snapshot,
                HarnessEventPayloadV1::Warning(vertebrae_core::session::DiagnosticEvent {
                    message: format!(
                        "ignored unknown Claude message content block type: {unknown}"
                    ),
                    code: Some("claude_unknown_content_block".into()),
                }),
            )),
        }
        Ok(())
    }

    fn push_assistant_text_block(
        &mut self,
        (text, reasoning): (&str, bool),
        (content_index, matched): (u64, &mut HashSet<u64>),
        target: DraftTarget<'_>,
        drafts: &mut Vec<HarnessEventDraftV1>,
    ) {
        let block_index = Self::snapshot_block_index(
            self.streamed_blocks(target.stream_id, reasoning),
            matched,
            text,
            content_index,
        );
        let payload = if reasoning {
            HarnessEventPayloadV1::Reasoning(vertebrae_core::session::ReasoningEvent {
                text: text.into(),
            })
        } else {
            HarnessEventPayloadV1::Text(TextEvent {
                text: text.into(),
                completion_status: Some(CompletionStatus::Completed),
            })
        };
        let mut draft = self.draft(target, UpdateSemantics::Snapshot, payload);
        draft.correlation.item_id = Some(self.content_block_item_id(target.stream_id, block_index));
        draft.correlation.message_id = self
            .stream_messages
            .get(target.stream_id)
            .and_then(|state| state.current_item_id.clone());
        drafts.push(draft);
    }

    fn decode_tool_use_block(
        &mut self,
        item: &Map<String, Value>,
        assistant: bool,
        target: DraftTarget<'_>,
        drafts: &mut Vec<HarnessEventDraftV1>,
    ) -> Result<(), ClaudeDecodeError> {
        let id = required_nonempty_string(item, "id", "tool_use content block")?;
        let name = required_nonempty_string(item, "name", "tool_use content block")?;
        let input = item.get("input").cloned().ok_or_else(|| {
            ClaudeDecodeError::Malformed("tool_use content block has no input".into())
        })?;
        if !assistant {
            return Ok(());
        }
        if let Some(changes) = claude_file_changes(name, &input) {
            let tool_call_id = ToolCallId::new(id);
            self.pending_file_changes
                .insert(tool_call_id.clone(), changes.clone());
            drafts.push(self.draft(
                target,
                UpdateSemantics::Snapshot,
                HarnessEventPayloadV1::FileChange(FileChangeEvent {
                    tool_call_id: Some(tool_call_id),
                    changes,
                    status: ToolStatus::Started,
                }),
            ));
        } else {
            // The latest call owns its ID, so an earlier change is not its result.
            self.pending_file_changes.remove(&ToolCallId::new(id));
        }
        self.decode_tool_use((id, name, input), target, drafts)
    }

    fn decode_tool_result_block(
        &mut self,
        item: &Map<String, Value>,
        assistant: bool,
        target: DraftTarget<'_>,
        drafts: &mut Vec<HarnessEventDraftV1>,
    ) -> Result<(), ClaudeDecodeError> {
        let id = required_nonempty_string(item, "tool_use_id", "tool_result content block")?;
        let output = item.get("content").cloned().ok_or_else(|| {
            ClaudeDecodeError::Malformed("tool_result content block has no content".into())
        })?;
        let failed = optional_bool(item, "is_error", "tool_result content block")?.unwrap_or(false);
        if assistant {
            return Ok(());
        }
        let status = if failed {
            ToolStatus::Failed
        } else {
            ToolStatus::Completed
        };
        let tool_call_id = ToolCallId::new(id);
        if let Some(changes) = self.pending_file_changes.remove(&tool_call_id) {
            drafts.push(self.draft(
                target,
                UpdateSemantics::Snapshot,
                HarnessEventPayloadV1::FileChange(FileChangeEvent {
                    tool_call_id: Some(tool_call_id.clone()),
                    changes,
                    status,
                }),
            ));
        }
        drafts.push(self.draft(
            target,
            UpdateSemantics::Snapshot,
            HarnessEventPayloadV1::ToolOutput(ToolOutputEvent {
                tool_call_id,
                output,
                status,
                content_semantics: UpdateSemantics::Snapshot,
            }),
        ));
        Ok(())
    }

    fn decode_tool_use(
        &mut self,
        (id, name, input): (&str, &str, Value),
        target: DraftTarget<'_>,
        drafts: &mut Vec<HarnessEventDraftV1>,
    ) -> Result<(), ClaudeDecodeError> {
        let tool_call_id = ToolCallId::new(id);
        if is_spawn_tool(name) {
            self.spawn_tools.insert(
                tool_call_id.clone(),
                SpawnInfo {
                    parent_thread_id: target.thread_id.clone(),
                    tool_call_id: tool_call_id.clone(),
                    prompt: input
                        .get("prompt")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    metadata: AgentMetadata {
                        name: input
                            .get("name")
                            .or_else(|| input.get("subagent_type"))
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        role: input
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        model: input
                            .get("model")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    },
                },
            );
        }
        let plan = if name == "TodoWrite"
            && let Some(todos) = input.get("todos")
        {
            Some(decode_todo_entries(todos)?)
        } else {
            None
        };
        drafts.push(self.draft(
            target,
            UpdateSemantics::Snapshot,
            HarnessEventPayloadV1::ToolCall(ToolCallEvent {
                summary: None,
                tool_call_id,
                name: name.into(),
                input,
                status: ToolStatus::Started,
            }),
        ));
        if let Some(entries) = plan {
            let mut draft = self.draft(
                target,
                UpdateSemantics::Snapshot,
                HarnessEventPayloadV1::Plan(PlanEvent { entries }),
            );
            draft.correlation.item_id =
                Some(vertebrae_core::session::ItemId::new(format!("plan:{id}")));
            drafts.push(draft);
        }
        Ok(())
    }
}

fn decode_todo_entries(todos: &Value) -> Result<Vec<PlanEntry>, ClaudeDecodeError> {
    let todos = todos
        .as_array()
        .ok_or_else(|| ClaudeDecodeError::Malformed("TodoWrite todos is not an array".into()))?;
    let mut entries = Vec::with_capacity(todos.len());
    for (index, todo) in todos.iter().enumerate() {
        let todo = todo.as_object().ok_or_else(|| {
            ClaudeDecodeError::Malformed(format!("TodoWrite item {} is not an object", index + 1))
        })?;
        let text = todo
            .get("content")
            .or_else(|| todo.get("text"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ClaudeDecodeError::Malformed(format!("TodoWrite item {} has no text", index + 1))
            })?;
        entries.push(PlanEntry {
            id: todo
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| index.to_string()),
            text: text.into(),
            status: todo
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_owned),
        });
    }
    Ok(entries)
}

/// Convert Claude's native file tools into the shared file-change shape.
///
/// Claude reports edits as tool inputs rather than a provider-neutral diff:
/// `Edit`/`MultiEdit` carry replacements and `Write` carries the complete
/// file body. The synthetic unified diff keeps the original operation useful
/// to both the trace and local-chat renderers without making either surface
/// understand Claude's private input schema.
fn claude_file_changes(name: &str, input: &Value) -> Option<Vec<FileChange>> {
    match name {
        "Edit" => {
            let path = string_field(input, &["file_path", "path"])?;
            let old = string_field_allow_empty(input, "old_string")?;
            let new = string_field_allow_empty(input, "new_string")?;
            Some(vec![replacement_change(path, old, new)])
        }
        "Write" => {
            let path = string_field(input, &["file_path", "path"])?;
            let content = string_field_allow_empty(input, "content")?;
            Some(vec![FileChange {
                path: path.to_owned(),
                kind: FileChangeKind::Added,
                previous_path: None,
                patch: Some(unified_replacement("", content)),
            }])
        }
        "MultiEdit" => {
            let path = string_field(input, &["file_path", "path"])?;
            let edits = input.get("edits")?.as_array()?;
            let mut hunks = Vec::new();
            for edit in edits {
                let old = string_field_allow_empty(edit, "old_string")?;
                let new = string_field_allow_empty(edit, "new_string")?;
                hunks.push(unified_replacement(old, new));
            }
            (!hunks.is_empty()).then(|| {
                vec![FileChange {
                    path: path.to_owned(),
                    kind: FileChangeKind::Modified,
                    previous_path: None,
                    patch: Some(hunks.join("\n")),
                }]
            })
        }
        "NotebookEdit" => {
            let path = string_field(input, &["notebook_path", "file_path", "path"])?;
            let new_source = string_field_allow_empty(input, "new_source")?;
            Some(vec![FileChange {
                path: path.to_owned(),
                kind: FileChangeKind::Modified,
                previous_path: None,
                patch: Some(unified_replacement("", new_source)),
            }])
        }
        _ => None,
    }
}

fn string_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
        .filter(|value| !value.is_empty())
}

fn string_field_allow_empty<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn replacement_change(path: &str, old: &str, new: &str) -> FileChange {
    FileChange {
        path: path.to_owned(),
        kind: FileChangeKind::Modified,
        previous_path: None,
        patch: Some(unified_replacement(old, new)),
    }
}

fn unified_replacement(old: &str, new: &str) -> String {
    let mut lines = vec!["@@".to_owned()];
    lines.extend(old.lines().map(|line| format!("-{line}")));
    lines.extend(new.lines().map(|line| format!("+{line}")));
    if old.is_empty() && new.is_empty() {
        lines.push("+".to_owned());
    }
    lines.join("\n")
}
