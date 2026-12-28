use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use vertebrae_core::session::{
    ApprovalCategory, ApprovalRequest, ControlRequest, ControlRequestEnvelope, ControlRequestId,
    SessionId,
};

use vertebrae_core::StepHarness;

use super::*;
use crate::{
    HarnessCreateSessionInput, LocalChatHarnessInfo, LocalChatModelOption, RunActivity,
    RunProgress, RunProgressSink, RunStop,
};

// Test-only call log; boxing the create input would only obscure assertions.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum MockCall {
    Create(HarnessCreateSessionInput),
    Send {
        backend_session_id: String,
        content: String,
    },
    Close {
        backend_session_id: String,
    },
    Interrupt {
        backend_session_id: String,
    },
}

#[derive(Clone)]
struct MockHarness {
    sink: Arc<Mutex<Option<crate::events::LocalChatEventSink>>>,
    kind: LocalChatHarnessKind,
    available: bool,
    unavailable_reason: Option<String>,
    fail_create: Option<LocalChatSessionError>,
    fail_close: Option<LocalChatSessionError>,
    calls: Arc<Mutex<Vec<MockCall>>>,
}

impl MockHarness {
    fn new(kind: LocalChatHarnessKind) -> Self {
        Self {
            kind,
            sink: Default::default(),
            available: true,
            unavailable_reason: None,
            fail_create: None,
            fail_close: None,
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn unavailable(mut self, reason: &str) -> Self {
        self.available = false;
        self.unavailable_reason = Some(reason.to_string());
        self
    }

    fn fail_create(mut self, error: LocalChatSessionError) -> Self {
        self.fail_create = Some(error);
        self
    }

    fn fail_close(mut self, error: LocalChatSessionError) -> Self {
        self.fail_close = Some(error);
        self
    }

    fn calls(&self) -> Vec<MockCall> {
        self.calls.lock().expect("mock calls lock poisoned").clone()
    }
}

#[async_trait]
impl LocalChatHarness for MockHarness {
    fn starts_sessions_ahead(&self) -> bool {
        self.kind == LocalChatHarnessKind::Claude
    }

    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: format!("{:?}", self.kind),
            available: self.available,
            unavailable_reason: self.unavailable_reason.clone(),
            default_model_id: Some("default-model".to_string()),
            models: vec![LocalChatModelOption {
                id: "default-model".to_string(),
                label: "Default Model".to_string(),
                supported_reasoning_effort_ids: None,
                supported_speed_tier_ids: None,
                supports_personality: None,
            }],
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            speed_tiers: Vec::new(),
            permission_modes: None,
            personality_options: None,
            supports_resume: true,
        }
    }

    async fn create_session(
        &self,
        input: HarnessCreateSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        *self.sink.lock().unwrap() = Some(runtime.event_sink().clone());
        self.calls
            .lock()
            .expect("mock calls lock poisoned")
            .push(MockCall::Create(input));
        if let Some(error) = self.fail_create.clone() {
            return Err(error);
        }
        Ok(())
    }

    async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        self.calls
            .lock()
            .expect("mock calls lock poisoned")
            .push(MockCall::Send {
                backend_session_id: backend_session_id.to_string(),
                content: content.to_string(),
            });
        Ok(())
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        self.calls
            .lock()
            .expect("mock calls lock poisoned")
            .push(MockCall::Close {
                backend_session_id: backend_session_id.to_string(),
            });
        if let Some(error) = self.fail_close.clone() {
            return Err(error);
        }
        Ok(())
    }

    async fn interrupt_turn(
        &self,
        backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        self.calls
            .lock()
            .expect("mock calls lock poisoned")
            .push(MockCall::Interrupt {
                backend_session_id: backend_session_id.to_string(),
            });
        Ok(())
    }

    async fn has_session(&self, _backend_session_id: &str) -> bool {
        true
    }

    /// Runs until stopped.
    async fn run_structured(
        &self,
        input: StructuredRunInput,
    ) -> Result<serde_json::Value, LocalChatSessionError> {
        input.progress.report(RunProgress {
            tools: 0,
            activity: RunActivity::Starting,
        });
        input.stop.stopped().await;
        Err(LocalChatSessionError::RunStopped {})
    }
}

fn create_input(
    harness: LocalChatHarnessKind,
    backend_session_id: &str,
) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        discussion: false,
        harness,
        backend_session_id: backend_session_id.to_string(),
        chat_session_id: "chat-1".to_string(),
        project_id: None,
        recording_worktree: None,
        recording_branch: None,
        working_dir: Some("/tmp/project".to_string()),
        initial_prompt: Some("hello".to_string()),
        provider_resume_id: Some("provider-resume-1".to_string()),
        model_id: Some("model-1".to_string()),
        reasoning_effort: Some("high".to_string()),
        speed_tier: None,
        permission_mode: None,
        personality: None,
        provider_id: None,
        gate: None,
        review: None,
        edit: false,
    }
}

#[tokio::test]
async fn catalog_defaults_to_the_first_available_harness_and_retains_diagnostics() {
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(
            MockHarness::new(LocalChatHarnessKind::Claude).unavailable("Claude Code CLI not found"),
        ),
        Arc::new(MockHarness::new(LocalChatHarnessKind::Codex)),
    ]);
    let catalog = manager.catalog().await.unwrap();

    assert_eq!(catalog.default_harness, LocalChatHarnessKind::Codex);
    assert_eq!(
        catalog
            .harnesses
            .iter()
            .find(|info| info.harness == LocalChatHarnessKind::Claude)
            .and_then(|info| info.unavailable_reason.as_deref()),
        Some("Claude Code CLI not found")
    );
    assert!(catalog
        .harnesses
        .iter()
        .any(|info| info.harness == LocalChatHarnessKind::Claude));
    assert!(catalog
        .harnesses
        .iter()
        .any(|info| info.harness == LocalChatHarnessKind::Codex));
}

#[tokio::test]
async fn catalog_uses_claude_when_it_is_the_only_available_harness() {
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(MockHarness::new(LocalChatHarnessKind::Claude)),
        Arc::new(MockHarness::new(LocalChatHarnessKind::Codex).unavailable("Codex CLI not found")),
    ]);

    assert_eq!(
        manager.catalog().await.unwrap().default_harness,
        LocalChatHarnessKind::Claude
    );
}

#[tokio::test]
async fn catalog_falls_back_to_claude_kind_when_neither_harness_is_available() {
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(
            MockHarness::new(LocalChatHarnessKind::Claude).unavailable("Claude Code CLI not found"),
        ),
        Arc::new(MockHarness::new(LocalChatHarnessKind::Codex).unavailable("Codex CLI not found")),
    ]);

    assert_eq!(
        manager.catalog().await.unwrap().default_harness,
        LocalChatHarnessKind::Claude
    );
}

fn custom_profiles() -> std::collections::BTreeMap<ProviderId, ProviderProfile> {
    let profile = |harness, models: &[&str]| ProviderProfile {
        models: models.iter().map(|model| model.to_string()).collect(),
        ..ProviderProfile::new(harness)
    };
    std::collections::BTreeMap::from([
        (
            ProviderId::new("openrouter").unwrap(),
            ProviderProfile {
                default_model: Some("z-ai/glm-5".into()),
                ..profile(StepHarness::Claude, &["moonshotai/kimi-k2", "z-ai/glm-5"])
            },
        ),
        (
            ProviderId::new("local").unwrap(),
            profile(StepHarness::Codex, &["qwen3-coder"]),
        ),
        (
            ProviderId::new("staging").unwrap(),
            profile(StepHarness::Typesafe, &["jev-staging"]),
        ),
    ])
}

#[tokio::test]
async fn catalog_lists_builtin_and_custom_providers_but_not_typesafe_profiles() {
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(MockHarness::new(LocalChatHarnessKind::Claude)),
        Arc::new(MockHarness::new(LocalChatHarnessKind::Codex)),
    ])
    .with_provider_profiles_for_tests(custom_profiles());

    let catalog = manager.catalog().await.unwrap();

    let ids = catalog
        .providers
        .iter()
        .map(|provider| (provider.id.as_str(), provider.harness, provider.custom))
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        vec![
            ("anthropic", LocalChatHarnessKind::Claude, false),
            ("openai", LocalChatHarnessKind::Codex, false),
            ("local", LocalChatHarnessKind::Codex, true),
            ("openrouter", LocalChatHarnessKind::Claude, true),
        ]
    );
    assert_eq!(catalog.default_provider, "anthropic");
    let openrouter = catalog
        .providers
        .iter()
        .find(|provider| provider.id == "openrouter")
        .unwrap();
    assert!(openrouter.available);
    assert_eq!(
        openrouter
            .models
            .as_ref()
            .unwrap()
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        vec!["moonshotai/kimi-k2", "z-ai/glm-5"]
    );
    assert_eq!(openrouter.default_model_id.as_deref(), Some("z-ai/glm-5"));
    assert!(catalog
        .providers
        .iter()
        .find(|provider| provider.id == "anthropic")
        .unwrap()
        .models
        .is_none());
}

#[tokio::test]
async fn builtin_and_custom_providers_route_to_their_configured_harness() {
    for (kind, builtin, custom, expected) in [
        (
            LocalChatHarnessKind::Claude,
            "anthropic",
            "openrouter",
            StepHarness::Claude,
        ),
        (
            LocalChatHarnessKind::Codex,
            "openai",
            "local",
            StepHarness::Codex,
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let harness = Arc::new(MockHarness::new(kind));
        let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![harness.clone()])
            .with_provider_config_path_for_tests(path.clone());

        let mut input = create_input(kind, builtin);
        input.provider_id = Some(builtin.into());
        manager
            .create_session_with_runtime(input, LocalChatRuntime::inert_for_tests())
            .await
            .unwrap();

        let profile =
            format!("[providers.{custom}]\nharness = '{expected}'\nmodels = ['custom-model']\n");
        std::fs::write(path, profile).unwrap();

        let mut input = create_input(kind, custom);
        input.provider_id = Some(custom.into());
        manager
            .create_session_with_runtime(input, LocalChatRuntime::inert_for_tests())
            .await
            .unwrap();

        let calls = harness.calls();
        let [MockCall::Create(first), MockCall::Create(second)] = calls.as_slice() else {
            panic!("expected exactly two sessions on {expected}");
        };
        assert_eq!(first.provider_id.as_deref(), Some(builtin));
        assert!(first.provider.is_none());

        let provider = second.provider.as_ref().expect("custom provider selection");
        assert_eq!(provider.id.as_str(), custom);
        assert_eq!(provider.profile.harness, expected);
    }
}

#[tokio::test]
async fn mismatched_providers_are_rejected_before_launch() {
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(MockHarness::new(LocalChatHarnessKind::Claude)),
        Arc::new(MockHarness::new(LocalChatHarnessKind::Codex)),
    ])
    .with_provider_profiles_for_tests(custom_profiles());

    for (harness, provider_id, expected) in [
        (
            LocalChatHarnessKind::Claude,
            "local",
            "configured for the codex harness",
        ),
        (
            LocalChatHarnessKind::Claude,
            "staging",
            "configured for the typesafe harness",
        ),
        (LocalChatHarnessKind::Claude, "bedrock", "not configured"),
        (
            LocalChatHarnessKind::Claude,
            "openai",
            "does not run on the claude harness",
        ),
    ] {
        let mut input = create_input(harness, &format!("backend-{provider_id}"));
        input.provider_id = Some(provider_id.into());
        let error = manager
            .create_session_with_runtime(input, LocalChatRuntime::inert_for_tests())
            .await
            .expect_err("mismatched provider must fail");
        assert!(
            error.to_string().contains(expected),
            "{provider_id}: {error}"
        );
    }
}

#[test]
fn provider_selection_falls_back_to_default_model_with_warning() {
    let selection = LocalChatProviderSelection {
        id: ProviderId::new("openrouter").unwrap(),
        profile: custom_profiles()[&ProviderId::new("openrouter").unwrap()].clone(),
    };
    assert_eq!(
        selection.resolve_model(Some("moonshotai/kimi-k2")),
        ("moonshotai/kimi-k2".to_string(), None)
    );
    assert_eq!(
        selection.resolve_model(None),
        ("z-ai/glm-5".to_string(), None)
    );
    let (model, warning) = selection.resolve_model(Some("sonnet"));
    assert_eq!(model, "z-ai/glm-5");
    assert!(warning.unwrap().contains("sonnet"));
}

#[tokio::test]
async fn manager_routes_create_send_and_close_through_registry() {
    let claude = MockHarness::new(LocalChatHarnessKind::Claude);
    let codex = MockHarness::new(LocalChatHarnessKind::Codex);
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(claude.clone()),
        Arc::new(codex.clone()),
    ]);

    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Claude, "backend-claude"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("Claude create should route");
    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Codex, "backend-codex"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("Codex create should route");

    manager
        .send_message(
            "backend-claude",
            "message to claude",
            LocalChatTurnSettings::default(),
        )
        .await
        .expect("Claude send should route by backend session id");
    manager
        .send_message(
            "backend-codex",
            "message to codex",
            LocalChatTurnSettings::default(),
        )
        .await
        .expect("Codex send should route by backend session id");
    manager
        .close_session("backend-claude")
        .await
        .expect("Claude close should route by backend session id");

    let claude_calls = claude.calls();
    assert_eq!(
        claude_calls,
        vec![
            MockCall::Create(HarnessCreateSessionInput {
                discussion: false,
                backend_session_id: "backend-claude".to_string(),
                working_dir: Some("/tmp/project".to_string()),
                initial_prompt: Some("hello".to_string()),
                provider_resume_id: Some("provider-resume-1".to_string()),
                model_id: Some("model-1".to_string()),
                reasoning_effort: Some("high".to_string()),
                speed_tier: None,
                permission_mode: None,
                personality: None,
                provider_id: None,
                provider: None,
                gate: None,
                review: None,
                ask: None,
            }),
            MockCall::Send {
                backend_session_id: "backend-claude".to_string(),
                content: "message to claude".to_string(),
            },
            MockCall::Close {
                backend_session_id: "backend-claude".to_string(),
            },
        ]
    );

    let codex_calls = codex.calls();
    assert_eq!(
        codex_calls,
        vec![
            MockCall::Create(HarnessCreateSessionInput {
                discussion: false,
                backend_session_id: "backend-codex".to_string(),
                working_dir: Some("/tmp/project".to_string()),
                initial_prompt: Some("hello".to_string()),
                provider_resume_id: Some("provider-resume-1".to_string()),
                model_id: Some("model-1".to_string()),
                reasoning_effort: Some("high".to_string()),
                speed_tier: None,
                permission_mode: None,
                personality: None,
                provider_id: None,
                provider: None,
                gate: None,
                review: None,
                ask: None,
            }),
            MockCall::Send {
                backend_session_id: "backend-codex".to_string(),
                content: "message to codex".to_string(),
            },
        ]
    );
}

#[tokio::test]
async fn interrupt_routes_to_the_owning_harness_and_keeps_the_session() {
    let claude = MockHarness::new(LocalChatHarnessKind::Claude);
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(claude.clone())]);
    let input = create_input(LocalChatHarnessKind::Claude, "discussion");
    manager
        .create_session_with_runtime(input, LocalChatRuntime::inert_for_tests())
        .await
        .expect("create");

    manager
        .interrupt_turn("discussion", None)
        .await
        .expect("interrupt routes");
    manager
        .send_message("discussion", "follow-up", LocalChatTurnSettings::default())
        .await
        .expect("the session survives an interrupt");

    let calls = claude.calls();
    assert!(matches!(
        &calls[1..],
        [
            MockCall::Interrupt { backend_session_id },
            MockCall::Send { content, .. },
        ] if backend_session_id == "discussion" && content == "follow-up"
    ));
    assert!(!calls
        .iter()
        .any(|call| matches!(call, MockCall::Close { .. })));
    assert!(matches!(
        manager.interrupt_turn("missing", None).await,
        Err(LocalChatSessionError::SessionNotFound(_))
    ));
}

#[tokio::test]
async fn close_all_sessions_drops_registry_when_provider_close_fails() {
    let harness = MockHarness::new(LocalChatHarnessKind::Codex)
        .fail_close(LocalChatSessionError::StartFailed("close timed out".into()));
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(harness)]);

    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Codex, "ghost-session"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("session should be registered");

    manager.close_all_sessions().await;

    assert!(
        !manager.has_session("ghost-session").await,
        "failed close must still drop live ownership"
    );
    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Codex, "ghost-session"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("the same conversation id must be recreatable after a failed close");
}

#[tokio::test]
async fn close_all_sessions_closes_transient_ownership_and_can_be_reused() {
    let claude = MockHarness::new(LocalChatHarnessKind::Claude);
    let codex = MockHarness::new(LocalChatHarnessKind::Codex);
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(claude.clone()),
        Arc::new(codex.clone()),
    ]);

    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Claude, "project-a-session"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("first project session should be registered");
    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Codex, "project-a-codex"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("second project session should be registered");

    manager.close_all_sessions().await;

    assert_eq!(
        manager
            .send_message(
                "project-a-session",
                "stale",
                LocalChatTurnSettings::default()
            )
            .await,
        Err(LocalChatSessionError::SessionNotFound(
            "project-a-session".to_string()
        ))
    );
    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Claude, "project-b-session"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("manager should accept sessions after a project switch");

    assert_eq!(
        claude
            .calls()
            .into_iter()
            .filter(|call| matches!(call, MockCall::Close { .. }))
            .count(),
        1
    );
    assert_eq!(
        codex
            .calls()
            .into_iter()
            .filter(|call| matches!(call, MockCall::Close { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn close_all_sessions_denies_pending_controls_before_provider_close() {
    let bridge = PermissionBridge::new();
    let harness = MockHarness::new(LocalChatHarnessKind::Codex);
    let manager = LocalChatSessionManager::with_harnesses_and_permission_bridge(
        vec![Arc::new(harness.clone())],
        bridge.clone(),
    );
    let response = bridge.queue_harness_control_for_tests(
        "control-session",
        ControlRequestEnvelope {
            request_id: ControlRequestId::new("control-request"),
            session_id: Some(SessionId::new("control-session")),
            turn_id: None,
            thread_id: None,
            is_root: Some(true),
            request: ControlRequest::Approval(ApprovalRequest {
                category: ApprovalCategory::CommandExecution,
                title: "Run command".into(),
                details: None,
                modification_supported: false,
            }),
            presentation: None,
            timeout_ms: None,
            automatic_resolution: None,
        },
    );
    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Codex, "control-session"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("control session should be registered");

    manager.close_all_sessions().await;

    let decision = response.await.expect("close should resolve the control");
    assert_eq!(decision.behavior, "deny");
    assert!(decision
        .message
        .as_deref()
        .is_some_and(|message| message.contains("closing")));
    assert_eq!(
        bridge.pending_harness_control_count_for_session("control-session"),
        0
    );
}

#[tokio::test]
async fn shutdown_reuses_close_all_sessions_and_is_idempotent() {
    let claude = MockHarness::new(LocalChatHarnessKind::Claude);
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(claude.clone())]);
    manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Claude, "shutdown-session"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .expect("shutdown session should be registered");

    manager.shutdown().await;
    manager.shutdown().await;

    assert_eq!(
        claude
            .calls()
            .into_iter()
            .filter(|call| matches!(call, MockCall::Close { .. }))
            .count(),
        1
    );

    assert_eq!(
        manager
            .create_session_with_runtime(
                create_input(LocalChatHarnessKind::Claude, "after-shutdown"),
                LocalChatRuntime::inert_for_tests(),
            )
            .await,
        Err(LocalChatSessionError::StartFailed(
            "cannot create a local chat session while the application is shutting down".into(),
        ))
    );
}

#[tokio::test]
async fn failed_create_does_not_leave_stale_registry_entry() {
    let failing = MockHarness::new(LocalChatHarnessKind::Claude).fail_create(
        LocalChatSessionError::SpawnFailed("mock spawn failed".to_string()),
    );
    let manager =
        LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(failing.clone())]);

    let result = manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Claude, "backend-failed"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await;

    assert_eq!(
        result,
        Err(LocalChatSessionError::SpawnFailed(
            "mock spawn failed".to_string()
        ))
    );
    assert_eq!(
        manager
            .send_message("backend-failed", "hello", LocalChatTurnSettings::default())
            .await,
        Err(LocalChatSessionError::SessionNotFound(
            "backend-failed".to_string()
        ))
    );
    assert_eq!(failing.calls().len(), 1);
}

#[tokio::test]
async fn unsupported_harness_returns_before_spawning() {
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(
        MockHarness::new(LocalChatHarnessKind::Claude),
    )]);

    let result = manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Codex, "backend-codex"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await;

    assert_eq!(
        result,
        Err(LocalChatSessionError::UnsupportedHarness(
            LocalChatHarnessKind::Codex
        ))
    );
}

#[tokio::test]
async fn unavailable_harness_returns_before_calling_create() {
    let unavailable =
        MockHarness::new(LocalChatHarnessKind::Claude).unavailable("Claude binary missing");
    let manager =
        LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(unavailable.clone())]);

    let result = manager
        .create_session_with_runtime(
            create_input(LocalChatHarnessKind::Claude, "backend-claude"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await;

    assert_eq!(
        result,
        Err(LocalChatSessionError::UnavailableHarness {
            harness: LocalChatHarnessKind::Claude,
            reason: Some("Claude binary missing".to_string()),
        })
    );
    assert!(unavailable.calls().is_empty());
}

fn gate() -> crate::LocalChatGateBinding {
    crate::LocalChatGateBinding {
        project_id: None,
        task_run_id: "run-1".into(),
        step_id: Some(vertebrae_core::Id::fixture("approve")),
        step_name: "approve".into(),
        execution_id: "exec-1".into(),
        artifact: "approval".into(),
        role: None,
        question: None,
        output_schema: None,
        revision: None,
        draftable: None,
        draft: None,
    }
}

#[tokio::test]
async fn gate_sessions_bind_their_submission_until_closed() {
    let bridge = PermissionBridge::new();
    let harness = Arc::new(MockHarness::new(LocalChatHarnessKind::Codex));
    let manager = LocalChatSessionManager::with_harnesses_and_permission_bridge(
        vec![harness.clone()],
        bridge.clone(),
    );
    let mut input = create_input(LocalChatHarnessKind::Codex, "backend-gate");
    input.gate = Some(gate());

    manager
        .create_session_with_runtime(
            input,
            LocalChatRuntime::inert_with_permission_bridge_for_tests(bridge.clone()),
        )
        .await
        .expect("gate session should start");

    assert!(bridge.has_gate_binding("backend-gate"));
    assert!(matches!(
        harness.calls().as_slice(),
        [MockCall::Create(HarnessCreateSessionInput {
            gate: Some(_),
            ..
        })]
    ));

    manager.close_session("backend-gate").await.unwrap();
    assert!(!bridge.has_gate_binding("backend-gate"));
}

#[tokio::test]
async fn refreshing_a_gate_rebinds_it_and_sends_the_updated_hidden_protocol() {
    let bridge = PermissionBridge::new();
    let harness = Arc::new(MockHarness::new(LocalChatHarnessKind::Codex));
    let manager = LocalChatSessionManager::with_harnesses_and_permission_bridge(
        vec![harness.clone()],
        bridge.clone(),
    );
    let mut input = create_input(LocalChatHarnessKind::Codex, "backend-gate");
    input.gate = Some(gate());
    manager
        .create_session_with_runtime(
            input,
            LocalChatRuntime::inert_with_permission_bridge_for_tests(bridge),
        )
        .await
        .unwrap();

    let updated = crate::LocalChatGateBinding {
        execution_id: "exec-2".into(),
        role: None,
        question: Some("Updated question?".into()),
        ..gate()
    };
    let sent = manager
        .refresh_gate("backend-gate", updated)
        .await
        .expect("gate refresh should send");
    assert!(sent);

    let calls = harness.calls();
    let Some(MockCall::Send { content, .. }) = calls.last() else {
        panic!("expected a gate refresh send, got {calls:?}");
    };
    assert!(content.starts_with("<vertebrae-hidden-turn>"));
    assert!(content.contains("exec-2"));
    assert!(content.contains("Updated question?"));
}

#[tokio::test]
async fn refreshing_a_gate_twice_for_the_same_execution_sends_one_turn() {
    let bridge = PermissionBridge::new();
    let harness = Arc::new(MockHarness::new(LocalChatHarnessKind::Claude));
    let manager = LocalChatSessionManager::with_harnesses_and_permission_bridge(
        vec![harness.clone()],
        bridge.clone(),
    );
    let mut input = create_input(LocalChatHarnessKind::Claude, "backend-gate");
    input.gate = Some(gate());
    manager
        .create_session_with_runtime(
            input,
            LocalChatRuntime::inert_with_permission_bridge_for_tests(bridge),
        )
        .await
        .unwrap();

    let revision = crate::LocalChatGateBinding {
        execution_id: "exec-2".into(),
        revision: Some(crate::LocalChatGateRevision {
            attempt: 2,
            verdict: Some(serde_json::json!({ "reasons": "Missing rollback plan" })),
        }),
        ..gate()
    };
    let mut sent = Vec::new();
    for binding in [revision.clone(), revision, gate()] {
        sent.push(
            manager
                .refresh_gate("backend-gate", binding)
                .await
                .expect("gate refresh should succeed"),
        );
    }
    assert_eq!(sent, [true, false, true]);

    let sends = harness
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            MockCall::Send { content, .. } => Some(content),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(sends.len(), 2, "one turn per new execution: {sends:?}");
    assert!(sends[0].starts_with("<vertebrae-hidden-turn>\n[Vertebrae evaluation]"));
    assert!(sends[0].contains("Missing rollback plan"));
    assert!(sends[1].contains("exec-1"));
}

#[tokio::test]
async fn failed_gate_session_start_drops_the_binding() {
    let bridge = PermissionBridge::new();
    let manager = LocalChatSessionManager::with_harnesses_and_permission_bridge(
        vec![Arc::new(
            MockHarness::new(LocalChatHarnessKind::Claude)
                .fail_create(LocalChatSessionError::StartFailed("boom".into())),
        )],
        bridge.clone(),
    );
    let mut input = create_input(LocalChatHarnessKind::Claude, "backend-gate");
    input.gate = Some(gate());

    let result = manager
        .create_session_with_runtime(
            input,
            LocalChatRuntime::inert_with_permission_bridge_for_tests(bridge.clone()),
        )
        .await;

    assert!(result.is_err());
    assert!(!bridge.has_gate_binding("backend-gate"));
}

#[tokio::test]
async fn new_sessions_and_catalogs_reload_without_mutating_existing_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    let profile = |model: &str, endpoint: &str, key: &str| {
        format!("[providers.dynamic]\nharness = 'codex'\nmodels = ['{model}']\nbase_url = '{endpoint}'\napi_key = '{key}'\n")
    };
    std::fs::write(
        &path,
        profile("old-model", "http://localhost:8001", "old-key"),
    )
    .unwrap();
    let harness = Arc::new(MockHarness::new(LocalChatHarnessKind::Codex));
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![harness.clone()])
        .with_provider_config_path_for_tests(path.clone());
    let mut first = create_input(LocalChatHarnessKind::Codex, "first");
    first.provider_id = Some("dynamic".into());
    manager
        .create_session_with_runtime(first, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap();
    std::fs::write(
        &path,
        profile("new-model", "http://localhost:8002", "new-key"),
    )
    .unwrap();
    let catalog = manager.catalog().await.unwrap();
    let dynamic = catalog
        .providers
        .iter()
        .find(|provider| provider.id == "dynamic")
        .unwrap();
    assert_eq!(dynamic.models.as_ref().unwrap()[0].id, "new-model");
    let mut second = create_input(LocalChatHarnessKind::Codex, "second");
    second.provider_id = Some("dynamic".into());
    manager
        .create_session_with_runtime(second, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap();
    let calls = harness.calls();
    let MockCall::Create(first) = &calls[0] else {
        panic!("expected first create")
    };
    let MockCall::Create(second) = &calls[1] else {
        panic!("expected second create")
    };
    let first = &first.provider.as_ref().unwrap().profile;
    let second = &second.provider.as_ref().unwrap().profile;
    assert_eq!(first.models, vec!["old-model"]);
    assert_eq!(first.api_key.as_deref(), Some("old-key"));
    assert_eq!(first.base_url.as_deref(), Some("http://localhost:8001"));
    assert_eq!(second.models, vec!["new-model"]);
    assert_eq!(second.api_key.as_deref(), Some("new-key"));
    assert_eq!(second.base_url.as_deref(), Some("http://localhost:8002"));
    std::fs::write(&path, "api_key = 'secret-that-must-not-leak\n").unwrap();
    assert!(manager.catalog().await.is_err());
    let mut invalid = create_input(LocalChatHarnessKind::Codex, "invalid");
    invalid.provider_id = Some("dynamic".into());
    let error = manager
        .create_session_with_runtime(invalid, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap_err();
    assert!(!error.to_string().contains("secret-that-must-not-leak"));
    manager
        .send_message("first", "still active", LocalChatTurnSettings::default())
        .await
        .unwrap();
    assert!(
        matches!(harness.calls().last(), Some(MockCall::Send { backend_session_id, .. }) if backend_session_id == "first")
    );
    std::fs::write(
        &path,
        profile("recovered", "http://localhost:8003", "recovered-key"),
    )
    .unwrap();
    assert!(manager
        .catalog()
        .await
        .unwrap()
        .providers
        .iter()
        .any(|provider| provider.id == "dynamic"));
}

#[tokio::test]
async fn live_chat_session_ids_come_from_the_create_contract() {
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(
        MockHarness::new(LocalChatHarnessKind::Claude),
    )]);
    let mut input = create_input(
        LocalChatHarnessKind::Claude,
        "runtime-without-chat-id-shape",
    );
    input.chat_session_id = "chat-1700000000000-abc1234".to_string();
    manager
        .create_session_with_runtime(input, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap();

    let live = manager.live_chat_session_ids().await;

    assert_eq!(
        live,
        std::collections::HashSet::from(["chat-1700000000000-abc1234".to_string()])
    );
    manager
        .close_session("runtime-without-chat-id-shape")
        .await
        .unwrap();
    assert!(manager.live_chat_session_ids().await.is_empty());
}

#[tokio::test]
async fn create_rejects_an_invalid_chat_session_id() {
    let harness = MockHarness::new(LocalChatHarnessKind::Claude);
    let calls = harness.calls.clone();
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(harness)]);
    for invalid in ["", "claude:resume-1", "../escape", "chat 1"] {
        let mut input = create_input(LocalChatHarnessKind::Claude, "backend-invalid");
        input.chat_session_id = invalid.to_string();

        let error = manager
            .create_session_with_runtime(input, LocalChatRuntime::inert_for_tests())
            .await
            .unwrap_err();

        assert_eq!(
            error,
            LocalChatSessionError::InvalidChatSessionId(invalid.to_string())
        );
    }
    assert!(calls.lock().unwrap().is_empty());
    assert!(!manager.has_session("backend-invalid").await);
}

fn structured_input() -> StructuredRunInput {
    StructuredRunInput {
        working_dir: "/tmp/project".into(),
        provider: None,
        model_id: None,
        reasoning_effort: None,
        instructions: String::new(),
        prompt: "tell".to_string(),
        output_schema: serde_json::json!({}),
        timeout: std::time::Duration::from_secs(60),
        progress: Default::default(),
        stop: RunStop::default(),
    }
}

/// Starts a structured run asked as `request_id` and waits until it is known.
async fn running(
    manager: &Arc<LocalChatSessionManager>,
    request_id: &'static str,
) -> tokio::task::JoinHandle<Result<serde_json::Value, LocalChatSessionError>> {
    let run = tokio::spawn({
        let manager = manager.clone();
        async move {
            manager
                .run_structured(
                    request_id,
                    LocalChatHarnessKind::Claude,
                    None,
                    structured_input(),
                )
                .await
        }
    });
    while !manager
        .structured_runs
        .lock()
        .unwrap()
        .contains_key(request_id)
    {
        tokio::task::yield_now().await;
    }
    run
}

#[tokio::test]
async fn a_structured_run_stops_by_its_request_and_is_then_forgotten() {
    let manager = Arc::new(LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(MockHarness::new(LocalChatHarnessKind::Claude)),
    ]));
    assert!(!manager.stop_structured_run("unknown"));
    let run = running(&manager, "story-1").await;
    assert!(!manager.stop_structured_run("story-2"));
    assert!(manager.stop_structured_run("story-1"));
    assert!(matches!(
        run.await.unwrap(),
        Err(LocalChatSessionError::RunStopped {})
    ));
    assert!(!manager.stop_structured_run("story-1"));
}

#[tokio::test]
async fn a_held_request_stops_all_its_runs_together_and_stays_known_between_them() {
    let manager = Arc::new(LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(MockHarness::new(LocalChatHarnessKind::Claude)),
    ]));
    let stop = RunStop::default();
    let held = manager.hold_structured_request("story-1", &stop);
    let started = tokio::sync::watch::Sender::new(0);
    let runs: Vec<_> = (0..3)
        .map(|_| {
            let (manager, stop, started) = (manager.clone(), stop.clone(), started.clone());
            tokio::spawn(async move {
                let progress = RunProgressSink::new(move |_| started.send_modify(|n| *n += 1));
                manager
                    .run_structured(
                        "story-1",
                        LocalChatHarnessKind::Claude,
                        None,
                        StructuredRunInput {
                            stop,
                            progress,
                            ..structured_input()
                        },
                    )
                    .await
            })
        })
        .collect();
    started.subscribe().wait_for(|&n| n == 3).await.unwrap();
    assert_eq!(manager.structured_runs.lock().unwrap()["story-1"].1, 4);
    assert!(manager.stop_structured_run("story-1"));
    for run in runs {
        assert!(matches!(
            run.await.unwrap(),
            Err(LocalChatSessionError::RunStopped {})
        ));
    }
    assert!(manager.stop_structured_run("story-1"));
    drop(held);
    assert!(!manager.stop_structured_run("story-1"));
}

#[test]
fn prewarm_on_runs_from_non_tokio_thread_without_panicking() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    let handle = runtime.handle().clone();
    let manager = Arc::new(LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(MockHarness::new(LocalChatHarnessKind::Claude)),
    ]));

    // Simulate Tauri's synchronous setup() thread where no Tokio reactor is entered.
    let manager_for_thread = Arc::clone(&manager);
    std::thread::spawn(move || {
        manager_for_thread.prewarm_on(&handle);
    })
    .join()
    .expect("prewarm_on should not panic outside a Tokio runtime");

    runtime.block_on(async {
        manager.shutdown().await;
    });
}

#[hegel::test(test_cases = 200)]
fn holding_requests_follows_its_model(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let manager = LocalChatSessionManager::with_harnesses_for_tests(Vec::new());
    let stops: Vec<RunStop> = (0..3).map(|_| RunStop::default()).collect();
    let ids = ["a", "b"];
    let mut holders = Vec::new();
    let mut model: HashMap<&str, (usize, usize)> = HashMap::new();
    for _ in 0..tc.draw(gs::integers::<usize>().max_value(20)) {
        if !holders.is_empty() && tc.draw(gs::booleans()) {
            let at = tc.draw(gs::integers::<usize>().max_value(holders.len() - 1));
            let (id, stop, holder): (&str, usize, _) = holders.swap_remove(at);
            drop(holder);
            if let Some((current, count)) = model.get_mut(id) {
                if *current == stop {
                    *count -= 1;
                    if *count == 0 {
                        model.remove(id);
                    }
                }
            }
        } else {
            let id = tc.draw(gs::sampled_from(&ids[..]));
            let stop = tc.draw(gs::integers::<usize>().max_value(stops.len() - 1));
            holders.push((id, stop, manager.hold_structured_request(id, &stops[stop])));
            match model.get_mut(id) {
                Some((current, count)) if *current == stop => *count += 1,
                _ => {
                    model.insert(id, (stop, 1));
                }
            }
        }
        let runs = manager.structured_runs.lock().unwrap();
        assert_eq!(runs.len(), model.len());
        for (id, (stop, count)) in &model {
            let (known, holders) = &runs[*id];
            assert!(known.same(&stops[*stop]));
            assert_eq!(holders, count);
        }
    }
}

#[tokio::test]
async fn closing_every_session_stops_structured_runs() {
    let manager = Arc::new(LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(MockHarness::new(LocalChatHarnessKind::Claude)),
    ]));
    let first = running(&manager, "story-1").await;
    let second = running(&manager, "story-2").await;
    manager.close_all_sessions().await;
    for run in [first, second] {
        assert!(matches!(
            run.await.unwrap(),
            Err(LocalChatSessionError::RunStopped {})
        ));
    }
    assert!(manager.structured_runs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn spontaneous_exit_cleans_registry_gate_bindings_and_recordings() {
    use crate::gate::LocalChatGateBinding;

    struct SpontaneousExitHarness {
        runtimes: Mutex<HashMap<String, LocalChatRuntime>>,
    }

    #[async_trait]
    impl LocalChatHarness for SpontaneousExitHarness {
        fn kind(&self) -> LocalChatHarnessKind {
            LocalChatHarnessKind::Claude
        }

        async fn info(&self) -> LocalChatHarnessInfo {
            LocalChatHarnessInfo {
                harness: LocalChatHarnessKind::Claude,
                label: "Claude".into(),
                available: true,
                unavailable_reason: None,
                default_model_id: None,
                models: Vec::new(),
                default_reasoning_effort: None,
                reasoning_efforts: Vec::new(),
                speed_tiers: Vec::new(),
                permission_modes: None,
                personality_options: None,
                supports_resume: true,
            }
        }

        async fn create_session(
            &self,
            input: HarnessCreateSessionInput,
            runtime: LocalChatRuntime,
        ) -> Result<(), LocalChatSessionError> {
            self.runtimes
                .lock()
                .unwrap()
                .insert(input.backend_session_id, runtime);
            Ok(())
        }

        async fn has_session(&self, backend_session_id: &str) -> bool {
            self.runtimes
                .lock()
                .unwrap()
                .contains_key(backend_session_id)
        }

        async fn send_message(
            &self,
            _backend_session_id: &str,
            _content: &str,
            _settings: LocalChatTurnSettings,
        ) -> Result<(), LocalChatSessionError> {
            Ok(())
        }

        async fn interrupt_turn(
            &self,
            _backend_session_id: &str,
            _turn_id: Option<&str>,
        ) -> Result<(), LocalChatSessionError> {
            Ok(())
        }

        async fn close_session(
            &self,
            backend_session_id: &str,
        ) -> Result<(), LocalChatSessionError> {
            if let Some(runtime) = self.runtimes.lock().unwrap().remove(backend_session_id) {
                runtime.notify_exit();
            }
            Ok(())
        }
    }

    let harness = Arc::new(SpontaneousExitHarness {
        runtimes: Mutex::new(HashMap::new()),
    });
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![harness.clone()]);
    let bridge = manager.permission_bridge();

    let mut input = create_input(LocalChatHarnessKind::Claude, "backend-crash");
    input.gate = Some(LocalChatGateBinding {
        project_id: None,
        task_run_id: "run-1".into(),
        step_id: Some(vertebrae_core::Id::fixture("approve")),
        step_name: "approve".into(),
        execution_id: "exec-1".into(),
        artifact: "approval".into(),
        role: None,
        question: None,
        output_schema: None,
        revision: None,
        draftable: None,
        draft: None,
    });

    manager
        .create_session_with_runtime(
            input.clone(),
            LocalChatRuntime::inert_with_permission_bridge_for_tests(bridge.clone()),
        )
        .await
        .expect("initial create");

    assert!(manager.is_registered("backend-crash").await);
    assert!(bridge.has_gate_binding("backend-crash"));
    assert_eq!(manager.recordings.chat_session_ids().len(), 1);

    // Simulate spontaneous backend exit (as InteractiveSession::finish does).
    let exited_runtime = harness
        .runtimes
        .lock()
        .unwrap()
        .remove("backend-crash")
        .expect("runtime stored");
    exited_runtime.notify_exit();

    assert!(
        !manager.is_registered("backend-crash").await,
        "session_registry must be cleared on spontaneous exit"
    );
    assert!(
        !bridge.has_gate_binding("backend-crash"),
        "gate_bindings must be cleared on spontaneous exit"
    );
    assert!(
        manager.recordings.chat_session_ids().is_empty(),
        "Recordings must be cleared on spontaneous exit"
    );

    // Immediate restart with the same backend_session_id must succeed.
    manager
        .create_session_with_runtime(
            input,
            LocalChatRuntime::inert_with_permission_bridge_for_tests(bridge),
        )
        .await
        .expect("immediate restart after spontaneous exit must succeed");
}

mod lifecycle;

/// A review with one discussion, in a store of its own.
fn review_discussion(dir: &tempfile::TempDir) -> (crate::store::LocalChatStore, String) {
    use crate::store::{
        LocalChatStore, NewReview, NewReviewDiscussion, NewRevision, ReviewDiscussionAnchor,
    };

    let store = LocalChatStore::open(dir.path().join("local-chat.db")).unwrap();
    let review = NewReview {
        id: "r1".into(),
        project_id: "p".into(),
        branch: "feature".into(),
        base: "refs/heads/main".into(),
        ticket_id: None,
        pr: None,
    };
    let revision = NewRevision {
        id: "v1".into(),
        capture: vertebrae_worktree_changes::capture::Capture {
            merge_base: "base".into(),
            head: "head".into(),
            snapshot: None,
            omitted: Vec::new(),
        },
        chunks: Vec::new(),
    };
    store.create_review(&review, &revision, "1").unwrap();
    let id = crate::store::new_review_discussion_id();
    let anchor = ReviewDiscussionAnchor {
        revision_id: "v1".into(),
        ..crate::review::ask_for_tests().discussion.anchor
    };
    store
        .create_review_discussion(
            NewReviewDiscussion {
                id: &id,
                review_id: "r1",
                anchor: &anchor,
                question: "Why?",
                finding_id: None,
            },
            "2",
        )
        .unwrap();

    (store, id)
}

fn ask_input(id: &str, backend: &str) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        chat_session_id: id.into(),
        initial_prompt: None,
        provider_resume_id: Some("someone-elses".into()),
        permission_mode: Some(vertebrae_core::PermissionMode::BypassPermissions),
        gate: Some(gate()),
        recording_worktree: Some("/tmp/project".into()),
        ..create_input(LocalChatHarnessKind::Codex, backend)
    }
}

#[tokio::test]
async fn a_reviews_discussion_only_reads_and_goes_on_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (store, id) = review_discussion(&dir);
    let started = |harness: &MockHarness| match harness.calls().remove(0) {
        MockCall::Create(input) => input,
        other => panic!("{other:?}"),
    };

    let codex = MockHarness::new(LocalChatHarnessKind::Codex);
    let manager =
        LocalChatSessionManager::with_harnesses(vec![Arc::new(codex.clone())]).with_store(store);
    manager
        .create_session_with_runtime_sinks(
            ask_input(&id, "backend-1"),
            crate::events::LocalChatEventSink::from_emitter(Arc::new(|_| Ok(()))),
            Arc::new(|_| Ok(())),
        )
        .await
        .unwrap();
    let first = started(&codex);
    assert_eq!(first.ask.as_ref().unwrap().discussion.id, id);
    assert_eq!(first.permission_mode, None);
    assert_eq!(first.gate, None);
    assert_eq!(first.provider_resume_id, None);
    let sink = codex.sink.lock().unwrap().clone().unwrap();
    sink.emit(crate::events::LocalChatEvent::Init(
        crate::events::LocalChatSessionInitEvent {
            backend_session_id: "backend-1".into(),
            harness: LocalChatHarnessKind::Codex,
            provider_resume_id: Some("thread-1".into()),
            model: "model-1".into(),
            tools: Vec::new(),
            speed_tier_status: None,
        },
    ));
    manager.close_conversation(&id).await;
    assert!(manager.live_chat_session_ids().await.is_empty());

    let codex = MockHarness::new(LocalChatHarnessKind::Codex);
    let store = crate::store::LocalChatStore::open(dir.path().join("local-chat.db")).unwrap();
    let manager = LocalChatSessionManager::with_harnesses(vec![Arc::new(codex.clone())])
        .with_store(store.clone());
    manager
        .create_session_with_runtime(
            ask_input(&id, "backend-2"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .unwrap();
    let second = started(&codex);
    assert_eq!(second.provider_resume_id.as_deref(), Some("thread-1"));
    assert!(second.ask.is_some());
}

#[tokio::test]
async fn a_deleted_discussion_starts_no_agent() {
    let dir = tempfile::tempdir().unwrap();
    let (store, id) = review_discussion(&dir);
    store.delete_review("r1").unwrap();
    let codex = MockHarness::new(LocalChatHarnessKind::Codex);
    let manager =
        LocalChatSessionManager::with_harnesses(vec![Arc::new(codex.clone())]).with_store(store);

    let refused = manager
        .create_session_with_runtime(
            ask_input(&id, "backend-1"),
            LocalChatRuntime::inert_for_tests(),
        )
        .await;

    assert!(matches!(
        refused,
        Err(LocalChatSessionError::StartFailed(_))
    ));
    assert!(codex.calls().is_empty());
}

/// Notes what it is told, and refuses once told to.
#[derive(Default)]
struct Edits {
    told: Mutex<Vec<String>>,
    refuses: bool,
}

#[async_trait]
impl crate::worktree_turns::ReviewEdits for Edits {
    async fn asked(
        &self,
        discussion_id: &str,
        _: &std::path::Path,
        request: &str,
    ) -> Result<String, String> {
        if self.refuses {
            return Err("It is being rebased".into());
        }
        self.told.lock().unwrap().push(format!("asked {request}"));
        Ok(format!("edit of {discussion_id}"))
    }

    async fn began(&self, _: &str, _: &std::path::Path) -> Result<(), String> {
        self.told.lock().unwrap().push("began".into());
        Ok(())
    }

    async fn ended(&self, _: &str, outcome: EditOutcome) {
        self.told.lock().unwrap().push(format!("{outcome:?}"));
    }
}

fn edit_input(id: &str, dir: &tempfile::TempDir) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        edit: true,
        initial_prompt: Some("Rename it".into()),
        working_dir: Some(dir.path().to_string_lossy().into_owned()),
        ..ask_input(id, "backend-1")
    }
}

#[tokio::test]
async fn an_edit_is_noted_before_its_agent_starts_and_its_request_says_it_may_edit() {
    let dir = tempfile::tempdir().unwrap();
    let (store, id) = review_discussion(&dir);
    let codex = MockHarness::new(LocalChatHarnessKind::Codex);
    let manager =
        LocalChatSessionManager::with_harnesses(vec![Arc::new(codex.clone())]).with_store(store);
    let edits = Arc::new(Edits::default());
    manager.keep_review_edits(edits.clone());

    manager
        .create_session_with_runtime(edit_input(&id, &dir), LocalChatRuntime::inert_for_tests())
        .await
        .unwrap();

    let calls = codex.calls();
    let [MockCall::Create(started), MockCall::Send { content, .. }] = calls.as_slice() else {
        panic!("{calls:?}");
    };
    assert!(started.ask.as_ref().unwrap().edit);
    assert_eq!(started.permission_mode, None);
    assert!(content.ends_with("\n\nRename it"), "{content}");
    assert!(content.contains("you may edit the files"), "{content}");
    assert_eq!(edits.told.lock().unwrap()[0], "asked Rename it");
}

#[tokio::test]
async fn an_edit_that_cannot_be_starts_no_agent_and_one_that_did_not_start_has_failed() {
    let dir = tempfile::tempdir().unwrap();
    let (store, id) = review_discussion(&dir);
    let broken = MockHarness::new(LocalChatHarnessKind::Codex)
        .fail_create(LocalChatSessionError::SpawnFailed("no codex".into()));
    let run = async |edits: Option<Arc<Edits>>| {
        let manager = LocalChatSessionManager::with_harnesses(vec![Arc::new(broken.clone())])
            .with_store(store.clone());
        if let Some(edits) = edits {
            manager.keep_review_edits(edits);
        }
        manager
            .create_session_with_runtime(edit_input(&id, &dir), LocalChatRuntime::inert_for_tests())
            .await
            .unwrap_err()
            .to_string()
    };

    let refuses = Edits {
        refuses: true,
        ..Edits::default()
    };
    assert!(run(None).await.contains("cannot be edited"));
    assert!(run(Some(Arc::new(refuses))).await.contains("rebased"));
    assert!(broken.calls().is_empty());

    let edits = Arc::new(Edits::default());
    assert!(run(Some(edits.clone())).await.contains("no codex"));
    tokio::task::yield_now().await;
    let told = edits.told.lock().unwrap().clone();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].starts_with("Failed("), "{told:?}");
}
