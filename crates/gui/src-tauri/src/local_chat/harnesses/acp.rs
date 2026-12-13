use super::{Error, Info, Input, Kind, Runtime};
use async_trait::async_trait;
use futures::{stream, StreamExt};
use std::time::{Duration, Instant};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::sync::Mutex;
use vertebrae_core::session::SpeedTier;
use vertebrae_harness::{AcpDiscovery, AcpRuntime, HarnessFactoryConfig, HarnessRuntimeFactory};
use vertebrae_sacrum_client::config::lock_config_snapshot_at;

use super::{Launch, Provider, Sessions};
use crate::local_chat::harness::{
    LocalChatModelOption, LocalChatPermissionModeOption, LocalChatProviderInfo,
    LocalChatReasoningEffortOption, LocalChatSpeedTierOption,
};

type DiscoveryCache = HashMap<String, (Arc<AcpRuntime>, Instant, LocalChatProviderInfo)>;

pub(crate) struct AcpLocalChatHarness {
    discovery_cache: Mutex<DiscoveryCache>,
    config_path: Option<PathBuf>,
    sessions: Sessions,
}
#[derive(serde::Serialize, specta::Type)]
pub(crate) struct RecoveredAcpMessage {
    user: bool,
    text: String,
}

impl AcpLocalChatHarness {
    pub(crate) fn new(config_path: Option<PathBuf>) -> Self {
        Self {
            discovery_cache: Mutex::default(),
            config_path,
            sessions: Default::default(),
        }
    }

    async fn with_agents<T: Send + 'static>(
        path: Option<PathBuf>,
        read: impl FnOnce(
                &vertebrae_sacrum_client::VertebraeConfigFile,
                &HarnessRuntimeFactory,
            ) -> Result<T, Error>
            + Send
            + 'static,
    ) -> Result<T, Error> {
        tokio::task::spawn_blocking(move || {
            let shell = crate::shell_environment::user_shell_environment();
            let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
                search_path: Some(shell.path.into()),
                environment: shell.variables,
                ..Default::default()
            });
            match path {
                Some(path) => {
                    let snapshot = lock_config_snapshot_at(&path).map_err(|_| {
                        Error::StartFailed("Could not read ACP settings from config.toml.".into())
                    })?;
                    read(snapshot.config(), &factory)
                }
                None => read(&Default::default(), &factory),
            }
        })
        .await
        .map_err(|_| Error::StartFailed("Could not load ACP agent settings.".into()))?
    }

    async fn configured_adapter(
        path: Option<PathBuf>,
        provider_id: Option<String>,
    ) -> Result<Arc<AcpRuntime>, Error> {
        Self::with_agents(path, move |config, factory| {
            let id = provider_id
                .as_deref()
                .and_then(|id| id.strip_prefix("local:acp:"));
            let (key, agent) = config
                .acp_agents()
                .find(|(key, _)| Some(key.as_str()) == id)
                .ok_or_else(|| Error::StartFailed("Select a configured ACP connection.".into()))?;
            factory
                .create_acp_provider(key, agent)
                .map_err(|error| Error::StartFailed(error.to_string()))
        })
        .await
    }

    pub(crate) async fn recover_history(
        config_path: Option<PathBuf>,
        provider_id: String,
        provider_resume_id: String,
        working_dir: PathBuf,
    ) -> Result<Vec<RecoveredAcpMessage>, Error> {
        let adapter = Self::configured_adapter(config_path, Some(provider_id)).await?;
        let messages = adapter
            .load_history(Some(working_dir), &provider_resume_id)
            .await
            .map_err(|error| Error::StartFailed(error.to_string()))?;
        Ok(messages
            .into_iter()
            .map(|message| RecoveredAcpMessage {
                user: message.user,
                text: message.text,
            })
            .collect())
    }

    async fn entries(
        &self,
    ) -> Result<Vec<(LocalChatProviderInfo, Option<Arc<AcpRuntime>>)>, Error> {
        Self::with_agents(self.config_path.clone(), |config, factory| {
            Ok(config
                .acp_agents()
                .map(|(id, agent)| {
                    let adapter = factory.create_acp_provider(id, agent);
                    let provider = LocalChatProviderInfo {
                        id: format!("local:acp:{id}"),
                        label: agent.name.clone().unwrap_or_else(|| id.to_string()),
                        harness: Kind::Acp,
                        custom: true,
                        available: adapter.is_ok(),
                        unavailable_reason: adapter.as_ref().err().map(ToString::to_string),
                        models: (!agent.models.is_empty()).then(|| {
                            agent
                                .models
                                .iter()
                                .map(|id| LocalChatModelOption {
                                    id: id.clone(),
                                    label: id.clone(),
                                    supported_reasoning_effort_ids: None,
                                    supported_speed_tier_ids: None,
                                    supports_personality: None,
                                })
                                .collect()
                        }),
                        default_model_id: agent.default_model.clone(),
                        discovered: None,
                        supports_steering: None,
                    };
                    (provider, adapter.ok())
                })
                .collect::<Vec<_>>())
        })
        .await
    }
}
#[async_trait]
impl Provider for AcpLocalChatHarness {
    fn sessions(&self) -> &Sessions {
        &self.sessions
    }
    async fn prepare(&self, input: &Input, _: &Runtime) -> Result<Launch, Error> {
        if input.gate.is_some() {
            return Err(Error::UnsupportedHarness(self.kind()));
        }
        let adapter =
            Self::configured_adapter(self.config_path.clone(), input.provider_id.clone()).await?;
        Ok(Launch::new(
            adapter,
            input,
            vertebrae_core::session::RequestConfig {
                working_directory: input.working_dir.as_ref().map(Into::into),
                developer_instructions: Some(input.developer_instructions()),
                ..Default::default()
            },
        ))
    }
    fn kind(&self) -> Kind {
        Kind::Acp
    }

    async fn info(&self) -> Info {
        Info::from_capabilities(super::catalog::Capabilities::Acp(None))
    }
    async fn catalog_entries(&self) -> Result<(Info, Vec<LocalChatProviderInfo>), Error> {
        let entries = self.entries().await?;

        let mut cache = self.discovery_cache.lock().await;
        let mut previous = std::mem::take(&mut *cache);
        let probes = entries.into_iter().map(|(mut provider, adapter)| {
            let cached = previous.remove(&provider.id);

            async move {
                let Some(adapter) = adapter else {
                    return (provider, None);
                };
                if let Some((old, checked, result)) = cached {
                    if old == adapter && checked.elapsed() < Duration::from_secs(60) {
                        provider.discovered = result.discovered.clone();
                        provider.supports_steering = result.supports_steering;
                        provider.available = result.available;
                        provider.unavailable_reason = result.unavailable_reason.clone();
                        return (provider, Some((old, checked, result)));
                    }
                }
                match tokio::time::timeout(Duration::from_secs(12), adapter.discover())
                    .await
                    .map_err(|_| "ACP connection discovery timed out.".to_owned())
                    .and_then(|r| r.map_err(|e| e.to_string()))
                {
                    Ok(discovered) => {
                        provider.supports_steering = Some(discovered.supports_steering);
                        provider.discovered = Some(Info::from_capabilities(
                            super::catalog::Capabilities::Acp(Some(discovered)),
                        ));
                    }
                    Err(error) => {
                        provider.available = false;
                        provider.unavailable_reason = Some(error);
                    }
                }
                let cached = (adapter, Instant::now(), provider.clone());
                (provider, Some(cached))
            }
        });
        let mut probes = stream::iter(probes).buffered(2);
        let mut providers = Vec::new();
        while let Some((mut provider, cached)) = probes.next().await {
            if let Some(cached) = cached {
                cache.insert(provider.id.clone(), cached);
            }
            restrict_models(&mut provider);
            providers.push(provider);
        }
        let mut info = self.info().await;
        info.available = providers.iter().any(|provider| provider.available);
        Ok((info, providers))
    }
}
fn restrict_models(provider: &mut LocalChatProviderInfo) {
    if let Some(discovered) = &mut provider.discovered {
        if let Some(configured) = provider.models.take() {
            discovered
                .models
                .retain(|model| configured.iter().any(|entry| entry.id == model.id));
            if discovered.models.is_empty() {
                provider.available = false;
                provider.unavailable_reason =
                    Some("The ACP agent did not advertise any configured models.".into());
            }
        }
        let preferred = provider
            .default_model_id
            .take()
            .into_iter()
            .chain(discovered.default_model_id.take())
            .find(|model| discovered.models.iter().any(|entry| &entry.id == model));
        discovered.default_model_id =
            preferred.or_else(|| discovered.models.first().map(|entry| entry.id.clone()));
    }
}
impl Info {
    pub(super) fn with_discovery(mut self, discovery: AcpDiscovery) -> Self {
        let info = &mut self;
        add_options(info, &discovery);
        let AcpDiscovery {
            config,
            model_options,
            supports_resume,
            ..
        } = discovery;
        info.supports_resume = supports_resume;
        info.default_model_id = config.current("model").map(str::to_owned);
        info.default_reasoning_effort = config.current("thought_level").map(str::to_owned);
        info.models = config
            .choices("model")
            .map(|choice| {
                let settings = model_options
                    .iter()
                    .find(|(model, _)| model == &choice.value)
                    .map(|(_, settings)| settings)
                    .or_else(|| {
                        (config.current("model") == Some(&choice.value)).then_some(&config)
                    });
                LocalChatModelOption {
                    id: choice.value.clone(),
                    label: choice.name.clone(),
                    supported_reasoning_effort_ids: Some(
                        settings
                            .into_iter()
                            .flat_map(|settings| settings.choices("thought_level"))
                            .map(|effort| effort.value.clone())
                            .collect(),
                    ),
                    supported_speed_tier_ids: Some(
                        settings
                            .into_iter()
                            .flat_map(|settings| settings.choices("speed"))
                            .filter(|tier| SpeedTier::parse(&tier.value).is_some())
                            .map(|tier| tier.value.clone())
                            .collect(),
                    ),
                    supports_personality: None,
                }
            })
            .collect();
        info.permission_modes = Some(
            config
                .permission_modes()
                .map(|(mode, choice)| LocalChatPermissionModeOption {
                    id: mode,
                    label: choice.name.clone(),
                    is_default: config.current("mode") == Some(&choice.value),
                })
                .collect(),
        );
        self
    }
}
fn add_options(info: &mut Info, discovery: &AcpDiscovery) {
    let AcpDiscovery {
        config,
        model_options,
        ..
    } = discovery;
    for settings in
        std::iter::once(config).chain(model_options.iter().map(|(_, settings)| settings))
    {
        for choice in settings.choices("thought_level") {
            if !info
                .reasoning_efforts
                .iter()
                .any(|effort| effort.id == choice.value)
            {
                info.reasoning_efforts.push(LocalChatReasoningEffortOption {
                    id: choice.value.clone(),
                    label: choice.name.clone(),
                });
            }
        }
        for choice in settings.choices("speed") {
            if SpeedTier::parse(&choice.value).is_some()
                && !info.speed_tiers.iter().any(|tier| tier.id == choice.value)
            {
                info.speed_tiers.push(LocalChatSpeedTierOption {
                    id: choice.value.clone(),
                    label: choice.name.clone(),
                    is_default: config.current("speed") == Some(&choice.value),
                });
            }
        }
    }
}
#[tokio::test]
async fn missing_connection_does_not_fall_back_to_another_agent() {
    assert!(matches!(
        AcpLocalChatHarness::configured_adapter(None, Some("local:acp:missing".into())).await,
        Err(Error::StartFailed(_))
    ));
}
