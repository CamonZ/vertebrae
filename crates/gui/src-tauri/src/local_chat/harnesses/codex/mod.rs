use super::catalog::Capabilities;
use super::{warn, Launch, Provider, Sessions};
use super::{Error, Info, Input, Kind, Policy, Runtime};
use crate::helpers::build_augmented_path_from;
use crate::local_chat::binaries::ProviderBinaries;

use crate::shell_environment::user_shell_environment;
use async_trait::async_trait;

use std::{path::PathBuf, sync::Arc};
use tokio::sync::OnceCell;
use vertebrae_core::{AgentConfig, ProviderId};
use vertebrae_harness::{
    CodexEndpointCache, HarnessFactoryConfig, HarnessRuntimeFactory, HarnessRuntimeOptions,
};

pub(crate) struct CodexLocalChatHarness {
    sessions: Sessions,
    catalog: Arc<OnceCell<Info>>,
    binaries: Arc<ProviderBinaries>,
    /// Where the managed App Server daemon was last found, shared by every
    /// runtime this harness builds.
    endpoints: Arc<CodexEndpointCache>,
}

impl CodexLocalChatHarness {
    pub(crate) fn new() -> Self {
        Self::with_binaries(Arc::new(ProviderBinaries::new(user_shell_environment())))
    }

    pub(crate) fn with_binaries(binaries: Arc<ProviderBinaries>) -> Self {
        Self {
            sessions: Sessions::default(),
            catalog: Arc::new(OnceCell::new()),
            binaries,
            endpoints: Arc::default(),
        }
    }

    fn factory_config(
        &self,
        binary: PathBuf,
        installed_skills_roots: Vec<PathBuf>,
    ) -> HarnessFactoryConfig {
        let shell_environment = self.binaries.shell_environment();

        HarnessFactoryConfig {
            codex: vertebrae_harness::CodexSettings {
                endpoints: self.endpoints.clone(),
                executable: vertebrae_harness::ExecutableState::Configured(binary),
            },
            search_path: Some(build_augmented_path_from(&shell_environment.path).into()),
            environment: shell_environment.variables.clone(),
            installed_skills_roots,
            ..HarnessFactoryConfig::default()
        }
    }

    fn installed_skills_root(&self) -> Result<PathBuf, String> {
        let root = vertebrae_installer::installed_skills_dir().map_err(|e| e.to_string())?;
        if root.is_dir() {
            Ok(root)
        } else {
            Err(format!(
                "Installed skills directory invariant violated; directory does not exist: {}",
                root.display()
            ))
        }
    }

    async fn discover_info(&self) -> Info {
        Info::from_capabilities(Capabilities::Codex(self.discover().await))
    }

    async fn discover(&self) -> Result<vertebrae_core::session::HarnessCapabilities, String> {
        let binary = self.binaries.codex().await?;
        let instance = HarnessRuntimeFactory::new(self.factory_config(binary, vec![]))
            .create_async(HarnessRuntimeOptions {
                agent_config: AgentConfig::new().with_provider(ProviderId::openai()),
                request_config: Default::default(),
            })
            .await
            .map_err(|e| e.to_string())?;
        instance
            .runtime
            .capabilities()
            .await
            .map_err(|e| e.to_string())
    }
}

#[async_trait]
impl Provider for CodexLocalChatHarness {
    const POLICY: Policy = Policy {
        compaction: true,
        background_send: true,
        turn_id: |id, n| vertebrae_core::session::TurnId::new(format!("{id}:{n}")),
        ..Policy::new(Kind::Codex, "Codex default", |mut s| {
            s.model_id = explicit(
                s.model_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty()),
            )
            .map(str::to_owned);
            s.reasoning_effort = explicit(s.reasoning_effort.as_deref()).map(str::to_owned);
            Ok(super::settings(s))
        })
    };

    fn sessions(&self) -> &Sessions {
        &self.sessions
    }

    /// Starts the managed App Server daemon, so the first session only has
    /// to attach. Nothing is concluded from a failure here: the catalog is
    /// still discovered by the first caller that asks for it.
    async fn prewarm(&self) {
        if let Ok(binary) = self.binaries.codex().await {
            HarnessRuntimeFactory::new(self.factory_config(binary, Vec::new()))
                .prewarm_codex_app_server()
                .await;
        }
    }

    /// The catalog, kept once Codex has answered. A failed discovery is
    /// reported but not kept, so the next caller tries again.
    async fn info(&self) -> Info {
        self.catalog
            .get_or_try_init(|| async {
                let info = self.discover_info().await;
                if info.available {
                    Ok(info)
                } else {
                    Err(info)
                }
            })
            .await
            .map_or_else(|unavailable| unavailable, Clone::clone)
    }

    async fn prepare(&self, input: &Input, runtime: &Runtime) -> Result<Launch, Error> {
        let skills = self.installed_skills_root().map_err(Error::StartFailed)?;

        let (model, warning) = model_for(input.provider.as_ref(), input.model_id.as_deref());
        if let Some(warning) = warning {
            warn(runtime, input, self.kind(), warning);
        }

        let reasoning_effort = explicit(input.reasoning_effort.as_deref()).map(str::to_owned);
        let (personality, personality_warning) = resolve_codex_personality(
            &self.info().await,
            input.model_id.as_deref(),
            input.personality.clone(),
        );
        if let Some(warning) = personality_warning {
            warn(runtime, input, self.kind(), warning);
        }

        let binary = self.binaries.codex().await.map_err(Error::StartFailed)?;
        Launch::build(
            self.factory_config(binary, vec![skills]),
            input,
            ProviderId::openai(),
            vertebrae_core::session::RequestConfig {
                model,
                reasoning_effort,
                personality,
                ..Default::default()
            },
        )
        .await
    }

    async fn run_structured(
        &self,
        input: crate::local_chat::StructuredRunInput,
    ) -> Result<serde_json::Value, Error> {
        let binary = self.binaries.codex().await.map_err(Error::StartFailed)?;
        let factory_config = self.factory_config(binary, Vec::new());

        let (model, _) = model_for(input.provider.as_ref(), input.model_id.as_deref());
        let agent_config = AgentConfig {
            provider: Some(ProviderId::openai()),
            model,
            reasoning_effort: explicit(input.reasoning_effort.as_deref()).map(str::to_owned),
            ..AgentConfig::default()
        };

        let input = crate::local_chat::StructuredRunInput {
            reasoning_effort: agent_config.reasoning_effort.clone(),
            ..input
        };
        crate::local_chat::harnesses::structured_run::run_structured(
            factory_config,
            agent_config,
            input,
        )
        .await
    }
}

fn explicit(value: Option<&str>) -> Option<&str> {
    value.filter(|v| *v != "default")
}

fn model_for(
    provider: Option<&super::LocalChatProviderSelection>,
    requested: Option<&str>,
) -> (Option<String>, Option<String>) {
    super::resolve_model(provider, requested, || {
        (explicit(requested).map(str::to_owned), None)
    })
}

fn resolve_codex_personality(
    info: &Info,
    model_id: Option<&str>,
    requested: Option<String>,
) -> (Option<String>, Option<String>) {
    let Some(requested) = requested
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    else {
        return (None, None);
    };

    let supported_option = info
        .personality_options
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(|option| option.id == requested);

    let selected_model = model_id
        .and_then(|id| info.models.iter().find(|model| model.id == id))
        .or_else(|| info.models.iter().find(|model| model.id == "default"));
    let supports_personality = selected_model.and_then(|model| model.supports_personality);
    let supported = supported_option
        && (supports_personality == Some(true)
            || (requested == "none" && supports_personality == Some(false)));

    if supported {
        return (Some(requested), None);
    }

    (
        None,
        Some(format!(
            "Codex personality '{}' is unavailable for the selected model; using the provider default.",
            requested
        )),
    )
}

#[test]
fn config_reuses_the_endpoint_cache_and_pins_the_binary() {
    let harness = CodexLocalChatHarness::new();
    let binary = PathBuf::from("/test/codex");

    let config = harness.factory_config(binary.clone(), vec![]);

    assert!(Arc::ptr_eq(&config.codex.endpoints, &harness.endpoints));
    assert!(matches!(
        config.codex.executable,
        vertebrae_harness::ExecutableState::Configured(path) if path == binary
    ));
}
