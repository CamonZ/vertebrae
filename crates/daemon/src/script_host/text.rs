use rhai::{Dynamic, INT, Map, Module};
use vertebrae_worktree_changes::excerpt;

use super::string_argument;
use crate::script_worker::HostError;

pub(super) const NAMESPACE: &str = "vtb::text";

pub(super) fn module() -> Module {
    let mut module = Module::new();

    module.set_native_fn("truncate_bytes", |text: Dynamic, max_bytes: Dynamic| {
        truncate_bytes(text, max_bytes)
            .map_err(|error| error.in_function("vtb::text::truncate_bytes").into())
    });

    module
}

fn truncate_bytes(text: Dynamic, max_bytes: Dynamic) -> Result<Map, HostError> {
    let text = string_argument(text, "Text")?;
    let max_bytes = byte_count(max_bytes)?;

    let (kept, cut_short) = excerpt::cut(&text, max_bytes);

    let mut result = Map::new();
    result.insert("text".into(), kept.into());
    result.insert("cut_short".into(), cut_short.into());

    Ok(result)
}

fn byte_count(value: Dynamic) -> Result<usize, HostError> {
    let type_name = value.type_name();
    let number: INT = value.as_int().map_err(|_| {
        HostError::invalid(format!("max_bytes must be an integer, got {type_name}"))
    })?;

    usize::try_from(number)
        .map_err(|_| HostError::invalid(format!("max_bytes must not be negative, got {number}")))
}

#[cfg(test)]
mod tests;
