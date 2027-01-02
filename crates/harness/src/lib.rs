//! Provider selection and construction for the existing V1 harness contract.
//!
//! Surface crates provide `AgentConfig` plus portable request options and
//! consume the `HarnessRuntime` trait and V1 events. Provider wire protocols,
//! launch configuration, and permission translation stay here and in the
//! provider modules.

mod acp;
mod claude;
mod codex;
mod login;
pub mod runtime;
mod typesafe;

#[cfg(test)]
#[path = "../../core/tests/common/lifecycle.rs"]
mod lifecycle;

#[cfg(test)]
mod test_support;

mod decision_model;
mod model_picker;

pub use decision_model::ResolvedDecisionModel;
pub use login::Login;
pub use model_picker::curate_local_chat_models;

use std::{
    collections::BTreeMap,
    env, fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::claude::{
    ClaudeProviderConfig, ClaudeProviderEndpoint, ClaudeProviderPrelude, ClaudeRootLocatorResolver,
    ClaudeRuntime, ClaudeTranscriptReplay,
};
use crate::codex::{
    CodexCustomModelProvider, CodexPermissionConfig, CodexProviderConfig, CodexRuntime,
    CodexTranscriptReplay, ManagedCodexAppServerLauncher,
};
use crate::runtime::TranscriptReplay;
use crate::typesafe::{TypeSafeClientConfig, TypeSafeError, TypeSafeRuntime};
pub use acp::{
    AcpRuntime, Discovery as AcpDiscovery, run_stdio_bridge as run_acp_mcp_bridge,
    run_stdio_bridge_if_requested as run_acp_mcp_bridge_if_requested,
};
pub use claude::{ClaudeMcpPolicy, builtin_claude_model_capabilities};
pub use codex::EndpointCache as CodexEndpointCache;
use serde_json::{Value, json};
use vertebrae_core::session::{
    HarnessError, HarnessRuntime, ProviderThreadRef, RequestConfig, SessionId,
    TranscriptChildSession, TranscriptReplayPage, TranscriptReplayPageRequest,
    TranscriptReplayRequest,
};
use vertebrae_core::{
    AgentConfig, BuiltinProvider, PermissionMode, ProviderId, ProviderProfile, StepHarness,
};

mod factory_config;
pub use factory_config::{
    ClaudeSettings, CodexSettings, CredentialSource, ExecutableState, HarnessFactoryConfig,
    TypeSafeSettings,
};

/// Options supplied for one runtime construction. `AgentConfig` is the
/// daemon's persisted input; local chat builds the same shape from its UI
/// options before calling the factory.
#[derive(Debug, Clone)]
pub struct HarnessRuntimeOptions {
    pub agent_config: AgentConfig,
    pub request_config: RequestConfig,
}

/// A selected runtime plus the normalized portable request options that must
/// be used with it.
pub struct HarnessRuntimeInstance {
    pub provider: ProviderId,
    pub harness: StepHarness,
    pub runtime: Arc<dyn HarnessRuntime>,
    pub request_config: RequestConfig,
}

/// The provider a request resolved to and the harness that runs it. Custom
/// providers carry their validated config.toml profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedProvider {
    Builtin(BuiltinProvider),
    Custom {
        id: ProviderId,
        profile: Box<ProviderProfile>,
    },
}

impl ResolvedProvider {
    pub fn id(&self) -> ProviderId {
        match self {
            Self::Builtin(provider) => provider.id(),
            Self::Custom { id, .. } => id.clone(),
        }
    }

    pub fn harness(&self) -> StepHarness {
        match self {
            Self::Builtin(provider) => provider.harness(),
            Self::Custom { profile, .. } => profile.harness,
        }
    }

    pub fn builtin_provider(&self) -> Option<BuiltinProvider> {
        match self {
            Self::Builtin(provider) => Some(*provider),
            Self::Custom { .. } => None,
        }
    }

    /// Whether the provider runs `model`, as far as this machine knows.
    /// `codex_upstream` names a Codex model provider with models of its own.
    pub fn check_model(
        &self,
        model: Option<&str>,
        codex_upstream: Option<&str>,
    ) -> Result<(), HarnessError> {
        let checked = match self {
            Self::Builtin(provider) => {
                let upstream = codex_upstream.filter(|_| *provider == BuiltinProvider::Openai);
                vertebrae_core::model_catalog::validate_provider_model_with_codex_provider(
                    *provider, model, upstream,
                )
                .map_err(|error| error.to_string())
            }
            Self::Custom { id, profile } => match model {
                Some(model) => profile.resolve_model(id, Some(model)).map(drop),
                None => Ok(()),
            },
        };
        checked.map_err(HarnessError::InvalidRequest)
    }

    fn profile(&self) -> Option<&ProviderProfile> {
        match self {
            Self::Builtin(_) => None,
            Self::Custom { profile, .. } => Some(profile),
        }
    }
}

/// Resolve the provider and harness for an optional step harness selector
/// and `AgentConfig.provider`.
///
/// - No provider: the harness's built-in provider, or Anthropic/Claude when
///   no harness is selected either.
/// - A built-in provider runs on its own harness.
/// - A custom provider must have a valid profile in `profiles`; its harness
///   comes from the profile.
///
/// An explicit harness that disagrees with the provider's harness fails
/// instead of silently switching runtimes.
pub fn resolve_provider(
    harness: Option<StepHarness>,
    agent_config: &AgentConfig,
    profiles: &BTreeMap<ProviderId, ProviderProfile>,
) -> Result<ResolvedProvider, HarnessError> {
    let resolved = match &agent_config.provider {
        None => ResolvedProvider::Builtin(
            harness.map_or(BuiltinProvider::Anthropic, BuiltinProvider::for_harness),
        ),
        Some(id) => match id.builtin() {
            Some(builtin) => ResolvedProvider::Builtin(builtin),
            None => {
                let profile = profiles.get(id).ok_or_else(|| {
                    HarnessError::InvalidRequest(format!(
                        "provider '{id}' is not configured on this machine; add [providers.{id}] to config.toml"
                    ))
                })?;
                profile.validate(id).map_err(HarnessError::InvalidRequest)?;
                ResolvedProvider::Custom {
                    id: id.clone(),
                    profile: Box::new(profile.clone()),
                }
            }
        },
    };
    if let Some(harness) = harness
        && harness != resolved.harness()
    {
        return Err(HarnessError::InvalidRequest(format!(
            "step harness '{}' conflicts with agent_config.provider '{}', which runs on the '{}' harness",
            harness,
            resolved.id(),
            resolved.harness()
        )));
    }
    Ok(resolved)
}

/// Environment, arguments, and model that point a one-off provider CLI
/// invocation (for example `claude --print` or `codex exec`) at a custom
/// provider. Produced by the adapters' own translation; Debug output lists
/// environment keys only.
#[derive(Clone, PartialEq, Eq)]
pub struct CustomProviderProcessLaunch {
    pub environment: BTreeMap<String, String>,
    pub args: Vec<String>,
    pub model: String,
}

impl fmt::Debug for CustomProviderProcessLaunch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CustomProviderProcessLaunch")
            .field("environment", &self.environment.keys().collect::<Vec<_>>())
            .field("args", &self.args)
            .field("model", &self.model)
            .finish()
    }
}

#[derive(Clone, Default)]
pub struct HarnessRuntimeFactory {
    config: HarnessFactoryConfig,
}

/// Validated executable and literal arguments for an ACP agent.
#[derive(Clone)]
pub struct AcpLaunch {
    executable: PathBuf,
    args: Vec<String>,
}

impl AcpLaunch {
    pub fn resolve(
        executable: &Path,
        args: Vec<String>,
        search_path: Option<&std::ffi::OsStr>,
    ) -> Result<Self, HarnessError> {
        if args.iter().any(|arg| arg.contains('\0')) {
            return Err(HarnessError::InvalidRequest(
                "ACP arguments cannot contain a NUL character.".into(),
            ));
        }
        let check = runtime::ExecutableCheck::AbsoluteExecutable;
        let found = if executable.is_absolute() {
            check.accepts(executable).then(|| executable.to_path_buf())
        } else if executable.components().count() == 1
            && executable.file_name().is_some()
            && executable.as_os_str() == executable.file_name().unwrap_or_default()
        {
            let path = search_path
                .map(std::ffi::OsStr::to_os_string)
                .or_else(|| env::var_os("PATH"))
                .unwrap_or_default();
            check.find(&path, executable)
        } else {
            return Err(HarnessError::InvalidRequest(
                "Enter an absolute ACP executable path or a command on PATH.".into(),
            ));
        };
        let executable = found.ok_or_else(|| {
            HarnessError::Unavailable(format!(
                "ACP executable '{}' was not found or is not executable",
                executable.display()
            ))
        })?;
        Ok(Self { executable, args })
    }

    fn into_runtime(self, environment: BTreeMap<String, String>) -> AcpRuntime {
        AcpRuntime::new(self.executable, self.args, environment)
    }
}

impl HarnessRuntimeFactory {
    pub fn new(config: HarnessFactoryConfig) -> Self {
        Self { config }
    }

    pub fn create_acp_provider(
        &self,
        id: &ProviderId,
        profile: &ProviderProfile,
    ) -> Result<Arc<AcpRuntime>, HarnessError> {
        profile.validate(id).map_err(HarnessError::InvalidRequest)?;
        let executable = profile.executable.as_deref().ok_or_else(|| {
            HarnessError::InvalidRequest(format!("Set the executable in [providers.{id}]"))
        })?;
        let launch = AcpLaunch::resolve(
            executable,
            profile.args.clone(),
            self.config.search_path.as_deref(),
        )
        .map_err(|error| {
            HarnessError::Unavailable(format!(
                "ACP provider '{id}': {error}. Check [providers.{id}] and the login shell PATH."
            ))
        })?;
        let mut environment = self.config.environment.clone();
        environment.extend(profile.env.clone());
        Ok(Arc::new(launch.into_runtime(environment)))
    }

    pub fn resolve_provider(
        &self,
        harness: Option<StepHarness>,
        agent_config: &AgentConfig,
    ) -> Result<ResolvedProvider, HarnessError> {
        resolve_provider(harness, agent_config, &self.config.provider_profiles)
    }

    /// Construct a runtime without blocking an async worker on OS credential
    /// access (which can wait for a locked store or an OS approval prompt).
    pub async fn create_async(
        self,
        options: HarnessRuntimeOptions,
    ) -> Result<HarnessRuntimeInstance, HarnessError> {
        self.create_for_harness_async(None, options).await
    }

    pub async fn create_for_harness_async(
        self,
        harness: Option<StepHarness>,
        options: HarnessRuntimeOptions,
    ) -> Result<HarnessRuntimeInstance, HarnessError> {
        tokio::task::spawn_blocking(move || self.create_for_harness(harness, options))
            .await
            .map_err(|_| HarnessError::Operation("Provider construction failed".into()))?
    }

    pub fn create(
        &self,
        options: HarnessRuntimeOptions,
    ) -> Result<HarnessRuntimeInstance, HarnessError> {
        self.create_for_harness(None, options)
    }

    /// Construct the runtime selected by a workflow step. An absent selector
    /// resolves the harness from the provider (Anthropic when unset).
    pub fn create_for_harness(
        &self,
        harness: Option<StepHarness>,
        options: HarnessRuntimeOptions,
    ) -> Result<HarnessRuntimeInstance, HarnessError> {
        let resolved = self.resolve_provider(harness, &options.agent_config)?;
        let selected_harness = resolved.harness();
        self.create_for_resolved(resolved, options)
            .map_err(|error| match (harness, error) {
                (Some(_), HarnessError::Unavailable(reason)) => HarnessError::Unavailable(format!(
                    "selected '{}' harness is unavailable: {reason}",
                    selected_harness
                )),
                (_, error) => error,
            })
    }

    fn create_for_resolved(
        &self,
        resolved: ResolvedProvider,
        options: HarnessRuntimeOptions,
    ) -> Result<HarnessRuntimeInstance, HarnessError> {
        if options.request_config.locked_down()
            && !matches!(resolved.harness(), StepHarness::Claude | StepHarness::Codex)
        {
            let policy = match options.request_config.read_only {
                true => "read-only",
                false => "files-only",
            };
            let message = format!("{policy} policy is unsupported by '{}'", resolved.harness());

            return Err(HarnessError::Unsupported(message));
        }

        vertebrae_core::validate_harness_agent_config(resolved.harness(), &options.agent_config)
            .map_err(|error| HarnessError::InvalidRequest(error.to_string()))?;
        if resolved.profile().is_some() && options.agent_config.codex_model_provider.is_some() {
            return Err(HarnessError::InvalidRequest(format!(
                "codex_model_provider cannot be combined with custom provider '{}'; the provider's config.toml entry selects the upstream",
                resolved.id()
            )));
        }
        let request_config =
            normalized_request_config(&resolved, &options.agent_config, options.request_config)?;
        let runtime: Arc<dyn HarnessRuntime> = match resolved.harness() {
            StepHarness::Claude => {
                Arc::new(self.build_claude(&resolved, &options.agent_config, &request_config)?)
            }
            StepHarness::Codex => {
                Arc::new(self.build_codex(&resolved, &options.agent_config, &request_config)?)
            }
            StepHarness::Typesafe => Arc::new(self.build_typesafe(&resolved, &request_config)?),
            StepHarness::Acp => self.create_acp_provider(
                &resolved.id(),
                resolved.profile().ok_or_else(|| {
                    HarnessError::InvalidRequest(
                        "Select a named ACP provider from [providers.<id>]".into(),
                    )
                })?,
            )?,
        };
        Ok(HarnessRuntimeInstance {
            provider: resolved.id(),
            harness: resolved.harness(),
            runtime,
            request_config,
        })
    }

    /// Translate a configured custom Claude/Codex provider into the launch
    /// settings for a one-off CLI process that runs its default model.
    pub fn custom_provider_process_launch(
        &self,
        id: &ProviderId,
    ) -> Result<CustomProviderProcessLaunch, HarnessError> {
        let resolved =
            self.resolve_provider(None, &AgentConfig::new().with_provider(id.clone()))?;
        let Some(profile) = resolved.profile() else {
            return Err(HarnessError::InvalidRequest(format!(
                "provider '{id}' is built in, not a custom provider"
            )));
        };
        let model = profile
            .resolve_model(id, None)
            .map_err(HarnessError::InvalidRequest)?;
        let api_key = self.custom_provider_api_key(&resolved.id(), profile)?;
        match resolved.harness() {
            StepHarness::Claude => Ok(CustomProviderProcessLaunch {
                environment: ClaudeProviderEndpoint {
                    base_url: profile.base_url.clone(),
                    auth_token: api_key,
                    environment: profile.env.clone(),
                }
                .launch_environment(),
                args: Vec::new(),
                model,
            }),
            StepHarness::Codex => {
                let provider = CodexCustomModelProvider {
                    id: id.to_string(),
                    base_url: profile.base_url.clone(),
                    api_key,
                    wire_api: profile
                        .wire_api
                        .map(|wire_api| wire_api.as_str().to_string()),
                    environment: profile.env.clone(),
                };
                let mut args = provider.config_overrides();
                args.extend(["-c".to_string(), format!("model_provider=\"{id}\"")]);
                Ok(CustomProviderProcessLaunch {
                    environment: provider.launch_environment(),
                    args,
                    model,
                })
            }
            StepHarness::Typesafe => Err(HarnessError::Unsupported(format!(
                "provider '{id}' runs on the typesafe harness, which has no CLI process"
            ))),
            StepHarness::Acp => Err(HarnessError::Unsupported(format!(
                "provider '{id}' runs on the acp harness, which has no custom CLI launch"
            ))),
        }
    }

    /// Read a credential environment variable, preferring the factory's
    /// captured environment over the process environment.
    fn lookup_environment(&self, name: &str) -> Option<String> {
        self.config
            .environment
            .get(name)
            .cloned()
            .or_else(|| env::var(name).ok())
    }

    /// Resolve a custom provider credential. A configured but missing
    /// `api_key_env` fails instead of silently sending no credential.
    fn custom_provider_api_key(
        &self,
        id: &ProviderId,
        profile: &ProviderProfile,
    ) -> Result<Option<String>, HarnessError> {
        let environment_key = profile
            .api_key_env
            .as_deref()
            .and_then(|name| self.lookup_environment(name.trim()))
            .filter(|value| !value.trim().is_empty());
        let api_key = match environment_key {
            Some(value) => Some(value),
            None => vertebrae_credentials::resolve(
                &vertebrae_credentials::OsSecretStore,
                profile.api_key_secret.as_deref(),
                profile.api_key.as_deref(),
            )
            .map_err(|error| HarnessError::Unavailable(error.to_string()))?,
        };
        if api_key.is_none()
            && let Some(name) = &profile.api_key_env
        {
            return Err(HarnessError::Unavailable(format!(
                "provider '{}' credential is not configured; set {} in the environment or api_key in [providers.{}]",
                id,
                name.trim(),
                id
            )));
        }
        Ok(api_key)
    }

    /// Discover and replay a durable provider transcript without exposing
    /// provider-specific JSONL formats to the caller.
    pub fn replay_transcript(
        &self,
        harness: StepHarness,
        request: &TranscriptReplayRequest,
    ) -> Result<Option<TranscriptReplay>, HarnessError> {
        match harness {
            StepHarness::Claude => {
                ClaudeTranscriptReplay::new(self.config.transcript_home_dir.clone()).replay(request)
            }
            StepHarness::Codex => {
                CodexTranscriptReplay::new(self.config.transcript_home_dir.clone()).replay(request)
            }
            StepHarness::Typesafe | StepHarness::Acp => Ok(None),
        }
    }

    /// Provider-owned parent identity for history classification, without replay.
    pub fn transcript_parent_session(
        &self,
        harness: StepHarness,
        request: &TranscriptReplayRequest,
    ) -> Result<Option<vertebrae_core::session::ProviderResumeId>, HarnessError> {
        match harness {
            StepHarness::Codex => {
                CodexTranscriptReplay::new(self.config.transcript_home_dir.clone())
                    .parent_session(request)
            }
            StepHarness::Claude | StepHarness::Typesafe | StepHarness::Acp => Ok(None),
        }
    }

    /// Discover directly spawned conversations through their provider adapter.
    pub fn discover_child_sessions(
        &self,
        harness: StepHarness,
        request: &TranscriptReplayRequest,
    ) -> Result<Vec<TranscriptChildSession>, HarnessError> {
        match harness {
            StepHarness::Claude => {
                ClaudeTranscriptReplay::new(self.config.transcript_home_dir.clone())
                    .child_sessions(request)
            }
            StepHarness::Codex => {
                CodexTranscriptReplay::new(self.config.transcript_home_dir.clone())
                    .child_sessions(request)
            }
            StepHarness::Typesafe | StepHarness::Acp => Ok(Vec::new()),
        }
    }

    /// Discover and load one page of a durable provider transcript while
    /// keeping provider-specific indexing and decoding inside its adapter.
    pub fn replay_transcript_page(
        &self,
        harness: StepHarness,
        request: &TranscriptReplayRequest,
        page: &TranscriptReplayPageRequest,
    ) -> Result<Option<TranscriptReplayPage>, HarnessError> {
        match harness {
            StepHarness::Claude => {
                ClaudeTranscriptReplay::new(self.config.transcript_home_dir.clone())
                    .replay_page(request, page)
            }
            StepHarness::Codex => {
                CodexTranscriptReplay::new(self.config.transcript_home_dir.clone())
                    .replay_page(request, page)
            }
            StepHarness::Typesafe | StepHarness::Acp => Ok(None),
        }
    }

    fn build_claude(
        &self,
        resolved: &ResolvedProvider,
        agent_config: &AgentConfig,
        request_config: &RequestConfig,
    ) -> Result<ClaudeRuntime, HarnessError> {
        self.claude_provider_config(resolved, agent_config, request_config)
            .map(ClaudeRuntime::new)
    }

    fn claude_endpoint(
        &self,
        resolved: &ResolvedProvider,
        request_config: &RequestConfig,
    ) -> Result<Option<ClaudeProviderEndpoint>, HarnessError> {
        match resolved {
            ResolvedProvider::Custom { id, profile } => Ok(Some(ClaudeProviderEndpoint {
                base_url: profile.base_url.clone(),
                auth_token: self.custom_provider_api_key(id, profile)?,
                environment: profile.env.clone(),
            })),
            ResolvedProvider::Builtin(_) => {
                resolved.check_model(request_config.model.as_deref(), None)?;
                Ok(None)
            }
        }
    }

    fn claude_provider_config(
        &self,
        resolved: &ResolvedProvider,
        agent_config: &AgentConfig,
        request_config: &RequestConfig,
    ) -> Result<ClaudeProviderConfig, HarnessError> {
        let endpoint = self.claude_endpoint(resolved, request_config)?;
        let mut agent_config = agent_config.clone();
        if agent_config.model.is_none() {
            agent_config.model = request_config.model.clone();
        }
        let permission_mode = agent_config
            .permission_mode
            .as_ref()
            .or(self.config.default_permission_mode.as_ref())
            .cloned();
        let settings = &self.config.claude;
        let mut provider = ClaudeProviderConfig {
            executable: settings.executable.path().cloned(),
            search_path: self
                .config
                .search_path
                .clone()
                .or_else(|| env::var_os("PATH")),
            environment: self.config.environment.clone(),
            endpoint,
            prelude: ClaudeProviderPrelude {
                settings_path: settings.settings_path.clone(),
                args: Vec::new(),
            },
            plugin_roots: settings.plugin_roots.clone(),
            installed_skills_roots: self.config.installed_skills_roots.clone(),
            agent_paths: settings.agent_paths.clone(),
            permission_mode,
            permission_prompt_tool: settings.permission_prompt_tool.clone(),
            mcp_config: settings.mcp_config.clone(),
            mcp_policy: settings.mcp_policy,
            root_locator_resolver: settings.root_locator_resolver.clone(),
            ..ClaudeProviderConfig::default()
        };

        settings
            .executable
            .validate(|| provider.resolve_executable())?;
        runtime::validate_directory(request_config.working_directory.as_deref())?;
        if request_config.working_directory.is_some()
            && !request_config.locked_down()
            && let Some(root) = &settings.managed_plugin_root
        {
            merge_plugin_root(&mut agent_config, root);
        }
        agent_config.json_schema = None;

        if request_config.locked_down() {
            agent_config.plugin_dirs.clear();
            agent_config.mcp_config.clear();
            agent_config.tools.clear();
            agent_config.allowed_tools.clear();
            agent_config.agents = None;
            agent_config.permission_mode = None;
        }

        provider.prelude.args = agent_config.to_claude_cli_args();
        if request_config.read_only {
            provider.restrict_to_read_only();
        } else if request_config.files_only {
            provider.restrict_to_files();
        }

        Ok(provider)
    }

    /// The settings that select and reach the managed Codex App Server
    /// daemon, shared by every Codex runtime this factory builds.
    fn codex_daemon_config(&self) -> CodexProviderConfig {
        CodexProviderConfig {
            executable: self.config.codex.executable.path().cloned(),
            search_path: self
                .config
                .search_path
                .clone()
                .or_else(|| env::var_os("PATH")),
            environment: self.config.environment.clone(),
            endpoints: Arc::clone(&self.config.codex.endpoints),
            ..CodexProviderConfig::default()
        }
    }

    /// Starts the managed Codex App Server daemon ahead of the first Codex
    /// session, which then attaches to it without waiting for it to start.
    /// Does nothing when Codex is not installed.
    pub async fn prewarm_codex_app_server(&self) {
        let config = self.codex_daemon_config();
        if config.resolve_executable().is_ok() {
            ManagedCodexAppServerLauncher::prewarm(config).await;
        }
    }

    fn build_codex(
        &self,
        resolved: &ResolvedProvider,
        agent_config: &AgentConfig,
        request_config: &RequestConfig,
    ) -> Result<CodexRuntime, HarnessError> {
        let custom_model_provider = match resolved.profile() {
            Some(profile) => Some(CodexCustomModelProvider {
                id: resolved.id().to_string(),
                base_url: profile.base_url.clone(),
                api_key: self.custom_provider_api_key(&resolved.id(), profile)?,
                wire_api: profile
                    .wire_api
                    .map(|wire_api| wire_api.as_str().to_string()),
                environment: profile.env.clone(),
            }),
            None => {
                resolved.check_model(
                    request_config.model.as_deref(),
                    agent_config.codex_model_provider.as_deref(),
                )?;
                None
            }
        };
        let permission_mode = agent_config
            .permission_mode
            .as_ref()
            .or(self.config.default_permission_mode.as_ref());
        let mut provider = CodexProviderConfig {
            model_provider: agent_config.codex_model_provider.clone(),
            custom_model_provider,
            permission: codex_permission_config(permission_mode, &agent_config.disallowed_tools),
            installed_skills_roots: self.config.installed_skills_roots.clone(),
            ..self.codex_daemon_config()
        };
        if request_config.read_only {
            provider.permission.restrict_to_read_only();
        } else if request_config.files_only {
            provider.permission.restrict_to_files();
        }

        self.config
            .codex
            .executable
            .validate(|| provider.resolve_executable())?;
        Ok(CodexRuntime::new(provider))
    }

    fn typesafe_api_key(&self) -> Result<Option<String>, HarnessError> {
        match &self.config.typesafe.credential {
            CredentialSource::Absent => Ok(None),
            CredentialSource::Inline(key) => Ok(Some(key.clone())),
            CredentialSource::Secret(reference) => match self
                .lookup_environment("TYPESAFE_API_KEY")
                .filter(|value| !value.trim().is_empty())
            {
                Some(value) => Ok(Some(value)),
                None => vertebrae_credentials::resolve(
                    &vertebrae_credentials::OsSecretStore,
                    Some(reference),
                    None,
                )
                .map_err(|error| HarnessError::Unavailable(error.to_string())),
            },
        }
    }

    fn build_typesafe(
        &self,
        resolved: &ResolvedProvider,
        request_config: &RequestConfig,
    ) -> Result<TypeSafeRuntime, HarnessError> {
        if let Some(profile) = resolved.profile() {
            // A custom TypeSafe provider replaces the [typesafe] section and
            // the TYPESAFE_* environment overrides for this step.
            let api_key = self.custom_provider_api_key(&resolved.id(), profile)?;
            let mut config = TypeSafeClientConfig::new(api_key.unwrap_or_default());
            if let Some(url) = &profile.url {
                config = config.with_url(url.clone());
            }
            return TypeSafeRuntime::from_config(config).map_err(map_typesafe_configuration_error);
        }

        resolved.check_model(request_config.model.as_deref(), None)?;
        let api_key = self.typesafe_api_key()?;
        let mut config = TypeSafeClientConfig::new(api_key.unwrap_or_default());
        if let Some(base_url) = &self.config.typesafe.base_url {
            config = config.with_base_url(base_url.clone());
        } else if let Some(url) = &self.config.typesafe.url {
            config = config.with_url(url.clone());
        }
        TypeSafeRuntime::from_config(config).map_err(map_typesafe_configuration_error)
    }
}

fn normalized_request_config(
    resolved: &ResolvedProvider,
    agent_config: &AgentConfig,
    mut request_config: RequestConfig,
) -> Result<RequestConfig, HarnessError> {
    let harness = resolved.harness();
    let model = request_config.model.or_else(|| agent_config.model.clone());
    request_config.model = match resolved {
        ResolvedProvider::Custom { profile, .. }
            if harness == StepHarness::Acp && profile.models.is_empty() =>
        {
            model.or_else(|| profile.default_model.clone())
        }
        ResolvedProvider::Custom { id, profile } => Some(
            profile
                .resolve_model(id, model.as_deref())
                .map_err(HarnessError::InvalidRequest)?,
        ),
        ResolvedProvider::Builtin(provider) => {
            model.or_else(|| provider.default_model().map(str::to_owned))
        }
    };

    if request_config.reasoning_effort.is_none() {
        // Inherited workflow AgentConfig retains its existing policy. Explicit
        // native RequestConfig options are validated by the selected adapter.
        let inherited_effort = vertebrae_core::normalize_harness_reasoning_effort(
            harness,
            agent_config.reasoning_effort.as_deref(),
        )
        .map_err(|error| HarnessError::InvalidRequest(error.to_string()))?;

        request_config.reasoning_effort = inherited_effort;
    }
    request_config.speed_tier = request_config.speed_tier.or(agent_config.speed_tier);
    request_config.personality = request_config
        .personality
        .or_else(|| agent_config.personality.clone());
    request_config.verbosity = request_config.verbosity.or(agent_config.verbosity);
    request_config.output_schema = request_config
        .output_schema
        .or_else(|| agent_config.json_schema.clone());

    if harness == StepHarness::Claude {
        ClaudeProviderConfig::normalize_request_options(&mut request_config)?;
    } else {
        request_config.reasoning_effort = vertebrae_core::normalize_harness_reasoning_effort(
            harness,
            request_config.reasoning_effort.as_deref(),
        )
        .map_err(|error| HarnessError::InvalidRequest(error.to_string()))?;
        request_config.personality = vertebrae_core::normalize_harness_personality(
            harness,
            request_config.personality.as_deref(),
        )
        .map_err(|error| HarnessError::InvalidRequest(error.to_string()))?;
    }

    request_config.verbosity =
        vertebrae_core::normalize_harness_verbosity(harness, request_config.verbosity)
            .map_err(|error| HarnessError::InvalidRequest(error.to_string()))?;
    if harness == StepHarness::Typesafe {
        validate_typesafe_request_config(&request_config)?;
    }
    Ok(request_config)
}

fn validate_typesafe_request_config(config: &RequestConfig) -> Result<(), HarnessError> {
    let unsupported = [
        ("working_directory", config.working_directory.is_some()),
        ("speed_tier", config.speed_tier.is_some()),
        ("output_schema", config.output_schema.is_some()),
        (
            "developer_instructions",
            config.developer_instructions.is_some(),
        ),
        ("environment", !config.environment.is_empty()),
    ];
    if let Some((option, true)) = unsupported.into_iter().find(|(_, present)| *present) {
        return Err(HarnessError::Unsupported(format!(
            "TypeSafe does not support RequestConfig.{option}"
        )));
    }
    Ok(())
}

fn redacted_environment(environment: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    environment
        .iter()
        .map(|(key, value)| {
            let value = if key == "TYPESAFE_API_KEY"
                || key.ends_with("_API_KEY")
                || key.ends_with("_TOKEN")
                || key.ends_with("_SECRET")
                || key.ends_with("_PASSWORD")
            {
                "<redacted>".to_string()
            } else {
                value.clone()
            };
            (key.clone(), value)
        })
        .collect()
}

fn redacted_base_url(base_url: &Option<String>) -> Option<String> {
    base_url.as_ref().map(|value| {
        if value.contains('@') || value.contains('?') || value.contains('#') {
            "<redacted>".to_string()
        } else {
            value.clone()
        }
    })
}

fn resolve_typesafe_api_key(
    configured_api_key: Option<String>,
    environment_api_key: Option<String>,
) -> Option<String> {
    let nonblank = |value: String| (!value.trim().is_empty()).then_some(value);
    environment_api_key
        .and_then(nonblank)
        .or_else(|| configured_api_key.and_then(nonblank))
}

fn map_typesafe_configuration_error(error: TypeSafeError) -> HarnessError {
    match error {
        TypeSafeError::InvalidConfiguration(message) => HarnessError::InvalidRequest(message),
        TypeSafeError::InvalidRequest(_)
        | TypeSafeError::Timeout { .. }
        | TypeSafeError::Transport(_)
        | TypeSafeError::ResponseTooLarge
        | TypeSafeError::MalformedResponse(_)
        | TypeSafeError::ApiError { .. }
        | TypeSafeError::RequestSerialization(_) => {
            HarnessError::Unavailable(format!("TypeSafe provider is unavailable: {error}"))
        }
    }
}

fn merge_plugin_root(agent_config: &mut AgentConfig, plugin_root: &Path) {
    if !agent_config
        .plugin_dirs
        .iter()
        .any(|configured| Path::new(configured) == plugin_root)
    {
        agent_config
            .plugin_dirs
            .push(plugin_root.to_string_lossy().into_owned());
    }
}

fn codex_permission_config(
    mode: Option<&PermissionMode>,
    disallowed_tools: &[String],
) -> CodexPermissionConfig {
    let prefix_rules = disallowed_tools
        .iter()
        .filter_map(|tool| {
            tool.strip_prefix("Bash(")
                .and_then(|tool| tool.strip_suffix(')'))
        })
        .filter_map(|command| {
            let words = command
                .trim_end_matches('*')
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>();
            (!words.is_empty()).then(|| json!({"prefix_rule": words, "decision": "deny"}))
        })
        .collect::<Vec<_>>();
    CodexPermissionConfig::new(mode, prefix_rules)
}

pub fn daemon_opaque_claude_locator(
    session_id: &SessionId,
) -> Result<Option<ProviderThreadRef>, String> {
    Ok(Some(crate::claude::opaque_claude_root_locator(session_id)))
}

#[cfg(test)]
mod tests;
