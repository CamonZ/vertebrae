use super::{Error, Info, Input, Kind, Policy, Runtime, Settings};
use async_trait::async_trait;
use futures::{stream, StreamExt};
use std::time::{Duration, Instant};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::sync::Mutex;

use vertebrae_harness::{AcpRuntime, HarnessFactoryConfig, HarnessRuntimeFactory};
use vertebrae_sacrum_client::config::lock_config_snapshot_at;

use super::{Launch, Provider, Sessions};
use crate::harness::{LocalChatModelOption, LocalChatProviderInfo};

type DiscoveryCache = HashMap<String, (Arc<AcpRuntime>, Instant, LocalChatProviderInfo)>;

pub(crate) struct AcpLocalChatHarness {
    discovery_cache: Mutex<DiscoveryCache>,
    config_path: Option<PathBuf>,
    sessions: Sessions,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct RecoveredAcpMessage {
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

    async fn merge_discovery(&self, removed: DiscoveryCache, refreshed: DiscoveryCache) {
        let mut cache = self.discovery_cache.lock().await;
        for (id, (_, checked, _)) in removed {
            if cache.get(&id).is_some_and(|entry| entry.1 == checked) {
                cache.remove(&id);
            }
        }
        for (id, new) in refreshed {
            if cache.get(&id).is_none_or(|entry| entry.1 < new.1) {
                cache.insert(id, new);
            }
        }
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
    const POLICY: Policy = Policy::new(Kind::Acp, "Agent default", |s| {
        let requested = s.speed_tier.is_some();
        let settings = super::settings(s);
        if requested && settings.speed_tier.is_none() {
            return Err(Error::SendFailed("Unsupported ACP speed tier".into()));
        }
        Ok(settings)
    });

    fn initial_settings(&self, input: &Input) -> Settings {
        Settings {
            model_id: input.model_id.clone(),
            reasoning_effort: input.reasoning_effort.clone(),
            speed_tier: input.speed_tier.clone(),
            permission_mode: input.permission_mode.clone(),
        }
    }

    fn sessions(&self) -> &Sessions {
        &self.sessions
    }

    async fn prepare(&self, input: &Input, _: &Runtime) -> Result<Launch, Error> {
        if input.gate.is_some() {
            return Err(Error::UnsupportedHarness(self.kind()));
        }
        // Nothing in the protocol holds an agent to reading.
        if input.ask.is_some() {
            return Err(Error::StartFailed(
                "ACP agents cannot be kept from changing code; ask with Claude or Codex".into(),
            ));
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

    async fn info(&self) -> Info {
        Info::from_capabilities(super::catalog::Capabilities::Acp(None))
    }

    async fn catalog_entries(&self) -> Result<(Info, Vec<LocalChatProviderInfo>), Error> {
        let entries = self.entries().await?;

        // Keep the last complete snapshot available if discovery is cancelled.
        let mut previous = self.discovery_cache.lock().await.clone();
        let mut refreshed = DiscoveryCache::new();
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
                refreshed.insert(provider.id.clone(), cached);
            }
            restrict_models(&mut provider);
            providers.push(provider);
        }

        drop(probes);
        self.merge_discovery(previous, refreshed).await;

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

#[tokio::test]
async fn missing_connection_does_not_fall_back_to_another_agent() {
    assert!(matches!(
        AcpLocalChatHarness::configured_adapter(None, Some("local:acp:missing".into())).await,
        Err(Error::StartFailed(_))
    ));
}
