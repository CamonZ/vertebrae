pub(crate) mod args;
mod observation;
mod output_styles;

use self::output_styles::{discover_claude_output_styles, resolve_requested_claude_output_style};
use super::{warn, Launch, Provider, Sessions};
use super::{Error, Info, Input, Kind, Policy, Runtime};
use crate::binaries::ProviderBinaries;
use crate::helpers::{build_augmented_path_from, find_claude_binary_with_shell_environment};
use crate::shell_environment::{user_shell_environment, ShellEnvironment};
use crate::LocalChatPersonalityOption;
use args::{builtin_claude_output_styles, resolve_requested_claude_model};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use vertebrae_core::{
    session::{ProviderThreadRef, RequestConfig, SessionId},
    AgentConfig, ProviderId,
};
use vertebrae_harness::HarnessFactoryConfig;
use vertebrae_installer::{resolve_claude_plugin_dir, ClaudePluginDirResolution};

/// Per-project-root Claude capabilities (plugin directory and output styles).
#[derive(Debug, Clone)]
pub(crate) struct ClaudeProjectCapabilities {
    pub(crate) plugin_resolution: ClaudePluginDirResolution,
    pub(crate) output_styles: Vec<LocalChatPersonalityOption>,
}

/// Machine-wide Claude CLI discovery shared across sessions, with per-project
/// plugin-directory caching keyed by canonical project root.
#[derive(Debug, Clone)]
pub struct ClaudeStartupCapabilities {
    pub(crate) binary: Option<PathBuf>,
    pub(crate) binary_diagnostic: Option<String>,
    pub(crate) augmented_path: String,
    pub shell_environment: ShellEnvironment,
    plugin_cache: Arc<Mutex<HashMap<PathBuf, ClaudePluginDirResolution>>>,
}

impl ClaudeStartupCapabilities {
    /// Resolve the Claude CLI binary and shell environment once at startup.
    /// Per-project plugin directories and output styles are resolved per
    /// session working directory via [`Self::resolve_for_project`].
    pub fn resolve() -> Self {
        Self::without_compatibility_probe()
    }

    /// Resolve plugin compatibility and output styles for a specific project
    /// root. Plugin probing is cached per canonicalized root; output styles are
    /// discovered for `working_dir` using that root's plugin directory.
    pub(crate) fn resolve_for_project(&self, working_dir: &Path) -> ClaudeProjectCapabilities {
        let canonical =
            std::fs::canonicalize(working_dir).unwrap_or_else(|_| working_dir.to_path_buf());
        let cached = self
            .plugin_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(&canonical).cloned());
        let plugin_resolution = match cached {
            Some(resolution) => resolution,
            None => {
                let resolution = match &self.binary {
                    Some(binary) => {
                        resolve_claude_plugin_dir(binary, &canonical, &self.augmented_path)
                    }
                    None => ClaudePluginDirResolution {
                        plugin_root: None,
                        warning: None,
                    },
                };
                if let Ok(mut cache) = self.plugin_cache.lock() {
                    cache.insert(canonical.clone(), resolution.clone());
                }
                resolution
            }
        };
        let output_styles =
            discover_claude_output_styles(&canonical, plugin_resolution.plugin_root.as_deref());
        ClaudeProjectCapabilities {
            plugin_resolution,
            output_styles,
        }
    }

    /// Build the machine-wide Claude discovery without probing any project.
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
            plugin_cache: Arc::new(Mutex::new(HashMap::new())),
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
        input: crate::StructuredRunInput,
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
        let permission_emitter = runtime.permission_emitter().ok_or_else(|| {
            Error::SpawnFailed(
                "Permission event emitter is required to start a Claude session".into(),
            )
        })?;
        let working_dir = working_directory(input)?;

        let gate = self.binaries.gate().await.map_err(Error::StartFailed)?;
        #[cfg(unix)]
        let permission_socket = runtime
            .permission_bridge()
            .start_socket(&input.backend_session_id, permission_emitter)
            .map_err(Error::StartFailed)?;

        let project_caps = {
            let caps = startup_capabilities.clone();
            let dir = working_dir.clone();
            tokio::task::spawn_blocking(move || caps.resolve_for_project(&dir))
                .await
                .unwrap_or_else(|_| ClaudeProjectCapabilities {
                    plugin_resolution: ClaudePluginDirResolution {
                        plugin_root: None,
                        warning: None,
                    },
                    output_styles: builtin_claude_output_styles(),
                })
        };

        // Custom providers accept exactly their configured models; the
        // built-in Claude catalog applies only to the Anthropic provider.
        let (model, personality) = self.preferences(input, runtime, &project_caps);
        let mut config = startup_capabilities.config(
            input,
            gate,
            &working_dir,
            &project_caps.plugin_resolution,
        )?;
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

fn working_directory(input: &Input) -> Result<PathBuf, Error> {
    let working_dir = resolve_working_dir(input.working_dir.clone())
        .map(PathBuf::from)
        .ok_or_else(|| {
            Error::StartFailed("Cannot start Claude session without a working directory".into())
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
        plugin_resolution: &ClaudePluginDirResolution,
    ) -> Result<HarnessFactoryConfig, Error> {
        let root_locator_dir = claude_project_directory(dir);
        let mut factory = self.base_config()?;
        factory.environment.insert(
            "VTB_CLAUDE_SESSION_ID".into(),
            input.backend_session_id.clone(),
        );
        factory.claude = vertebrae_harness::ClaudeSettings {
            plugin_roots: plugin_resolution.plugin_root.clone().into_iter().collect(),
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

fn resolve_working_dir(working_dir: Option<String>) -> Option<String> {
    working_dir.filter(|dir| !dir.trim().is_empty())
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
    fn preferences(
        &self,
        input: &Input,
        runtime: &Runtime,
        project_caps: &ClaudeProjectCapabilities,
    ) -> (Option<String>, Option<String>) {
        let plugin = &project_caps.plugin_resolution;
        let styles = &project_caps.output_styles;

        let resume = input.provider_resume_id.is_some();
        let (style, warning) =
            resolve_requested_claude_output_style(input.personality.as_deref(), styles, resume);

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

#[test]
fn resolve_working_dir_requires_explicit_path() {
    assert_eq!(resolve_working_dir(None), None);
    assert_eq!(resolve_working_dir(Some("   ".into())), None);
    assert_eq!(
        resolve_working_dir(Some("/tmp/project-a".into())),
        Some("/tmp/project-a".into())
    );
}

#[test]
fn claude_capabilities_resolve_output_styles_and_plugins_per_project_root() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().expect("tempdir");
    let project_a = tmp.path().join("project-a");
    let project_b = tmp.path().join("project-b");
    let styles_a = project_a.join(".claude").join("output-styles");
    let styles_b = project_b.join(".claude").join("output-styles");
    std::fs::create_dir_all(&styles_a).expect("create project a styles");
    std::fs::create_dir_all(&styles_b).expect("create project b styles");
    std::fs::write(
        styles_a.join("alpha.md"),
        "---\nname: Alpha Style\ndescription: Project A style\n---\nAlpha body\n",
    )
    .expect("write alpha style");
    std::fs::write(
        styles_b.join("beta.md"),
        "---\nname: Beta Style\ndescription: Project B style\n---\nBeta body\n",
    )
    .expect("write beta style");

    // Provide a stub `claude` binary so `resolve_claude_plugin_dir` and
    // `plugin_cache` are actually exercised per canonical project root.
    let fake_claude = tmp.path().join("fake-claude");
    std::fs::write(&fake_claude, "#!/bin/sh\necho '--plugin-dir'\n").expect("write fake claude");
    let mut perms = std::fs::metadata(&fake_claude)
        .expect("fake claude metadata")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&fake_claude, perms).expect("chmod fake claude");

    let mut caps = ClaudeStartupCapabilities::without_compatibility_probe();
    caps.binary = Some(fake_claude);

    let resolved_a = caps.resolve_for_project(&project_a);
    let resolved_b = caps.resolve_for_project(&project_b);

    let canonical_a = std::fs::canonicalize(&project_a).expect("canonical a");
    let canonical_b = std::fs::canonicalize(&project_b).expect("canonical b");
    {
        let cache = caps.plugin_cache.lock().expect("plugin_cache lock");
        assert_eq!(
            cache.len(),
            2,
            "each project root must be cached separately"
        );
        assert!(cache.contains_key(&canonical_a));
        assert!(cache.contains_key(&canonical_b));
        assert_eq!(
            cache.get(&canonical_a).map(|r| &r.plugin_root),
            Some(&resolved_a.plugin_resolution.plugin_root)
        );
        assert_eq!(
            cache.get(&canonical_b).map(|r| &r.plugin_root),
            Some(&resolved_b.plugin_resolution.plugin_root)
        );
    }

    let ids_a: Vec<_> = resolved_a
        .output_styles
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    let ids_b: Vec<_> = resolved_b
        .output_styles
        .iter()
        .map(|s| s.id.as_str())
        .collect();

    assert!(
        ids_a.contains(&"Alpha Style"),
        "project A styles: {ids_a:?}"
    );
    assert!(
        !ids_a.contains(&"Beta Style"),
        "project A styles: {ids_a:?}"
    );
    assert!(ids_b.contains(&"Beta Style"), "project B styles: {ids_b:?}");
    assert!(
        !ids_b.contains(&"Alpha Style"),
        "project B styles: {ids_b:?}"
    );
}
