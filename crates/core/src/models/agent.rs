//! Agent execution configuration, permission modes and token usage.

use crate::{OutputVerbosity, ProviderId, SpeedTier};
use serde::{Deserialize, Serialize};

/// Permission mode for Claude CLI execution
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    #[serde(alias = "accept_edits")]
    AcceptEdits,
    #[serde(alias = "delegate")]
    Auto,
    #[serde(alias = "bypass_permissions")]
    BypassPermissions,
    Default,
    #[serde(alias = "dont_ask")]
    DontAsk,
    Plan,
}

impl PermissionMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionMode::AcceptEdits => "acceptEdits",
            PermissionMode::Auto => "auto",
            PermissionMode::BypassPermissions => "bypassPermissions",
            PermissionMode::Default => "default",
            PermissionMode::DontAsk => "dontAsk",
            PermissionMode::Plan => "plan",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "acceptEdits" => Some(PermissionMode::AcceptEdits),
            "auto" => Some(PermissionMode::Auto),
            "bypassPermissions" => Some(PermissionMode::BypassPermissions),
            "default" => Some(PermissionMode::Default),
            "dontAsk" => Some(PermissionMode::DontAsk),
            "plan" => Some(PermissionMode::Plan),
            _ => None,
        }
    }
}

impl std::fmt::Display for PermissionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Token usage statistics from Claude execution
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TokenUsage {
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub input_tokens: u64,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(type = Option<f64>))]
    pub cache_read_input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(type = Option<f64>))]
    pub cache_creation_input_tokens: Option<u64>,
}

impl TokenUsage {
    pub fn new(input_tokens: u64, output_tokens: u64) -> Self {
        Self {
            input_tokens,
            output_tokens,
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        }
    }

    pub fn with_cache_read(mut self, tokens: u64) -> Self {
        self.cache_read_input_tokens = Some(tokens);
        self
    }

    pub fn with_cache_creation(mut self, tokens: u64) -> Self {
        self.cache_creation_input_tokens = Some(tokens);
        self
    }

    pub fn total(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

/// Configuration for an agent execution.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AgentConfig {
    /// Provider ID: a built-in provider (`anthropic`, `openai`, `typesafe`)
    /// or a custom `[providers.<id>]` entry from the executing machine's
    /// config.toml. `None` means the step harness's built-in provider, or
    /// Anthropic when no harness is selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(type = Option<String>))]
    pub provider: Option<ProviderId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex_model_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Provider-neutral serving speed preference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_tier: Option<SpeedTier>,
    /// Provider-specific style identifier, normalized but otherwise opaque.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub personality: Option<String>,
    /// Provider-neutral output-detail preference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verbosity: Option<OutputVerbosity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub append_system_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents: Option<serde_json::Value>,
    // `default` last: specta reads it after `skip_serializing_if`, typing the field optional.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub tools: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub allowed_tools: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub disallowed_tools: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_budget_usd: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub mcp_config: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub plugin_dirs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json_schema: Option<serde_json::Value>,
}

impl AgentConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_provider(mut self, provider: ProviderId) -> Self {
        self.provider = Some(provider);
        self
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn with_codex_model_provider(mut self, provider: impl Into<String>) -> Self {
        self.codex_model_provider = Some(provider.into().trim().to_ascii_lowercase());
        self
    }

    pub fn with_reasoning_effort(mut self, effort: impl Into<String>) -> Self {
        self.reasoning_effort = Some(effort.into().trim().to_ascii_lowercase());
        self
    }

    pub fn with_speed_tier(mut self, speed_tier: SpeedTier) -> Self {
        self.speed_tier = Some(speed_tier);
        self
    }

    pub fn with_personality(mut self, personality: impl Into<String>) -> Self {
        self.personality = Some(personality.into().trim().to_ascii_lowercase());
        self
    }

    pub fn with_verbosity(mut self, verbosity: OutputVerbosity) -> Self {
        self.verbosity = Some(verbosity);
        self
    }

    pub fn with_fallback_model(mut self, model: impl Into<String>) -> Self {
        self.fallback_model = Some(model.into());
        self
    }

    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    pub fn with_append_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.append_system_prompt = Some(prompt.into());
        self
    }

    pub fn with_agents(mut self, agents: serde_json::Value) -> Self {
        self.agents = Some(agents);
        self
    }

    pub fn with_tools(mut self, tools: Vec<String>) -> Self {
        self.tools = tools;
        self
    }

    pub fn with_allowed_tools(mut self, tools: Vec<String>) -> Self {
        self.allowed_tools = tools;
        self
    }

    pub fn with_disallowed_tools(mut self, tools: Vec<String>) -> Self {
        self.disallowed_tools = tools;
        self
    }

    pub fn with_permission_mode(mut self, mode: PermissionMode) -> Self {
        self.permission_mode = Some(mode);
        self
    }

    pub fn with_max_budget_usd(mut self, budget: f64) -> Self {
        self.max_budget_usd = Some(budget);
        self
    }

    pub fn with_mcp_config(mut self, configs: Vec<String>) -> Self {
        self.mcp_config = configs;
        self
    }

    pub fn with_plugin_dirs(mut self, dirs: Vec<String>) -> Self {
        self.plugin_dirs = dirs;
        self
    }

    pub fn with_json_schema(mut self, schema: serde_json::Value) -> Self {
        self.json_schema = Some(schema);
        self
    }

    /// Translate this config into Claude Code CLI flags. Anthropic-specific —
    /// other providers must use their own translator.
    pub fn to_claude_cli_args(&self) -> Vec<String> {
        let mut args = Vec::new();

        if let Some(ref model) = self.model {
            args.push("--model".to_string());
            args.push(model.clone());
        }
        if let Some(ref model) = self.fallback_model {
            args.push("--fallback-model".to_string());
            args.push(model.clone());
        }
        if let Some(ref prompt) = self.system_prompt {
            args.push("--system-prompt".to_string());
            args.push(prompt.clone());
        }
        if let Some(ref prompt) = self.append_system_prompt {
            args.push("--append-system-prompt".to_string());
            args.push(prompt.clone());
        }
        if let Some(ref agents) = self.agents {
            args.push("--agents".to_string());
            args.push(agents.to_string());
        }
        if !self.tools.is_empty() {
            args.push("--tools".to_string());
            args.extend(self.tools.iter().cloned());
        }
        if !self.allowed_tools.is_empty() {
            args.push("--allowed-tools".to_string());
            args.extend(self.allowed_tools.iter().cloned());
        }
        if !self.disallowed_tools.is_empty() {
            args.push("--disallowed-tools".to_string());
            args.extend(self.disallowed_tools.iter().cloned());
        }
        if let Some(ref mode) = self.permission_mode {
            args.push("--permission-mode".to_string());
            args.push(mode.as_str().to_string());
        }
        if let Some(budget) = self.max_budget_usd {
            args.push("--max-budget-usd".to_string());
            args.push(format_float(budget));
        }
        for config in &self.mcp_config {
            args.push("--mcp-config".to_string());
            args.push(config.clone());
        }
        for dir in &self.plugin_dirs {
            args.push("--plugin-dir".to_string());
            args.push(dir.clone());
        }
        if let Some(ref schema) = self.json_schema {
            args.push("--json-schema".to_string());
            args.push(schema.to_string());
        }

        args
    }

    pub fn is_empty(&self) -> bool {
        self.provider.is_none()
            && self.model.is_none()
            && self.codex_model_provider.is_none()
            && self.reasoning_effort.is_none()
            && self.speed_tier.is_none()
            && self.personality.is_none()
            && self.verbosity.is_none()
            && self.fallback_model.is_none()
            && self.system_prompt.is_none()
            && self.append_system_prompt.is_none()
            && self.agents.is_none()
            && self.tools.is_empty()
            && self.allowed_tools.is_empty()
            && self.disallowed_tools.is_empty()
            && self.permission_mode.is_none()
            && self.max_budget_usd.is_none()
            && self.mcp_config.is_empty()
            && self.plugin_dirs.is_empty()
            && self.json_schema.is_none()
    }

    #[expect(
        clippy::cognitive_complexity,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn merge(mut self, other: AgentConfig) -> Self {
        if other.provider.is_some() {
            self.provider = other.provider;
        }
        if other.model.is_some() {
            self.model = other.model;
        }
        if other.codex_model_provider.is_some() {
            self.codex_model_provider = other.codex_model_provider;
        }
        if other.reasoning_effort.is_some() {
            self.reasoning_effort = other.reasoning_effort;
        }
        if other.speed_tier.is_some() {
            self.speed_tier = other.speed_tier;
        }
        if other.personality.is_some() {
            self.personality = other.personality;
        }
        if other.verbosity.is_some() {
            self.verbosity = other.verbosity;
        }
        if other.fallback_model.is_some() {
            self.fallback_model = other.fallback_model;
        }
        if other.system_prompt.is_some() {
            self.system_prompt = other.system_prompt;
        }
        if other.append_system_prompt.is_some() {
            self.append_system_prompt = other.append_system_prompt;
        }
        if other.agents.is_some() {
            self.agents = other.agents;
        }
        if !other.tools.is_empty() {
            self.tools = other.tools;
        }
        if !other.allowed_tools.is_empty() {
            self.allowed_tools = other.allowed_tools;
        }
        if !other.disallowed_tools.is_empty() {
            self.disallowed_tools = other.disallowed_tools;
        }
        if other.permission_mode.is_some() {
            self.permission_mode = other.permission_mode;
        }
        if other.max_budget_usd.is_some() {
            self.max_budget_usd = other.max_budget_usd;
        }
        if !other.mcp_config.is_empty() {
            self.mcp_config = other.mcp_config;
        }
        if !other.plugin_dirs.is_empty() {
            self.plugin_dirs = other.plugin_dirs;
        }
        if other.json_schema.is_some() {
            self.json_schema = other.json_schema;
        }
        self
    }
}

impl PartialEq for AgentConfig {
    fn eq(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.model == other.model
            && self.codex_model_provider == other.codex_model_provider
            && self.reasoning_effort == other.reasoning_effort
            && self.speed_tier == other.speed_tier
            && self.personality == other.personality
            && self.verbosity == other.verbosity
            && self.fallback_model == other.fallback_model
            && self.system_prompt == other.system_prompt
            && self.append_system_prompt == other.append_system_prompt
            && self.agents == other.agents
            && self.tools == other.tools
            && self.allowed_tools == other.allowed_tools
            && self.disallowed_tools == other.disallowed_tools
            && self.permission_mode == other.permission_mode
            && float_option_eq(self.max_budget_usd, other.max_budget_usd)
            && self.mcp_config == other.mcp_config
            && self.plugin_dirs == other.plugin_dirs
            && self.json_schema == other.json_schema
    }
}

impl Eq for AgentConfig {}

fn float_option_eq(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.total_cmp(&y) == std::cmp::Ordering::Equal,
        _ => false,
    }
}

fn format_float(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{:.0}", value)
    } else {
        let s = format!("{}", value);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_mode_as_str() {
        assert_eq!(PermissionMode::AcceptEdits.as_str(), "acceptEdits");
        assert_eq!(
            PermissionMode::BypassPermissions.as_str(),
            "bypassPermissions"
        );
        assert_eq!(PermissionMode::Auto.as_str(), "auto");
        assert_eq!(PermissionMode::Default.as_str(), "default");
        assert_eq!(PermissionMode::DontAsk.as_str(), "dontAsk");
        assert_eq!(PermissionMode::Plan.as_str(), "plan");
    }

    #[test]
    fn permission_mode_display() {
        assert_eq!(PermissionMode::AcceptEdits.to_string(), "acceptEdits");
        assert_eq!(
            PermissionMode::BypassPermissions.to_string(),
            "bypassPermissions"
        );
        assert_eq!(PermissionMode::Auto.to_string(), "auto");
        assert_eq!(PermissionMode::Default.to_string(), "default");
        assert_eq!(PermissionMode::DontAsk.to_string(), "dontAsk");
        assert_eq!(PermissionMode::Plan.to_string(), "plan");
    }

    #[test]
    fn permission_mode_parse() {
        assert_eq!(
            PermissionMode::parse("acceptEdits"),
            Some(PermissionMode::AcceptEdits)
        );
        assert_eq!(
            PermissionMode::parse("bypassPermissions"),
            Some(PermissionMode::BypassPermissions)
        );
        assert_eq!(PermissionMode::parse("auto"), Some(PermissionMode::Auto));
        assert_eq!(
            PermissionMode::parse("default"),
            Some(PermissionMode::Default)
        );
        assert_eq!(PermissionMode::parse("delegate"), None);
        assert_eq!(
            PermissionMode::parse("dontAsk"),
            Some(PermissionMode::DontAsk)
        );
        assert_eq!(PermissionMode::parse("plan"), Some(PermissionMode::Plan));
        assert_eq!(PermissionMode::parse("invalid"), None);
        assert_eq!(PermissionMode::parse(""), None);
    }

    #[test]
    fn permission_mode_deserializes_snake_case_gui_values() {
        for (value, expected) in [
            ("accept_edits", PermissionMode::AcceptEdits),
            ("bypass_permissions", PermissionMode::BypassPermissions),
            ("dont_ask", PermissionMode::DontAsk),
        ] {
            let mode: PermissionMode = serde_json::from_value(serde_json::json!(value))
                .expect("persisted GUI permission mode should deserialize");
            assert_eq!(mode, expected);
            assert_eq!(serde_json::to_value(&mode).unwrap(), expected.as_str());
        }
    }

    #[test]
    fn permission_mode_deserializes_legacy_delegate_as_auto() {
        let config: AgentConfig = serde_json::from_value(serde_json::json!({
            "model": "claude-sonnet-4-5",
            "permission_mode": "delegate"
        }))
        .expect("legacy delegate should not discard the agent config");

        assert_eq!(config.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(config.permission_mode, Some(PermissionMode::Auto));
    }

    // ─── TokenUsage Tests ───────────────────────────────────────────

    #[test]
    fn token_usage_new() {
        let usage = TokenUsage::new(100, 50);
        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.output_tokens, 50);
        assert!(usage.cache_read_input_tokens.is_none());
        assert!(usage.cache_creation_input_tokens.is_none());
    }

    #[test]
    fn token_usage_with_cache_read() {
        let usage = TokenUsage::new(100, 50).with_cache_read(20);
        assert_eq!(usage.cache_read_input_tokens, Some(20));
    }

    #[test]
    fn token_usage_with_cache_creation() {
        let usage = TokenUsage::new(100, 50).with_cache_creation(30);
        assert_eq!(usage.cache_creation_input_tokens, Some(30));
    }

    #[test]
    fn token_usage_total() {
        let usage = TokenUsage::new(100, 50);
        assert_eq!(usage.total(), 150);

        let usage2 = TokenUsage::new(1000, 2000);
        assert_eq!(usage2.total(), 3000);
    }

    // ─── AgentConfig Tests ──────────────────────────────────────────

    #[test]
    fn agent_config_new() {
        let config = AgentConfig::new();
        assert!(config.is_empty());

        let config2 = AgentConfig::new().with_model("claude");
        assert!(!config2.is_empty());
    }

    #[test]
    fn agent_config_with_model() {
        let config = AgentConfig::new().with_model("claude-opus");
        assert_eq!(config.model, Some("claude-opus".to_string()));
        assert!(!config.is_empty());
    }

    #[test]
    fn agent_config_with_reasoning_effort() {
        let config = AgentConfig::new().with_reasoning_effort(" HIGH ");
        assert_eq!(config.reasoning_effort, Some("high".to_string()));
        assert!(!config.is_empty());
    }

    #[test]
    fn agent_config_with_execution_settings() {
        let config = AgentConfig::new()
            .with_speed_tier(crate::SpeedTier::Fast)
            .with_personality(" Friendly ")
            .with_verbosity(crate::OutputVerbosity::High);

        assert_eq!(config.speed_tier, Some(crate::SpeedTier::Fast));
        assert_eq!(config.personality.as_deref(), Some("friendly"));
        assert_eq!(config.verbosity, Some(crate::OutputVerbosity::High));
        assert!(!config.is_empty());
    }

    #[test]
    fn agent_config_execution_settings_round_trip_json() {
        let config = AgentConfig::new()
            .with_speed_tier(crate::SpeedTier::Fast)
            .with_personality("pragmatic")
            .with_verbosity(crate::OutputVerbosity::Low);

        let serialized = serde_json::to_value(&config).expect("serialize agent config");
        assert_eq!(serialized["speed_tier"], "fast");
        assert_eq!(serialized["personality"], "pragmatic");
        assert_eq!(serialized["verbosity"], "low");
        assert_eq!(
            serde_json::from_value::<AgentConfig>(serialized).unwrap(),
            config
        );
    }

    #[test]
    fn agent_config_reasoning_effort_round_trips_json() {
        let config = AgentConfig::new()
            .with_provider(ProviderId::openai())
            .with_model("gpt-5.5")
            .with_reasoning_effort("xhigh");
        let json = serde_json::to_string(&config).expect("serialize agent config");
        assert!(json.contains(r#""reasoning_effort":"xhigh""#));

        let parsed: AgentConfig = serde_json::from_str(&json).expect("deserialize agent config");
        assert_eq!(parsed, config);
        assert_eq!(parsed.reasoning_effort.as_deref(), Some("xhigh"));
    }

    #[test]
    fn agent_config_codex_model_provider_round_trips_json() {
        let config = AgentConfig::new()
            .with_provider(ProviderId::openai())
            .with_model("deepseek/deepseek-v4-flash")
            .with_codex_model_provider(" OpenRouter ");
        let json = serde_json::to_string(&config).expect("serialize agent config");
        assert!(json.contains(r#""codex_model_provider":"openrouter""#));

        let parsed: AgentConfig = serde_json::from_str(&json).expect("deserialize agent config");
        assert_eq!(parsed, config);
        assert_eq!(parsed.codex_model_provider.as_deref(), Some("openrouter"));
    }

    #[test]
    fn agent_config_omits_absent_reasoning_effort() {
        let config = AgentConfig::new().with_model("gpt-5.5");
        let json = serde_json::to_value(&config).expect("serialize agent config");
        assert_eq!(json.get("model").and_then(|v| v.as_str()), Some("gpt-5.5"));
        assert!(
            json.get("reasoning_effort").is_none(),
            "reasoning_effort should be omitted when None, got {json}"
        );
    }

    #[test]
    fn agent_config_with_fallback_model() {
        let config = AgentConfig::new().with_fallback_model("claude-sonnet");
        assert_eq!(config.fallback_model, Some("claude-sonnet".to_string()));
    }

    #[test]
    fn agent_config_with_system_prompt() {
        let config = AgentConfig::new().with_system_prompt("Be helpful");
        assert_eq!(config.system_prompt, Some("Be helpful".to_string()));
    }

    #[test]
    fn agent_config_with_append_system_prompt() {
        let config = AgentConfig::new().with_append_system_prompt("Also be concise");
        assert_eq!(
            config.append_system_prompt,
            Some("Also be concise".to_string())
        );
    }

    #[test]
    fn agent_config_with_tools() {
        let tools = vec!["read".to_string(), "write".to_string()];
        let config = AgentConfig::new().with_tools(tools.clone());
        assert_eq!(config.tools, tools);
    }

    #[test]
    fn agent_config_with_allowed_tools() {
        let tools = vec!["bash".to_string()];
        let config = AgentConfig::new().with_allowed_tools(tools.clone());
        assert_eq!(config.allowed_tools, tools);
    }

    #[test]
    fn agent_config_with_disallowed_tools() {
        let tools = vec!["rm".to_string()];
        let config = AgentConfig::new().with_disallowed_tools(tools.clone());
        assert_eq!(config.disallowed_tools, tools);
    }

    #[test]
    fn agent_config_with_permission_mode() {
        let config = AgentConfig::new().with_permission_mode(PermissionMode::Plan);
        assert_eq!(config.permission_mode, Some(PermissionMode::Plan));
    }

    #[test]
    fn agent_config_with_max_budget_usd() {
        let config = AgentConfig::new().with_max_budget_usd(10.5);
        assert_eq!(config.max_budget_usd, Some(10.5));
    }

    #[test]
    fn agent_config_with_mcp_config() {
        let configs = vec!["config1".to_string()];
        let config = AgentConfig::new().with_mcp_config(configs.clone());
        assert_eq!(config.mcp_config, configs);
    }

    #[test]
    fn agent_config_with_plugin_dirs() {
        let dirs = vec!["plugins/".to_string()];
        let config = AgentConfig::new().with_plugin_dirs(dirs.clone());
        assert_eq!(config.plugin_dirs, dirs);
    }

    #[test]
    fn agent_config_with_json_schema() {
        let schema = serde_json::json!({"type": "object"});
        let config = AgentConfig::new().with_json_schema(schema.clone());
        assert_eq!(config.json_schema, Some(schema));
    }

    #[test]
    fn agent_config_is_empty() {
        let config = AgentConfig::new();
        assert!(config.is_empty());

        let config2 = AgentConfig::new().with_model("claude");
        assert!(!config2.is_empty());
    }

    #[test]
    fn agent_config_to_claude_cli_args() {
        let config = AgentConfig::new()
            .with_model("claude-opus")
            .with_fallback_model("claude-sonnet")
            .with_system_prompt("Be helpful")
            .with_tools(vec!["bash".to_string()])
            .with_permission_mode(PermissionMode::Plan)
            .with_max_budget_usd(5.5);

        let args = config.to_claude_cli_args();
        assert!(args.contains(&"--model".to_string()));
        assert!(args.contains(&"claude-opus".to_string()));
        assert!(args.contains(&"--fallback-model".to_string()));
        assert!(args.contains(&"claude-sonnet".to_string()));
        assert!(args.contains(&"--system-prompt".to_string()));
        assert!(args.contains(&"Be helpful".to_string()));
        assert!(args.contains(&"--tools".to_string()));
        assert!(args.contains(&"bash".to_string()));
        assert!(args.contains(&"--permission-mode".to_string()));
        assert!(args.contains(&"plan".to_string()));
        assert!(args.contains(&"--max-budget-usd".to_string()));
    }

    #[test]
    fn agent_config_merge() {
        let config1 = AgentConfig::new()
            .with_model("claude-opus")
            .with_system_prompt("Original");
        let config2 = AgentConfig::new()
            .with_model("claude-sonnet")
            .with_fallback_model("claude-haiku")
            .with_permission_mode(PermissionMode::Auto);

        let merged = config1.merge(config2);
        assert_eq!(merged.model, Some("claude-sonnet".to_string()));
        assert_eq!(merged.reasoning_effort, None);
        assert_eq!(merged.system_prompt, Some("Original".to_string()));
        assert_eq!(merged.fallback_model, Some("claude-haiku".to_string()));
        assert_eq!(merged.permission_mode, Some(PermissionMode::Auto));
    }

    #[test]
    fn agent_config_merge_overlays_reasoning_effort() {
        let config1 = AgentConfig::new()
            .with_model("gpt-5.5")
            .with_reasoning_effort("medium");
        let config2 = AgentConfig::new().with_reasoning_effort("high");

        let merged = config1.merge(config2);
        assert_eq!(merged.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(merged.reasoning_effort.as_deref(), Some("high"));
    }

    #[test]
    fn agent_config_merge_overlays_execution_settings() {
        let base = AgentConfig::new()
            .with_speed_tier(crate::SpeedTier::Default)
            .with_personality("friendly")
            .with_verbosity(crate::OutputVerbosity::Low);
        let overlay = AgentConfig::new()
            .with_speed_tier(crate::SpeedTier::Fast)
            .with_personality("pragmatic")
            .with_verbosity(crate::OutputVerbosity::High);

        let merged = base.merge(overlay);
        assert_eq!(merged.speed_tier, Some(crate::SpeedTier::Fast));
        assert_eq!(merged.personality.as_deref(), Some("pragmatic"));
        assert_eq!(merged.verbosity, Some(crate::OutputVerbosity::High));
    }

    #[test]
    fn agent_config_merge_overlays_codex_model_provider() {
        let config1 = AgentConfig::new()
            .with_provider(ProviderId::openai())
            .with_model("gpt-5.5")
            .with_codex_model_provider("openrouter");
        let config2 = AgentConfig::new().with_codex_model_provider("zai");

        let merged = config1.merge(config2);
        assert_eq!(merged.provider, Some(ProviderId::openai()));
        assert_eq!(merged.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(merged.codex_model_provider.as_deref(), Some("zai"));
    }

    #[test]
    fn agent_config_equality() {
        let config1 = AgentConfig::new()
            .with_model("claude")
            .with_max_budget_usd(10.5);
        let config2 = AgentConfig::new()
            .with_model("claude")
            .with_max_budget_usd(10.5);
        assert_eq!(config1, config2);

        let config3 = AgentConfig::new()
            .with_model("claude")
            .with_max_budget_usd(20.0);
        assert_ne!(config1, config3);

        let config4 = AgentConfig::new()
            .with_model("claude")
            .with_reasoning_effort("high")
            .with_max_budget_usd(10.5);
        assert_ne!(config1, config4);
    }

    #[test]
    fn format_float_whole() {
        let formatted = format_float(5.0);
        assert_eq!(formatted, "5");
    }

    #[test]
    fn format_float_with_decimals() {
        let formatted = format_float(5.5);
        assert_eq!(formatted, "5.5");

        let formatted2 = format_float(5.55);
        assert_eq!(formatted2, "5.55");
    }

    #[test]
    fn format_float_trailing_zeros() {
        let formatted = format_float(5.500);
        assert_eq!(formatted, "5.5");

        let formatted2 = format_float(5.10);
        assert_eq!(formatted2, "5.1");
    }
}
