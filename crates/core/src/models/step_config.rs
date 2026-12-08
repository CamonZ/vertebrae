//! The `step_type`-specific configuration carried by workflow steps.

use super::agent::AgentConfig;
use super::step::{SessionDirective, StepType};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Current version of every step config variant.
pub const STEP_CONFIG_VERSION: i32 = 1;

fn step_config_version() -> i32 {
    STEP_CONFIG_VERSION
}

/// Current version of the `human_input` config, which split `instructions`
/// into `role` and `question`.
pub const HUMAN_INPUT_CONFIG_VERSION: i32 = 2;

fn human_input_config_version() -> i32 {
    HUMAN_INPUT_CONFIG_VERSION
}

/// Config of an `llm_inference` step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LlmInferenceConfig {
    #[serde(default = "step_config_version")]
    pub version: i32,
    /// Prompt sent to the agent when executing this step
    #[serde(default)]
    pub prompt: Option<String>,
    /// JSON Schema describing the expected output of this step
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
    /// Agent file paths
    #[serde(default, deserialize_with = "null_as_default")]
    pub agents: Vec<String>,
    /// Skill names
    #[serde(default, deserialize_with = "null_as_default")]
    pub skills: Vec<String>,
    /// Agent configuration
    #[serde(default, deserialize_with = "null_as_default")]
    pub agent_config: AgentConfig,
}

impl Default for LlmInferenceConfig {
    fn default() -> Self {
        Self {
            version: STEP_CONFIG_VERSION,
            prompt: None,
            output_schema: None,
            agents: Vec::new(),
            skills: Vec::new(),
            agent_config: AgentConfig::default(),
        }
    }
}

/// Config of a `structured_inference` step. Sacrum requires every field on
/// create; they stay optional here so partial payloads decode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StructuredInferenceConfig {
    #[serde(default = "step_config_version")]
    pub version: i32,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Input sent to the provider: a string, object, or array that may hold
    /// `{{ dotted.path }}` references Sacrum resolves at dispatch
    #[serde(default)]
    pub state: Option<serde_json::Value>,
    /// Provider-shaped questions Sacrum resolves and validates for this step.
    #[serde(default)]
    pub questions: Option<serde_json::Value>,
}

impl Default for StructuredInferenceConfig {
    fn default() -> Self {
        Self {
            version: STEP_CONFIG_VERSION,
            provider: None,
            model: None,
            state: None,
            questions: None,
        }
    }
}

/// Provider-independent configuration for a daemon-run Rhai transformation.
/// Definitions contain version, script, and output_schema. Context is a
/// server-written execution snapshot and is never authored by clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(try_from = "ExecuteConfigFields")]
pub struct ExecuteConfig {
    pub version: i32,
    pub script: String,
    /// Complete PromptContext data on a rendered execution; definitions and
    /// unrendered snapshots carry no context. Separate from StepExecution.context.
    #[serde(default)]
    pub context: Option<serde_json::Value>,
    pub output_schema: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecuteConfigFields {
    // Sacrum channel snapshots carry their union discriminator as metadata.
    #[serde(default, rename = "__type__")]
    step_type: Option<String>,
    version: i32,
    script: String,
    #[serde(default)]
    context: Option<serde_json::Value>,
    #[serde(deserialize_with = "required_json_value")]
    output_schema: serde_json::Value,
}

fn required_json_value<'de, D>(deserializer: D) -> Result<serde_json::Value, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer)
}

impl TryFrom<ExecuteConfigFields> for ExecuteConfig {
    type Error = crate::error::ServiceError;

    fn try_from(fields: ExecuteConfigFields) -> Result<Self, Self::Error> {
        if fields
            .step_type
            .as_deref()
            .is_some_and(|kind| kind != "execute")
        {
            return Err(crate::error::ServiceError::validation_failed(
                "config: $.__type__: expected execute config",
            ));
        }
        let config = Self {
            version: fields.version,
            script: fields.script,
            context: fields.context,
            output_schema: fields.output_schema,
        };
        config.validate()?;
        Ok(config)
    }
}

impl ExecuteConfig {
    /// Validate the explicit execute contract without inference constraints.
    pub fn validate(&self) -> crate::error::ServiceResult<()> {
        self.validate_structure()?;
        jsonschema::validator_for(&self.output_schema).map_err(|error| {
            crate::error::ServiceError::validation_failed(format!(
                "config: $.output_schema: invalid JSON Schema: {error}"
            ))
        })?;
        Ok(())
    }

    /// Check bounded config structure without compiling its JSON Schema.
    /// Runtime consumers compile once inside their admitted blocking worker.
    pub fn validate_structure(&self) -> crate::error::ServiceResult<()> {
        use crate::error::ServiceError;

        if self.version != STEP_CONFIG_VERSION {
            return Err(ServiceError::validation_failed(format!(
                "config: $.version: execute requires version {STEP_CONFIG_VERSION}"
            )));
        }
        if self.script.trim().is_empty() {
            return Err(ServiceError::validation_failed(
                "config: $.script: execute requires a non-empty script",
            ));
        }
        if !self.output_schema.is_object() {
            return Err(ServiceError::validation_failed(
                "config: $.output_schema: must be a JSON Schema object",
            ));
        }
        if self
            .context
            .as_ref()
            .is_some_and(|context| !context.is_object())
        {
            return Err(ServiceError::validation_failed(
                "config: $.context: must be a JSON object or null",
            ));
        }
        validate_execute_json_bounds(&self.output_schema, "$.output_schema")?;
        Ok(())
    }

    /// Serialize only authored fields when reusing a read execution snapshot
    /// to create or update a workflow definition.
    pub fn definition_value(&self) -> serde_json::Value {
        serde_json::json!({
            "version": self.version,
            "script": self.script,
            "output_schema": self.output_schema,
        })
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn validate_execute_json_bounds(
    value: &serde_json::Value,
    label: &str,
) -> crate::error::ServiceResult<()> {
    use crate::error::ServiceError;
    let mut pending = vec![(value, 0)];
    while let Some((value, depth)) = pending.pop() {
        if depth > 32 {
            return Err(ServiceError::validation_failed(format!(
                "config: {label}: must have nesting depth at most 32"
            )));
        }
        match value {
            serde_json::Value::Array(items) => {
                if items.len() > 4096 {
                    return Err(ServiceError::validation_failed(format!(
                        "config: {label}: must have at most 4096 entries"
                    )));
                }
                pending.extend(items.iter().map(|value| (value, depth + 1)));
            }
            serde_json::Value::Object(fields) => {
                if fields.len() > 4096 {
                    return Err(ServiceError::validation_failed(format!(
                        "config: {label}: must have at most 4096 entries"
                    )));
                }
                pending.extend(fields.values().map(|value| (value, depth + 1)));
            }
            _ => {}
        }
    }
    let bytes = serde_json::to_vec(value)
        .map_err(|error| ServiceError::validation_failed(format!("config: {label}: {error}")))?;
    if bytes.len() > 1_048_576 {
        return Err(ServiceError::validation_failed(format!(
            "config: {label}: must encode to at most 1048576 bytes"
        )));
    }
    Ok(())
}

/// Config of a `route` step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RouteConfig {
    #[serde(default = "step_config_version")]
    pub version: i32,
    /// Opaque deterministic route configuration owned by Sacrum
    #[serde(default)]
    pub route_config: Option<serde_json::Value>,
}

impl Default for RouteConfig {
    fn default() -> Self {
        Self {
            version: STEP_CONFIG_VERSION,
            route_config: None,
        }
    }
}

/// Config of a `wait_children` step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct WaitChildrenConfig {
    #[serde(default = "step_config_version")]
    pub version: i32,
    /// JSON Schema describing the expected output of this step
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
    /// Fork directive every child run enters with: `{mode: fork, step_id}`
    /// naming an llm_inference step of this workflow. Sacrum rejects any
    /// other mode and a missing `step_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionDirective>,
}

impl Default for WaitChildrenConfig {
    fn default() -> Self {
        Self {
            version: STEP_CONFIG_VERSION,
            output_schema: None,
            session: None,
        }
    }
}

/// Config of a `human_input` step. On a waiting execution `question` is
/// already rendered (`role` is never rendered); attaching an artifact named
/// `artifact` whose body satisfies `output_schema` resolves the gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct HumanInputConfig {
    #[serde(default = "human_input_config_version")]
    pub version: i32,
    /// How the resolving agent behaves and what kind of decision this is;
    /// stored verbatim, `None` means the client's generic role
    #[serde(default)]
    pub role: Option<String>,
    /// Liquid template framing what must be answered and why
    #[serde(default)]
    pub question: Option<String>,
    /// Logical name of the artifact that resolves the gate
    #[serde(default)]
    pub artifact: Option<String>,
    /// JSON Schema the response must satisfy; `None` accepts any response
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
    /// Whether Sacrum accepts the response field by field as a draft. Read
    /// from Sacrum, never authored: it is not serialized, so a read config
    /// reused as a definition stays writable.
    #[serde(default, skip_serializing)]
    pub draftable: bool,
}

impl Default for HumanInputConfig {
    fn default() -> Self {
        Self {
            version: HUMAN_INPUT_CONFIG_VERSION,
            role: None,
            question: None,
            artifact: None,
            output_schema: None,
            draftable: false,
        }
    }
}

/// The response being built field by field on a waiting, draftable
/// `human_input` execution. Sacrum decides what is `missing` and whether the
/// draft is `complete`; clients only report it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct HumanInputDraft {
    pub execution_id: String,
    /// Answered fields by `output_schema` property name.
    #[serde(default)]
    pub values: serde_json::Map<String, serde_json::Value>,
    /// Required properties not yet set.
    #[serde(default)]
    pub missing: Vec<String>,
    /// Values that violate the schema.
    #[serde(default)]
    pub invalid: Vec<HumanInputDraftViolation>,
    /// True when nothing required is missing and the whole draft validates.
    pub complete: bool,
    /// When the draft last changed; `None` before its first change.
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
}

/// A draft value that violates the gate's `output_schema`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct HumanInputDraftViolation {
    /// JSON pointer to the offending value, such as `/approved`; empty for
    /// the whole draft.
    pub path: String,
    pub message: String,
}

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// A step's `step_type`-specific configuration.
///
/// Serializes as the bare config object; the owning step's `step_type` is the
/// discriminator, so deserialization goes through [`StepConfig::from_value`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(untagged)]
pub enum StepConfig {
    LlmInference(Box<LlmInferenceConfig>),
    StructuredInference(StructuredInferenceConfig),
    Execute(ExecuteConfig),
    Route(RouteConfig),
    WaitChildren(WaitChildrenConfig),
    HumanInput(HumanInputConfig),
}

impl StepConfig {
    /// Default config for a new step of `step_type`, or `None` for types
    /// without config or requiring an explicitly supplied execute config.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn default_for(step_type: &StepType) -> Option<Self> {
        match step_type {
            StepType::LlmInference => Some(Self::LlmInference(Box::default())),
            StepType::StructuredInference => Some(Self::StructuredInference(
                StructuredInferenceConfig::default(),
            )),
            StepType::Route => Some(Self::Route(RouteConfig::default())),
            StepType::WaitChildren => Some(Self::WaitChildren(WaitChildrenConfig::default())),
            StepType::HumanInput => Some(Self::HumanInput(HumanInputConfig::default())),
            _ => None,
        }
    }

    /// Decode a config object using the owning step's type.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn from_value(
        step_type: &StepType,
        value: serde_json::Value,
    ) -> Result<Option<Self>, serde_json::Error> {
        if value.is_null() && !matches!(step_type, StepType::Execute) {
            return Ok(None);
        }
        Ok(match step_type {
            StepType::LlmInference => {
                Some(Self::LlmInference(Box::new(serde_json::from_value(value)?)))
            }
            StepType::StructuredInference => {
                Some(Self::StructuredInference(serde_json::from_value(value)?))
            }
            StepType::Execute => Some(Self::Execute(serde_json::from_value(value)?)),
            StepType::Route => Some(Self::Route(serde_json::from_value(value)?)),
            StepType::WaitChildren => Some(Self::WaitChildren(serde_json::from_value(value)?)),
            StepType::HumanInput => Some(Self::HumanInput(serde_json::from_value(value)?)),
            _ => None,
        })
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn prompt(&self) -> Option<&str> {
        match self {
            Self::LlmInference(config) => config.prompt.as_deref(),
            _ => None,
        }
    }

    pub fn output_schema(&self) -> Option<&serde_json::Value> {
        match self {
            Self::LlmInference(config) => config.output_schema.as_ref(),
            Self::WaitChildren(config) => config.output_schema.as_ref(),
            Self::HumanInput(config) => config.output_schema.as_ref(),
            Self::Execute(config) => Some(&config.output_schema),
            Self::StructuredInference(_) | Self::Route(_) => None,
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn structured_inference(&self) -> Option<&StructuredInferenceConfig> {
        match self {
            Self::StructuredInference(config) => Some(config),
            _ => None,
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn execute(&self) -> Option<&ExecuteConfig> {
        match self {
            Self::Execute(config) => Some(config),
            _ => None,
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn agents(&self) -> &[String] {
        match self {
            Self::LlmInference(config) => &config.agents,
            _ => &[],
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn skills(&self) -> &[String] {
        match self {
            Self::LlmInference(config) => &config.skills,
            _ => &[],
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn agent_config(&self) -> Option<&AgentConfig> {
        match self {
            Self::LlmInference(config) => Some(&config.agent_config),
            _ => None,
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn route_config(&self) -> Option<&serde_json::Value> {
        match self {
            Self::Route(config) => config.route_config.as_ref(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Step;
    use crate::models::StepExecution;

    #[test]
    fn execute_config_round_trips_read_only_context_and_separate_audit_metadata() {
        for context in [
            serde_json::json!({
                "task": {"id": "task1", "title": "quotes\"\n\\ {{ unchanged }}"},
                "execution": {"previous_output": {"quantity": 3, "values": [true, null, false, ""]}},
                "inputs": {}, "steps": {"prepare": {"output": 12}},
                "workflow": {}, "artifacts": {}
            }),
            serde_json::Value::Null,
        ] {
            let value = serde_json::json!({
                "version": 1,
                "script": "execution.previous_output.quantity * 12",
                "context": context,
                "output_schema": {"type": "number"}
            });
            let config = StepConfig::from_value(&StepType::Execute, value.clone())
                .unwrap()
                .unwrap();
            assert_eq!(serde_json::to_value(&config).unwrap(), value);
            assert_eq!(
                config.execute().unwrap().context.as_ref(),
                (!context.is_null()).then_some(&context)
            );
            assert_eq!(
                config.execute().unwrap().definition_value(),
                serde_json::json!({
                    "version": 1, "script": "execution.previous_output.quantity * 12", "output_schema": {"type": "number"}
                })
            );
            assert_eq!(config.output_schema(), Some(&value["output_schema"]));
            assert_eq!(config.prompt(), None);
            assert_eq!(config.agent_config(), None);
            let step = Step::new("transform", "wf1")
                .with_step_type(StepType::Execute)
                .with_config(Some(config.clone()));
            assert_eq!(step.execute(), config.execute());
            assert_eq!(serde_json::to_value(step).unwrap()["config"], value);
            let mut execution =
                StepExecution::new("task1", "wf1", "transform").with_config(config.clone());
            execution.step_type = Some("execute".into());
            execution.context = Some("{\"audit\":\"separate\"}".into());
            let decoded: StepExecution =
                serde_json::from_value(serde_json::to_value(execution).unwrap()).unwrap();
            assert_eq!(decoded.config, Some(config));
            assert_eq!(decoded.context.as_deref(), Some("{\"audit\":\"separate\"}"));
            assert_eq!(
                decoded.execute().unwrap().context.as_ref(),
                (!context.is_null()).then_some(&context)
            );
        }
    }

    #[test]
    fn execute_definition_requires_authored_fields_and_rejects_obsolete_input() {
        let valid = serde_json::json!({"version": 1, "script": "task.id", "output_schema": {"type":"string"}});
        let definition = StepConfig::from_value(&StepType::Execute, valid.clone())
            .unwrap()
            .unwrap();
        assert_eq!(definition.execute().unwrap().context, None);
        assert_eq!(
            serde_json::to_value(&definition).unwrap()["context"],
            serde_json::Value::Null
        );
        for field in ["version", "script", "output_schema"] {
            let mut value = valid.clone();
            value.as_object_mut().unwrap().remove(field);
            let error = StepConfig::from_value(&StepType::Execute, value).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("missing field `{field}`")),
                "{error}"
            );
        }
        for (field, invalid, expected) in [
            (
                "version",
                serde_json::json!(2),
                "execute requires version 1",
            ),
            ("version", serde_json::Value::Null, "invalid type"),
            ("script", serde_json::json!(" \n\t"), "non-empty script"),
            ("script", serde_json::Value::Null, "invalid type"),
            ("script", serde_json::json!(42), "invalid type"),
            (
                "context",
                serde_json::json!([1]),
                "must be a JSON object or null",
            ),
            (
                "context",
                serde_json::json!("old input"),
                "must be a JSON object or null",
            ),
            (
                "output_schema",
                serde_json::Value::Null,
                "JSON Schema object",
            ),
            (
                "output_schema",
                serde_json::json!(true),
                "JSON Schema object",
            ),
            (
                "output_schema",
                serde_json::json!(false),
                "JSON Schema object",
            ),
            (
                "output_schema",
                serde_json::json!("schema"),
                "JSON Schema object",
            ),
            (
                "output_schema",
                serde_json::json!({"type": "unknown"}),
                "invalid JSON Schema",
            ),
        ] {
            let mut value = valid.clone();
            value[field] = invalid;
            let error = StepConfig::from_value(&StepType::Execute, value).unwrap_err();
            assert!(error.to_string().contains(expected), "{field}: {error}");
        }
        for field in [
            "input",
            "provider",
            "model",
            "harness",
            "agent_config",
            "unknown",
        ] {
            let mut value = valid.clone();
            value[field] = serde_json::Value::Null;
            let error = StepConfig::from_value(&StepType::Execute, value).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("unknown field `{field}`")),
                "{error}"
            );
        }
        assert!(StepConfig::from_value(&StepType::Execute, serde_json::Value::Null).is_err());
    }

    #[test]
    fn execute_structure_validation_defers_schema_compilation() {
        let mut config = ExecuteConfig {
            version: 1,
            script: "42".into(),
            context: None,
            output_schema: serde_json::json!({"type":"invalid"}),
        };
        config.validate_structure().unwrap();
        assert!(
            config
                .validate()
                .unwrap_err()
                .to_string()
                .contains("invalid JSON Schema")
        );
        config.output_schema = serde_json::Value::Null;
        assert!(config.validate_structure().is_err());
    }

    #[test]
    fn execute_config_accepts_non_inference_object_schemas() {
        for schema in [
            serde_json::json!({}),
            serde_json::json!({"type":"array", "items":{"type":"string"}}),
            serde_json::json!({"type":"number"}),
            serde_json::json!({"type":"object", "additionalProperties":false}),
        ] {
            let value = serde_json::json!({"version": 1, "script": "execution.previous_output", "output_schema": schema});
            let config = StepConfig::from_value(&StepType::Execute, value)
                .unwrap()
                .unwrap();
            assert_eq!(config.output_schema(), Some(&schema));
        }
    }

    #[test]
    fn execute_definition_bounds_schema_but_not_script_size() {
        let valid = ExecuteConfig {
            version: 1,
            script: "task.id".into(),
            context: None,
            output_schema: serde_json::json!({}),
        };
        let long_script = ExecuteConfig {
            script: format!("// {}\ntask.id", "x".repeat(262_145)),
            ..valid.clone()
        };
        assert!(long_script.validate().is_ok());
        let large_schema = ExecuteConfig {
            output_schema: serde_json::json!({"description": "x".repeat(1_048_576)}),
            ..valid.clone()
        };
        assert!(
            large_schema
                .validate()
                .unwrap_err()
                .to_string()
                .contains("1048576 bytes")
        );
        let mut nested = serde_json::Value::Null;
        for _ in 0..33 {
            nested = serde_json::json!({"unknown": nested});
        }
        let deep_schema = ExecuteConfig {
            output_schema: nested,
            ..valid.clone()
        };
        assert!(
            deep_schema
                .validate()
                .unwrap_err()
                .to_string()
                .contains("depth at most 32")
        );
        let large_map = (0..4097)
            .map(|i| (i.to_string(), serde_json::Value::Null))
            .collect::<serde_json::Map<_, _>>();
        let wide_schema = ExecuteConfig {
            output_schema: serde_json::Value::Object(large_map),
            ..valid
        };
        assert!(
            wide_schema
                .validate()
                .unwrap_err()
                .to_string()
                .contains("4096 entries")
        );
    }

    #[test]
    fn execute_config_accepts_matching_channel_discriminator_without_persisting_it() {
        let mut value = serde_json::json!({"__type__": "execute", "version": 1, "script": "task.id", "context": null, "output_schema": {}});
        let config = StepConfig::from_value(&StepType::Execute, value.clone())
            .unwrap()
            .unwrap();
        let mut expected = value.clone();
        expected.as_object_mut().unwrap().remove("__type__");
        assert_eq!(serde_json::to_value(config).unwrap(), expected);
        value["__type__"] = serde_json::json!("llm_inference");
        let error = StepConfig::from_value(&StepType::Execute, value).unwrap_err();
        assert!(
            error.to_string().contains("expected execute config"),
            "{error}"
        );
    }

    #[test]
    fn step_config_from_value_uses_step_type() {
        let value = serde_json::json!({
            "version": 1,
            "prompt": "Do it",
            "output_schema": null,
            "agents": null,
            "skills": ["s"],
            "agent_config": {"model": "opus"}
        });
        let config = StepConfig::from_value(&StepType::LlmInference, value)
            .unwrap()
            .unwrap();
        assert_eq!(config.prompt(), Some("Do it"));
        assert!(config.agents().is_empty());
        assert_eq!(config.skills(), ["s"]);
        assert_eq!(
            config.agent_config().unwrap().model.as_deref(),
            Some("opus")
        );

        let structured = StepConfig::from_value(
            &StepType::StructuredInference,
            serde_json::json!({
                "version": 1,
                "provider": "typesafe",
                "model": "jev",
                "state": "{{ task.title }}",
                "questions": {"is_urgent": {"type": "noul", "instructions": "urgent?", "criteria": "yes"}}
            }),
        )
        .unwrap()
        .unwrap();
        let StepConfig::StructuredInference(structured) = structured else {
            panic!("expected structured_inference config");
        };
        assert_eq!(structured.model.as_deref(), Some("jev"));
        assert_eq!(
            structured.state,
            Some(serde_json::json!("{{ task.title }}"))
        );
        assert_eq!(
            structured.questions,
            Some(serde_json::json!({
                "is_urgent": {"type": "noul", "instructions": "urgent?", "criteria": "yes"}
            }))
        );

        let wait = StepConfig::from_value(
            &StepType::WaitChildren,
            serde_json::json!({"version": 1, "output_schema": {"type": "object"}}),
        )
        .unwrap()
        .unwrap();
        assert!(matches!(wait, StepConfig::WaitChildren(_)));

        let human = StepConfig::from_value(
            &StepType::HumanInput,
            serde_json::json!({
                "version": 2,
                "role": "Review as a release manager",
                "question": "Approve {{ task.title }}?",
                "artifact": "approval",
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            human,
            StepConfig::HumanInput(HumanInputConfig {
                version: 2,
                role: Some("Review as a release manager".to_string()),
                question: Some("Approve {{ task.title }}?".to_string()),
                artifact: Some("approval".to_string()),
                output_schema: Some(serde_json::json!({"type": "object"})),
                draftable: false,
            })
        );
        assert_eq!(
            human.output_schema(),
            Some(&serde_json::json!({"type": "object"}))
        );
        assert_eq!(
            StepConfig::from_value(&StepType::HumanInput, serde_json::json!({"version": 2}))
                .unwrap(),
            Some(StepConfig::HumanInput(HumanInputConfig::default()))
        );

        assert_eq!(
            StepConfig::from_value(&StepType::Route, serde_json::Value::Null).unwrap(),
            None
        );
        assert_eq!(
            StepConfig::from_value(&StepType::Finish, serde_json::json!({})).unwrap(),
            None
        );
    }
}
