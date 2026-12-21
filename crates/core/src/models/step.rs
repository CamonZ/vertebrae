//! Workflow steps: step types, session directives, steps and step updates.

use super::agent::AgentConfig;
use super::step_config::{
    ExecuteConfig, HUMAN_INPUT_CONFIG_VERSION, HumanInputConfig, LlmInferenceConfig, RouteConfig,
    STEP_CONFIG_VERSION, StepConfig, StructuredInferenceConfig, WaitChildrenConfig,
};
use super::wire;
use crate::StepHarness;
use crate::id::{StepId, WorkflowId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The type of a workflow step.
///
/// `Stop` marks a run boundary: reaching it stops the current TaskRun without
/// completing the task, and the single outgoing transition is followed by a
/// later TaskRun. `Finish` is the promptless terminal step that completes the
/// task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum StepType {
    #[default]
    LlmInference,
    StructuredInference,
    /// Runs a rendered Rhai script with the runtime context snapshot in the daemon.
    Execute,
    Route,
    WaitChildren,
    HumanInput,
    /// Ends the current task run at a workflow boundary without completing the task.
    Stop,
    Finish,
    Unsupported(String),
}

impl StepType {
    pub fn from_wire_str(value: &str) -> Self {
        match value {
            "llm_inference" => StepType::LlmInference,
            "structured_inference" => StepType::StructuredInference,
            "execute" => StepType::Execute,
            "route" => StepType::Route,
            "wait_children" => StepType::WaitChildren,
            "human_input" => StepType::HumanInput,
            "stop" => StepType::Stop,
            "finish" => StepType::Finish,
            _ => StepType::Unsupported(value.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            StepType::LlmInference => "llm_inference",
            StepType::StructuredInference => "structured_inference",
            StepType::Execute => "execute",
            StepType::Route => "route",
            StepType::WaitChildren => "wait_children",
            StepType::HumanInput => "human_input",
            StepType::Stop => "stop",
            StepType::Finish => "finish",
            StepType::Unsupported(value) => value.as_str(),
        }
    }

    /// Version of the config this step type carries.
    pub fn config_version(&self) -> i32 {
        if *self == StepType::HumanInput {
            HUMAN_INPUT_CONFIG_VERSION
        } else {
            STEP_CONFIG_VERSION
        }
    }

    /// Config fields this step type declares, or `None` when steps of this
    /// type carry no config (`stop`, `finish`).
    pub fn config_fields(&self) -> Option<&'static [&'static str]> {
        match self {
            StepType::LlmInference => Some(&[
                "prompt",
                "output_schema",
                "agents",
                "skills",
                "agent_config",
            ]),
            StepType::StructuredInference => Some(&["provider", "model", "state", "questions"]),
            StepType::Execute => Some(&["version", "script", "context", "output_schema"]),
            StepType::Route => Some(&["route_config"]),
            StepType::WaitChildren => Some(&["output_schema", "session"]),
            StepType::HumanInput => Some(&["role", "question", "artifact", "output_schema"]),
            StepType::Stop | StepType::Finish => None,
            // Sacrum is the authority for types this client does not know.
            StepType::Unsupported(_) => None,
        }
    }
}

impl serde::Serialize for StepType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for StepType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Ok(StepType::from_wire_str(&value))
    }
}

/// TypeScript shape of [`StepType`]: the known wire names. Unknown names
/// still arrive as bare strings and decode as `Unsupported`.
#[cfg(feature = "specta")]
#[derive(specta::Type)]
#[specta(rename = "StepType", rename_all = "snake_case")]
enum StepTypeName {
    LlmInference,
    StructuredInference,
    Execute,
    Route,
    WaitChildren,
    HumanInput,
    Stop,
    Finish,
}

#[cfg(feature = "specta")]
impl StepTypeName {
    /// Exhaustive over [`StepType`], so a new step type cannot be added
    /// without also extending the exported TypeScript union.
    const fn of(step_type: &StepType) -> Option<Self> {
        match step_type {
            StepType::LlmInference => Some(Self::LlmInference),
            StepType::StructuredInference => Some(Self::StructuredInference),
            StepType::Execute => Some(Self::Execute),
            StepType::Route => Some(Self::Route),
            StepType::WaitChildren => Some(Self::WaitChildren),
            StepType::HumanInput => Some(Self::HumanInput),
            StepType::Stop => Some(Self::Stop),
            StepType::Finish => Some(Self::Finish),
            StepType::Unsupported(_) => None,
        }
    }
}

#[cfg(feature = "specta")]
const _: () = assert!(StepTypeName::of(&StepType::Finish).is_some());

#[cfg(feature = "specta")]
impl specta::Type for StepType {
    fn inline(
        type_map: &mut specta::TypeCollection,
        generics: specta::Generics,
    ) -> specta::DataType {
        StepTypeName::inline(type_map, generics)
    }

    fn reference(
        type_map: &mut specta::TypeCollection,
        generics: &[specta::DataType],
    ) -> specta::datatype::reference::Reference {
        StepTypeName::reference(type_map, generics)
    }
}

impl std::fmt::Display for StepType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// How a path into an `llm_inference` step enters a provider conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    New,
    Resume,
    Fork,
}

impl SessionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Resume => "resume",
            Self::Fork => "fork",
        }
    }
}

impl std::fmt::Display for SessionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for SessionMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "new" => Ok(Self::New),
            "resume" => Ok(Self::Resume),
            "fork" => Ok(Self::Fork),
            other => Err(format!(
                "unknown session mode '{other}' (expected new, resume, or fork)"
            )),
        }
    }
}

/// The session directive a step transition carries into its destination.
///
/// `step_id` names the step whose conversation is resumed or forked and
/// defaults to the destination; Sacrum rejects it with `new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SessionDirective {
    pub mode: SessionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
}

impl std::fmt::Display for SessionDirective {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.step_id, self.mode) {
            (Some(step_id), mode) => write!(f, "{mode} step {step_id}"),
            (None, SessionMode::New) => f.write_str("new"),
            (None, mode) => write!(f, "{mode} destination"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StepKind {
    Configured(StepConfig),
    Stop,
    Finish,
    Unsupported(String),
}

impl StepKind {
    pub fn default_for(step_type: &StepType) -> Option<Self> {
        let config = match step_type {
            StepType::LlmInference => StepConfig::LlmInference(Box::default()),
            StepType::StructuredInference => {
                StepConfig::StructuredInference(StructuredInferenceConfig::default())
            }
            StepType::Route => StepConfig::Route(RouteConfig::default()),
            StepType::WaitChildren => StepConfig::WaitChildren(WaitChildrenConfig::default()),
            StepType::HumanInput => StepConfig::HumanInput(HumanInputConfig::default()),
            StepType::Execute => return None,
            StepType::Stop => return Some(Self::Stop),
            StepType::Finish => return Some(Self::Finish),
            StepType::Unsupported(name) => return Some(Self::Unsupported(name.clone())),
        };
        Some(Self::Configured(config))
    }

    pub fn from_wire(
        step_type: &StepType,
        config: Option<serde_json::Value>,
    ) -> Result<Self, String> {
        let decoded = StepConfig::from_value(step_type, config.unwrap_or_default())
            .map_err(|e| e.to_string())?;
        match decoded {
            Some(config) => Ok(Self::Configured(config)),
            None => Self::default_for(step_type)
                .ok_or_else(|| format!("{step_type} steps require a config")),
        }
    }

    pub fn try_new(step_type: &StepType, config: Option<StepConfig>) -> Result<Self, String> {
        match config {
            Some(config) if config.step_type() == *step_type => Ok(Self::Configured(config)),
            Some(config) => Err(format!(
                "{} config does not belong to a {step_type} step",
                config.step_type()
            )),
            None => Self::default_for(step_type)
                .ok_or_else(|| format!("{step_type} steps require a config")),
        }
    }

    pub fn step_type(&self) -> StepType {
        match self {
            Self::Configured(config) => config.step_type(),
            Self::Stop => StepType::Stop,
            Self::Finish => StepType::Finish,
            Self::Unsupported(name) => StepType::Unsupported(name.clone()),
        }
    }

    pub fn config(&self) -> Option<&StepConfig> {
        match self {
            Self::Configured(config) => Some(config),
            Self::Stop | Self::Finish | Self::Unsupported(_) => None,
        }
    }

    pub fn config_mut(&mut self) -> Option<&mut StepConfig> {
        match self {
            Self::Configured(config) => Some(config),
            Self::Stop | Self::Finish | Self::Unsupported(_) => None,
        }
    }
}

impl Default for StepKind {
    fn default() -> Self {
        Self::Configured(StepConfig::LlmInference(Box::default()))
    }
}

impl From<StepConfig> for StepKind {
    fn from(config: StepConfig) -> Self {
        Self::Configured(config)
    }
}

#[derive(Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
struct StepKindWire<'a> {
    step_type: StepType,
    config: Option<&'a StepConfig>,
}

impl Serialize for StepKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        StepKindWire {
            step_type: self.step_type(),
            config: self.config(),
        }
        .serialize(serializer)
    }
}

#[cfg(feature = "specta")]
impl specta::Flatten for StepKind {}

#[cfg(feature = "specta")]
impl specta::Type for StepKind {
    fn inline(
        type_map: &mut specta::TypeCollection,
        generics: specta::Generics,
    ) -> specta::DataType {
        StepKindWire::inline(type_map, generics)
    }
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Step {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<StepId>,
    pub name: String,
    pub workflow_id: WorkflowId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(flatten)]
    pub kind: StepKind,
    /// Runtime harness selected for inference. `None` preserves Sacrum's
    /// configured default or provider backfill for existing workflows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<StepHarness>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persistence_options: Option<serde_json::Value>,
    pub transitions_to: Vec<StepId>,
    // `default` last: specta reads it after `skip_serializing_if`, typing the field optional.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub transition_sessions: BTreeMap<StepId, SessionDirective>,
    pub order: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

/// Field decoder for [`Step`]. Reads both the serialized core shape and
/// Sacrum's step payload, whose outgoing edges arrive as `transitions`
/// objects and whose order and creation time are `step_order` and
/// `inserted_at`. `config` is decoded once `step_type` is known.
#[derive(Deserialize)]
struct StepFields {
    #[serde(default)]
    id: Option<StepId>,
    name: String,
    workflow_id: WorkflowId,
    #[serde(default)]
    goal: Option<String>,
    #[serde(default, deserialize_with = "wire::null_as_default")]
    step_type: StepType,
    #[serde(default)]
    harness: Option<StepHarness>,
    #[serde(default)]
    config: Option<serde_json::Value>,
    #[serde(default)]
    persistence_options: Option<serde_json::Value>,
    #[serde(default)]
    transitions_to: Vec<StepId>,
    #[serde(default)]
    transition_sessions: BTreeMap<StepId, SessionDirective>,
    #[serde(default, deserialize_with = "wire::null_as_default")]
    transitions: Vec<StepEdge>,
    #[serde(
        default,
        alias = "step_order",
        deserialize_with = "wire::null_as_default"
    )]
    order: i32,
    #[serde(default, alias = "inserted_at")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    updated_at: Option<DateTime<Utc>>,
}

/// An outgoing step transition as Sacrum renders it.
#[derive(Deserialize)]
struct StepEdge {
    to_step_id: StepId,
    #[serde(default)]
    session: Option<SessionDirective>,
}

impl<'de> Deserialize<'de> for Step {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        let mut fields = StepFields::deserialize(deserializer)?;
        let kind = StepKind::from_wire(&fields.step_type, fields.config).map_err(|e| {
            D::Error::custom(format!(
                "Invalid {} config for step {}: {e}",
                fields.step_type,
                fields.id.map(|id| id.to_string()).unwrap_or_default()
            ))
        })?;
        for edge in fields.transitions {
            if let Some(session) = edge.session {
                fields.transition_sessions.insert(edge.to_step_id, session);
            }
            fields.transitions_to.push(edge.to_step_id);
        }

        Ok(Step {
            id: fields.id,
            name: fields.name,
            workflow_id: fields.workflow_id,
            goal: fields.goal,
            kind,
            harness: fields.harness,
            persistence_options: fields.persistence_options,
            transitions_to: fields.transitions_to,
            transition_sessions: fields.transition_sessions,
            order: fields.order,
            created_at: fields.created_at,
            updated_at: fields.updated_at,
        })
    }
}

impl Step {
    /// Create a new `llm_inference` step with default config
    pub fn new(name: impl Into<String>, workflow_id: WorkflowId) -> Self {
        Self {
            id: None,
            name: name.into(),
            workflow_id,
            goal: None,
            kind: StepKind::default(),
            harness: None,
            persistence_options: None,
            transitions_to: Vec::new(),
            transition_sessions: BTreeMap::new(),
            order: 0,
            created_at: None,
            updated_at: None,
        }
    }

    pub fn step_type(&self) -> StepType {
        self.kind.step_type()
    }

    pub fn config(&self) -> Option<&StepConfig> {
        self.kind.config()
    }

    pub fn prompt(&self) -> Option<&str> {
        self.config().and_then(StepConfig::prompt)
    }

    pub fn output_schema(&self) -> Option<&serde_json::Value> {
        self.config().and_then(StepConfig::output_schema)
    }

    pub fn agents(&self) -> &[String] {
        self.config().map_or(&[], StepConfig::agents)
    }

    pub fn skills(&self) -> &[String] {
        self.config().map_or(&[], StepConfig::skills)
    }

    pub fn agent_config(&self) -> Option<&AgentConfig> {
        self.config().and_then(StepConfig::agent_config)
    }

    pub fn route_config(&self) -> Option<&serde_json::Value> {
        self.config().and_then(StepConfig::route_config)
    }

    pub fn structured_inference(&self) -> Option<&StructuredInferenceConfig> {
        self.config().and_then(StepConfig::structured_inference)
    }

    pub fn execute(&self) -> Option<&ExecuteConfig> {
        self.config().and_then(StepConfig::execute)
    }

    fn llm_inference_config_mut(&mut self) -> Option<&mut LlmInferenceConfig> {
        match self.kind.config_mut() {
            Some(StepConfig::LlmInference(config)) => Some(config),
            Some(
                StepConfig::StructuredInference(_)
                | StepConfig::Execute(_)
                | StepConfig::Route(_)
                | StepConfig::WaitChildren(_)
                | StepConfig::HumanInput(_),
            )
            | None => None,
        }
    }

    /// Set the goal
    pub fn with_goal(mut self, goal: impl Into<String>) -> Self {
        self.goal = Some(goal.into());
        self
    }

    pub fn with_kind(mut self, kind: impl Into<StepKind>) -> Self {
        self.kind = kind.into();
        self
    }

    pub fn with_config(self, config: StepConfig) -> Self {
        self.with_kind(config)
    }

    /// Set the prompt of an `llm_inference` step.
    pub fn with_prompt(mut self, prompt: impl Into<String>) -> Self {
        if let Some(config) = self.llm_inference_config_mut() {
            config.prompt = Some(prompt.into());
        }
        self
    }

    /// Set the agents of an `llm_inference` step.
    pub fn with_agents(mut self, agents: Vec<String>) -> Self {
        if let Some(config) = self.llm_inference_config_mut() {
            config.agents = agents;
        }
        self
    }

    /// Add an agent to an `llm_inference` step.
    pub fn with_agent(mut self, agent: impl Into<String>) -> Self {
        if let Some(config) = self.llm_inference_config_mut() {
            config.agents.push(agent.into());
        }
        self
    }

    /// Set the skills of an `llm_inference` step.
    pub fn with_skills(mut self, skills: Vec<String>) -> Self {
        if let Some(config) = self.llm_inference_config_mut() {
            config.skills = skills;
        }
        self
    }

    /// Add a skill to an `llm_inference` step.
    pub fn with_skill(mut self, skill: impl Into<String>) -> Self {
        if let Some(config) = self.llm_inference_config_mut() {
            config.skills.push(skill.into());
        }
        self
    }

    /// Set the agent configuration of an `llm_inference` step.
    pub fn with_agent_config(mut self, agent_config: AgentConfig) -> Self {
        if let Some(config) = self.llm_inference_config_mut() {
            config.agent_config = agent_config;
        }
        self
    }

    /// Set the output schema of an inference, execute, wait_children, or
    /// human_input step.
    pub fn with_output_schema(mut self, schema: serde_json::Value) -> Self {
        match self.kind.config_mut() {
            Some(StepConfig::LlmInference(config)) => config.output_schema = Some(schema),
            Some(StepConfig::WaitChildren(config)) => config.output_schema = Some(schema),
            Some(StepConfig::HumanInput(config)) => config.output_schema = Some(schema),
            Some(StepConfig::Execute(config)) => config.output_schema = schema,
            Some(StepConfig::StructuredInference(_) | StepConfig::Route(_)) | None => {}
        }
        self
    }

    /// Set the deterministic route configuration of a `route` step.
    pub fn with_route_config(mut self, route_config: serde_json::Value) -> Self {
        if let Some(StepConfig::Route(config)) = self.kind.config_mut() {
            config.route_config = Some(route_config);
        }
        self
    }

    /// Set the orchestrator-owned persistence configuration
    pub fn with_persistence_options(mut self, options: serde_json::Value) -> Self {
        self.persistence_options = Some(options);
        self
    }

    /// Add a transition
    pub fn with_transition(mut self, step_id: StepId) -> Self {
        self.transitions_to.push(step_id);
        self
    }

    /// Set all transitions
    pub fn with_transitions_to(mut self, transitions: Vec<StepId>) -> Self {
        self.transitions_to = transitions;
        self
    }

    /// Set the session directive of the transition to `step_id`.
    pub fn with_transition_session(mut self, step_id: StepId, session: SessionDirective) -> Self {
        self.transition_sessions.insert(step_id, session);
        self
    }

    /// Set the order
    pub fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// Select the shared runtime harness for this step.
    pub fn with_harness(mut self, harness: StepHarness) -> Self {
        self.harness = Some(harness);
        self
    }
}

impl PartialEq for Step {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Step {}

/// Update options for a step (domain model, no Thing fields).
///
/// A step's type cannot change. `config` is a partial patch: only the keys it
/// contains are written, and a `null` value clears that field.
#[derive(Debug, Default, Clone)]
pub struct StepUpdate {
    /// New name
    pub name: Option<String>,
    /// New goal
    pub goal: Option<String>,
    /// New harness selection
    pub harness: Option<StepHarness>,
    /// Config fields to write
    pub config: Option<serde_json::Map<String, serde_json::Value>>,
    /// New orchestrator-owned persistence configuration (Some(None) clears it)
    pub persistence_options: Option<Option<serde_json::Value>>,
    pub transitions_to: Option<Vec<StepId>>,
    /// Session directives to write on outgoing transitions, keyed by
    /// destination step ID (`None` clears one). Kept transitions not named
    /// here keep their label and directive.
    pub transition_sessions: BTreeMap<StepId, Option<SessionDirective>>,
    /// New order value
    pub order: Option<i32>,
}

impl StepUpdate {
    /// Create a new empty update
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a new name
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Set a new goal
    pub fn with_goal(mut self, goal: impl Into<String>) -> Self {
        self.goal = Some(goal.into());
        self
    }

    /// Select a harness for this step.
    pub fn with_harness(mut self, harness: StepHarness) -> Self {
        self.harness = Some(harness);
        self
    }

    /// Write one config field; `Value::Null` clears it.
    pub fn with_config_field(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.config
            .get_or_insert_with(serde_json::Map::new)
            .insert(key.into(), value);
        self
    }

    /// Set a new prompt
    pub fn with_prompt(self, prompt: impl Into<String>) -> Self {
        self.with_config_field("prompt", serde_json::Value::String(prompt.into()))
    }

    /// Explicitly clear the prompt.
    pub fn clear_prompt(self) -> Self {
        self.with_config_field("prompt", serde_json::Value::Null)
    }

    /// Set agents list
    pub fn with_agents(self, agents: Vec<String>) -> Self {
        self.with_config_field("agents", serde_json::json!(agents))
    }

    /// Set skills list
    pub fn with_skills(self, skills: Vec<String>) -> Self {
        self.with_config_field("skills", serde_json::json!(skills))
    }

    /// Set a new agent config
    pub fn with_agent_config(self, config: serde_json::Value) -> Self {
        self.with_config_field("agent_config", config)
    }

    /// Set the output schema (Some to set, None to clear)
    pub fn with_output_schema(self, schema: Option<serde_json::Value>) -> Self {
        self.with_config_field("output_schema", schema.unwrap_or_default())
    }

    /// Set or clear the opaque deterministic route configuration.
    pub fn with_route_config(self, route_config: Option<serde_json::Value>) -> Self {
        self.with_config_field("route_config", route_config.unwrap_or_default())
    }

    /// Set or clear the orchestrator-owned persistence configuration
    pub fn with_persistence_options(mut self, options: Option<serde_json::Value>) -> Self {
        self.persistence_options = Some(options);
        self
    }

    pub fn with_transitions_to(mut self, transitions: Vec<StepId>) -> Self {
        self.transitions_to = Some(transitions);
        self
    }

    /// Set (`Some`) or clear (`None`) the session directive of the transition
    /// to `step_id`.
    pub fn with_transition_session(
        mut self,
        step_id: StepId,
        session: Option<SessionDirective>,
    ) -> Self {
        self.transition_sessions.insert(step_id, session);
        self
    }

    pub fn sets_route_config(&self) -> bool {
        self.config
            .as_ref()
            .and_then(|config| config.get("route_config"))
            .is_some_and(|route_config| !route_config.is_null())
    }

    /// Whether this update rewrites the step's outgoing transitions.
    pub fn changes_transitions(&self) -> bool {
        self.transitions_to.is_some() || !self.transition_sessions.is_empty()
    }

    /// Set the order
    pub fn with_order(mut self, order: i32) -> Self {
        self.order = Some(order);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{RouteConfig, WaitChildrenConfig};

    #[test]
    fn step_new_and_builders() {
        let step = Step::new("review", crate::Id::fixture("wf1"))
            .with_goal("Review the code")
            .with_agent("claude")
            .with_agents(vec!["agent1".into()])
            .with_skill("code-review")
            .with_skills(vec!["lint".into()])
            .with_agent_config(AgentConfig::default())
            .with_transition(crate::Id::fixture("step2"))
            .with_transitions_to(vec![crate::Id::fixture("s3")])
            .with_order(5);

        assert_eq!(step.name, "review");
        assert_eq!(step.workflow_id, crate::Id::fixture("wf1"));
        assert_eq!(step.goal.as_deref(), Some("Review the code"));
        assert_eq!(step.agents(), ["agent1"]);
        assert_eq!(step.skills(), ["lint"]);
        assert_eq!(step.transitions_to, vec![crate::Id::fixture("s3")]);
        assert_eq!(step.order, 5);
    }

    #[test]
    fn step_partial_eq_uses_id() {
        let mut a = Step::new("a", crate::Id::fixture("wf"));
        let mut b = Step::new("b", crate::Id::fixture("wf"));
        a.id = Some(crate::Id::fixture("same"));
        b.id = Some(crate::Id::fixture("same"));
        assert_eq!(a, b);

        b.id = Some(crate::Id::fixture("diff"));
        assert_ne!(a, b);
    }

    // ─── StepUpdate ─────────────────────────────────────────────────

    #[test]
    fn step_harness_is_optional_and_round_trips_exact_values() {
        let legacy = Step::new("Legacy", crate::Id::fixture("wf-1"));
        let legacy_json = serde_json::to_value(&legacy).unwrap();
        assert!(legacy_json.get("harness").is_none());

        for (harness, wire) in [
            (StepHarness::Claude, "claude"),
            (StepHarness::Codex, "codex"),
            (StepHarness::Typesafe, "typesafe"),
            (StepHarness::Acp, "acp"),
        ] {
            let step = Step::new("Selected", crate::Id::fixture("wf-1")).with_harness(harness);
            let encoded = serde_json::to_value(&step).unwrap();
            assert_eq!(encoded["harness"], wire);
        }
    }

    #[test]
    fn step_update_harness_patch_distinguishes_omission_and_set() {
        assert_eq!(StepUpdate::new().harness, None);
        assert_eq!(
            StepUpdate::new().with_harness(StepHarness::Codex).harness,
            Some(StepHarness::Codex)
        );
    }

    #[test]
    fn step_update_builders() {
        let u = StepUpdate::new()
            .with_name("new_name")
            .with_goal("new_goal")
            .with_agents(vec!["a1".into()])
            .with_skills(vec!["s1".into()])
            .with_agent_config(serde_json::json!({"key": "val"}))
            .with_transitions_to(vec![crate::Id::fixture("s2")])
            .with_order(3);

        assert_eq!(u.name.as_deref(), Some("new_name"));
        assert_eq!(u.goal.as_deref(), Some("new_goal"));
        let config = u.config.as_ref().unwrap();
        assert_eq!(config["agents"], serde_json::json!(["a1"]));
        assert_eq!(config["skills"], serde_json::json!(["s1"]));
        assert_eq!(config["agent_config"], serde_json::json!({"key": "val"}));
        assert_eq!(
            u.transitions_to.as_ref().unwrap(),
            &vec![crate::Id::fixture("s2")]
        );
        assert_eq!(u.order, Some(3));
    }

    // ─── StepType Enum Tests ────────────────────────────────────────

    #[test]
    fn step_type_default_is_llm_inference() {
        assert_eq!(StepType::default(), StepType::LlmInference);
    }

    #[test]
    fn step_type_as_str() {
        assert_eq!(StepType::LlmInference.as_str(), "llm_inference");
        assert_eq!(StepType::Execute.as_str(), "execute");
        assert_eq!(
            StepType::StructuredInference.as_str(),
            "structured_inference"
        );
        assert_eq!(StepType::Route.as_str(), "route");
        assert_eq!(StepType::WaitChildren.as_str(), "wait_children");
        assert_eq!(StepType::HumanInput.as_str(), "human_input");
        assert_eq!(StepType::Stop.as_str(), "stop");
        assert_eq!(StepType::Finish.as_str(), "finish");
        assert_eq!(
            StepType::Unsupported("manual_gate".to_string()).as_str(),
            "manual_gate"
        );
    }

    #[test]
    fn step_type_display() {
        assert_eq!(StepType::LlmInference.to_string(), "llm_inference");
        assert_eq!(StepType::Execute.to_string(), "execute");
        assert_eq!(StepType::Route.to_string(), "route");
        assert_eq!(StepType::WaitChildren.to_string(), "wait_children");
        assert_eq!(StepType::HumanInput.to_string(), "human_input");
        assert_eq!(StepType::Stop.to_string(), "stop");
        assert_eq!(StepType::Finish.to_string(), "finish");
        assert_eq!(
            StepType::Unsupported("manual_gate".to_string()).to_string(),
            "manual_gate"
        );
    }

    #[test]
    fn step_type_serde_roundtrip() {
        for (variant, expected_json) in [
            (StepType::LlmInference, "\"llm_inference\""),
            (StepType::StructuredInference, "\"structured_inference\""),
            (StepType::Execute, "\"execute\""),
            (StepType::Route, "\"route\""),
            (StepType::WaitChildren, "\"wait_children\""),
            (StepType::HumanInput, "\"human_input\""),
            (StepType::Stop, "\"stop\""),
            (StepType::Finish, "\"finish\""),
        ] {
            let serialized = serde_json::to_string(&variant).unwrap();
            assert_eq!(serialized, expected_json);

            let deserialized: StepType = serde_json::from_str(&serialized).unwrap();
            assert_eq!(deserialized, variant);
        }
    }

    #[test]
    fn step_type_serde_preserves_unknown_values() {
        let deserialized: StepType = serde_json::from_str("\"manual_gate\"").unwrap();
        assert_eq!(
            deserialized,
            StepType::Unsupported("manual_gate".to_string())
        );
        assert_eq!(
            serde_json::to_string(&deserialized).unwrap(),
            "\"manual_gate\""
        );
    }

    #[test]
    fn step_type_evaluate_remains_unsupported() {
        assert_eq!(
            StepType::from_wire_str("evaluate"),
            StepType::Unsupported("evaluate".to_string())
        );
    }

    #[test]
    fn step_type_config_fields() {
        assert_eq!(
            StepType::LlmInference.config_fields(),
            Some(
                &[
                    "prompt",
                    "output_schema",
                    "agents",
                    "skills",
                    "agent_config"
                ][..]
            )
        );
        assert_eq!(
            StepType::StructuredInference.config_fields(),
            Some(&["provider", "model", "state", "questions"][..])
        );
        assert_eq!(StepType::Route.config_fields(), Some(&["route_config"][..]));
        assert_eq!(
            StepType::Execute.config_fields(),
            Some(&["version", "script", "context", "output_schema"][..])
        );
        assert_eq!(
            StepType::WaitChildren.config_fields(),
            Some(&["output_schema", "session"][..])
        );
        assert_eq!(
            StepType::HumanInput.config_fields(),
            Some(&["role", "question", "artifact", "output_schema"][..])
        );
        for step_type in [StepType::Stop, StepType::Finish] {
            assert_eq!(step_type.config_fields(), None);
        }
    }

    #[test]
    fn step_kind_defaults_pair_each_type_with_its_config() {
        let schema = serde_json::json!({"type": "object"});
        let step = Step::new("wait", crate::Id::fixture("wf1"))
            .with_kind(StepKind::default_for(&StepType::WaitChildren).unwrap())
            .with_output_schema(schema.clone());
        assert_eq!(
            step.config(),
            Some(&StepConfig::WaitChildren(WaitChildrenConfig {
                version: 1,
                output_schema: Some(schema.clone()),
                session: None,
            }))
        );
        assert_eq!(step.step_type(), StepType::WaitChildren);
        assert_eq!(step.output_schema(), Some(&schema));
        assert_eq!(step.prompt(), None);

        let finish = Step::new("done", crate::Id::fixture("wf1")).with_kind(StepKind::Finish);
        assert_eq!(finish.config(), None);
        assert_eq!(finish.step_type(), StepType::Finish);
        assert!(StepKind::default_for(&StepType::Execute).is_none());
    }

    #[test]
    fn step_kind_try_new_rejects_mismatched_or_missing_config() {
        let route = StepConfig::Route(RouteConfig::default());
        assert_eq!(
            StepKind::try_new(&StepType::Route, Some(route.clone())),
            Ok(StepKind::Configured(route.clone()))
        );
        assert!(StepKind::try_new(&StepType::LlmInference, Some(route)).is_err());
        assert!(StepKind::try_new(&StepType::Execute, None).is_err());
        assert_eq!(StepKind::try_new(&StepType::Stop, None), Ok(StepKind::Stop));
    }

    #[test]
    fn step_wire_shape_is_unchanged_for_every_kind() {
        let wire = serde_json::json!({
            "id": crate::Id::<crate::id::kind::Step>::fixture("s1"),
            "name": "Gate",
            "workflow_id": crate::Id::<crate::id::kind::Workflow>::fixture("wf1"),
            "step_type": "stop",
            "config": null,
            "transitions_to": [],
            "order": 2
        });
        let step: Step = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(step.kind, StepKind::Stop);
        assert_eq!(serde_json::to_value(&step).unwrap(), wire);

        let unknown: Step = serde_json::from_value(serde_json::json!({
            "name": "Future",
            "workflow_id": crate::Id::<crate::id::kind::Workflow>::fixture("wf1"),
            "step_type": "teleport",
            "config": null
        }))
        .unwrap();
        assert_eq!(unknown.kind, StepKind::Unsupported("teleport".into()));
        assert_eq!(
            serde_json::to_value(&unknown).unwrap()["step_type"],
            "teleport"
        );

        let missing_execute = serde_json::from_value::<Step>(serde_json::json!({
            "name": "Transform",
            "workflow_id": crate::Id::<crate::id::kind::Workflow>::fixture("wf1"),
            "step_type": "execute",
            "config": null
        }));
        assert!(missing_execute.is_err());
    }

    #[test]
    fn step_new_defaults_to_llm_inference_config() {
        let step = Step::new("run", crate::Id::fixture("wf1"));
        assert_eq!(step.step_type(), StepType::LlmInference);
        assert_eq!(
            step.config(),
            Some(&StepConfig::LlmInference(Box::default()))
        );
        assert_eq!(step.output_schema(), None);
    }

    #[test]
    fn step_serializes_config_as_bare_object() {
        let route_config = serde_json::json!({"version": 1, "rules": []});
        let step = Step::new("route_step", crate::Id::fixture("wf1"))
            .with_kind(StepKind::default_for(&StepType::Route).unwrap())
            .with_route_config(route_config.clone());

        let json = serde_json::to_value(&step).unwrap();
        assert_eq!(json["step_type"], "route");
        assert_eq!(
            json["config"],
            serde_json::json!({"version": 1, "route_config": route_config})
        );
        assert_eq!(
            serde_json::to_value(
                Step::new("f", crate::Id::fixture("wf1")).with_kind(StepKind::Finish)
            )
            .unwrap()["config"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn step_update_config_is_a_partial_patch() {
        assert_eq!(StepUpdate::new().config, None);

        let schema = serde_json::json!({"type": "boolean"});
        let update = StepUpdate::new()
            .with_prompt("keep this")
            .with_output_schema(Some(schema.clone()))
            .with_route_config(None);
        assert_eq!(
            serde_json::Value::Object(update.config.unwrap()),
            serde_json::json!({
                "prompt": "keep this",
                "output_schema": schema,
                "route_config": null
            })
        );

        let cleared = StepUpdate::new().clear_prompt().with_output_schema(None);
        assert_eq!(
            serde_json::Value::Object(cleared.config.unwrap()),
            serde_json::json!({"prompt": null, "output_schema": null})
        );
    }

    #[test]
    fn step_update_sets_and_clears_persistence_options() {
        let options = serde_json::json!({
            "artifact": {"logical_name": "step_result"}
        });
        let set = StepUpdate::new().with_persistence_options(Some(options.clone()));
        assert_eq!(set.persistence_options, Some(Some(options)));

        let clear = StepUpdate::new().with_persistence_options(None);
        assert_eq!(clear.persistence_options, Some(None));
    }

    proptest::proptest! {
        #[test]
        fn step_wire_round_trips_every_step_kind(
            kind_idx in 0usize..8,
            name in "[a-zA-Z0-9_-]{1,16}",
            wf_raw in proptest::prelude::any::<u128>(),
        ) {
            let kind = match kind_idx {
                0 => StepKind::Configured(StepConfig::LlmInference(Box::default())),
                1 => StepKind::Configured(StepConfig::StructuredInference(
                    StructuredInferenceConfig::default(),
                )),
                2 => StepKind::Configured(StepConfig::Execute(ExecuteConfig {
                    version: STEP_CONFIG_VERSION,
                    script: "task.id".into(),
                    context: None,
                    output_schema: serde_json::json!({"type": "object"}),
                })),
                3 => StepKind::Configured(StepConfig::Route(RouteConfig::default())),
                4 => StepKind::Configured(StepConfig::WaitChildren(WaitChildrenConfig::default())),
                5 => StepKind::Configured(StepConfig::HumanInput(HumanInputConfig::default())),
                6 => StepKind::Stop,
                _ => StepKind::Finish,
            };
            let step = Step::new(name, WorkflowId::from_u128(wf_raw)).with_kind(kind.clone());
            let wire = serde_json::to_value(&step).unwrap();
            let decoded: Step = serde_json::from_value(wire).unwrap();
            proptest::prop_assert_eq!(&decoded.kind, &kind);
            proptest::prop_assert_eq!(decoded.step_type(), step.step_type());
        }
    }
}
