//! Whether a provider's own sign-in works, learnt without starting a model.

use std::time::Duration;

use tokio::time::timeout;
use vertebrae_core::StepHarness;

use crate::{
    HarnessRuntimeFactory, ResolvedProvider, claude::ClaudeProviderConfig, codex::CodexRuntime,
};

/// Long enough for an agent that is downloaded when it starts.
const PATIENCE: Duration = Duration::from_secs(60);

/// What a provider says about its own sign-in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Login {
    SignedIn,
    SignedOut,
    /// It could not be asked, or its answer was not understood.
    #[default]
    Unknown,
}

impl ResolvedProvider {
    /// Whether this provider runs on the sign-in of its own CLI or agent. A
    /// profile with an endpoint, credential or environment brings its own.
    pub fn uses_own_login(&self) -> bool {
        match self {
            Self::Builtin(provider) => {
                matches!(provider.harness(), StepHarness::Claude | StepHarness::Codex)
            }
            Self::Custom { profile, .. } => match profile.harness {
                StepHarness::Acp => true,
                StepHarness::Claude => {
                    profile.base_url.is_none()
                        && profile.api_key.is_none()
                        && profile.api_key_env.is_none()
                        && profile.api_key_secret.is_none()
                        && profile.env.is_empty()
                }
                StepHarness::Codex | StepHarness::Typesafe => false,
            },
        }
    }
}

impl HarnessRuntimeFactory {
    /// Ask the provider about its sign-in. Never sends a prompt, and never
    /// reads the OS credential store.
    pub async fn check_login(&self, provider: &ResolvedProvider) -> Login {
        if !provider.uses_own_login() {
            return Login::Unknown;
        }

        let check = async {
            match provider.harness() {
                StepHarness::Claude => self.claude_login_config().check_login().await,
                StepHarness::Codex => {
                    CodexRuntime::new(self.codex_daemon_config())
                        .check_login()
                        .await
                }
                StepHarness::Acp => {
                    let agent = provider
                        .profile()
                        .and_then(|profile| self.create_acp_provider(&provider.id(), profile).ok());
                    match agent {
                        Some(agent) => agent.check_login().await,
                        None => Login::Unknown,
                    }
                }
                StepHarness::Typesafe => Login::Unknown,
            }
        };
        timeout(PATIENCE, check).await.unwrap_or_default()
    }

    fn claude_login_config(&self) -> ClaudeProviderConfig {
        ClaudeProviderConfig {
            executable: self.config.claude.executable.path().cloned(),
            search_path: self.config.search_path.clone(),
            environment: self.config.environment.clone(),
            ..ClaudeProviderConfig::default()
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::collections::BTreeMap;

    use tempfile::TempDir;
    use vertebrae_core::{AgentConfig, ProviderId, ProviderProfile};
    use vertebrae_test_executables::fake_executable;

    use super::*;
    use crate::{ClaudeSettings, ExecutableState, HarnessFactoryConfig, resolve_provider};

    const KNOWS_AUTH: &str = r#"
case "$*" in
  "auth status --help") echo "Usage: claude auth status [options]" ;;
  "auth status --json") ANSWER ;;
  *) touch "$0.prompted" ;;
esac"#;

    /// Takes every word it does not know for a prompt, unless asked for help.
    const PREDATES_AUTH: &str = r#"
case "$*" in
  *--help*) echo "Usage: claude [options] [command] [prompt]" ;;
  *) touch "$0.prompted"; echo '{"loggedIn": true}' ;;
esac"#;

    async fn claude_login(script: &str) -> Login {
        let directory = TempDir::new().unwrap();
        let claude = fake_executable(directory.path(), "claude", script).unwrap();
        let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
            claude: ClaudeSettings {
                executable: ExecutableState::Resolved(claude),
                ..Default::default()
            },
            ..Default::default()
        });
        let claude = ResolvedProvider::Builtin(vertebrae_core::BuiltinProvider::Anthropic);

        let login = factory.check_login(&claude).await;

        let prompted = std::fs::read_dir(directory.path())
            .unwrap()
            .any(|entry| entry.unwrap().path().extension() == Some("prompted".as_ref()));
        assert!(!prompted, "a login check reached the model");
        login
    }

    #[tokio::test]
    async fn claude_login_is_read_without_prompting_any_release() {
        for (answer, login) in [
            (
                r#"echo '{"loggedIn": true, "email": "x"}'"#,
                Login::SignedIn,
            ),
            (r#"echo '{"loggedIn": false}'; exit 1"#, Login::SignedOut),
            ("echo broken; exit 1", Login::Unknown),
        ] {
            let script = KNOWS_AUTH.replace("ANSWER", answer);
            assert_eq!(claude_login(&script).await, login, "{answer}");
        }

        assert_eq!(claude_login(PREDATES_AUTH).await, Login::Unknown);
    }

    #[tokio::test]
    async fn acp_login_is_whether_the_agent_opens_a_session() {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/acp/fixtures/failure.py");

        for (mode, login) in [
            ("idle", Login::SignedIn),
            ("auth", Login::SignedOut),
            ("version", Login::Unknown),
            ("stderr", Login::Unknown),
        ] {
            let id = ProviderId::new("agent").unwrap();
            let profile = ProviderProfile {
                executable: Some("/usr/bin/env".into()),
                args: vec!["python3".into(), fixtures.into(), mode.into()],
                ..ProviderProfile::new(StepHarness::Acp)
            };
            let profiles = BTreeMap::from([(id.clone(), profile)]);
            let agent = AgentConfig::new().with_provider(id);
            let provider = resolve_provider(None, &agent, &profiles).unwrap();

            let factory = HarnessRuntimeFactory::default();
            assert_eq!(factory.check_login(&provider).await, login, "{mode}");
        }
    }

    #[test]
    fn a_claude_profile_uses_the_login_only_without_credentials_of_its_own() {
        let uses_login = |profile: ProviderProfile| {
            ResolvedProvider::Custom {
                id: ProviderId::new("profile").unwrap(),
                profile: Box::new(profile),
            }
            .uses_own_login()
        };
        let plain = || ProviderProfile::new(StepHarness::Claude);

        assert!(uses_login(plain()));
        for own in [
            ProviderProfile {
                base_url: Some("http://localhost".into()),
                ..plain()
            },
            ProviderProfile {
                api_key_env: Some("KEY".into()),
                ..plain()
            },
            ProviderProfile {
                env: [("CLAUDE_CODE_USE_BEDROCK".into(), "1".into())].into(),
                ..plain()
            },
            ProviderProfile::new(StepHarness::Codex),
        ] {
            assert!(!uses_login(own.clone()), "{own:?}");
        }
    }
}
