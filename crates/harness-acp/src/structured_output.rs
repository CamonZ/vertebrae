mod mcp;

use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex, PoisonError},
};

use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};
use vertebrae_core::session::HarnessError;

use crate::{protocol::operation, updates::option_of_kind};

pub(crate) const TOOL_NAME: &str = "StructuredOutput";
const SERVER_NAME: &str = "vertebrae";
const MAX_DIAGNOSTICS: usize = 20;

pub(crate) const INSTRUCTIONS: &str = "Submit your final answer by calling the StructuredOutput tool with arguments that match its input schema. If the tool reports errors, correct the arguments and call it again. Your answer counts only once StructuredOutput accepts it.";

pub(crate) const NUDGE: &str = "You finished without submitting your answer. Call the StructuredOutput tool now with your final answer as its arguments.";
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
    server: Value,
    submission: Arc<Mutex<Option<Value>>>,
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
        let server = json!({
            "type": "http",
            "name": SERVER_NAME,
            "url": format!("http://{address}/mcp"),
            "headers": [{"name": "Authorization", "value": token}],
        });

        let submission = Arc::new(Mutex::new(None));
        let input_schema = schema.schema.clone();
        let endpoint = mcp::Endpoint::new(schema, token, submission.clone());

        Ok(Self {
            schema: input_schema,
            server,
            submission,
            task: Some(tokio::spawn(mcp::serve(listener, endpoint))),
        })
    }

    pub(crate) fn schema(&self) -> &Value {
        &self.schema
    }

    pub(crate) fn mcp_server(&self) -> &Value {
        &self.server
    }
    pub(crate) fn take(&self) -> Option<Value> {
        self.submission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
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
    let generic = tool["kind"].as_str().is_none_or(|kind| kind == "other");
    let named = ["title", "name"]
        .into_iter()
        .filter_map(|field| tool[field].as_str())
        .any(names_output_tool);
    let addressed =
        tool["rawInput"]["ServerName"] == SERVER_NAME && tool["rawInput"]["ToolName"] == TOOL_NAME;
    if !(generic && named || addressed) {
        return None;
    }

    let option = option_of_kind(&params["options"], &["allow_once", "allow_always"])?;

    Some(json!({
        "jsonrpc": "2.0", "id": rpc_id,
        "result": {"outcome": {"outcome": "selected", "optionId": option}}
    }))
}

fn names_output_tool(label: &str) -> bool {
    let label = label.trim();
    let label = label.strip_prefix("mcp__").unwrap_or(label);
    let label = label.strip_prefix(SERVER_NAME).map_or(label, |rest| {
        rest.trim_start_matches(['_', '/', '.', ':', '-'])
    });

    label == TOOL_NAME
}

#[cfg(test)]
mod tests;
