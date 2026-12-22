/// Claude Code's `--effort` levels, also accepted in-session as the
/// `effortLevel` flag setting.
const CLAUDE_EFFORT_LEVELS: &[(&str, &str)] = &[
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra high"),
    ("max", "Max"),
];

use super::{Info, Kind};
use std::collections::BTreeSet;

use crate::local_chat::LocalChatSpeedTierOption;
use vertebrae_core::session::{HarnessCapabilities, SpeedTier};
use vertebrae_harness::AcpDiscovery;

use crate::local_chat::{
    LocalChatModelOption, LocalChatPermissionModeOption, LocalChatPersonalityOption,
    LocalChatReasoningEffortOption,
};
use vertebrae_core::PermissionMode;

const CODEX_PERSONALITIES: &[(&str, &str)] = &[
    ("friendly", "Friendly"),
    ("pragmatic", "Pragmatic"),
    ("none", "None"),
];

pub(super) enum Capabilities<'a> {
    Claude(&'a super::claude::ClaudeStartupCapabilities),
    Codex(Result<HarnessCapabilities, String>),
    Acp(Option<vertebrae_harness::AcpDiscovery>),
}

impl Info {
    pub(super) fn from_capabilities(source: Capabilities<'_>) -> Self {
        match source {
            Capabilities::Claude(caps) => Self::claude(caps),
            Capabilities::Codex(Ok(caps)) => Self::codex(caps),
            Capabilities::Codex(Err(error)) => Self::empty(Kind::Codex, "Codex", Some(error)),
            Capabilities::Acp(discovery) => {
                let info = Self::empty(Kind::Acp, "ACP agent", None);
                if let Some(d) = discovery {
                    info.with_discovery(d)
                } else {
                    info
                }
            }
        }
    }

    fn empty(kind: Kind, label: &str, error: Option<String>) -> Self {
        Info {
            harness: kind,
            label: label.into(),
            available: error.is_none(),
            unavailable_reason: error,
            default_model_id: None,
            models: Vec::new(),
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            speed_tiers: Vec::new(),
            permission_modes: Some(Vec::new()),
            personality_options: None,
            supports_resume: kind != Kind::Acp,
        }
    }

    fn claude(caps: &super::claude::ClaudeStartupCapabilities) -> Self {
        let models = vertebrae_harness::curate_local_chat_models(
            vertebrae_core::BuiltinProvider::Anthropic,
            vertebrae_harness::builtin_claude_model_capabilities(),
        );
        let default = models
            .iter()
            .find(|m| m.id.starts_with("claude-sonnet-"))
            .or_else(|| models.first())
            .map(|m| m.id.clone());
        let speed_tiers = super::speed_tiers(&models);

        Info {
            harness: Kind::Claude,
            label: "Claude".into(),
            available: caps.binary.is_some(),
            unavailable_reason: caps.binary_diagnostic.clone(),
            default_model_id: default,
            models: models
                .into_iter()
                .map(|m| LocalChatModelOption::from_model(m, false))
                .collect(),
            default_reasoning_effort: None,
            reasoning_efforts: CLAUDE_EFFORT_LEVELS
                .iter()
                .map(|&(id, label)| LocalChatReasoningEffortOption {
                    id: id.into(),
                    label: label.into(),
                })
                .collect(),
            speed_tiers,
            permission_modes: Some(
                [
                    (PermissionMode::Default, "Ask before edits"),
                    (PermissionMode::AcceptEdits, "Edit automatically"),
                    (PermissionMode::Plan, "Plan mode"),
                    (PermissionMode::Auto, "Auto mode"),
                    (PermissionMode::DontAsk, "Don't ask"),
                    (PermissionMode::BypassPermissions, "Bypass permissions"),
                ]
                .into_iter()
                .map(|(id, label)| LocalChatPermissionModeOption {
                    is_default: id == PermissionMode::Default,
                    id,
                    label: label.into(),
                })
                .collect(),
            ),
            personality_options: Some(super::claude::args::builtin_claude_output_styles()),
            supports_resume: true,
        }
    }

    fn codex(mut capabilities: HarnessCapabilities) -> Self {
        capabilities.models = vertebrae_harness::curate_local_chat_models(
            vertebrae_core::BuiltinProvider::Openai,
            capabilities.models,
        );
        let has_known_personality_capability = capabilities
            .models
            .iter()
            .any(|model| model.supports_personality.is_some());

        let mut reasoning_effort_ids = BTreeSet::<String>::new();
        let speed_tiers = super::speed_tiers(&capabilities.models);
        let models = capabilities
            .models
            .into_iter()
            .map(|m| {
                reasoning_effort_ids.extend(m.reasoning_efforts.iter().cloned());
                LocalChatModelOption::from_model(m, true)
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

        Info {
            harness: Kind::Codex,
            label: "Codex".into(),
            available: capabilities.available,
            unavailable_reason: capabilities.unavailable_reason,
            default_model_id: capabilities.default_model,
            models,
            default_reasoning_effort: capabilities.available.then_some("default".into()),
            reasoning_efforts: reasoning_effort_ids
                .into_iter()
                .map(|id| LocalChatReasoningEffortOption {
                    label: reasoning_effort_label(&id),
                    id,
                })
                .collect(),
            speed_tiers,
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
}

impl LocalChatModelOption {
    pub(crate) fn from_model(m: vertebrae_core::session::ModelCapability, efforts: bool) -> Self {
        Self {
            supported_reasoning_effort_ids: (efforts && m.id != "default")
                .then(|| m.reasoning_efforts.into_iter().collect()),
            supported_speed_tier_ids: (!m.supported_speed_tiers.is_empty()).then(|| {
                m.supported_speed_tiers
                    .iter()
                    .map(|t| t.as_str().into())
                    .collect()
            }),
            id: m.id,
            label: m.label,
            supports_personality: m.supports_personality,
        }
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

impl Info {
    fn with_discovery(mut self, discovery: AcpDiscovery) -> Self {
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
