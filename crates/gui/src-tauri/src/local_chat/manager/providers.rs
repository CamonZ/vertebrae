//! Which providers a local chat can run on, and the one a session picked.

use std::collections::BTreeMap;

use vertebrae_core::{BuiltinProvider, ProviderId, ProviderProfile, StepHarness};

use crate::local_chat::{
    LocalChatHarnessInfo, LocalChatHarnessKind, LocalChatModelOption, LocalChatProviderInfo,
    LocalChatProviderSelection, LocalChatSessionError,
};

/// Resolve the picker's provider for a session on `harness` against one
/// snapshot of the configured profiles.
pub(super) fn provider_selection_from_profiles(
    profiles: &BTreeMap<ProviderId, ProviderProfile>,
    harness: LocalChatHarnessKind,
    provider_id: Option<&str>,
) -> Result<Option<LocalChatProviderSelection>, LocalChatSessionError> {
    let Some(provider_id) = provider_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    let id = ProviderId::new(provider_id).map_err(LocalChatSessionError::StartFailed)?;
    let expected =
        step_harness(harness).ok_or(LocalChatSessionError::UnsupportedHarness(harness))?;
    if let Some(builtin) = id.builtin() {
        if builtin.harness() != expected {
            return Err(LocalChatSessionError::StartFailed(format!(
                "provider '{id}' does not run on the {expected} harness"
            )));
        }
        return Ok(None);
    }
    let profile = profiles.get(&id).ok_or_else(|| {
        LocalChatSessionError::StartFailed(format!(
            "provider '{id}' is not configured; add [providers.{id}] to config.toml"
        ))
    })?;
    profile
        .validate(&id)
        .map_err(LocalChatSessionError::StartFailed)?;
    if profile.harness != expected {
        return Err(LocalChatSessionError::StartFailed(format!(
            "provider '{id}' is configured for the {} harness, not {expected}",
            profile.harness
        )));
    }
    let mut profile = profile.clone();
    if profile.api_key_secret.is_some() {
        let agent = vertebrae_core::AgentConfig::new().with_provider(id.clone());
        let mut factory = vertebrae_harness::HarnessFactoryConfig {
            environment: crate::shell_environment::user_shell_environment().variables,
            provider_profiles: BTreeMap::from([(id.clone(), profile)]),
            ..Default::default()
        };
        factory
            .resolve_request_credentials(Some(expected), &agent)
            .map_err(|error| LocalChatSessionError::StartFailed(error.to_string()))?;
        profile = factory.provider_profiles.remove(&id).ok_or_else(|| {
            LocalChatSessionError::StartFailed("Provider settings changed during selection.".into())
        })?;
    }
    Ok(Some(LocalChatProviderSelection { id, profile }))
}

pub(super) fn step_harness(harness: LocalChatHarnessKind) -> Option<StepHarness> {
    match harness {
        LocalChatHarnessKind::Claude => Some(StepHarness::Claude),
        LocalChatHarnessKind::Codex => Some(StepHarness::Codex),
        LocalChatHarnessKind::Acp => None,
    }
}

fn local_chat_harness(harness: StepHarness) -> Option<LocalChatHarnessKind> {
    match harness {
        StepHarness::Claude => Some(LocalChatHarnessKind::Claude),
        StepHarness::Codex => Some(LocalChatHarnessKind::Codex),
        StepHarness::Typesafe | StepHarness::Acp => None,
    }
}

/// Built-in Anthropic/OpenAI choices followed by custom Claude/Codex
/// providers. TypeSafe providers are step-only and never listed.
#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) fn provider_catalog(
    harnesses: &[LocalChatHarnessInfo],
    profiles: &BTreeMap<ProviderId, ProviderProfile>,
) -> Vec<LocalChatProviderInfo> {
    let harness_info = |kind| harnesses.iter().find(|info| info.harness == kind);
    let mut providers = Vec::new();
    for (builtin, label) in [
        (BuiltinProvider::Anthropic, "Anthropic"),
        (BuiltinProvider::Openai, "OpenAI"),
    ] {
        let Some(kind) = local_chat_harness(builtin.harness()) else {
            continue;
        };
        let Some(info) = harness_info(kind) else {
            continue;
        };
        providers.push(LocalChatProviderInfo {
            id: builtin.as_str().to_string(),
            label: label.to_string(),
            harness: kind,
            custom: false,
            available: info.available,
            unavailable_reason: info.unavailable_reason.clone(),
            models: None,
            default_model_id: info.default_model_id.clone(),
            discovered: None,
            supports_steering: None,
        });
    }
    for (id, profile) in profiles {
        let Some(kind) = local_chat_harness(profile.harness) else {
            continue;
        };
        let harness = harness_info(kind);
        let (available, unavailable_reason) = match (profile.validate(id), harness) {
            (Err(error), _) => (false, Some(error)),
            (Ok(()), Some(info)) if !info.available => (false, info.unavailable_reason.clone()),
            (Ok(()), Some(_)) => (true, None),
            (Ok(()), None) => (
                false,
                Some(format!("{} harness is unavailable", profile.harness)),
            ),
        };
        let harness_speed_tiers = |model: &str| {
            harness
                .and_then(|info| info.models.iter().find(|option| option.id == model))
                .and_then(|option| option.supported_speed_tier_ids.clone())
        };
        providers.push(LocalChatProviderInfo {
            id: id.to_string(),
            label: id.to_string(),
            harness: kind,
            custom: true,
            available,
            unavailable_reason,
            models: Some(
                profile
                    .models
                    .iter()
                    .map(|model| LocalChatModelOption {
                        id: model.clone(),
                        label: model.clone(),
                        supported_reasoning_effort_ids: None,
                        supported_speed_tier_ids: harness_speed_tiers(model),
                        supports_personality: None,
                    })
                    .collect(),
            ),
            default_model_id: profile.resolve_model(id, None).ok(),
            discovered: None,
            supports_steering: None,
        });
    }
    providers
}
