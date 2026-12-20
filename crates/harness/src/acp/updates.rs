use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_core::session::{
    CompletionStatus, ControlDecision, ControlPresentation, ControlRequest, ControlRequestEnvelope,
    ControlRequestId, ControlResolution, EventCorrelation, HarnessEventPayloadV1 as Event, ItemId,
    QuestionOption, SessionUsage, TextEvent, ToolCallEvent, ToolCallId, ToolOutputEvent,
    ToolStatus, UpdateSemantics, UsageEvent, UserQuestion,
};

const INSTRUCTIONS_START: &str = "<vertebrae-session-instructions>\n";
const INSTRUCTIONS_END: &str = "\n</vertebrae-session-instructions>";

pub(crate) fn instruction_block(instructions: &str) -> String {
    format!("{INSTRUCTIONS_START}{instructions}{INSTRUCTIONS_END}")
}

/// ACP agents may replay prompt blocks as user text. Match across chunks and
/// message IDs while preserving the original boundaries of real user messages.
pub(crate) fn strip_instruction_frames(messages: &mut Vec<crate::acp::HistoryMessage>) {
    for group in messages.chunk_by_mut(|left, right| left.user && right.user) {
        if !group[0].user {
            continue;
        }
        let joined: String = group.iter().map(|message| message.text.as_str()).collect();
        let mut frames = Vec::new();
        let mut cursor = 0;
        while let Some(start) = joined[cursor..].find(INSTRUCTIONS_START) {
            let start = cursor + start;
            let body = start + INSTRUCTIONS_START.len();
            cursor = joined[body..]
                .find(INSTRUCTIONS_END)
                .map_or(joined.len(), |end| body + end + INSTRUCTIONS_END.len());
            frames.push(start..cursor);
        }
        if frames.is_empty() {
            continue;
        }
        let mut frames = frames.iter().peekable();
        let mut start = 0;
        for message in group {
            let end = start + message.text.len();
            let mut cursor = start;
            let mut visible = String::new();
            while let Some(frame) = frames.peek().filter(|frame| frame.start < end) {
                if cursor < frame.start {
                    visible.push_str(&joined[cursor..frame.start]);
                }
                cursor = frame.end.min(end);
                if frame.end > end {
                    break;
                }
                frames.next();
            }
            visible.push_str(&joined[cursor..end]);
            message.text = visible;
            start = end;
        }
    }
    messages.retain(|message| !message.text.is_empty());
}

pub(crate) enum TextTracker {
    Segmented {
        active: Option<(ItemId, String)>,
        total: String,
    },
    Accumulated {
        item: Option<ItemId>,
        total: String,
    },
}

impl Default for TextTracker {
    fn default() -> Self {
        Self::Accumulated {
            item: None,
            total: String::new(),
        }
    }
}

impl TextTracker {
    pub(crate) const fn segmented() -> Self {
        Self::Segmented {
            active: None,
            total: String::new(),
        }
    }

    pub(crate) fn push(&mut self, text: &str) -> ItemId {
        let new_id = || ItemId::new(uuid::Uuid::new_v4().to_string());
        match self {
            Self::Segmented { active, total } => {
                let (id, accumulated) = active.get_or_insert_with(|| (new_id(), String::new()));
                accumulated.push_str(text);
                total.push_str(text);
                id.clone()
            }
            Self::Accumulated { item, total } => {
                total.push_str(text);
                item.get_or_insert_with(new_id).clone()
            }
        }
    }

    pub(crate) fn boundary(&mut self, status: CompletionStatus) -> Option<(ItemId, TextEvent)> {
        match self {
            Self::Segmented { active, .. } => active.take().map(|(id, text)| {
                (
                    id,
                    TextEvent {
                        text,
                        completion_status: Some(status),
                    },
                )
            }),
            Self::Accumulated { item, .. } => {
                *item = None;
                None
            }
        }
    }

    pub(crate) fn result(self) -> String {
        match self {
            Self::Segmented { total, .. } | Self::Accumulated { total, .. } => total,
        }
    }
}

pub(crate) fn session_title(value: &Value) -> Option<Event> {
    let title = value["title"].as_str()?.trim();
    if title.is_empty() {
        return None;
    }

    Some(Event::SessionTitle(vertebrae_core::session::SessionTitle {
        title: title.to_owned(),
    }))
}

pub(crate) fn update(value: &Value) -> Option<(Event, UpdateSemantics)> {
    match value["sessionUpdate"].as_str()? {
        "agent_message_chunk" if value["content"]["type"] == "text" => Some((
            Event::Text(TextEvent {
                text: value["content"]["text"]
                    .as_str()
                    .filter(|text| !text.is_empty())?
                    .to_owned(),
                completion_status: None,
            }),
            UpdateSemantics::Delta,
        )),
        _ => session_snapshot(value).map(|event| (event, UpdateSemantics::Snapshot)),
    }
}

pub(crate) fn session_snapshot(value: &Value) -> Option<Event> {
    match value["sessionUpdate"].as_str()? {
        "session_info_update" => session_title(value),
        "usage_update" => {
            let size = value["size"].as_u64().filter(|size| *size > 0)?;
            let used = value["used"].as_u64()?;
            Some(Event::Usage(UsageEvent {
                turn_delta: None,
                session_snapshot: Some(SessionUsage {
                    context_tokens: Some(used),
                    context_window: Some(size),
                    ..Default::default()
                }),
            }))
        }
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct ToolCalls(HashMap<String, ToolCall>);

struct ToolCall {
    name: String,
    summary: Option<String>,
    input: Value,
    output: Option<Value>,
    status: ToolStatus,
}

impl ToolCalls {
    pub(crate) fn update(&mut self, value: &Value) -> Option<Vec<(Event, UpdateSemantics)>> {
        if !matches!(
            value["sessionUpdate"].as_str()?,
            "tool_call" | "tool_call_update"
        ) {
            return None;
        }
        let id = value["toolCallId"].as_str()?;
        let first = !self.0.contains_key(id);
        let call = self.0.entry(id.to_owned()).or_insert_with(|| ToolCall {
            name: "Agent tool".to_owned(),
            summary: None,
            input: json!({}),
            output: None,
            status: ToolStatus::Started,
        });

        let (changed, output_changed, previous_status) = call.apply_update(value, first);
        let tool_call_id = ToolCallId::new(id);
        let mut events = Vec::new();
        if changed || (call.status != previous_status && !call.status.is_terminal()) {
            events.push((
                Event::ToolCall(call.to_event(tool_call_id.clone())),
                UpdateSemantics::Snapshot,
            ));
        }
        if call.status.is_terminal() && (first || call.status != previous_status || output_changed)
        {
            events.push((
                Event::ToolOutput(ToolOutputEvent {
                    tool_call_id,
                    output: call.output.clone().unwrap_or_else(|| json!("")),
                    status: call.status,
                    content_semantics: UpdateSemantics::Snapshot,
                }),
                UpdateSemantics::Snapshot,
            ));
        }
        Some(events)
    }
}

impl ToolCall {
    fn apply_update(&mut self, value: &Value, first: bool) -> (bool, bool, ToolStatus) {
        let name = value["name"].as_str().or_else(|| {
            (self.name == "Agent tool")
                .then(|| value["kind"].as_str())
                .flatten()
        });
        let mut changed = first;
        if let Some(name) = name {
            changed |= self.name != name;
            self.name = name.to_owned();
        }
        if let Some(title) = value["title"]
            .as_str()
            .filter(|title| !title.trim().is_empty())
        {
            changed |= self.summary.as_deref() != Some(title);
            self.summary = Some(title.to_owned());
        }
        if let Some(input) = value.get("rawInput").filter(|input| !input.is_null()) {
            changed |= &self.input != input;
            self.input = input.clone();
        }

        let output = tool_output(value);
        let output_changed = output
            .as_ref()
            .is_some_and(|output| self.output.as_ref() != Some(output));
        if let Some(output) = output {
            self.output = Some(output);
        }

        let previous_status = self.status;
        self.status = match value["status"].as_str() {
            Some("completed") => ToolStatus::Completed,
            Some("failed") => ToolStatus::Failed,
            Some("in_progress") => ToolStatus::Running,
            _ => self.status,
        };
        (changed, output_changed, previous_status)
    }

    fn to_event(&self, tool_call_id: ToolCallId) -> ToolCallEvent {
        ToolCallEvent {
            tool_call_id,
            name: self.name.clone(),
            summary: self.input["toolSummary"]
                .as_str()
                .map(str::trim)
                .filter(|summary| !summary.is_empty())
                .map(str::to_owned)
                .or_else(|| self.summary.clone()),
            input: self.input.clone(),
            status: self.status,
        }
    }
}

fn tool_output(value: &Value) -> Option<Value> {
    if let Some(content) = value["content"]
        .as_array()
        .filter(|content| !content.is_empty())
    {
        let text: Vec<_> = content
            .iter()
            .filter_map(|block| {
                (block["type"] == "content" && block["content"]["type"] == "text")
                    .then(|| block["content"]["text"].as_str())
                    .flatten()
            })
            .collect();
        return Some(if text.len() == content.len() {
            json!(text.join("\n"))
        } else {
            json!(content)
        });
    }
    value
        .get("rawOutput")
        .filter(|output| !output.is_null())
        .cloned()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionOption {
    option_id: String,
    name: String,
    #[serde(rename = "_meta")]
    metadata: Option<Value>,
}

pub(crate) fn permission(
    params: &Value,
    correlation: &EventCorrelation,
) -> Option<ControlRequestEnvelope> {
    let options = permission_options(&params["options"])?;
    let tool = &params["toolCall"];
    let title = tool["title"].as_str().unwrap_or("Agent tool");
    let fixed_choice = tool["toolCallId"]
        .as_str()
        .is_some_and(|id| id.starts_with("interaction_"));
    let question = UserQuestion {
        id: "permission".into(),
        prompt: title.to_owned(),
        header: Some(
            if fixed_choice {
                "Question"
            } else {
                "Agent permission"
            }
            .into(),
        ),
        options,
        multiple: false,
        free_form: false,
    };

    Some(ControlRequestEnvelope {
        request_id: ControlRequestId::new(uuid::Uuid::new_v4().to_string()),
        session_id: correlation.session_id.clone(),
        turn_id: correlation.turn_id.clone(),
        thread_id: correlation.thread_id.clone(),
        is_root: Some(true),
        request: ControlRequest::UserQuestion {
            questions: vec![question],
        },
        presentation: Some(ControlPresentation {
            question_presentation: Some(if fixed_choice {
                vertebrae_core::session::QuestionPresentation::FixedChoice
            } else {
                vertebrae_core::session::QuestionPresentation::Approval
            }),
            ..Default::default()
        }),
        timeout_ms: None,
        automatic_resolution: None,
    })
}

fn permission_options(raw: &Value) -> Option<Vec<QuestionOption>> {
    let options: Vec<PermissionOption> = serde_json::from_value(raw.clone()).ok()?;
    let mut ids = HashSet::new();
    if options.is_empty()
        || options.iter().any(|option| {
            option.option_id.is_empty()
                || option.name.trim().is_empty()
                || !ids.insert(&option.option_id)
        })
    {
        return None;
    }

    let mut names = HashSet::new();
    let disambiguate = options.iter().any(|option| !names.insert(&option.name));
    Some(
        options
            .into_iter()
            .enumerate()
            .map(|(index, option)| QuestionOption {
                id: option.option_id,
                label: if disambiguate {
                    format!("{}. {}", index + 1, option.name)
                } else {
                    option.name
                },
                description: option
                    .metadata
                    .as_ref()
                    .and_then(|metadata| metadata.pointer("/agy.security.warning/message"))
                    .and_then(Value::as_str)
                    .map(|message| message.chars().take(512).collect()),
            })
            .collect(),
    )
}

pub(crate) fn permission_response(
    id: &Value,
    request: &ControlRequestEnvelope,
    options: &Value,
    resolution: Option<ControlResolution>,
) -> Value {
    let selected = resolution
        .filter(|resolution| resolution.request_id == request.request_id)
        .and_then(|resolution| resolution.decision)
        .and_then(|decision| match (&request.request, decision) {
            (
                ControlRequest::UserQuestion { questions },
                ControlDecision::QuestionsAnswered(answers),
            ) => {
                let question = questions.first()?;
                let answer = answers
                    .iter()
                    .find(|answer| answer.question_id == question.id)?;
                question
                    .options
                    .iter()
                    .find(|option| answer.selected_option_ids.as_slice() == [option.id.as_str()])
                    .map(|option| option.id.clone())
            }
            (ControlRequest::UserQuestion { .. }, ControlDecision::AllowOnce) => {
                option_of_kind(options, &["allow_once", "allow_always"])
            }
            (ControlRequest::UserQuestion { .. }, ControlDecision::AllowForSession) => {
                option_of_kind(options, &["allow_always", "allow_once"])
            }
            (ControlRequest::UserQuestion { .. }, ControlDecision::Deny) => {
                option_of_kind(options, &["reject_once", "reject_always"])
            }
            _ => None,
        });
    let outcome = selected.map_or_else(
        || json!({"outcome":"cancelled"}),
        |option_id| json!({"outcome":"selected", "optionId":option_id}),
    );
    json!({"jsonrpc":"2.0", "id":id, "result":{"outcome":outcome}})
}

pub(crate) fn option_of_kind(options: &Value, kinds: &[&str]) -> Option<String> {
    let options = options.as_array()?;

    kinds.iter().find_map(|kind| {
        options
            .iter()
            .find(|option| option["kind"] == *kind)
            .and_then(|option| option["optionId"].as_str())
            .map(str::to_owned)
    })
}

pub(crate) fn cancel_permission(id: &Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "result":{"outcome":{"outcome":"cancelled"}}})
}

#[cfg(test)]
mod tool_tests {
    use super::*;

    #[test]
    fn tool_updates_preserve_the_latest_title_and_prior_output() {
        let mut calls = ToolCalls::default();
        let initial = calls
            .update(&json!({
                "sessionUpdate": "tool_call", "toolCallId": "tool",
                "name": "read_file", "title": "Reading config"
            }))
            .unwrap();
        assert!(matches!(&initial[0].0, Event::ToolCall(call)
            if call.name == "read_file" && call.summary.as_deref() == Some("Reading config")));

        let progress = calls
            .update(&json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "tool",
                "title": "short title", "rawInput": {"toolSummary": "Read config"}, "status": "in_progress",
                "content": [{"type":"content", "content":{"type":"text", "text":"loaded"}}]
            }))
            .unwrap();
        assert!(matches!(&progress[..], [(Event::ToolCall(call), _)]
            if call.name == "read_file" && call.summary.as_deref() == Some("Read config")));

        let completion = calls
            .update(&json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "tool", "status": "completed"
            }))
            .unwrap();
        assert!(matches!(&completion[..], [(Event::ToolOutput(output), _)]
            if output.output == "loaded" && output.status == ToolStatus::Completed));
    }
}
