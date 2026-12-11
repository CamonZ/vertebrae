use std::collections::BTreeSet;

use vertebrae_core::session::HarnessCapabilities;

use crate::local_chat::{
    LocalChatHarnessInfo, LocalChatHarnessKind, LocalChatModelOption,
    LocalChatPermissionModeOption, LocalChatPersonalityOption, LocalChatReasoningEffortOption,
    LocalChatSpeedTierOption,
};
use vertebrae_core::PermissionMode;

pub(super) const CODEX_DEFAULT_MODEL_ID: &str = "default";
pub(super) const CODEX_DEFAULT_REASONING_EFFORT: &str = "default";
const CODEX_PERSONALITIES: &[(&str, &str)] = &[
    ("friendly", "Friendly"),
    ("pragmatic", "Pragmatic"),
    ("none", "None"),
];

pub(super) fn requested_model_override(model_id: Option<&str>) -> Option<&str> {
    match model_id {
        Some(CODEX_DEFAULT_MODEL_ID) | None => None,
        Some(model_id) => Some(model_id),
    }
}

pub(super) fn requested_reasoning_effort(reasoning_effort: Option<&str>) -> Option<&str> {
    match reasoning_effort {
        Some(CODEX_DEFAULT_REASONING_EFFORT) | None => None,
        Some(reasoning_effort) => Some(reasoning_effort),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) fn local_chat_harness_info_from_capabilities(
    mut capabilities: HarnessCapabilities,
) -> LocalChatHarnessInfo {
    capabilities.models = vertebrae_harness::curate_local_chat_models(
        vertebrae_core::BuiltinProvider::Openai,
        capabilities.models,
    );
    let has_known_personality_capability = capabilities
        .models
        .iter()
        .any(|model| model.supports_personality.is_some());
    let mut reasoning_effort_ids = BTreeSet::new();
    let supports_fast = capabilities.models.iter().any(|model| {
        model
            .supported_speed_tiers
            .contains(&vertebrae_core::session::SpeedTier::Fast)
    });
    let models = capabilities
        .models
        .into_iter()
        .map(|model| {
            reasoning_effort_ids.extend(model.reasoning_efforts.iter().cloned());
            let supported_reasoning_effort_ids = if model.id == CODEX_DEFAULT_MODEL_ID {
                None
            } else {
                Some(model.reasoning_efforts.into_iter().collect())
            };
            let supported_speed_tier_ids = if model.supported_speed_tiers.is_empty() {
                None
            } else {
                Some(
                    model
                        .supported_speed_tiers
                        .iter()
                        .map(|tier| tier.as_str().to_string())
                        .collect(),
                )
            };
            LocalChatModelOption {
                id: model.id,
                label: model.label,
                supported_reasoning_effort_ids,
                supported_speed_tier_ids,
                supports_personality: model.supports_personality,
            }
        })
        .collect();

    let permission_modes = capabilities
        .permission_modes
        .into_iter()
        .filter_map(|mode| {
            Some(LocalChatPermissionModeOption {
                id: permission_mode_from_id(&mode.id)?,
                label: mode.label,
                is_default: mode.is_default,
            })
        })
        .collect::<Vec<_>>();

    LocalChatHarnessInfo {
        harness: LocalChatHarnessKind::Codex,
        label: "Codex".into(),
        available: capabilities.available,
        unavailable_reason: capabilities.unavailable_reason,
        default_model_id: capabilities.default_model,
        models,
        default_reasoning_effort: capabilities
            .available
            .then_some(CODEX_DEFAULT_REASONING_EFFORT.into()),
        reasoning_efforts: reasoning_effort_ids
            .into_iter()
            .map(|id| LocalChatReasoningEffortOption {
                label: reasoning_effort_label(&id),
                id,
            })
            .collect(),
        speed_tiers: if supports_fast {
            vec![
                LocalChatSpeedTierOption {
                    id: "default".into(),
                    label: "Standard".into(),
                    is_default: true,
                },
                LocalChatSpeedTierOption {
                    id: "fast".into(),
                    label: "Fast".into(),
                    is_default: false,
                },
            ]
        } else {
            Vec::new()
        },
        permission_modes: Some(permission_modes),
        personality_options: has_known_personality_capability.then(|| {
            CODEX_PERSONALITIES
                .iter()
                .map(|(id, label)| LocalChatPersonalityOption {
                    id: (*id).into(),
                    label: (*label).into(),
                    is_default: false,
                })
                .collect()
        }),
        supports_resume: capabilities.session_resumption,
    }
}

fn permission_mode_from_id(id: &str) -> Option<PermissionMode> {
    match id {
        "accept_edits" => Some(PermissionMode::AcceptEdits),
        "auto" => Some(PermissionMode::Auto),
        "bypass_permissions" => Some(PermissionMode::BypassPermissions),
        "default" => Some(PermissionMode::Default),
        "dont_ask" => Some(PermissionMode::DontAsk),
        "plan" => Some(PermissionMode::Plan),
        _ => None,
    }
}

fn reasoning_effort_label(effort: &str) -> String {
    match effort {
        "xhigh" => "Extra high".to_string(),
        _ => {
            let mut label = effort.to_string();
            if let Some(first) = label.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            label
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use vertebrae_core::session::{HarnessCapabilities, ModelCapability, QuestionCapabilities};

    use super::*;

    #[test]
    fn local_chat_catalog_uses_provider_discovered_models_and_efforts() {
        let info = local_chat_harness_info_from_capabilities(HarnessCapabilities {
            provider: "openai".into(),
            available: true,
            unavailable_reason: None,
            persistent_sessions: true,
            one_shot_runs: true,
            structured_inference: false,
            session_resumption: true,
            default_model: Some("default".into()),
            models: vec![
                ModelCapability {
                    id: "default".into(),
                    label: "Codex default".into(),
                    reasoning_efforts: BTreeSet::new(),
                    supported_speed_tiers: BTreeSet::new(),
                    supports_personality: Some(false),
                },
                ModelCapability {
                    id: "gpt-6-astra".into(),
                    label: "Server only model".into(),
                    reasoning_efforts: BTreeSet::from(["ultra".into()]),
                    supported_speed_tiers: BTreeSet::from([
                        vertebrae_core::session::SpeedTier::Default,
                        vertebrae_core::session::SpeedTier::Fast,
                    ]),
                    supports_personality: Some(true),
                },
            ],
            default_permission_mode: Some("default".into()),
            permission_modes: vec![
                vertebrae_core::session::PermissionModeCapability {
                    id: "default".into(),
                    label: "Ask for approval".into(),
                    is_default: true,
                },
                vertebrae_core::session::PermissionModeCapability {
                    id: "auto".into(),
                    label: "Approve for me".into(),
                    is_default: false,
                },
            ],
            approval_categories: BTreeSet::new(),
            questions: QuestionCapabilities::default(),
        });

        assert_eq!(
            info.models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["default", "gpt-6-astra"]
        );
        assert_eq!(
            info.models[1].supported_reasoning_effort_ids,
            Some(vec!["ultra".into()])
        );
        assert_eq!(
            info.reasoning_efforts,
            vec![LocalChatReasoningEffortOption {
                id: "ultra".into(),
                label: "Ultra".into(),
            }]
        );
        assert_eq!(
            info.personality_options
                .as_ref()
                .unwrap()
                .iter()
                .map(|option| option.id.as_str())
                .collect::<Vec<_>>(),
            ["friendly", "pragmatic", "none"]
        );
        assert_eq!(
            info.permission_modes,
            Some(vec![
                LocalChatPermissionModeOption {
                    id: PermissionMode::Default,
                    label: "Ask for approval".into(),
                    is_default: true,
                },
                LocalChatPermissionModeOption {
                    id: PermissionMode::Auto,
                    label: "Approve for me".into(),
                    is_default: false,
                },
            ])
        );
        assert!(!info.models.iter().any(|model| model.id == "gpt-5.5"));
    }

    #[test]
    fn codex_exposes_none_when_all_models_report_personality_unsupported() {
        let info = local_chat_harness_info_from_capabilities(HarnessCapabilities {
            provider: "openai".into(),
            available: true,
            unavailable_reason: None,
            persistent_sessions: true,
            one_shot_runs: true,
            structured_inference: false,
            session_resumption: true,
            default_model: Some("gpt-6-luna".into()),
            models: vec![ModelCapability {
                id: "gpt-6-luna".into(),
                label: "Luna".into(),
                reasoning_efforts: BTreeSet::new(),
                supported_speed_tiers: BTreeSet::new(),
                supports_personality: Some(false),
            }],
            default_permission_mode: None,
            permission_modes: Vec::new(),
            approval_categories: BTreeSet::new(),
            questions: QuestionCapabilities::default(),
        });

        assert_eq!(
            info.personality_options
                .unwrap()
                .into_iter()
                .map(|option| option.id)
                .collect::<Vec<_>>(),
            vec!["friendly", "pragmatic", "none"]
        );
    }

    #[test]
    fn codex_hides_personality_options_when_capability_is_unknown() {
        let info = local_chat_harness_info_from_capabilities(HarnessCapabilities {
            provider: "openai".into(),
            available: true,
            unavailable_reason: None,
            persistent_sessions: true,
            one_shot_runs: true,
            structured_inference: false,
            session_resumption: true,
            default_model: Some("unknown".into()),
            models: vec![ModelCapability {
                id: "unknown".into(),
                label: "Unknown".into(),
                reasoning_efforts: BTreeSet::new(),
                supported_speed_tiers: BTreeSet::new(),
                supports_personality: None,
            }],
            default_permission_mode: None,
            permission_modes: Vec::new(),
            approval_categories: BTreeSet::new(),
            questions: QuestionCapabilities::default(),
        });

        assert!(info.personality_options.is_none());
    }

    #[test]
    fn failed_discovery_does_not_expose_a_static_picker() {
        let info = local_chat_harness_info_from_capabilities(HarnessCapabilities {
            provider: "openai".into(),
            available: false,
            unavailable_reason: Some("catalog unavailable".into()),
            persistent_sessions: true,
            one_shot_runs: true,
            structured_inference: false,
            session_resumption: true,
            default_model: None,
            models: Vec::new(),
            default_permission_mode: None,
            permission_modes: Vec::new(),
            approval_categories: BTreeSet::new(),
            questions: QuestionCapabilities::default(),
        });

        assert!(!info.available);
        assert!(info.models.is_empty());
        assert!(info.reasoning_efforts.is_empty());
        assert_eq!(info.default_model_id, None);
    }
}
