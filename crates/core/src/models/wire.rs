//! Serde field decoders that let the core models read Sacrum's GraphQL and
//! WebSocket payloads directly, in addition to their own serialized shape.
//!
//! Sacrum renders some fields differently from the core models (nullable
//! scalars, JSON values where the core keeps a string, numeric strings, free
//! form status strings). These decoders absorb those differences so the models
//! need no separate wire DTO layer.

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::HashMap;

use super::execution::ExecutionStatus;
use super::task::Level;

/// Decode `null` as the type's default value.
pub(super) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Decode an empty string as absent.
pub(super) fn non_empty_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.filter(|value| !value.is_empty()))
}

pub(super) fn non_empty_id<'de, D, K>(deserializer: D) -> Result<Option<crate::Id<K>>, D::Error>
where
    D: Deserializer<'de>,
{
    non_empty_string(deserializer)?
        .map(|value| value.parse().map_err(serde::de::Error::custom))
        .transpose()
}

/// Decode any JSON value as a string: strings stay verbatim and every other
/// value is JSON-encoded.
pub(super) fn json_as_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<Value>::deserialize(deserializer)?.map(|value| {
        if let Value::String(text) = value {
            text
        } else {
            value.to_string()
        }
    }))
}

/// Decode a JSON object as a string map, keeping only its string values.
pub(super) fn string_map<'de, D>(deserializer: D) -> Result<HashMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    let Some(Value::Object(fields)) = Option::<Value>::deserialize(deserializer)? else {
        return Ok(HashMap::new());
    };
    Ok(fields
        .into_iter()
        .filter_map(|(key, value)| {
            if let Value::String(text) = value {
                Some((key, text))
            } else {
                None
            }
        })
        .collect())
}

/// Decode a number that may arrive as a JSON number or a numeric string
/// (Sacrum renders decimals as strings).
pub(super) fn number_or_string<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumberOrString {
        Number(f64),
        String(String),
    }

    match Option::<NumberOrString>::deserialize(deserializer)? {
        None => Ok(None),
        Some(NumberOrString::Number(number)) => Ok(Some(number)),
        Some(NumberOrString::String(text)) => text
            .parse::<f64>()
            .map(Some)
            .map_err(|_| serde::de::Error::custom(format!("cannot parse '{text}' as f64"))),
    }
}

fn parsed_string<'de, D, T>(
    deserializer: D,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.and_then(|value| parse(&value)))
}

/// A task level. Sacrum's GraphQL level is a nullable string, and a null
/// level is a task; an unrecognised level is an error.
pub(crate) fn level<'de, D>(deserializer: D) -> Result<Level, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<Level>::deserialize(deserializer)?.unwrap_or(Level::Task))
}

/// A step execution status. Sacrum's status is a free string that includes
/// states the core model does not distinguish; those read as in progress.
pub(super) fn execution_status<'de, D>(deserializer: D) -> Result<ExecutionStatus, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(parsed_string(deserializer, ExecutionStatus::parse)?.unwrap_or(ExecutionStatus::InProgress))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Probe {
        #[serde(default, deserialize_with = "json_as_string")]
        json: Option<String>,
        #[serde(default, deserialize_with = "number_or_string")]
        number: Option<f64>,
        #[serde(default, deserialize_with = "string_map")]
        map: HashMap<String, String>,
        #[serde(default, deserialize_with = "null_as_default")]
        count: i32,
        #[serde(default, deserialize_with = "non_empty_string")]
        text: Option<String>,
    }

    fn probe(value: Value) -> Probe {
        serde_json::from_value(value).expect("probe decodes")
    }

    #[test]
    fn json_as_string_keeps_strings_and_encodes_other_values() {
        assert_eq!(
            probe(serde_json::json!({"json": "plain"})).json.as_deref(),
            Some("plain")
        );
        assert_eq!(
            probe(serde_json::json!({"json": {"a": 1}})).json.as_deref(),
            Some(r#"{"a":1}"#)
        );
        assert_eq!(probe(serde_json::json!({"json": null})).json, None);
    }

    #[test]
    fn number_or_string_accepts_both_forms() {
        assert_eq!(
            probe(serde_json::json!({"number": 0.05})).number,
            Some(0.05)
        );
        assert_eq!(
            probe(serde_json::json!({"number": "1.25"})).number,
            Some(1.25)
        );
        assert_eq!(probe(serde_json::json!({"number": null})).number, None);
        assert!(serde_json::from_value::<Probe>(serde_json::json!({"number": "nope"})).is_err());
    }

    #[test]
    fn string_map_keeps_only_string_values() {
        let map = probe(serde_json::json!({"map": {"a": "x", "b": 2}})).map;
        assert_eq!(map.len(), 1);
        assert_eq!(map.get("a").map(String::as_str), Some("x"));
        assert!(probe(serde_json::json!({"map": null})).map.is_empty());
    }

    #[derive(Debug, Deserialize)]
    struct LevelProbe {
        #[serde(deserialize_with = "level")]
        level: Level,
    }

    #[test]
    fn level_reads_null_as_task_and_rejects_unknown_levels() {
        let decode = |value: Value| serde_json::from_value::<LevelProbe>(value);
        assert_eq!(
            decode(serde_json::json!({"level": "epic"})).unwrap().level,
            Level::Epic
        );
        assert_eq!(
            decode(serde_json::json!({"level": null})).unwrap().level,
            Level::Task
        );
        assert!(decode(serde_json::json!({"level": "saga"})).is_err());
        assert!(decode(serde_json::json!({})).is_err());
    }

    #[test]
    fn null_and_empty_values_read_as_absent() {
        let decoded = probe(serde_json::json!({"count": null, "text": ""}));
        assert_eq!(decoded.count, 0);
        assert_eq!(decoded.text, None);
    }
}
