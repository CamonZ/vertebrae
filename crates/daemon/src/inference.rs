//! What this machine can launch. Reports to Sacrum and launches both decide
//! here, so they agree on every combination. A launch also refuses models that a
//! built-in provider does not have, for which there is no list to report.

use std::{sync::LazyLock, time::Duration};

use regex::Regex;
use serde::Serialize;
use vertebrae_core::{AgentConfig, ProviderId, StepHarness};
use vertebrae_harness::{Login, ResolvedProvider, resolve_provider};

use crate::{
    actors::step_executor::StepConfig,
    capabilities::{DaemonCapabilities, environment_holds},
};

/// Announced when joining, and the version of [`InferenceReport`].
pub(crate) const INFERENCE_VERSION: u8 = 1;

/// Three heartbeats.
const TTL_SECONDS: u16 = 90;

/// Sacrum's limits. It refuses a whole report that exceeds one.
const MAX_ENTRIES: usize = 64;
const MAX_MODELS: usize = 64;
/// Half of what Sacrum accepts for everything a report says.
const MAX_BYTES: usize = 16 * 1024;

/// Asking an agent again must not hold up the other steps of its project.
const RECHECK_PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Readiness {
    Ready,
    /// Something is missing. The reason stays on this machine until a step
    /// fails for it.
    Unavailable(String),
    SignedOut,
    /// Everything is there, but the provider did not say whether it is signed in.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InferenceReport {
    version: u8,
    ttl_seconds: u16,
    entries: Vec<Entry>,
}

/// Nothing but names: no reason, path, endpoint or credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Entry {
    provider: ProviderId,
    harness: StepHarness,
    status: Status,
    operations: [&'static str; 1],
    /// The only models it accepts, when this machine knows them.
    #[serde(skip_serializing_if = "Option::is_none")]
    models: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ready,
    Unavailable,
    Unknown,
}

impl From<Readiness> for Status {
    fn from(readiness: Readiness) -> Self {
        match readiness {
            Readiness::Ready => Self::Ready,
            Readiness::Unavailable(_) | Readiness::SignedOut => Self::Unavailable,
            Readiness::Unknown => Self::Unknown,
        }
    }
}

const fn operation(harness: StepHarness) -> &'static str {
    if harness.answers_structured_inference() {
        "structured_inference"
    } else {
        "llm_inference"
    }
}

impl DaemonCapabilities {
    /// Every provider a step could name here, resolved as a launch resolves it.
    pub(crate) fn providers(
        &self,
    ) -> impl Iterator<Item = (ProviderId, StepHarness, Result<ResolvedProvider, String>)> {
        let builtin = [
            (ProviderId::anthropic(), StepHarness::Claude),
            (ProviderId::openai(), StepHarness::Codex),
            (ProviderId::typesafe(), StepHarness::Typesafe),
        ];
        let custom = self
            .provider_profiles
            .iter()
            .filter(|(id, _)| !id.is_builtin())
            .map(|(id, profile)| (id.clone(), profile.harness));

        builtin.into_iter().chain(custom).map(|(id, harness)| {
            let agent = AgentConfig::new().with_provider(id.clone());
            let provider = resolve_provider(Some(harness), &agent, &self.provider_profiles)
                .map_err(|error| error.to_string());
            (id, harness, provider)
        })
    }

    pub(crate) fn readiness(&self, provider: &ResolvedProvider) -> Readiness {
        let installed = self
            .check_provider(provider)
            .and_then(|()| self.check_configuration(provider));
        if let Err(reason) = installed {
            return Readiness::Unavailable(reason);
        }
        if !provider.uses_own_login() {
            return Readiness::Ready;
        }

        match self.logins.last(provider) {
            Login::SignedIn => Readiness::Ready,
            Login::SignedOut => Readiness::SignedOut,
            Login::Unknown => Readiness::Unknown,
        }
    }

    /// Settings a launch needs beyond an executable. A stored key is only
    /// known by its reference here, as opening the OS store can ask the user.
    fn check_configuration(&self, provider: &ResolvedProvider) -> Result<(), String> {
        let (stored_key, environment_key) = match provider {
            ResolvedProvider::Builtin(builtin) => match builtin.harness() {
                StepHarness::Claude | StepHarness::Codex => return Ok(()),
                StepHarness::Typesafe if !self.typesafe_configured() => {
                    return Err("TypeSafe has no API key. Set one in Settings.".into());
                }
                StepHarness::Typesafe => (
                    self.typesafe_api_key_secret.as_deref(),
                    Some("TYPESAFE_API_KEY"),
                ),
                StepHarness::Acp => {
                    return Err("Select a named ACP provider from [providers.<id>]".into());
                }
            },
            ResolvedProvider::Custom { profile, .. } => (
                profile.api_key_secret.as_deref(),
                profile.api_key_env.as_deref(),
            ),
        };

        match stored_key {
            Some(reference) if !environment_key.is_some_and(environment_holds) => {
                vertebrae_credentials::validate_reference(reference)
                    .map_err(|error| error.to_string())
            }
            _ => Ok(()),
        }
    }

    /// Whether `provider` can run `step` now. An unconfirmed sign-in does not
    /// stop it: a server that checks reports held it back already, and an
    /// older one relies on the provider's own error.
    pub(crate) async fn check_launch(
        &self,
        step: &StepConfig,
        provider: &ResolvedProvider,
    ) -> Result<(), String> {
        let harness = provider.harness();
        let structured = step.execution_kind.is_structured_inference();
        if structured != harness.answers_structured_inference() {
            return Err(format!(
                "the '{harness}' harness runs only {} steps",
                operation(harness)
            ));
        }

        let upstream = step
            .agent_config
            .codex_model_provider
            .as_deref()
            .filter(|upstream| !upstream.trim().is_empty());
        provider
            .check_model(step.agent_config.model.as_deref(), upstream)
            .map_err(|error| error.to_string())?;

        match self.readiness(provider) {
            Readiness::Unavailable(reason) => Err(reason),
            // The upstream has credentials of its own.
            Readiness::SignedOut if upstream.is_some() => Ok(()),
            Readiness::SignedOut => {
                // The user may have signed in since.
                let recheck = self.check_login(provider.clone());
                let _ = tokio::time::timeout(RECHECK_PATIENCE, recheck).await;

                if self.readiness(provider) == Readiness::Ready {
                    return Ok(());
                }
                Err(format!(
                    "'{}' is signed out on this location. Sign in with its CLI or agent there, then run the step again",
                    provider.id()
                ))
            }
            Readiness::Ready | Readiness::Unknown => Ok(()),
        }
    }

    /// Nothing can be launched while `config.toml` cannot be read.
    pub(crate) fn inference_report(&self) -> InferenceReport {
        let readable = self.resource_limits.is_some();
        let mut bytes = 0;
        let entries = self
            .providers()
            .filter(|(id, ..)| readable && is_reportable(id.as_str()))
            .map(|(id, harness, provider)| self.entry(id, harness, provider))
            .take_while(|entry| {
                bytes += serde_json::to_string(entry).map_or(MAX_BYTES, |json| json.len() + 1);
                bytes <= MAX_BYTES
            })
            .take(MAX_ENTRIES)
            .collect();

        InferenceReport {
            version: INFERENCE_VERSION,
            ttl_seconds: TTL_SECONDS,
            entries,
        }
    }

    fn entry(
        &self,
        id: ProviderId,
        harness: StepHarness,
        provider: Result<ResolvedProvider, String>,
    ) -> Entry {
        let mut status = provider.as_ref().map_or(Status::Unavailable, |provider| {
            self.readiness(provider).into()
        });

        let listed = match &provider {
            Ok(ResolvedProvider::Custom { profile, .. }) if !profile.models.is_empty() => {
                Some(profile.models.as_slice())
            }
            Ok(_) | Err(_) => None,
        };
        let models = listed.map(reportable_models);
        // Without a list Sacrum would take every model for supported.
        let models = models.filter(|models| {
            if models.is_empty() && status == Status::Ready {
                status = Status::Unknown;
            }
            !models.is_empty()
        });

        Entry {
            provider: id,
            harness,
            status,
            operations: [operation(harness)],
            models,
        }
    }
}

fn reportable_models(listed: &[String]) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    for model in listed {
        if models.len() < MAX_MODELS && is_reportable(model) && !models.contains(model) {
            models.push(model.clone());
        }
    }
    models
}

/// Whether Sacrum takes this for a name. It refuses a report with anything that
/// looks like an address, a path or a credential, as its `TaskRuns.Redaction`
/// recognizes them.
fn is_reportable(name: &str) -> bool {
    static NAME: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9][A-Za-z0-9._:/@+\[\]-]{0,127}\z").ok());
    static CREDENTIAL: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i:(?:password|passwd|passphrase|secret(?:[_-]?(?:access[_-]?)?key)?|token|",
            r"api[_-]?key|access[_-]?key|private[_-]?key|credentials?|authorization|cookie):)",
            r"|\b(?:sacd?_|gh[pousr]_|github_pat_|glpat-|xox[abeoprs]-|sk-|sk_live_|rk_live_|npm_|hf_)[A-Za-z0-9_-]{16}",
            r"|\bAIza[A-Za-z0-9_-]{30}",
            r"|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
            r"|\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.",
        ))
        .ok()
    });

    let is_name = NAME
        .as_ref()
        .is_some_and(|name_shape| name_shape.is_match(name));
    let is_credential = CREDENTIAL.as_ref().is_none_or(|shape| shape.is_match(name));
    is_name && !name.contains("://") && !is_credential
}

#[cfg(test)]
mod tests;
