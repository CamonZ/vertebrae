use std::{collections::HashMap, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use tokio::sync::{Mutex, OnceCell, RwLock};
use vertebrae_core::session::{
    EventSink, HarnessError, SendTurnRequest, SessionHandle, SessionId, SessionMode, SpeedTier,
    StartSessionRequest, StreamId, TurnHandle, TurnId, TurnSettings,
};
use vertebrae_core::{AgentConfig, ProviderId};
use vertebrae_harness::runtime::interrupt_close_and_await;
use vertebrae_harness::{
    CodexEndpointCache, HarnessFactoryConfig, HarnessRuntimeFactory, HarnessRuntimeOptions,
};

use crate::helpers::build_augmented_path_from;
use crate::local_chat::binaries::ProviderBinaries;
use crate::local_chat::{
    HarnessCreateSessionInput, LocalChatEvent, LocalChatHarness, LocalChatHarnessInfo,
    LocalChatHarnessKind, LocalChatProviderSelection, LocalChatRuntime, LocalChatSessionError,
    LocalChatSessionErrorEvent, LocalChatTurnSettings,
};
use crate::shell_environment::{user_shell_environment, ShellEnvironment};

use crate::local_chat::harnesses::shared::{
    core_permission_mode, LocalChatControlSink, LocalChatHarnessEventSink,
};
use crate::local_chat::permissions::PermissionBridge;

use super::models::{
    local_chat_harness_info_from_capabilities, requested_model_override, requested_reasoning_effort,
};

#[derive(Clone)]
pub(crate) struct CodexLocalChatHarness {
    sessions: Arc<RwLock<HashMap<String, Arc<CodexLocalChatSession>>>>,
    installed_skills_root_override: Option<PathBuf>,
    catalog: Arc<OnceCell<LocalChatHarnessInfo>>,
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
            sessions: Arc::new(RwLock::new(HashMap::new())),
            installed_skills_root_override: None,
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
        let mut config = codex_factory_config(
            binary,
            installed_skills_roots,
            self.binaries.shell_environment(),
        );
        config.codex.endpoints = Arc::clone(&self.endpoints);
        config
    }

    fn installed_skills_root(&self) -> Result<PathBuf, String> {
        let root = match &self.installed_skills_root_override {
            Some(root) => root.clone(),
            None => vertebrae_installer::installed_skills_dir().map_err(|error| {
                format!("Failed to resolve the installed skills directory: {error}")
            })?,
        };
        if root.is_dir() {
            Ok(root)
        } else {
            Err(format!(
                "Installed skills directory invariant violated; directory does not exist: {}",
                root.display()
            ))
        }
    }

    async fn discover_info(&self) -> LocalChatHarnessInfo {
        let binary = match self.binaries.codex().await {
            Ok(binary) => binary,
            Err(error) => return unavailable_codex_info(error),
        };
        let factory = HarnessRuntimeFactory::new(self.factory_config(binary, Vec::new()));
        let instance = match factory
            .create_async(HarnessRuntimeOptions {
                agent_config: AgentConfig::new().with_provider(ProviderId::openai()),
                request_config: Default::default(),
            })
            .await
        {
            Ok(instance) => instance,
            Err(error) => return unavailable_codex_info(error.to_string()),
        };
        match instance.runtime.capabilities().await {
            Ok(capabilities) => local_chat_harness_info_from_capabilities(capabilities),
            Err(error) => unavailable_codex_info(error.to_string()),
        }
    }
}

impl Default for CodexLocalChatHarness {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl LocalChatHarness for CodexLocalChatHarness {
    fn kind(&self) -> LocalChatHarnessKind {
        LocalChatHarnessKind::Codex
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
    async fn info(&self) -> LocalChatHarnessInfo {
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

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn create_session(
        &self,
        input: HarnessCreateSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        let backend_session_id = input.backend_session_id.clone();
        if self.sessions.read().await.contains_key(&backend_session_id) {
            return Err(LocalChatSessionError::SessionExists(backend_session_id));
        }
        let skills_root = self.installed_skills_root().map_err(|error| {
            emit_error(&runtime, &backend_session_id, error.clone());
            LocalChatSessionError::StartFailed(error)
        })?;
        let initial_prompt = input.initial_prompt.clone();
        // Custom providers accept exactly their configured models.
        let model = match &input.provider {
            Some(provider) => {
                let (model, warning) = provider.resolve_model(input.model_id.as_deref());
                if let Some(warning) = warning {
                    emit_warning(&runtime, &backend_session_id, warning);
                }
                Some(model)
            }
            None => requested_model_override(input.model_id.as_deref()).map(str::to_owned),
        };
        let sink_model = model.clone();
        let reasoning_effort =
            requested_reasoning_effort(input.reasoning_effort.as_deref()).map(str::to_owned);
        let (personality, personality_warning) = resolve_codex_personality(
            &self.info().await,
            input.model_id.as_deref(),
            input.personality.clone(),
        );
        if let Some(warning) = personality_warning {
            emit_warning(&runtime, &backend_session_id, warning);
        }
        let permission_mode = input.permission_mode.as_ref().map(core_permission_mode);
        let mut agent_config = AgentConfig {
            provider: Some(ProviderId::openai()),
            model: model.clone(),
            reasoning_effort: reasoning_effort.clone(),
            permission_mode,
            ..AgentConfig::default()
        };
        let mut request = codex_start_request(&input, model, reasoning_effort, personality);
        let adapter = Arc::new(
            LocalChatHarnessEventSink::new(
                backend_session_id.clone(),
                LocalChatHarnessKind::Codex,
                runtime.event_sink(),
                sink_model,
                0,
                true,
            )
            .with_recording(runtime.recording()),
        );
        let event_sink: Arc<dyn EventSink> = adapter.clone();
        let control_sink: Arc<dyn vertebrae_core::session::ControlSink> = Arc::new(
            LocalChatControlSink::new(backend_session_id.clone(), runtime.clone()),
        );
        let binary = self.binaries.codex().await.map_err(|error| {
            emit_error(&runtime, &backend_session_id, error.clone());
            LocalChatSessionError::StartFailed(error)
        })?;
        let mut factory_config = self.factory_config(binary, vec![skills_root]);
        if let Some(provider) = &input.provider {
            provider.apply(&mut factory_config, &mut agent_config);
        }
        let instance = HarnessRuntimeFactory::new(factory_config)
            .create_async(HarnessRuntimeOptions {
                agent_config,
                request_config: request.config.clone(),
            })
            .await
            .map_err(|error| {
                let error = error.to_string();
                emit_error(&runtime, &backend_session_id, error.clone());
                LocalChatSessionError::StartFailed(error)
            })?;
        request.config = instance.request_config;
        let session = instance
            .runtime
            .start_session(request, event_sink, control_sink)
            .await
            .map_err(|error| {
                let error = error.to_string();
                emit_error(&runtime, &backend_session_id, error.clone());
                LocalChatSessionError::StartFailed(error)
            })?;
        let session = Arc::new(CodexLocalChatSession {
            adapter,
            session,
            permission_bridge: runtime.permission_bridge(),
            active_turn: Arc::new(Mutex::new(None)),
            provider: input.provider,
        });
        let mut sessions = self.sessions.write().await;
        if sessions.contains_key(&backend_session_id) {
            return Err(LocalChatSessionError::SessionExists(backend_session_id));
        }
        sessions.insert(backend_session_id, Arc::clone(&session));
        drop(sessions);
        if let Some(prompt) = initial_prompt {
            tokio::spawn(async move {
                if let Err(error) = session.send(&prompt, TurnSettings::default()).await {
                    let _ = session.adapter.emit_error(error.to_string());
                }
            });
        }
        Ok(())
    }

    async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        let session = self
            .sessions
            .read()
            .await
            .get(backend_session_id)
            .cloned()
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        let content = content.to_owned();
        let settings = codex_turn_settings(session.provider.as_ref(), settings);
        tokio::spawn(async move {
            if let Err(error) = session.send(&content, settings).await {
                let _ = session.adapter.emit_error(error.to_string());
            }
        });
        Ok(())
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        let session = self
            .sessions
            .write()
            .await
            .remove(backend_session_id)
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        session.close().await?;
        Ok(())
    }

    async fn compact_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        let session = self
            .sessions
            .read()
            .await
            .get(backend_session_id)
            .cloned()
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        if session
            .permission_bridge
            .pending_harness_control_count_for_session(backend_session_id)
            > 0
        {
            return Err(LocalChatSessionError::SendFailed(
                "Resolve pending controls before compacting".into(),
            ));
        }
        match session.session.compact().await {
            Ok(()) => Ok(()),
            Err(HarnessError::InvalidRequest(error)) => {
                Err(LocalChatSessionError::SendFailed(error))
            }
            Err(error) => {
                // A failed operation may still be running remotely. Close our attachment
                // before allowing a later send to resume this durable conversation.
                let cleanup = self.close_session(backend_session_id).await;
                let message = match cleanup {
                    Ok(()) => error.to_string(),
                    Err(cleanup) => format!("{error}; session cleanup: {cleanup}"),
                };
                Err(LocalChatSessionError::CompactionFailed(message))
            }
        }
    }

    async fn steer_turn(
        &self,
        backend_session_id: &str,
        expected_turn_id: &str,
        content: String,
    ) -> Result<String, LocalChatSessionError> {
        let session = self
            .sessions
            .read()
            .await
            .get(backend_session_id)
            .cloned()
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        crate::local_chat::harnesses::shared::steer_session(
            session.session.as_ref(),
            expected_turn_id,
            content,
        )
        .await
    }

    async fn interrupt_turn(
        &self,
        backend_session_id: &str,
        expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        let session = self
            .sessions
            .read()
            .await
            .get(backend_session_id)
            .cloned()
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        let turn = session.active_turn.lock().await.clone();
        match turn.filter(|turn| expected_turn_id.is_none_or(|id| id == turn.turn_id().as_str())) {
            Some(turn) => turn
                .interrupt()
                .await
                .map_err(|error| LocalChatSessionError::SendFailed(error.to_string())),
            None => Ok(()),
        }
    }

    async fn has_session(&self, backend_session_id: &str) -> bool {
        self.sessions.read().await.contains_key(backend_session_id)
    }

    /// One read-only structured run; no skills, as nothing is changed.
    async fn run_structured(
        &self,
        input: crate::local_chat::StructuredRunInput,
    ) -> Result<serde_json::Value, LocalChatSessionError> {
        let binary = self
            .binaries
            .codex()
            .await
            .map_err(LocalChatSessionError::StartFailed)?;
        let mut factory_config = self.factory_config(binary, Vec::new());
        let model = match &input.provider {
            Some(provider) => Some(provider.resolve_model(input.model_id.as_deref()).0),
            None => requested_model_override(input.model_id.as_deref()).map(str::to_owned),
        };
        let mut agent_config = AgentConfig {
            provider: Some(ProviderId::openai()),
            model,
            reasoning_effort: requested_reasoning_effort(input.reasoning_effort.as_deref())
                .map(str::to_owned),
            ..AgentConfig::default()
        };
        if let Some(provider) = &input.provider {
            provider.apply(&mut factory_config, &mut agent_config);
        }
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

fn codex_factory_config(
    binary: PathBuf,
    installed_skills_roots: Vec<PathBuf>,
    shell_environment: &ShellEnvironment,
) -> HarnessFactoryConfig {
    HarnessFactoryConfig {
        codex: vertebrae_harness::CodexSettings {
            executable: vertebrae_harness::ExecutableState::Configured(binary),
            ..Default::default()
        },
        search_path: Some(build_augmented_path_from(&shell_environment.path).into()),
        environment: shell_environment.variables.clone(),
        installed_skills_roots,
        ..HarnessFactoryConfig::default()
    }
}

fn unavailable_codex_info(reason: String) -> LocalChatHarnessInfo {
    LocalChatHarnessInfo {
        harness: LocalChatHarnessKind::Codex,
        label: "Codex".into(),
        available: false,
        unavailable_reason: Some(reason),
        default_model_id: None,
        models: Vec::new(),
        default_reasoning_effort: None,
        reasoning_efforts: Vec::new(),
        speed_tiers: Vec::new(),
        permission_modes: Some(Vec::new()),
        personality_options: None,
        supports_resume: true,
    }
}

struct CodexLocalChatSession {
    adapter: Arc<LocalChatHarnessEventSink>,
    session: Arc<dyn SessionHandle>,
    permission_bridge: PermissionBridge,
    active_turn: Arc<Mutex<Option<Arc<dyn TurnHandle>>>>,
    provider: Option<LocalChatProviderSelection>,
}

/// Resolves the composer's selection for a Codex turn. A model a custom
/// provider does not list, or Codex's `default` sentinel, leaves the model
/// unchanged.
fn codex_turn_settings(
    provider: Option<&LocalChatProviderSelection>,
    settings: LocalChatTurnSettings,
) -> TurnSettings {
    let requested_model = settings
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty());
    let model = match provider {
        Some(provider) => requested_model.and_then(|model| {
            provider
                .profile
                .resolve_model(&provider.id, Some(model))
                .ok()
        }),
        None => requested_model_override(requested_model).map(str::to_owned),
    };
    TurnSettings {
        speed_tier: settings.speed_tier.as_deref().and_then(SpeedTier::parse),
        model,
        reasoning_effort: requested_reasoning_effort(settings.reasoning_effort.as_deref())
            .map(str::to_owned),
        permission_mode: settings.permission_mode.as_ref().map(core_permission_mode),
    }
}

impl CodexLocalChatSession {
    async fn send(&self, content: &str, settings: TurnSettings) -> Result<(), HarnessError> {
        let turn_number = self.adapter.record_turn();
        let turn = self
            .session
            .send(SendTurnRequest {
                turn_id: TurnId::new(format!("{}:{turn_number}", self.adapter.backend_session_id)),
                content: content.into(),
                output_schema: None,
                settings,
            })
            .await?;
        let turn_id = turn.turn_id().clone();
        self.active_turn.lock().await.replace(turn.clone());
        let result = turn.await_outcome().await.map(|_| ());
        let mut active_turn = self.active_turn.lock().await;
        if active_turn
            .as_ref()
            .is_some_and(|candidate| candidate.turn_id() == &turn_id)
        {
            active_turn.take();
        }
        result
    }

    async fn close(&self) -> Result<(), LocalChatSessionError> {
        self.permission_bridge.fail_pending_permissions_for_session(
            &self.adapter.backend_session_id,
            "Codex session ended before the permission request was resolved",
        );
        let active_turn = self.active_turn.lock().await.take();
        let shutdown =
            interrupt_close_and_await(active_turn, Some(Arc::clone(&self.session))).await;
        if shutdown.interrupt_timed_out {
            log::warn!(
                "[LOCAL_CHAT] timed out interrupting Codex turn for {}",
                self.adapter.backend_session_id
            );
        }
        if shutdown.outcome_timed_out {
            log::warn!(
                "[LOCAL_CHAT] timed out awaiting Codex turn settlement for {}",
                self.adapter.backend_session_id
            );
        }
        if shutdown.close_timed_out {
            return Err(LocalChatSessionError::StartFailed(format!(
                "timed out closing Codex session {}",
                self.adapter.backend_session_id
            )));
        }
        match shutdown.close {
            Some(Ok(_)) | None => Ok(()),
            Some(Err(error)) => Err(LocalChatSessionError::StartFailed(error.to_string())),
        }
    }
}

fn resolve_codex_personality(
    info: &LocalChatHarnessInfo,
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

/// Builds the Codex session start request. Every new session carries the
/// session's developer instructions: the shared local-chat instructions,
/// including the agent-context index, plus its gate protocol or discussion
/// context.
fn codex_start_request(
    input: &HarnessCreateSessionInput,
    model: Option<String>,
    reasoning_effort: Option<String>,
    personality: Option<String>,
) -> StartSessionRequest {
    let backend_session_id = &input.backend_session_id;

    StartSessionRequest {
        session_id: SessionId::new(backend_session_id.as_str()),
        stream_id: StreamId::new(format!("local-chat:{backend_session_id}")),
        mode: input
            .provider_resume_id
            .clone()
            .map_or(SessionMode::New, |id| SessionMode::Resume(id.into())),
        config: vertebrae_core::session::RequestConfig {
            verbosity: None,
            working_directory: input.working_dir.as_ref().map(PathBuf::from),
            model,
            reasoning_effort,
            speed_tier: input.speed_tier.as_deref().and_then(SpeedTier::parse),
            personality,
            developer_instructions: Some(input.developer_instructions()),
            ..Default::default()
        },
    }
}

fn emit_warning(runtime: &LocalChatRuntime, backend_session_id: &str, warning: String) {
    runtime.event_sink().emit(LocalChatEvent::Warning(
        crate::local_chat::LocalChatSessionWarningEvent {
            backend_session_id: backend_session_id.to_string(),
            harness: LocalChatHarnessKind::Codex,
            turn_id: None,
            thread_id: None,
            is_root: true,
            warning,
        },
    ));
}

fn emit_error(runtime: &LocalChatRuntime, backend_session_id: &str, error: String) {
    runtime
        .event_sink()
        .emit(LocalChatEvent::Error(LocalChatSessionErrorEvent {
            backend_session_id: backend_session_id.into(),
            harness: LocalChatHarnessKind::Codex,
            turn_id: None,
            thread_id: None,
            is_root: true,
            error,
            item_id: None,
        }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat_input() -> HarnessCreateSessionInput {
        HarnessCreateSessionInput {
            discussion: false,
            backend_session_id: "backend-codex".into(),
            working_dir: Some("/tmp/codex-work".into()),
            initial_prompt: None,
            provider_resume_id: Some("resume-1".into()),
            model_id: None,
            reasoning_effort: None,
            speed_tier: Some("fast".into()),
            permission_mode: None,
            personality: None,
            provider: None,
            provider_id: None,
            gate: None,
        }
    }

    #[test]
    fn start_request_carries_reference_instructions_and_agent_context_index() {
        let request = codex_start_request(
            &chat_input(),
            Some("gpt-test".into()),
            Some("high".into()),
            None,
        );

        assert_eq!(request.session_id.as_str(), "backend-codex");
        assert_eq!(request.stream_id.as_str(), "local-chat:backend-codex");
        assert_eq!(
            request.mode.source_id().map(|id| id.as_str()),
            Some("resume-1")
        );
        assert_eq!(
            request.config.working_directory.as_deref(),
            Some(std::path::Path::new("/tmp/codex-work"))
        );
        assert_eq!(request.config.speed_tier, Some(SpeedTier::Fast));
        let instructions = request
            .config
            .developer_instructions
            .expect("Codex sessions receive developer instructions");
        assert!(instructions.starts_with(crate::local_chat::CHAT_REFERENCE_INSTRUCTIONS));
        assert!(instructions.contains("# Vertebrae agent context"));
        let docs_root = vertebrae_installer::installed_agent_context_dir()
            .expect("home dir resolvable in tests");
        assert!(instructions.contains(&format!(
            "(<{}>)",
            docs_root.join("permissions.md").display()
        )));
    }

    #[hegel::test(test_cases = 100)]
    fn a_discussion_starts_like_its_parent_chat_apart_from_its_instructions(tc: hegel::TestCase) {
        let chat = crate::local_chat::harness::generated_chat_input(&tc);
        let discussion = HarnessCreateSessionInput {
            discussion: true,
            ..chat.clone()
        };
        let start = |input: &HarnessCreateSessionInput| {
            codex_start_request(
                input,
                chat.model_id.clone(),
                chat.reasoning_effort.clone(),
                chat.personality.clone(),
            )
        };

        let mut chat_request = start(&chat);
        let mut discussion_request = start(&discussion);

        assert_eq!(
            discussion_request.config.developer_instructions.take(),
            Some(crate::local_chat::discussion_developer_instructions())
        );
        chat_request.config.developer_instructions = None;
        assert_eq!(discussion_request, chat_request);
        assert!(!discussion_request.config.read_only);
    }

    #[test]
    fn turn_settings_drop_sentinels_and_models_a_custom_provider_does_not_list() {
        let builtin = codex_turn_settings(
            None,
            LocalChatTurnSettings {
                speed_tier: None,
                model_id: Some("default".into()),
                reasoning_effort: Some("default".into()),
                permission_mode: Some(vertebrae_core::PermissionMode::BypassPermissions),
            },
        );
        assert_eq!(
            builtin,
            TurnSettings {
                permission_mode: Some(vertebrae_core::PermissionMode::BypassPermissions),
                ..TurnSettings::default()
            }
        );

        let profile = vertebrae_core::ProviderProfile {
            models: vec!["glm-5".into()],
            ..vertebrae_core::ProviderProfile::new(vertebrae_core::StepHarness::Codex)
        };
        let provider = LocalChatProviderSelection {
            id: ProviderId::new("zai").expect("provider id"),
            profile,
        };
        let listed = codex_turn_settings(
            Some(&provider),
            LocalChatTurnSettings {
                model_id: Some("glm-5".into()),
                ..LocalChatTurnSettings::default()
            },
        );
        let unlisted = codex_turn_settings(
            Some(&provider),
            LocalChatTurnSettings {
                model_id: Some("gpt-test".into()),
                ..LocalChatTurnSettings::default()
            },
        );
        assert_eq!(listed.model.as_deref(), Some("glm-5"));
        assert_eq!(unlisted.model, None);
    }

    #[test]
    fn codex_factory_config_pins_binary_and_augments_gui_path() {
        let binary = PathBuf::from("/tmp/codex");
        let skills_root = PathBuf::from("/tmp/skills");

        let harness = super::CodexLocalChatHarness::new();
        let config = harness.factory_config(binary.clone(), vec![skills_root.clone()]);

        assert!(std::sync::Arc::ptr_eq(
            &config.codex.endpoints,
            &harness.endpoints
        ));
        assert_eq!(config.codex.executable.path(), Some(&binary));
        assert_eq!(config.installed_skills_roots, vec![skills_root]);
        let search_path = config
            .search_path
            .expect("Codex factory should receive a search path")
            .to_string_lossy()
            .into_owned();
        let home_local_bin = dirs::home_dir()
            .expect("test environment should have a home directory")
            .join(".local/bin")
            .to_string_lossy()
            .into_owned();
        assert!(search_path.split(':').any(|entry| entry == home_local_bin));
    }
}
