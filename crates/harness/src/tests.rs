use super::*;
use std::ffi::OsString;

fn executable() -> PathBuf {
    std::env::current_exe().expect("the test executable should exist")
}

#[cfg(unix)]
#[test]
fn acp_chat_validates_executable_and_literal_arguments() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("test-agent");
    std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        search_path: Some(directory.path().as_os_str().to_owned()),
        ..Default::default()
    });
    assert!(matches!(
        AcpLaunch::resolve(
            Path::new("test-agent"),
            vec![],
            factory.config.search_path.as_deref()
        ),
        Err(HarnessError::Unavailable(_))
    ));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    for args in [
        vec![],
        vec![
            "two words".into(),
            "$HOME; literal".into(),
            "".into(),
            "-x".into(),
        ],
        vec!["💡".into(), "line one\nline two".into()],
    ] {
        let launch = AcpLaunch::resolve(
            Path::new("test-agent"),
            args.clone(),
            factory.config.search_path.as_deref(),
        )
        .unwrap();
        assert_eq!(launch.executable, path);
        assert_eq!(launch.args, args);
    }
    assert!(matches!(
        AcpLaunch::resolve(
            Path::new("./test-agent"),
            vec![],
            factory.config.search_path.as_deref()
        ),
        Err(HarnessError::InvalidRequest(_))
    ));
    assert!(matches!(
        AcpLaunch::resolve(
            &path,
            vec!["bad\0argument".into()],
            factory.config.search_path.as_deref()
        ),
        Err(HarnessError::InvalidRequest(_))
    ));
}

#[test]
fn typesafe_environment_key_overrides_config_and_blank_values_fall_back() {
    assert_eq!(
        resolve_typesafe_api_key(Some("toml-key".into()), Some("environment-key".into())),
        Some("environment-key".into())
    );
    assert_eq!(
        resolve_typesafe_api_key(Some("toml-key".into()), None),
        Some("toml-key".into())
    );
    assert_eq!(
        resolve_typesafe_api_key(Some("toml-key".into()), Some(" \t".into())),
        Some("toml-key".into())
    );
    assert_eq!(
        resolve_typesafe_api_key(None, Some("environment-key".into())),
        Some("environment-key".into())
    );
    assert_eq!(resolve_typesafe_api_key(None, Some(" ".into())), None);
}

#[test]
fn read_only_claude_factory_does_not_load_managed_or_explicit_plugins() {
    let directory = tempfile::tempdir().unwrap();
    let executable = executable();
    let managed_plugin_root = directory.path().join("managed");
    let provider_plugin_root = directory.path().join("provider-plugin");
    let factory_config = HarnessFactoryConfig {
        claude: ClaudeSettings {
            executable: ExecutableState::Configured(executable),
            managed_plugin_root: Some(managed_plugin_root),
            plugin_roots: vec![provider_plugin_root],
            ..Default::default()
        },
        ..Default::default()
    };
    let factory = HarnessRuntimeFactory::new(factory_config);
    let agent = AgentConfig {
        plugin_dirs: vec!["/explicit-plugin".into()],
        mcp_config: vec!["/explicit-mcp.json".into()],
        tools: vec!["Edit".into()],
        allowed_tools: vec!["Bash".into()],
        ..Default::default()
    };
    let resolved = factory
        .resolve_provider(Some(StepHarness::Claude), &agent)
        .unwrap();

    for read_only in [false, true] {
        let working_directory = directory.path().to_path_buf();
        let request = RequestConfig {
            read_only,
            working_directory: Some(working_directory),
            ..Default::default()
        };
        let provider = factory
            .claude_provider_config(&resolved, &agent, &request)
            .unwrap();
        let command = provider
            .command_spec(
                crate::claude::ClaudeLaunchMode::Persistent { resume_id: None },
                &request,
            )
            .unwrap();

        let has_plugin_dir = command.args.iter().any(|arg| arg == "--plugin-dir");
        assert_eq!(has_plugin_dir, !read_only);

        if read_only {
            let has_ambient_config = command.args.iter().any(|arg| {
                arg.contains("explicit-plugin")
                    || arg.contains("managed")
                    || arg.contains("explicit-mcp.json")
            });
            let has_safe_mode = command.args.iter().any(|arg| arg == "--safe-mode");
            let has_allowed_tools = command.args.iter().any(|arg| arg == "--allowed-tools");

            assert!(!has_ambient_config);
            assert!(has_safe_mode);
            assert_eq!(flag_values(&command.args, "--tools"), ["Read,Grep,Glob"]);
            assert!(!has_allowed_tools);
        }
    }
}

fn flag_values<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    args.windows(2)
        .filter(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
        .collect()
}

/// Launch policy: caller-supplied agent options can never widen a Claude
/// launch that only reads, or only changes files.
#[hegel::test]
fn locked_down_claude_launch_policy_holds_for_generated_agent_configs(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let tool_names = [
        "Read",
        "Grep",
        "Glob",
        "Write",
        "Edit",
        "MultiEdit",
        "NotebookEdit",
        "Bash",
        "WebFetch",
        "mcp__writer__write",
        "Task",
        "read",
    ];
    let tools = |tc: &hegel::TestCase| -> Vec<String> {
        tc.draw(gs::vecs(gs::sampled_from(&tool_names[..])).max_size(4))
            .into_iter()
            .map(String::from)
            .collect()
    };
    let directory = tempfile::tempdir().unwrap();
    let mut agent = AgentConfig {
        tools: tools(&tc),
        allowed_tools: tools(&tc),
        disallowed_tools: tools(&tc),
        ..Default::default()
    };
    if tc.draw(gs::booleans()) {
        agent.plugin_dirs.push("/explicit-plugin".into());
    }
    if tc.draw(gs::booleans()) {
        agent.mcp_config.push("/explicit-mcp.json".into());
    }
    agent.permission_mode = tc.draw(gs::optional(gs::sampled_from(
        &[
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::BypassPermissions,
            PermissionMode::DontAsk,
            PermissionMode::Plan,
            PermissionMode::Auto,
        ][..],
    )));
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        claude: ClaudeSettings {
            executable: ExecutableState::Configured(executable()),
            managed_plugin_root: Some(directory.path().join("managed")),
            plugin_roots: vec![directory.path().join("provider-plugin")],
            permission_prompt_tool: Some("mcp__vtb-gate__permission_prompt".into()),
            mcp_config: Some(json!({"mcpServers": {"vtb-gate": {"command": "gate"}}})),
            ..Default::default()
        },
        default_permission_mode: tc.draw(gs::optional(gs::just(PermissionMode::BypassPermissions))),
        ..Default::default()
    });
    let resolved = factory
        .resolve_provider(Some(StepHarness::Claude), &agent)
        .unwrap();
    let files_only = tc.draw(gs::booleans());
    let request = RequestConfig {
        read_only: !files_only,
        files_only,
        working_directory: Some(directory.path().to_path_buf()),
        model: tc
            .draw(gs::optional(gs::sampled_from(&["opus", "sonnet"][..])))
            .map(String::from),
        reasoning_effort: tc
            .draw(gs::optional(gs::sampled_from(&["low", "high"][..])))
            .map(String::from),
        speed_tier: tc.draw(gs::optional(gs::sampled_from(
            &[
                vertebrae_core::session::SpeedTier::Default,
                vertebrae_core::session::SpeedTier::Fast,
            ][..],
        ))),
        personality: tc
            .draw(gs::optional(gs::sampled_from(
                &["Concise", "Explanatory"][..],
            )))
            .map(String::from),
        ..Default::default()
    };
    let provider = factory
        .claude_provider_config(&resolved, &agent, &request)
        .unwrap();
    let resume = tc.draw(gs::booleans());
    let mode = if resume {
        crate::claude::ClaudeLaunchMode::Persistent {
            resume_id: Some("resume"),
        }
    } else {
        crate::claude::ClaudeLaunchMode::PersistentNew {
            session_id: "discussion",
        }
    };
    let args = provider.command_spec(mode, &request).unwrap().args;

    let (tools, permission_mode) = match files_only {
        true => ("Read,Grep,Glob,Edit,Write", "acceptEdits"),
        false => ("Read,Grep,Glob", "default"),
    };
    assert_eq!(flag_values(&args, "--tools"), [tools]);
    assert_eq!(flag_values(&args, "--mcp-config"), [r#"{"mcpServers":{}}"#]);
    assert_eq!(flag_values(&args, "--permission-mode"), [permission_mode]);
    for absent in [
        "--allowed-tools",
        "--plugin-dir",
        "--agent",
        "--agents",
        "--permission-prompt-tool",
        "--allow-dangerously-skip-permissions",
    ] {
        assert!(!args.iter().any(|arg| arg == absent), "{absent}: {args:?}");
    }
    assert!(args.iter().any(|arg| arg == "--strict-mcp-config"));
}

/// Every combination of MCP policy, declaring party, launch mode and
/// read-only request, against the rule stated independently of the
/// adapter: which servers Claude may connect to, and whether it may also
/// read the user's and project's own MCP configuration.
#[test]
fn claude_connects_only_to_the_mcp_servers_its_policy_allows() {
    let directory = tempfile::tempdir().unwrap();
    let policies = [
        ClaudeMcpPolicy::Ambient,
        ClaudeMcpPolicy::DeclaredOnly,
        ClaudeMcpPolicy::Disabled,
    ];
    let cases = policies.into_iter().flat_map(|policy| {
        (0..16u8).map(move |bits| (policy, [0, 1, 2, 3].map(|bit| bits >> bit & 1 == 1)))
    });
    for (policy, [agent_declares, factory_declares, read_only, one_shot]) in cases {
        let agent = AgentConfig {
            mcp_config: Vec::from_iter(agent_declares.then(|| "/declared-mcp.json".into())),
            ..Default::default()
        };
        let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
            claude: ClaudeSettings {
                executable: ExecutableState::Configured(executable()),
                mcp_policy: policy,
                mcp_config: factory_declares
                    .then(|| json!({"mcpServers": {"gate": {"command": "gate"}}})),
                ..Default::default()
            },
            ..Default::default()
        });
        let resolved = factory
            .resolve_provider(Some(StepHarness::Claude), &agent)
            .unwrap();
        let request = RequestConfig {
            working_directory: Some(directory.path().to_path_buf()),
            read_only,
            ..Default::default()
        };
        let mode = if one_shot {
            crate::claude::ClaudeLaunchMode::OneShot { prompt: "run" }
        } else {
            crate::claude::ClaudeLaunchMode::Persistent { resume_id: None }
        };

        let args = factory
            .claude_provider_config(&resolved, &agent, &request)
            .unwrap()
            .command_spec(mode, &request)
            .unwrap()
            .args;

        let case = format!(
            "{policy:?} agent={agent_declares} factory={factory_declares} read_only={read_only} one_shot={one_shot}"
        );
        let servers_allowed = !read_only && policy != ClaudeMcpPolicy::Disabled;
        let ambient_allowed = !read_only && policy == ClaudeMcpPolicy::Ambient;
        let configs = flag_values(&args, "--mcp-config");
        assert_eq!(
            args.iter().any(|arg| arg == "--strict-mcp-config"),
            !ambient_allowed,
            "{case}"
        );
        assert_eq!(
            configs.contains(&"/declared-mcp.json"),
            servers_allowed && agent_declares,
            "{case}"
        );
        assert_eq!(
            configs.iter().any(|config| config.contains("\"gate\"")),
            servers_allowed && factory_declares,
            "{case}"
        );
        // Without ambient servers, Claude is always handed an explicit
        // configuration, even when it names no server.
        assert!(ambient_allowed || !configs.is_empty(), "{case}");
        if !servers_allowed {
            assert_eq!(configs, [r#"{"mcpServers":{}}"#], "{case}");
        }
        // The empty configuration stands in for a missing one only.
        assert_eq!(
            configs.contains(&r#"{"mcpServers":{}}"#),
            !ambient_allowed && !(servers_allowed && (agent_declares || factory_declares)),
            "{case}"
        );
    }
}

#[test]
fn locked_down_policies_reject_unsupported_harnesses_before_launch() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig::default());
    for (read_only, files_only) in [(true, false), (false, true)] {
        let options = HarnessRuntimeOptions {
            agent_config: AgentConfig::default(),
            request_config: RequestConfig {
                read_only,
                files_only,
                ..Default::default()
            },
        };

        let result = factory.create_for_harness(Some(StepHarness::Acp), options);

        assert!(matches!(result, Err(HarnessError::Unsupported(_))));
    }
}

#[test]
fn named_acp_provider_accepts_dynamic_model_ids() {
    let id = ProviderId::new("test-agent").unwrap();
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        provider_profiles: [(
            id.clone(),
            ProviderProfile {
                executable: Some(executable()),
                ..ProviderProfile::new(StepHarness::Acp)
            },
        )]
        .into(),
        ..Default::default()
    });
    let instance = factory
        .create_for_harness(
            Some(StepHarness::Acp),
            HarnessRuntimeOptions {
                agent_config: AgentConfig::new()
                    .with_provider(id.clone())
                    .with_model("agent-model"),
                request_config: RequestConfig::default(),
            },
        )
        .unwrap();
    assert_eq!(instance.provider, id);
    assert_eq!(
        instance.request_config.model.as_deref(),
        Some("agent-model")
    );
}

#[test]
fn acp_runtime_inherits_step_reasoning_effort() {
    let id = ProviderId::new("test-agent").unwrap();
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        provider_profiles: [(
            id.clone(),
            ProviderProfile {
                executable: Some(executable()),
                ..ProviderProfile::new(StepHarness::Acp)
            },
        )]
        .into(),
        ..Default::default()
    });

    let instance = factory
        .create_for_harness(
            Some(StepHarness::Acp),
            HarnessRuntimeOptions {
                agent_config: AgentConfig::new()
                    .with_provider(id)
                    .with_reasoning_effort(" HIGH "),
                request_config: RequestConfig::default(),
            },
        )
        .unwrap();

    assert_eq!(
        instance.request_config.reasoning_effort.as_deref(),
        Some("high")
    );
}

fn custom_id(id: &str) -> ProviderId {
    ProviderId::new(id).unwrap()
}

fn custom_profile(harness: StepHarness, models: &[&str]) -> ProviderProfile {
    ProviderProfile {
        models: models.iter().map(|model| model.to_string()).collect(),
        ..ProviderProfile::new(harness)
    }
}

fn custom_factory(
    profiles: impl IntoIterator<Item = (&'static str, ProviderProfile)>,
) -> HarnessRuntimeFactory {
    HarnessRuntimeFactory::new(HarnessFactoryConfig {
        claude: ClaudeSettings {
            executable: ExecutableState::Configured(executable()),
            ..Default::default()
        },
        codex: CodexSettings {
            executable: ExecutableState::Configured(executable()),
            ..Default::default()
        },
        search_path: Some(OsString::new()),
        provider_profiles: profiles
            .into_iter()
            .map(|(id, profile)| (custom_id(id), profile))
            .collect(),
        ..HarnessFactoryConfig::default()
    })
}

fn create_error(
    factory: &HarnessRuntimeFactory,
    harness: Option<StepHarness>,
    agent_config: AgentConfig,
) -> HarnessError {
    match factory.create_for_harness(
        harness,
        HarnessRuntimeOptions {
            agent_config,
            request_config: RequestConfig::default(),
        },
    ) {
        Err(error) => error,
        Ok(_) => panic!("runtime construction must fail"),
    }
}

#[test]
fn custom_provider_runs_on_its_configured_harness_with_listed_models_only() {
    let factory = custom_factory([
        (
            "openrouter",
            custom_profile(StepHarness::Claude, &["moonshotai/kimi-k2", "z-ai/glm-5"]),
        ),
        (
            "local",
            custom_profile(StepHarness::Codex, &["qwen3-coder"]),
        ),
    ]);

    let claude = factory
        .create(HarnessRuntimeOptions {
            agent_config: AgentConfig::new()
                .with_provider(custom_id("openrouter"))
                .with_model("z-ai/glm-5"),
            request_config: RequestConfig::default(),
        })
        .expect("custom Claude provider");
    assert_eq!(claude.provider, custom_id("openrouter"));
    assert_eq!(claude.harness, StepHarness::Claude);
    assert_eq!(claude.request_config.model.as_deref(), Some("z-ai/glm-5"));

    let codex = factory
        .create_for_harness(
            Some(StepHarness::Codex),
            HarnessRuntimeOptions {
                agent_config: AgentConfig::new()
                    .with_provider(custom_id("local"))
                    .with_reasoning_effort("high"),
                request_config: RequestConfig::default(),
            },
        )
        .expect("custom Codex provider");
    assert_eq!(codex.harness, StepHarness::Codex);
    assert_eq!(codex.request_config.model.as_deref(), Some("qwen3-coder"));
    assert_eq!(
        codex.request_config.reasoning_effort.as_deref(),
        Some("high")
    );
}

#[test]
fn custom_provider_failures_are_descriptive() {
    let factory = custom_factory([(
        "openrouter",
        custom_profile(StepHarness::Claude, &["moonshotai/kimi-k2"]),
    )]);

    let unknown = create_error(
        &factory,
        None,
        AgentConfig::new().with_provider(custom_id("bedrock")),
    );
    assert!(
        unknown
            .to_string()
            .contains("provider 'bedrock' is not configured on this machine"),
        "{unknown}"
    );

    let mismatch = create_error(
        &factory,
        Some(StepHarness::Codex),
        AgentConfig::new().with_provider(custom_id("openrouter")),
    );
    assert!(
            mismatch.to_string().contains(
                "step harness 'codex' conflicts with agent_config.provider 'openrouter', which runs on the 'claude' harness"
            ),
            "{mismatch}"
        );

    let model = create_error(
        &factory,
        None,
        AgentConfig::new()
            .with_provider(custom_id("openrouter"))
            .with_model("claude-sonnet-5-5"),
    );
    assert!(
        model
            .to_string()
            .contains("model 'claude-sonnet-5-5' is not configured for provider 'openrouter'"),
        "{model}"
    );

    let effort = create_error(
        &factory,
        None,
        AgentConfig::new()
            .with_provider(custom_id("openrouter"))
            .with_reasoning_effort("minimal"),
    );
    assert!(effort.to_string().contains("claude harness"), "{effort}");
}

#[test]
fn custom_provider_missing_credential_environment_is_unavailable() {
    let factory = custom_factory([(
        "openrouter",
        ProviderProfile {
            api_key_env: Some("VTB_TEST_UNSET_PROVIDER_KEY_7F3A".into()),
            ..custom_profile(StepHarness::Claude, &["kimi-k2"])
        },
    )]);
    let error = create_error(
        &factory,
        None,
        AgentConfig::new().with_provider(custom_id("openrouter")),
    );
    assert!(matches!(error, HarnessError::Unavailable(_)));
    assert!(
        error
            .to_string()
            .contains("VTB_TEST_UNSET_PROVIDER_KEY_7F3A"),
        "{error}"
    );
}

#[test]
fn custom_typesafe_provider_uses_profile_credentials_instead_of_typesafe_section() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        environment: BTreeMap::from([(
            "CUSTOM_TYPESAFE_API_KEY".to_string(),
            "profile-secret".to_string(),
        )]),
        provider_profiles: BTreeMap::from([(
            custom_id("staging"),
            ProviderProfile {
                url: Some("https://staging.typesafe.test/v1/systemone".into()),
                api_key_env: Some("CUSTOM_TYPESAFE_API_KEY".into()),
                api_key: Some("literal-profile-secret".into()),
                ..custom_profile(StepHarness::Typesafe, &["jev-staging"])
            },
        )]),
        ..HarnessFactoryConfig::default()
    });

    let instance = factory
        .create(HarnessRuntimeOptions {
            agent_config: AgentConfig::new().with_provider(custom_id("staging")),
            request_config: RequestConfig::default(),
        })
        .expect("the profile credential replaces the missing [typesafe] key");
    assert_eq!(instance.harness, StepHarness::Typesafe);
    assert_eq!(
        instance.request_config.model.as_deref(),
        Some("jev-staging")
    );

    // The built-in provider keeps using the [typesafe] section, which has
    // no key; credentials are optional, so construction still succeeds.
    let builtin = factory
        .create(HarnessRuntimeOptions {
            agent_config: AgentConfig::new().with_provider(ProviderId::typesafe()),
            request_config: RequestConfig::default(),
        })
        .expect("a missing TypeSafe API key does not make the provider unavailable");
    assert_eq!(builtin.harness, StepHarness::Typesafe);
    let debug = format!("{:?}", factory.config);
    assert!(!debug.contains("profile-secret"), "{debug}");
    assert!(!debug.contains("staging.typesafe.test"), "{debug}");
}

#[test]
fn custom_provider_process_launch_uses_adapter_translation() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        provider_profiles: BTreeMap::from([
            (
                custom_id("openrouter"),
                ProviderProfile {
                    base_url: Some("https://openrouter.ai/api".into()),
                    api_key: Some("claude-profile-secret".into()),
                    default_model: Some("z-ai/glm-5".into()),
                    ..custom_profile(StepHarness::Claude, &["kimi-k2", "z-ai/glm-5"])
                },
            ),
            (
                custom_id("local"),
                ProviderProfile {
                    base_url: Some("http://localhost:8080/v1".into()),
                    ..custom_profile(StepHarness::Codex, &["qwen3-coder"])
                },
            ),
        ]),
        ..HarnessFactoryConfig::default()
    });

    let claude = factory
        .custom_provider_process_launch(&custom_id("openrouter"))
        .unwrap();
    assert_eq!(claude.model, "z-ai/glm-5");
    assert_eq!(
        claude
            .environment
            .get("ANTHROPIC_AUTH_TOKEN")
            .map(String::as_str),
        Some("claude-profile-secret")
    );
    assert!(!format!("{claude:?}").contains("claude-profile-secret"));

    let codex = factory
        .custom_provider_process_launch(&custom_id("local"))
        .unwrap();
    assert_eq!(codex.model, "qwen3-coder");
    assert!(codex.args.contains(&"model_provider=\"local\"".to_string()));
    assert!(
        codex
            .args
            .contains(&"model_providers.local.base_url=\"http://localhost:8080/v1\"".to_string())
    );
    assert!(
        factory
            .custom_provider_process_launch(&ProviderId::anthropic())
            .is_err()
    );
}

#[test]
fn custom_provider_cannot_be_combined_with_codex_model_provider() {
    let factory = custom_factory([("local", custom_profile(StepHarness::Codex, &["qwen"]))]);
    let error = create_error(
        &factory,
        None,
        AgentConfig::new()
            .with_provider(custom_id("local"))
            .with_codex_model_provider("openrouter"),
    );
    assert!(
        error.to_string().contains("codex_model_provider"),
        "{error}"
    );
}

#[test]
fn explicit_harness_mismatch_and_unavailability_fail_without_fallback() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        search_path: Some(OsString::new()),
        ..HarnessFactoryConfig::default()
    });
    let mismatch = match factory.create_for_harness(
        Some(StepHarness::Codex),
        HarnessRuntimeOptions {
            agent_config: AgentConfig::new().with_provider(ProviderId::anthropic()),
            request_config: RequestConfig::default(),
        },
    ) {
        Err(error) => error,
        Ok(_) => panic!("a conflicting agent_config.provider must fail"),
    };
    assert!(
        mismatch
            .to_string()
            .contains("step harness 'codex' conflicts")
    );

    let unavailable = match factory.create_for_harness(
        Some(StepHarness::Codex),
        HarnessRuntimeOptions {
            agent_config: AgentConfig::default(),
            request_config: RequestConfig::default(),
        },
    ) {
        Err(error) => error,
        Ok(_) => panic!("Codex must not silently fall back when unavailable"),
    };
    assert!(matches!(unavailable, HarnessError::Unavailable(_)));
    assert!(
        unavailable
            .to_string()
            .contains("selected 'codex' harness is unavailable")
    );
}

#[test]
fn selects_provider_and_normalizes_request_options() {
    let binary = executable();
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        claude: ClaudeSettings {
            executable: ExecutableState::Configured(binary.clone()),
            ..Default::default()
        },
        codex: CodexSettings {
            executable: ExecutableState::Configured(binary),
            ..Default::default()
        },
        search_path: Some(OsString::new()),
        ..HarnessFactoryConfig::default()
    });

    let claude = factory
        .create(HarnessRuntimeOptions {
            agent_config: AgentConfig::new()
                .with_provider(ProviderId::anthropic())
                .with_model("sonnet")
                .with_reasoning_effort(" MAX "),
            request_config: RequestConfig::default(),
        })
        .expect("Claude runtime should be selected");
    assert_eq!(claude.provider, ProviderId::anthropic());
    assert_eq!(claude.request_config.model.as_deref(), Some("sonnet"));
    assert_eq!(
        claude.request_config.reasoning_effort.as_deref(),
        Some("max")
    );

    let codex = factory
        .create(HarnessRuntimeOptions {
            agent_config: AgentConfig::new()
                .with_provider(ProviderId::openai())
                .with_model("gpt-5.5")
                .with_reasoning_effort(" HIGH "),
            request_config: RequestConfig::default(),
        })
        .expect("Codex runtime should be selected");
    assert_eq!(codex.provider, ProviderId::openai());
    assert_eq!(
        codex.request_config.reasoning_effort.as_deref(),
        Some("high")
    );
}

#[test]
fn claude_native_request_options_reach_read_only_runtime_unchanged() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        claude: ClaudeSettings {
            executable: ExecutableState::Configured(executable()),
            ..Default::default()
        },
        search_path: Some(OsString::new()),
        ..HarnessFactoryConfig::default()
    });
    let request_config = RequestConfig {
        read_only: true,
        model: Some("opus".into()),
        reasoning_effort: Some(" HIGH ".into()),
        speed_tier: Some(vertebrae_core::session::SpeedTier::Fast),
        personality: Some("Concise".into()),
        ..RequestConfig::default()
    };
    let agent_config = AgentConfig::new().with_provider(ProviderId::anthropic());
    let options = HarnessRuntimeOptions {
        agent_config,
        request_config,
    };

    let instance = factory
        .create(options)
        .expect("native Claude options must be supported");
    let config = instance.request_config;

    assert!(config.read_only);
    assert_eq!(config.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(config.personality.as_deref(), Some("Concise"));
    assert_eq!(
        config.speed_tier,
        Some(vertebrae_core::session::SpeedTier::Fast)
    );
}

#[test]
fn accepts_fable_as_an_anthropic_model() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        claude: ClaudeSettings {
            executable: ExecutableState::Configured(executable()),
            ..Default::default()
        },
        search_path: Some(OsString::new()),
        ..HarnessFactoryConfig::default()
    });

    let claude = factory
        .create(HarnessRuntimeOptions {
            agent_config: AgentConfig::new()
                .with_provider(ProviderId::anthropic())
                .with_model("fable"),
            request_config: RequestConfig::default(),
        })
        .expect("Fable should be accepted by the Anthropic harness");

    assert_eq!(claude.provider, ProviderId::anthropic());
    assert_eq!(claude.request_config.model.as_deref(), Some("fable"));
}

#[test]
fn request_settings_override_agent_config_settings() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        codex: CodexSettings {
            executable: ExecutableState::Configured(executable()),
            ..Default::default()
        },
        search_path: Some(OsString::new()),
        ..HarnessFactoryConfig::default()
    });

    let codex = factory
        .create(HarnessRuntimeOptions {
            agent_config: AgentConfig::new()
                .with_provider(ProviderId::openai())
                .with_model("gpt-5.5")
                .with_speed_tier(vertebrae_core::SpeedTier::Default)
                .with_personality("friendly")
                .with_verbosity(vertebrae_core::OutputVerbosity::Low),
            request_config: RequestConfig {
                speed_tier: Some(vertebrae_core::session::SpeedTier::Fast),
                personality: Some("pragmatic".into()),
                verbosity: Some(vertebrae_core::session::OutputVerbosity::High),
                ..Default::default()
            },
        })
        .expect("Codex runtime should be selected");

    assert_eq!(
        codex.request_config.speed_tier,
        Some(vertebrae_core::session::SpeedTier::Fast)
    );
    assert_eq!(
        codex.request_config.personality.as_deref(),
        Some("pragmatic")
    );
    assert_eq!(
        codex.request_config.verbosity,
        Some(vertebrae_core::OutputVerbosity::High)
    );
}

#[test]
fn rejects_verbosity_for_claude_before_starting_runtime() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        claude: ClaudeSettings {
            executable: ExecutableState::Configured(executable()),
            ..Default::default()
        },
        search_path: Some(OsString::new()),
        ..HarnessFactoryConfig::default()
    });

    let result = factory.create(HarnessRuntimeOptions {
        agent_config: AgentConfig::new()
            .with_provider(ProviderId::anthropic())
            .with_model("sonnet")
            .with_verbosity(vertebrae_core::OutputVerbosity::Low),
        request_config: RequestConfig::default(),
    });

    assert!(matches!(
        result,
        Err(HarnessError::InvalidRequest(message))
            if message.contains("output verbosity")
    ));
}

#[test]
fn reports_unavailable_provider_from_factory_configuration() {
    let result = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        codex: CodexSettings {
            executable: ExecutableState::Configured(PathBuf::from("/definitely/missing/codex")),
            ..Default::default()
        },
        ..HarnessFactoryConfig::default()
    })
    .create(HarnessRuntimeOptions {
        agent_config: AgentConfig::new().with_provider(ProviderId::openai()),
        request_config: RequestConfig::default(),
    });

    assert!(matches!(result, Err(HarnessError::Unavailable(_))));
}

#[test]
fn cached_provider_resolution_does_not_reprobe_executable_path() {
    let result = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        claude: ClaudeSettings {
            executable: ExecutableState::Resolved(PathBuf::from("/definitely/missing/claude")),
            ..Default::default()
        },
        ..HarnessFactoryConfig::default()
    })
    .create(HarnessRuntimeOptions {
        agent_config: AgentConfig::new()
            .with_provider(ProviderId::anthropic())
            .with_model("sonnet"),
        request_config: RequestConfig::default(),
    });

    assert!(
        result.is_ok(),
        "cached construction must not re-probe the path"
    );
}

#[test]
fn selects_typesafe_with_server_configuration_and_default_model() {
    let config = HarnessFactoryConfig {
        typesafe: TypeSafeSettings {
            credential: Some("typesafe-secret".into()).into(),
            base_url: Some("https://typesafe.example.test".into()),
            ..Default::default()
        },
        ..HarnessFactoryConfig::default()
    };
    let debug = format!("{config:?}");
    assert!(!debug.contains("typesafe-secret"));
    assert!(debug.contains("<redacted>"));

    let instance = HarnessRuntimeFactory::new(config).create(HarnessRuntimeOptions {
        agent_config: AgentConfig::new().with_provider(ProviderId::typesafe()),
        request_config: RequestConfig::default(),
    });
    let instance = instance.expect("TypeSafe runtime should be selected");
    assert_eq!(instance.provider, ProviderId::typesafe());
    assert_eq!(
        instance.request_config.model.as_deref(),
        Some(vertebrae_core::DEFAULT_TYPESAFE_MODEL)
    );
}

#[test]
fn typesafe_base_url_override_takes_precedence_over_configured_full_url() {
    let config = HarnessFactoryConfig {
        typesafe: TypeSafeSettings {
            credential: Some("typesafe-secret".into()).into(),
            base_url: Some("https://typesafe.example.test".into()),
            url: Some("not a valid URL".into()),
        },
        ..HarnessFactoryConfig::default()
    };

    let instance = HarnessRuntimeFactory::new(config).create(HarnessRuntimeOptions {
        agent_config: AgentConfig::new().with_provider(ProviderId::typesafe()),
        request_config: RequestConfig::default(),
    });

    assert!(
        instance.is_ok(),
        "the legacy base URL override should be used instead of the configured full URL"
    );
}

#[test]
fn environment_overrides_secure_provider_reference_and_broken_reference_fails_closed() {
    let id = ProviderId::new("secure-provider").unwrap();
    let mut profile = custom_profile(StepHarness::Codex, &["model"]);
    profile.api_key_secret = Some("invalid-reference".into());
    profile.api_key = Some("legacy-key".into());
    profile.api_key_env = Some(" CUSTOM_SECURE_KEY ".into());
    let resolved = ResolvedProvider::Custom {
        id,
        profile: Box::new(profile.clone()),
    };
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        environment: BTreeMap::from([("CUSTOM_SECURE_KEY".into(), "environment-key".into())]),
        ..Default::default()
    });
    assert_eq!(
        factory
            .custom_provider_api_key(&resolved.id(), &profile)
            .unwrap()
            .as_deref(),
        Some("environment-key")
    );
    profile.api_key_env = None;
    let error = factory
        .custom_provider_api_key(&resolved.id(), &profile)
        .unwrap_err()
        .to_string();
    assert!(error.contains("credential reference"));
    assert!(!error.contains("legacy-key"));
}

#[test]
fn typesafe_environment_overrides_secure_reference_without_opening_the_store() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        typesafe: TypeSafeSettings {
            credential: CredentialSource::Secret("invalid-reference".into()),
            ..Default::default()
        },
        environment: BTreeMap::from([("TYPESAFE_API_KEY".into(), "environment-key".into())]),
        ..Default::default()
    });
    let resolved = ResolvedProvider::Builtin(BuiltinProvider::Typesafe);
    assert!(
        factory
            .build_typesafe(&resolved, &RequestConfig::default())
            .is_ok()
    );
}

#[test]
fn missing_typesafe_api_key_does_not_make_the_provider_unavailable() {
    let result =
        HarnessRuntimeFactory::new(HarnessFactoryConfig::default()).create(HarnessRuntimeOptions {
            agent_config: AgentConfig::new().with_provider(ProviderId::typesafe()),
            request_config: RequestConfig::default(),
        });

    assert!(result.is_ok());
}

#[test]
fn rejects_typesafe_agent_and_request_options_before_runtime_creation() {
    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig {
        typesafe: TypeSafeSettings {
            credential: Some("typesafe-secret".into()).into(),
            ..Default::default()
        },
        ..HarnessFactoryConfig::default()
    });

    let result = factory.create(HarnessRuntimeOptions {
        agent_config: AgentConfig::new()
            .with_provider(ProviderId::typesafe())
            .with_tools(vec!["Bash".into()]),
        request_config: RequestConfig::default(),
    });
    assert!(matches!(
        result,
        Err(HarnessError::InvalidRequest(message)) if message.contains("AgentConfig.tools")
    ));

    let result = factory.create(HarnessRuntimeOptions {
        agent_config: AgentConfig::new().with_provider(ProviderId::typesafe()),
        request_config: RequestConfig {
            environment: BTreeMap::from([(String::from("SECRET"), String::from("value"))]),
            ..RequestConfig::default()
        },
    });
    assert!(matches!(
        result,
        Err(HarnessError::Unsupported(message)) if message.contains("RequestConfig.environment")
    ));

    let result = factory.create(HarnessRuntimeOptions {
        agent_config: AgentConfig::new().with_provider(ProviderId::typesafe()),
        request_config: RequestConfig {
            model: Some("gpt-5.5".into()),
            ..RequestConfig::default()
        },
    });
    assert!(matches!(
        result,
        Err(HarnessError::InvalidRequest(message)) if message.contains("gpt-5.5")
    ));
}
