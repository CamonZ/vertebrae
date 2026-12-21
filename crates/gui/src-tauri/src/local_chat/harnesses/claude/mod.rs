pub(crate) mod args;
mod observation;
mod output_styles;

use self::output_styles::{discover_claude_output_styles, resolve_requested_claude_output_style};
use super::{warn, Launch, Provider, Sessions};
use super::{Error, Info, Input, Kind, Policy, Runtime};
use crate::commands::AppState;
use crate::helpers::{build_augmented_path_from, find_claude_binary_with_shell_environment};
use crate::local_chat::binaries::ProviderBinaries;
use crate::local_chat::LocalChatPersonalityOption;
use crate::shell_environment::{user_shell_environment, ShellEnvironment};
use args::{builtin_claude_output_styles, resolve_requested_claude_model};
use async_trait::async_trait;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::Manager;
use vertebrae_core::{
    session::{ProviderThreadRef, RequestConfig, SessionId},
    AgentConfig, ProviderId,
};
use vertebrae_harness::HarnessFactoryConfig;
use vertebrae_installer::{resolve_claude_plugin_dir, ClaudePluginDirResolution};

/// GUI startup discovery shared by every Claude local-chat session.
#[derive(Debug, Clone)]
pub(crate) struct ClaudeStartupCapabilities {
    pub(crate) binary: Option<PathBuf>,
    pub(crate) binary_diagnostic: Option<String>,
    pub(crate) augmented_path: String,
    pub(crate) shell_environment: ShellEnvironment,
    pub(crate) plugin_resolution: ClaudePluginDirResolution,
    pub(crate) output_styles: Vec<LocalChatPersonalityOption>,
}

impl ClaudeStartupCapabilities {
    /// Resolve Claude and its managed-skill compatibility once from the Tauri
    /// setup hook. A missing executable is retained as a diagnostic without
    /// preventing the GUI from launching.
    pub(crate) fn resolve(working_dir: &Path) -> Self {
        let mut caps = Self::without_compatibility_probe();
        if let Some(binary) = &caps.binary {
            caps.plugin_resolution =
                resolve_claude_plugin_dir(binary, working_dir, &caps.augmented_path);
        }
        caps.output_styles = discover_claude_output_styles(
            working_dir,
            caps.plugin_resolution.plugin_root.as_deref(),
        );
        caps
    }

    /// Build the compatibility-free default used by unit-test adapters. The
    /// production Tauri path always uses [`Self::resolve`] during setup.
    fn without_compatibility_probe() -> Self {
        let shell_environment = user_shell_environment();
        let augmented_path = build_augmented_path_from(&shell_environment.path);
        let (binary, binary_diagnostic) =
            match find_claude_binary_with_shell_environment(&shell_environment) {
                Ok(binary) => (Some(binary), None),
                Err(error) => (None, Some(error)),
            };

        Self {
            binary,
            binary_diagnostic,
            augmented_path,
            shell_environment,
            plugin_resolution: ClaudePluginDirResolution {
                plugin_root: None,
                warning: None,
            },
            output_styles: builtin_claude_output_styles(),
        }
    }
}

pub(crate) struct ClaudeLocalChatHarness {
    sessions: Sessions,
    startup_capabilities: ClaudeStartupCapabilities,
    binaries: Arc<ProviderBinaries>,
}

impl ClaudeLocalChatHarness {
    pub(crate) fn new() -> Self {
        let caps = ClaudeStartupCapabilities::without_compatibility_probe();
        let binaries = Arc::new(ProviderBinaries::new(caps.shell_environment.clone()));
        Self::with_startup_capabilities(caps, binaries)
    }

    pub(crate) fn with_startup_capabilities(
        startup_capabilities: ClaudeStartupCapabilities,
        binaries: Arc<ProviderBinaries>,
    ) -> Self {
        Self {
            startup_capabilities,
            binaries,
            sessions: Sessions::default(),
        }
    }
}

#[async_trait]
impl Provider for ClaudeLocalChatHarness {
    const POLICY: Policy = Policy {
        terminal_window: Some(200_000),
        missing_turn_error: Some("Claude turn handle is not available"),
        prestart: true,
        ..Policy::new(Kind::Claude, "Claude default", |mut s| {
            s.model_id = resolve_requested_claude_model(s.model_id, true).model_id;
            s.reasoning_effort = s
                .reasoning_effort
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty());
            Ok(super::settings(s))
        })
    };

    fn sessions(&self) -> &Sessions {
        &self.sessions
    }

    async fn info(&self) -> Info {
        Info::from_capabilities(super::catalog::Capabilities::Claude(
            &self.startup_capabilities,
        ))
    }

    async fn run_structured(
        &self,
        input: crate::local_chat::StructuredRunInput,
    ) -> Result<serde_json::Value, Error> {
        let factory_config = self.startup_capabilities.base_config()?;
        let (model, _) =
            super::resolve_model(input.provider.as_ref(), input.model_id.as_deref(), || {
                let resolved = resolve_requested_claude_model(input.model_id.clone(), false);
                (resolved.model_id, resolved.warning)
            });

        super::structured_run::run_structured(
            factory_config,
            AgentConfig {
                provider: Some(ProviderId::anthropic()),
                model,
                ..Default::default()
            },
            input,
        )
        .await
    }

    async fn prepare(&self, input: &Input, runtime: &Runtime) -> Result<Launch, Error> {
        let startup_capabilities = &self.startup_capabilities;
        let app_handle = runtime.app_handle().ok_or_else(|| {
            Error::SpawnFailed("Tauri app handle is required to start a Claude session".into())
        })?;
        let working_dir = working_directory(input, &app_handle)?;

        let gate = self.binaries.gate().await.map_err(Error::StartFailed)?;
        #[cfg(unix)]
        let permission_socket = runtime
            .permission_bridge()
            .start_socket(&input.backend_session_id, app_handle)
            .map_err(Error::StartFailed)?;

        // Custom providers accept exactly their configured models; the
        // built-in Claude catalog applies only to the Anthropic provider.
        let (model, personality) = self.preferences(input, runtime, &working_dir).await;
        let mut config = startup_capabilities.config(input, gate, &working_dir)?;
        #[cfg(unix)]
        config.environment.insert(
            "VTB_GATE_SOCKET".into(),
            permission_socket.path().to_string_lossy().into_owned(),
        );

        let mut launch = Launch::build(
            config,
            input,
            ProviderId::anthropic(),
            RequestConfig {
                working_directory: Some(working_dir),
                model,
                personality,
                reasoning_effort: input.reasoning_effort.clone(),
                ..Default::default()
            },
        )
        .await?;

        launch.observer = Some(Box::new(observation::ClaudeObserver::new(
            #[cfg(unix)]
            permission_socket,
        )));
        Ok(launch)
    }
}

fn working_directory(input: &Input, app_handle: &tauri::AppHandle) -> Result<PathBuf, Error> {
    let working_dir = resolve_working_dir(input.working_dir.clone(), app_handle)
        .map(PathBuf::from)
        .ok_or_else(|| {
            Error::StartFailed("Cannot start Claude session without a selected project path".into())
        })?;

    if !working_dir.is_dir() {
        return Err(Error::StartFailed(format!(
            "Working directory does not exist or is not a directory: {}",
            working_dir.display()
        )));
    }
    Ok(working_dir)
}

impl ClaudeStartupCapabilities {
    fn base_config(&self) -> Result<HarnessFactoryConfig, Error> {
        let binary = self.binary.clone().ok_or_else(|| {
            Error::SpawnFailed(
                self.binary_diagnostic
                    .clone()
                    .unwrap_or_else(|| "Claude Code CLI was not resolved at startup".into()),
            )
        })?;

        Ok(HarnessFactoryConfig {
            claude: vertebrae_harness::ClaudeSettings {
                executable: vertebrae_harness::ExecutableState::Resolved(binary),
                ..Default::default()
            },
            search_path: Some(self.augmented_path.clone().into()),
            environment: self.shell_environment.variables.clone(),
            ..Default::default()
        })
    }

    fn config(
        &self,
        input: &Input,
        gate: PathBuf,
        dir: &Path,
    ) -> Result<HarnessFactoryConfig, Error> {
        let root_locator_dir = claude_project_directory(dir);
        let mut factory = self.base_config()?;
        factory.environment.insert(
            "VTB_CLAUDE_SESSION_ID".into(),
            input.backend_session_id.clone(),
        );
        factory.claude = vertebrae_harness::ClaudeSettings {
            plugin_roots: self
                .plugin_resolution
                .plugin_root
                .clone()
                .into_iter()
                .collect(),
            permission_prompt_tool: Some("mcp__vtb-gate__permission_prompt".into()),
            mcp_config: Some(serde_json::json!({
                "mcpServers": { "vtb-gate": { "command": gate } }
            })),
            root_locator_resolver: Some(Arc::new(move |session_id: &SessionId| {
                Ok(Some(ProviderThreadRef::new(
                    root_locator_dir
                        .join(format!("{}.jsonl", session_id.as_str()))
                        .to_string_lossy()
                        .into_owned(),
                )))
            })),
            ..factory.claude
        };

        Ok(factory)
    }
}

fn current_project_path<R: tauri::Runtime>(app_handle: &tauri::AppHandle<R>) -> Option<String> {
    let state = app_handle.try_state::<AppState>()?;
    let slug = state.project_config.get_current_project()?;

    match vertebrae_sacrum_client::load_config_file() {
        Ok(config) => config
            .projects
            .get(&slug)
            .map(|project| project.path.clone()),
        Err(error) => {
            log::warn!(
                "Failed to load config while resolving current project path: {}",
                error
            );
            None
        }
    }
}

fn resolve_working_dir<R: tauri::Runtime>(
    working_dir: Option<String>,
    app_handle: &tauri::AppHandle<R>,
) -> Option<String> {
    working_dir
        .filter(|dir| !dir.trim().is_empty())
        .or_else(|| current_project_path(app_handle))
        .filter(|dir| !dir.trim().is_empty())
}

fn claude_project_directory(working_dir: &Path) -> PathBuf {
    let encoded = working_dir
        .to_string_lossy()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>();
    dirs::home_dir()
        .unwrap_or_default()
        .join(".claude")
        .join("projects")
        .join(encoded)
}

impl ClaudeLocalChatHarness {
    async fn preferences(
        &self,
        input: &Input,
        runtime: &Runtime,
        dir: &Path,
    ) -> (Option<String>, Option<String>) {
        let plugin = &self.startup_capabilities.plugin_resolution;
        let dir = dir.to_owned();
        let root = plugin.plugin_root.clone();
        let styles = tokio::task::spawn_blocking(move || {
            discover_claude_output_styles(&dir, root.as_deref())
        })
        .await
        .unwrap_or_else(|_| builtin_claude_output_styles());

        let resume = input.provider_resume_id.is_some();
        let (style, warning) =
            resolve_requested_claude_output_style(input.personality.as_deref(), &styles, resume);

        let (model, model_warning) =
            super::resolve_model(input.provider.as_ref(), input.model_id.as_deref(), || {
                let resolved = resolve_requested_claude_model(input.model_id.clone(), resume);
                (resolved.model_id, resolved.warning)
            });

        for w in [model_warning, warning, plugin.warning.clone()]
            .into_iter()
            .flatten()
        {
            warn(runtime, input, self.kind(), w)
        }
        (model, style)
    }
}

#[test]
fn fresh_chat_offers_latest_claude_families_and_defaults_to_sonnet() {
    let caps = ClaudeStartupCapabilities::without_compatibility_probe();
    let info = Info::from_capabilities(super::catalog::Capabilities::Claude(&caps));

    let ids: Vec<_> = info.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "claude-fable-5-2",
            "claude-opus-5-6",
            "claude-sonnet-5-6",
            "claude-haiku-5-5"
        ]
    );
    assert_eq!(info.default_model_id.as_deref(), Some("claude-sonnet-5-6"));
}

#[test]
fn config_preserves_startup_resolution() {
    let mut caps = ClaudeStartupCapabilities::without_compatibility_probe();
    caps.binary = Some("/test/claude".into());

    let config = caps.base_config().unwrap();

    assert!(matches!(
        config.claude.executable,
        vertebrae_harness::ExecutableState::Resolved(path) if path == Path::new("/test/claude")
    ));
    assert_eq!(config.environment, caps.shell_environment.variables);
}
