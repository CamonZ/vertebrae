use super::*;
use std::ffi::OsString;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ExecutableState {
    #[default]
    Unresolved,
    Configured(PathBuf),
    Resolved(PathBuf),
    Unavailable(String),
}

impl ExecutableState {
    pub fn snapshot(path: Option<PathBuf>, diagnostic: Option<String>, provider: &str) -> Self {
        match path {
            Some(path) => Self::Resolved(path),
            None => Self::Unavailable(diagnostic.unwrap_or_else(|| {
                format!("{provider} provider executable was not resolved at startup")
            })),
        }
    }

    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            Self::Configured(path) | Self::Resolved(path) => Some(path),
            Self::Unresolved | Self::Unavailable(_) => None,
        }
    }

    pub(super) fn validate(
        &self,
        lookup: impl FnOnce() -> Result<PathBuf, HarnessError>,
    ) -> Result<(), HarnessError> {
        match self {
            Self::Configured(_) | Self::Unresolved => lookup().map(drop),
            Self::Resolved(_) => Ok(()),
            Self::Unavailable(reason) => Err(HarnessError::Unavailable(reason.clone())),
        }
    }
}

#[derive(Clone, Default)]
pub enum CredentialSource {
    #[default]
    Absent,
    Inline(String),
    Secret(String),
}

impl From<Option<String>> for CredentialSource {
    fn from(key: Option<String>) -> Self {
        key.map_or(Self::Absent, Self::Inline)
    }
}

impl CredentialSource {
    pub fn inline(&self) -> Option<&String> {
        if let Self::Inline(key) = self {
            Some(key)
        } else {
            None
        }
    }

    pub fn secret(&self) -> Option<&String> {
        if let Self::Secret(key) = self {
            Some(key)
        } else {
            None
        }
    }
}

#[derive(Clone, Default)]
pub struct TypeSafeSettings {
    pub credential: CredentialSource,
    pub base_url: Option<String>,
    pub url: Option<String>,
}

impl TypeSafeSettings {
    pub fn set_secret(&mut self, reference: Option<String>) {
        if let Some(reference) = reference {
            self.credential = CredentialSource::Secret(reference);
        }
    }
}

#[derive(Clone, Default)]
pub struct CodexSettings {
    pub executable: ExecutableState,
    pub endpoints: Arc<CodexEndpointCache>,
}

#[derive(Clone, Default)]
pub struct ClaudeSettings {
    pub executable: ExecutableState,
    pub settings_path: Option<PathBuf>,
    pub agent_paths: Vec<PathBuf>,
    pub permission_prompt_tool: Option<String>,
    pub mcp_config: Option<Value>,
    pub mcp_policy: ClaudeMcpPolicy,
    pub root_locator_resolver: Option<Arc<dyn ClaudeRootLocatorResolver>>,
    pub plugin_roots: Vec<PathBuf>,
    pub managed_plugin_root: Option<PathBuf>,
}

#[derive(Clone, Default)]
pub struct HarnessFactoryConfig {
    pub claude: ClaudeSettings,
    pub codex: CodexSettings,
    pub typesafe: TypeSafeSettings,
    pub search_path: Option<OsString>,
    pub environment: BTreeMap<String, String>,
    pub installed_skills_roots: Vec<PathBuf>,
    /// Optional home directory override for provider-owned transcript replay.
    /// Runtime launch still uses the process environment as before.
    pub transcript_home_dir: Option<PathBuf>,
    pub default_permission_mode: Option<PermissionMode>,
    pub provider_profiles: BTreeMap<ProviderId, ProviderProfile>,
}

impl fmt::Debug for HarnessFactoryConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HarnessFactoryConfig")
            .field("claude", &self.claude.executable)
            .field("codex", &self.codex.executable)
            .field("environment", &redacted_environment(&self.environment))
            .field("transcript_home_dir", &self.transcript_home_dir)
            .field("default_permission_mode", &self.default_permission_mode)
            .field(
                "typesafe_api_key",
                &self.typesafe.credential.inline().map(|_| "<redacted>"),
            )
            .field(
                "typesafe_base_url",
                &redacted_base_url(&self.typesafe.base_url),
            )
            .field(
                "typesafe_url",
                &self.typesafe.url.as_ref().map(|_| "<redacted>"),
            )
            .field("provider_profiles", &self.provider_profiles)
            .finish()
    }
}

impl HarnessFactoryConfig {
    /// Capture server startup configuration once. Explicit struct fields may
    /// still be supplied by an embedding server and take precedence when the
    /// factory constructs a TypeSafe client.
    pub fn from_environment() -> Self {
        Self::from_environment_with_typesafe_configured_settings(None, None)
    }

    /// Freeze the selected request's credential into this owned factory
    /// config. Call while holding the shared config read guard when using live
    /// file settings. No session is started, and unused providers are untouched.
    pub fn resolve_request_credentials(
        &mut self,
        harness: Option<StepHarness>,
        agent: &AgentConfig,
    ) -> Result<(), HarnessError> {
        let factory = HarnessRuntimeFactory::new(self.clone());
        let resolved = factory.resolve_provider(harness, agent)?;
        if let ResolvedProvider::Custom { id, mut profile } = resolved {
            profile.api_key = factory.custom_provider_api_key(&id, &profile)?;
            profile.api_key_secret = None;
            self.provider_profiles.insert(id, *profile);
        } else if resolved.harness() == StepHarness::Typesafe {
            self.typesafe.credential = factory.typesafe_api_key()?.into();
        }
        Ok(())
    }

    /// Capture environment configuration while using the shared app config as
    /// the TypeSafe key fallback. A nonblank environment key takes precedence.
    pub fn from_environment_with_typesafe_configured_api_key(
        configured_api_key: Option<String>,
    ) -> Self {
        Self::from_environment_with_typesafe_configured_settings(configured_api_key, None)
    }

    /// Capture environment configuration while using shared app config as
    /// fallbacks for the TypeSafe key and full endpoint URL. The legacy base
    /// URL environment override takes precedence over the configured URL.
    pub fn from_environment_with_typesafe_configured_settings(
        configured_api_key: Option<String>,
        configured_url: Option<String>,
    ) -> Self {
        let environment_api_key = env::var("TYPESAFE_API_KEY").ok();
        Self {
            typesafe: TypeSafeSettings {
                credential: resolve_typesafe_api_key(configured_api_key, environment_api_key)
                    .into(),
                base_url: env::var("TYPESAFE_BASE_URL").ok(),
                url: configured_url,
            },
            ..Self::default()
        }
    }
}
