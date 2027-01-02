//! The last known sign-in of each provider CLI and agent on this machine.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use futures::{StreamExt, stream};
use tokio::time::Instant;
use vertebrae_core::{ProviderId, StepHarness};
use vertebrae_harness::{
    ClaudeSettings, CodexEndpointCache, CodexSettings, ExecutableState, HarnessFactoryConfig,
    HarnessRuntimeFactory, Login, ResolvedProvider,
};

use crate::{capabilities::DaemonCapabilities, startup_gate::HarnessStartups};

/// Shorter than a heartbeat, so that each one finds the previous check due.
const CLI_RECHECK: Duration = Duration::from_secs(20);
/// Asking an ACP agent starts it and opens a session.
const AGENT_RECHECK: Duration = Duration::from_secs(5 * 60);
const FAILED_AGENT_RECHECK: Duration = Duration::from_secs(60);
const CONCURRENT_CHECKS: usize = 4;

struct Checked {
    /// An edited profile is a provider that was never checked.
    provider: ResolvedProvider,
    login: Login,
    at: Instant,
}

impl Checked {
    fn is_due(&self) -> bool {
        let patience = match (self.provider.harness(), self.login) {
            (StepHarness::Acp, Login::SignedIn) => AGENT_RECHECK,
            (StepHarness::Acp, _) => FAILED_AGENT_RECHECK,
            _ => CLI_RECHECK,
        };
        self.at.elapsed() >= patience
    }
}

/// Shared by every copy of the daemon's capabilities.
#[derive(Default)]
pub struct Logins {
    pub(crate) codex_endpoints: Arc<CodexEndpointCache>,
    checked: Mutex<BTreeMap<ProviderId, Checked>>,
}

impl Logins {
    pub(crate) fn last(&self, provider: &ResolvedProvider) -> Login {
        self.with_checked(|checked| {
            checked
                .get(&provider.id())
                .filter(|last| last.provider == *provider)
                .map_or(Login::Unknown, |last| last.login)
        })
    }

    fn is_due(&self, provider: &ResolvedProvider) -> bool {
        self.with_checked(|checked| {
            checked
                .get(&provider.id())
                .is_none_or(|last| last.provider != *provider || last.is_due())
        })
    }

    /// Whether this is news.
    pub(crate) fn record(&self, provider: ResolvedProvider, login: Login) -> bool {
        let changed = self.last(&provider) != login;
        let checked = Checked {
            login,
            at: Instant::now(),
            provider,
        };
        self.with_checked(|all| all.insert(checked.provider.id(), checked));
        changed
    }

    fn with_checked<T>(&self, read: impl FnOnce(&mut BTreeMap<ProviderId, Checked>) -> T) -> T {
        read(&mut self.checked.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl DaemonCapabilities {
    /// Steps find the Codex app server where the sign-in check found it.
    pub(crate) fn harness_startups(&self) -> HarnessStartups {
        HarnessStartups {
            codex_endpoints: Arc::clone(&self.logins.codex_endpoints),
            ..Default::default()
        }
    }

    /// Ask again wherever the last answer is old, and say whether any changed.
    pub(crate) async fn refresh_logins(&self) -> bool {
        let due = self
            .providers()
            .filter_map(|(_, _, provider)| provider.ok())
            .filter(|provider| provider.uses_own_login() && self.check_provider(provider).is_ok())
            .filter(|provider| self.logins.is_due(provider));

        stream::iter(due)
            .map(|provider| self.check_login(provider))
            .buffer_unordered(CONCURRENT_CHECKS)
            .fold(false, |any, changed| async move { any | changed })
            .await
    }

    pub(crate) async fn check_login(&self, provider: ResolvedProvider) -> bool {
        let executable = |path: &Option<PathBuf>| {
            path.clone()
                .map_or_else(ExecutableState::default, ExecutableState::Resolved)
        };
        let mut config = HarnessFactoryConfig {
            claude: ClaudeSettings {
                executable: executable(&self.provider_binaries.anthropic),
                ..Default::default()
            },
            codex: CodexSettings {
                executable: executable(&self.provider_binaries.openai),
                endpoints: Arc::clone(&self.logins.codex_endpoints),
            },
            search_path: Some(self.shell_path.clone().into()),
            ..Default::default()
        };
        self.configure_provider_harnesses(&mut config);

        let login = HarnessRuntimeFactory::new(config)
            .check_login(&provider)
            .await;
        self.logins.record(provider, login)
    }
}
