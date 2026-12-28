use std::{collections::BTreeMap, env, ffi::OsString, path::PathBuf, sync::Arc, time::Duration};

use serde_json::{Value, json};
use vertebrae_core::session::{HarnessCapabilities, HarnessError, PermissionMode, RequestConfig};

use crate::codex::{CodexAppServerLauncher, EndpointCache};

/// Codex-only permission and sandbox parameters. The provider adapter owns
/// their wire representation; surfaces choose the policy without adding it to
/// the provider-neutral request contract.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CodexPermissionConfig {
    policy: SandboxPolicy,
    prefix_rules: Vec<Value>,
}

#[derive(Debug, Clone, Default, PartialEq)]
enum SandboxPolicy {
    #[default]
    Inherited,
    ReadOnly,
    /// Files in the working directory may change, and nothing is asked.
    Files,
    Writable(PermissionMode),
    Turn(PermissionMode),
}

impl CodexPermissionConfig {
    pub(crate) fn new(mode: Option<&PermissionMode>, prefix_rules: Vec<Value>) -> Self {
        let policy = match mode {
            None | Some(PermissionMode::Default) => SandboxPolicy::Inherited,
            Some(mode) => SandboxPolicy::Writable(mode.clone()),
        };
        Self {
            policy,
            prefix_rules,
        }
    }

    pub fn restrict_to_read_only(&mut self) {
        self.policy = SandboxPolicy::ReadOnly;
    }

    pub fn restrict_to_files(&mut self) {
        self.policy = SandboxPolicy::Files;
    }

    pub fn apply_to_params(&self, params: &mut Value) {
        match &self.policy {
            SandboxPolicy::Inherited => {}
            SandboxPolicy::ReadOnly | SandboxPolicy::Files => {
                let sandbox = if self.policy == SandboxPolicy::Files {
                    "workspaceWrite"
                } else {
                    "readOnly"
                };
                params["approvalPolicy"] = json!("never");
                params["approvalsReviewer"] = json!("user");
                params["sandboxPolicy"] = json!({"type":sandbox});
            }
            SandboxPolicy::Writable(mode) | SandboxPolicy::Turn(mode) => {
                let (approval, reviewer, profile, sandbox) = match mode {
                    PermissionMode::Default | PermissionMode::AcceptEdits => {
                        ("on-request", "user", ":workspace", "workspaceWrite")
                    }
                    PermissionMode::Auto => {
                        ("on-request", "auto_review", ":workspace", "workspaceWrite")
                    }
                    PermissionMode::DontAsk | PermissionMode::Plan => {
                        ("never", "user", ":workspace", "workspaceWrite")
                    }
                    PermissionMode::BypassPermissions => {
                        ("never", "user", ":danger-full-access", "dangerFullAccess")
                    }
                };
                params["approvalPolicy"] = json!(approval);
                if matches!(self.policy, SandboxPolicy::Turn(_)) {
                    params["approvalsReviewer"] = json!(reviewer);
                    params["sandboxPolicy"] = json!({"type":sandbox});
                } else {
                    params["permissions"] = json!(profile);
                    if matches!(mode, PermissionMode::Auto) {
                        params["approvalsReviewer"] = json!(reviewer);
                    }
                }
            }
        }
        if !self.prefix_rules.is_empty() {
            params["prefixRules"] = json!(self.prefix_rules);
        }
    }

    pub fn turn_override(&self, mode: &PermissionMode) -> Self {
        let policy = match self.policy {
            SandboxPolicy::ReadOnly => SandboxPolicy::ReadOnly,
            SandboxPolicy::Files => SandboxPolicy::Files,
            SandboxPolicy::Inherited | SandboxPolicy::Writable(_) | SandboxPolicy::Turn(_) => {
                SandboxPolicy::Turn(mode.clone())
            }
        };
        Self {
            policy,
            prefix_rules: self.prefix_rules.clone(),
        }
    }
}

/// Environment variable a one-off Codex CLI process reads a custom provider's
/// resolved credential from; the generated `model_providers.<id>.env_key`
/// names it.
pub(crate) const CODEX_CUSTOM_PROVIDER_API_KEY_ENV: &str = "VERTEBRAE_MODEL_PROVIDER_API_KEY";

/// A custom Codex model provider declared outside `~/.codex/config.toml`.
/// App Server threads receive it as a per-thread `model_providers.<id>`
/// table ([`Self::thread_provider_table`]) plus `modelProvider=<id>`; one-off
/// CLI processes receive `-c model_providers.<id>.*` overrides.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct CodexCustomModelProvider {
    /// Provider ID used as the `model_providers` key and `modelProvider`.
    pub id: String,
    pub base_url: Option<String>,
    /// Resolved credential, exported under
    /// [`CODEX_CUSTOM_PROVIDER_API_KEY_ENV`]. `None` sends no credential.
    pub api_key: Option<String>,
    pub wire_api: Option<String>,
    pub environment: BTreeMap<String, String>,
}

impl CodexCustomModelProvider {
    pub fn config_overrides(&self) -> Vec<String> {
        let key = format!("model_providers.{}", self.id);
        let mut entries = vec![("name", self.id.clone())];
        if let Some(base_url) = &self.base_url {
            entries.push(("base_url", base_url.clone()));
        }
        if self.api_key.is_some() {
            entries.push(("env_key", CODEX_CUSTOM_PROVIDER_API_KEY_ENV.to_string()));
        }
        if let Some(wire_api) = &self.wire_api {
            entries.push(("wire_api", wire_api.clone()));
        }
        entries
            .into_iter()
            .flat_map(|(field, value)| {
                // A JSON string literal is a valid TOML basic string, so the
                // value is never reinterpreted by Codex's TOML override parser.
                let value = Value::String(value).to_string();
                ["-c".to_string(), format!("{key}.{field}={value}")]
            })
            .collect()
    }

    /// Per-thread `model_providers.<id>` table for the shared App Server
    /// daemon. The credential is an `experimental_bearer_token`: `env_key`
    /// would be resolved in the daemon's environment, which never carries
    /// Vertebrae secrets. Codex does not persist per-thread config, so it is
    /// sent again on every `thread/resume`.
    pub fn thread_provider_table(&self) -> Value {
        let mut table = serde_json::Map::new();
        table.insert("name".into(), json!(self.id));
        if let Some(base_url) = &self.base_url {
            table.insert("base_url".into(), json!(base_url));
        }
        if let Some(wire_api) = &self.wire_api {
            table.insert("wire_api".into(), json!(wire_api));
        }
        if let Some(api_key) = &self.api_key {
            table.insert("experimental_bearer_token".into(), json!(api_key));
        }
        Value::Object(table)
    }

    pub fn launch_environment(&self) -> BTreeMap<String, String> {
        let mut environment = self.environment.clone();
        if let Some(api_key) = &self.api_key {
            environment.insert(CODEX_CUSTOM_PROVIDER_API_KEY_ENV.into(), api_key.clone());
        }
        environment
    }
}

impl std::fmt::Debug for CodexCustomModelProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CodexCustomModelProvider")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("wire_api", &self.wire_api)
            .field("environment", &self.environment.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Construction policy for the Codex App Server adapter.
#[derive(Clone)]
pub(crate) struct CodexProviderConfig {
    pub executable: Option<PathBuf>,
    pub executable_environment_key: String,
    pub search_path: Option<OsString>,
    /// Surface environment. `CODEX_HOME` selects the managed daemon; every
    /// entry is also exported to tool execution per thread.
    pub environment: BTreeMap<String, String>,
    pub client_name: String,
    pub client_title: String,
    pub client_version: String,
    pub model_provider: Option<String>,
    /// Custom provider defined for this launch; takes precedence over
    /// `model_provider` for thread start.
    pub custom_model_provider: Option<CodexCustomModelProvider>,
    pub permission: CodexPermissionConfig,
    pub installed_skills_roots: Vec<PathBuf>,
    pub cleanup_timeout: Duration,
    /// Maximum wait for `codex app-server daemon version|start`. Starting the
    /// daemon may install its managed package first.
    pub daemon_command_timeout: Duration,
    /// Maximum wait for an App Server request/response round trip once the
    /// connection is ready.
    pub request_timeout: Duration,
    pub terminal_exit_timeout: Duration,
    pub launch_attempts: usize,
    pub launcher: Option<Arc<dyn CodexAppServerLauncher>>,
    /// Where the managed daemon was last found. Runtimes built with the same
    /// cache ask the Codex CLI once between them; a config built on its own
    /// starts with nothing remembered.
    pub endpoints: Arc<EndpointCache>,
}

impl std::fmt::Debug for CodexProviderConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CodexProviderConfig")
            .field("executable", &self.executable)
            .field(
                "executable_environment_key",
                &self.executable_environment_key,
            )
            .field("search_path", &self.search_path)
            .field("environment", &self.environment)
            .field("client_name", &self.client_name)
            .field("client_title", &self.client_title)
            .field("client_version", &self.client_version)
            .field("model_provider", &self.model_provider)
            .field("custom_model_provider", &self.custom_model_provider)
            .field("permission", &self.permission)
            .field("installed_skills_roots", &self.installed_skills_roots)
            .field("cleanup_timeout", &self.cleanup_timeout)
            .field("daemon_command_timeout", &self.daemon_command_timeout)
            .field("request_timeout", &self.request_timeout)
            .field("terminal_exit_timeout", &self.terminal_exit_timeout)
            .field("launch_attempts", &self.launch_attempts)
            .field("launcher", &self.launcher.as_ref().map(|_| "configured"))
            .finish()
    }
}

impl Default for CodexProviderConfig {
    fn default() -> Self {
        Self {
            executable: None,
            executable_environment_key: "CODEX_PATH".into(),
            search_path: env::var_os("PATH"),
            environment: BTreeMap::new(),
            client_name: "vertebrae".into(),
            client_title: "Vertebrae".into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            model_provider: None,
            custom_model_provider: None,
            permission: CodexPermissionConfig::default(),
            installed_skills_roots: Vec::new(),
            cleanup_timeout: Duration::from_secs(3),
            daemon_command_timeout: Duration::from_secs(60),
            request_timeout: Duration::from_secs(30),
            terminal_exit_timeout: Duration::from_millis(250),
            launch_attempts: 8,
            launcher: None,
            endpoints: Arc::default(),
        }
    }
}

impl CodexProviderConfig {
    pub fn effective_model_provider(&self) -> Option<&str> {
        self.custom_model_provider
            .as_ref()
            .map(|provider| provider.id.as_str())
            .or(self.model_provider.as_deref())
    }

    pub async fn discover_capabilities(&self) -> Result<HarnessCapabilities, HarnessError> {
        crate::codex::models::discover_capabilities(self).await
    }

    pub fn resolve_executable(&self) -> Result<PathBuf, HarnessError> {
        crate::runtime::ExecutableLookup {
            provider: "Codex",
            command: "codex",
            executable: self.executable.as_deref(),
            environment: &self.environment,
            key: &self.executable_environment_key,
            search_path: self.search_path.as_deref(),
        }
        .resolve()
    }

    pub fn validate_request(&self, request: &RequestConfig) -> Result<(), HarnessError> {
        crate::runtime::validate_directory(request.working_directory.as_deref())?;
        if let Some(personality) = request.personality.as_deref()
            && !matches!(personality, "none" | "friendly" | "pragmatic")
        {
            return Err(HarnessError::InvalidRequest(format!(
                "personality '{}' is not supported by Codex; supported values are none, friendly, and pragmatic",
                personality
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod discussion_tests {
    use super::*;

    #[test]
    fn default_permission_serialization_retains_the_existing_shape() {
        let config = CodexPermissionConfig::default();
        let mut serialized = json!({});
        config.apply_to_params(&mut serialized);

        assert_eq!(serialized, json!({}));
    }

    #[test]
    fn a_locked_policy_cannot_be_escalated_by_a_turn() {
        let mut read_only = CodexPermissionConfig::default();
        read_only.restrict_to_read_only();
        let mut files = CodexPermissionConfig::default();
        files.restrict_to_files();

        never_escalates(&read_only, "readOnly");
        never_escalates(&files, "workspaceWrite");
    }

    fn never_escalates(permission: &CodexPermissionConfig, sandbox: &str) {
        for mode in [
            PermissionMode::BypassPermissions,
            PermissionMode::Auto,
            PermissionMode::AcceptEdits,
            PermissionMode::Default,
            PermissionMode::Plan,
            PermissionMode::DontAsk,
        ] {
            let locked = permission.turn_override(&mode);
            let mut params = json!({});
            locked.apply_to_params(&mut params);

            assert_eq!(params["sandboxPolicy"], json!({"type": sandbox}));
            assert_eq!(params["approvalPolicy"], "never");
            assert!(params.get("permissions").is_none());
        }
    }
}
