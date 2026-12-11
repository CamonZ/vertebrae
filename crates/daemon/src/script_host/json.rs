use rhai::{Dynamic, Module};
use serde::Serialize;
use serde_json::Value;

use super::bounded_string;
use crate::output_validator::{CompiledSchema, extract_fenced_json};
use crate::script_worker::{HostError, json_to_rhai, rhai_to_json};

pub(super) const NAMESPACE: &str = "vtb::json";
const MAX_VALUE_BYTES: usize = 1024 * 1024;
const MAX_SCHEMA_BYTES: usize = 64 * 1024;
const MAX_TEXT_BYTES: usize = 1024 * 1024;

pub(super) fn module() -> Module {
    let mut module = Module::new();

    module.set_native_fn("validate", |value: Dynamic, schema: Dynamic| {
        validate(&value, &schema).map_err(|error| error.in_function("vtb::json::validate").into())
    });
    module.set_native_fn("extract", |text: Dynamic| {
        extract(text).map_err(|error| error.in_function("vtb::json::extract").into())
    });

    module
}

#[derive(Serialize)]
struct Report {
    ok: bool,
    errors: Vec<Violation>,
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Violation {
    path: String,
    message: String,
}

fn validate(value: &Dynamic, schema: &Dynamic) -> Result<Dynamic, HostError> {
    let instance = json_argument(value, "Value", MAX_VALUE_BYTES)?;
    let schema = json_argument(schema, "Schema", MAX_SCHEMA_BYTES)?;

    let compiled = CompiledSchema::compile(&schema)
        .map_err(|error| HostError::invalid(format!("Invalid JSON Schema: {error}")))?;

    let mut errors: Vec<Violation> = compiled
        .violations(&instance)
        .into_iter()
        .map(|error| Violation {
            path: error.instance_path,
            message: error.message,
        })
        .collect();
    errors.sort();
    errors.dedup();

    let report = Report {
        ok: errors.is_empty(),
        errors,
    };

    rhai::serde::to_dynamic(report)
        .map_err(|error| HostError::invalid(format!("Could not return the report: {error}")))
}

fn extract(text: Dynamic) -> Result<Dynamic, HostError> {
    let text = bounded_string(text, "Text", MAX_TEXT_BYTES)?;

    let parsed = match serde_json::from_str::<Value>(text.trim()) {
        Ok(parsed) => parsed,
        Err(_) => fenced(&text)?,
    };

    json_to_rhai(&parsed, "").map_err(HostError::invalid)
}

fn fenced(text: &str) -> Result<Value, HostError> {
    let block = extract_fenced_json(text).ok_or_else(|| {
        HostError::invalid("Text is neither JSON nor prose holding a ```json fenced block")
    })?;

    serde_json::from_str(block).map_err(|error| {
        HostError::invalid(format!(
            "The ```json fenced block is not valid JSON: {error}"
        ))
    })
}

fn json_argument(value: &Dynamic, what: &str, max_bytes: usize) -> Result<Value, HostError> {
    let json =
        rhai_to_json(value).map_err(|error| HostError::invalid(format!("{what} {error}")))?;

    let size = serde_json::to_vec(&json)
        .map_err(|error| HostError::invalid(format!("{what} is not JSON: {error}")))?
        .len();
    if size > max_bytes {
        return Err(HostError::invalid(format!(
            "{what} exceeds the {max_bytes}-byte limit as JSON"
        )));
    }

    Ok(json)
}

#[cfg(test)]
mod tests;
