use std::collections::BTreeMap;
use vertebrae_core::{AgentConfig, ProviderId, StepHarness, session::RequestConfig};
use vertebrae_harness::{
    HarnessFactoryConfig, HarnessRuntimeFactory, HarnessRuntimeOptions, TypeSafeSettings,
    resolve_provider,
};

#[test]
fn step_harness_selects_its_builtin_provider_when_provider_is_unset() {
    let profiles = BTreeMap::new();
    for (harness, provider) in [
        (StepHarness::Claude, ProviderId::anthropic()),
        (StepHarness::Codex, ProviderId::openai()),
        (StepHarness::Typesafe, ProviderId::typesafe()),
        (StepHarness::Acp, ProviderId::new("acp").unwrap()),
    ] {
        let resolved = resolve_provider(Some(harness), &AgentConfig::default(), &profiles)
            .expect("built-in selection");
        assert_eq!((resolved.id(), resolved.harness()), (provider, harness));
    }
    let resolved = resolve_provider(None, &AgentConfig::default(), &profiles).unwrap();
    assert_eq!(resolved.id(), ProviderId::anthropic());
    assert_eq!(resolved.harness(), StepHarness::Claude);

    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        typesafe: TypeSafeSettings {
            credential: Some("typesafe-secret".into()).into(),
            base_url: Some("https://typesafe.example.test".into()),
            ..Default::default()
        },
        ..HarnessFactoryConfig::default()
    });
    let instance = factory
        .create_for_harness(
            Some(StepHarness::Typesafe),
            HarnessRuntimeOptions {
                agent_config: AgentConfig::default(),
                request_config: RequestConfig::default(),
            },
        )
        .expect("the explicit TypeSafe step harness should be constructed");
    assert_eq!(instance.provider, ProviderId::typesafe());
    assert_eq!(instance.harness, StepHarness::Typesafe);
    assert_eq!(
        instance.request_config.model.as_deref(),
        Some(vertebrae_core::DEFAULT_TYPESAFE_MODEL)
    );
}
