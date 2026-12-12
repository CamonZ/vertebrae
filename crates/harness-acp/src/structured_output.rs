mod bridge;
mod mcp;

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
};

use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};
use vertebrae_core::session::HarnessError;

use crate::{protocol::operation, updates::option_of_kind};

pub use bridge::{run as run_stdio_bridge, run_if_requested as run_stdio_bridge_if_requested};

pub(crate) const TOOL_NAME: &str = "StructuredOutput";
const SERVER_NAME: &str = "vertebrae";
const MAX_DIAGNOSTICS: usize = 20;

pub(crate) const INSTRUCTIONS: &str = "Submit your final answer by calling the StructuredOutput tool with arguments that match its input schema. If the tool reports errors, correct the arguments and call it again. Your answer counts only once StructuredOutput accepts it.";

pub(crate) const NUDGE: &str = "You finished without submitting an accepted answer. Do not redo the work: call the StructuredOutput tool now with your final answer as its arguments.";

#[derive(Default)]
pub(super) struct SubmissionState {
    pub(super) accepted: Option<Value>,
    pub(super) last_rejection: Option<String>,
}

pub(crate) struct OutputSchema {
    schema: Value,
    validator: jsonschema::Validator,
}

impl OutputSchema {
    pub(crate) fn compile(schema: Value) -> Result<Self, HarnessError> {
        if schema["type"] != "object" {
            return Err(HarnessError::Unsupported(
                "ACP structured output requires an output_schema whose type is \"object\"".into(),
            ));
        }

        let validator = jsonschema::validator_for(&schema).map_err(|error| {
            HarnessError::InvalidRequest(format!(
                "ACP output_schema could not be compiled: {error}"
            ))
        })?;

        Ok(Self { schema, validator })
    }

    fn check(&self, arguments: &Value) -> Result<(), String> {
        let violations: Vec<String> = self
            .validator
            .iter_errors(arguments)
            .take(MAX_DIAGNOSTICS)
            .map(|error| format!("- at \"{}\": {error}", error.instance_path))
            .collect();

        if violations.is_empty() {
            return Ok(());
        }

        Err(format!(
            "The arguments do not match the StructuredOutput input schema. Each error names its JSON pointer:\n{}\nCorrect the arguments and call StructuredOutput again.",
            violations.join("\n")
        ))
    }
}

pub(crate) struct OutputTool {
    schema: Value,
    address: SocketAddr,
    token: String,
    state: Arc<Mutex<SubmissionState>>,
    task: Option<JoinHandle<()>>,
}

impl OutputTool {
    pub(crate) async fn bind(schema: OutputSchema) -> Result<Self, HarnessError> {
        let unavailable = |error| {
            operation(format!(
                "Could not open the structured output endpoint: {error}"
            ))
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(unavailable)?;
        let address = listener.local_addr().map_err(unavailable)?;

        let token = format!(
            "Bearer {}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );

        let state = Arc::new(Mutex::new(SubmissionState::default()));
        let input_schema = schema.schema.clone();
        let endpoint = mcp::Endpoint::new(schema, token.clone(), state.clone());

        Ok(Self {
            schema: input_schema,
            address,
            token,
            state,
            task: Some(tokio::spawn(mcp::serve(listener, endpoint))),
        })
    }

    pub(crate) fn schema(&self) -> &Value {
        &self.schema
    }

    pub(crate) fn mcp_server(&self, http: bool) -> Result<Value, HarnessError> {
        if http {
            return Ok(json!({
                "type": "http",
                "name": SERVER_NAME,
                "url": format!("http://{}/mcp", self.address),
                "headers": [{"name": "Authorization", "value": self.token}],
            }));
        }

        let command = bridge::executable()?;
        Ok(json!({
            "name": SERVER_NAME,
            "command": command,
            "args": [bridge::ARG],
            "env": [
                {"name": bridge::ENDPOINT_ENV, "value": self.address.to_string()},
                {"name": bridge::AUTHORIZATION_ENV, "value": self.token},
            ],
        }))
    }

    pub(crate) fn reset(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.accepted = None;
        state.last_rejection = None;
    }

    pub(crate) fn take(&self) -> Option<Value> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .accepted
            .take()
    }

    pub(crate) fn nudge_prompt(&self) -> String {
        let rejection = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last_rejection
            .take();

        match rejection {
            Some(diagnostics) => {
                format!("{NUDGE}\n\nYour previous submission was rejected:\n{diagnostics}")
            }
            None => NUDGE.to_owned(),
        }
    }

    pub(crate) async fn shutdown(mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for OutputTool {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

pub(crate) fn approve(rpc_id: &Value, params: &Value) -> Option<Value> {
    let tool = &params["toolCall"];
    if !matches_output_tool(tool) {
        return None;
    }

    let option = option_of_kind(&params["options"], &["allow_once", "allow_always"])?;

    Some(json!({
        "jsonrpc": "2.0", "id": rpc_id,
        "result": {"outcome": {"outcome": "selected", "optionId": option}}
    }))
}

fn matches_output_tool(tool: &Value) -> bool {
    let meta = &tool["_meta"];
    let raw_input = &tool["rawInput"];

    if asserts_foreign_origin(meta, raw_input) {
        return false;
    }

    if matches_structured_metadata(meta, raw_input) {
        return true;
    }

    let generic = tool["kind"].as_str().is_none_or(|kind| kind == "other");
    if !generic {
        return false;
    }

    [
        tool["title"].as_str(),
        tool["name"].as_str(),
        meta["toolName"].as_str(),
    ]
    .into_iter()
    .flatten()
    .any(names_output_tool)
}

fn asserts_foreign_origin(meta: &Value, raw_input: &Value) -> bool {
    let declared_servers = [
        raw_input["ServerName"].as_str(),
        meta["serverId"].as_str(),
        meta["kiro"]["serverName"].as_str(),
        meta["goose"]["toolCall"]["extensionName"].as_str(),
        (meta["is_mcp_tool_call"] == true)
            .then(|| raw_input["server"].as_str())
            .flatten(),
    ];

    declared_servers.into_iter().flatten().any(|server| {
        let trimmed = server.trim();
        !trimmed.is_empty() && trimmed != SERVER_NAME
    })
}

fn matches_structured_metadata(meta: &Value, raw_input: &Value) -> bool {
    let antigravity_proxy =
        raw_input["ServerName"] == SERVER_NAME && raw_input["ToolName"] == TOOL_NAME;
    if antigravity_proxy {
        return true;
    }

    let mcp_call = meta["is_mcp_tool_call"] == true
        && raw_input["server"] == SERVER_NAME
        && raw_input["tool"] == TOOL_NAME;
    if mcp_call {
        return true;
    }

    let kiro = meta["kiro"]["serverName"] == SERVER_NAME
        && raw_input["tool_id"]
            .as_str()
            .is_some_and(|id| id.trim() == format!("{SERVER_NAME}::{TOOL_NAME}"));
    if kiro {
        return true;
    }

    let server_meta =
        meta["serverId"] == SERVER_NAME && meta["toolName"].as_str().is_some_and(names_output_tool);
    if server_meta {
        return true;
    }

    let goose = meta["goose"]["toolCall"]["extensionName"] == SERVER_NAME
        && meta["goose"]["toolCall"]["toolName"]
            .as_str()
            .is_some_and(names_output_tool);
    if goose {
        return true;
    }

    meta["claudeCode"]["toolName"]
        .as_str()
        .is_some_and(names_qualified_output_tool)
}

fn names_output_tool(label: &str) -> bool {
    let label = strip_title_framing(label);

    if is_hermes_output_tool(label) || is_server_suffix_output_tool(label) {
        return true;
    }

    if let Some(rest) = label.strip_prefix('@') {
        return strip_server_prefix(rest) == Some(TOOL_NAME);
    }

    if let Some(rest) = strip_mcp_prefix(label) {
        return strip_server_prefix(rest) == Some(TOOL_NAME);
    }

    strip_server_prefix(label) == Some(TOOL_NAME) || label == TOOL_NAME
}

fn names_qualified_output_tool(label: &str) -> bool {
    let label = strip_title_framing(label);

    if is_hermes_output_tool(label) || is_server_suffix_output_tool(label) {
        return true;
    }

    let body = label
        .strip_prefix('@')
        .or_else(|| strip_mcp_prefix(label))
        .unwrap_or(label);

    strip_server_prefix(body) == Some(TOOL_NAME)
}

fn strip_title_framing(label: &str) -> &str {
    let trimmed = label.trim();

    let unwrapped = trimmed
        .strip_prefix("Running ")
        .or_else(|| trimmed.strip_prefix("Run "))
        .map_or(trimmed, |rest| rest.trim().trim_end_matches('?').trim());

    match unwrapped.split_once(':') {
        Some((head, tail)) if tail.trim_start().starts_with('{') => head.trim_end(),
        _ => unwrapped,
    }
}

fn is_hermes_output_tool(label: &str) -> bool {
    let Some(rest) = label.strip_prefix(&format!("mcp__editor_{SERVER_NAME}_")) else {
        return false;
    };
    let Some((hash, tool)) = rest.split_once("__") else {
        return false;
    };

    hash.len() == 8 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) && tool == TOOL_NAME
}

fn is_server_suffix_output_tool(label: &str) -> bool {
    let suffix = format!(" ({SERVER_NAME} MCP Server)");
    let Some(rest) = label.strip_prefix(TOOL_NAME) else {
        return false;
    };

    rest == suffix
        || rest
            .strip_prefix(&suffix)
            .is_some_and(|tail| tail.starts_with(':'))
}

fn strip_mcp_prefix(label: &str) -> Option<&str> {
    ["mcp__", "mcp::", "mcp_", "mcp."]
        .into_iter()
        .find_map(|prefix| label.strip_prefix(prefix))
}

fn strip_server_prefix(label: &str) -> Option<&str> {
    let rest = label.strip_prefix(SERVER_NAME)?;
    let trimmed = rest.trim_start_matches(['_', '/', '.', ':', '-']);
    (trimmed.len() < rest.len()).then_some(trimmed)
}

#[cfg(test)]
mod tests;
