use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, watch};
use vertebrae_harness_core::{
    ControlSink, DiagnosticEvent, EventCorrelation, EventSequencer, EventSink, HarnessError,
    HarnessEventDraftV1, HarnessEventPayloadV1, ProviderResumeId, ProviderThreadRef,
    SequencedEventSink, SessionCloseStatus, SessionId, SessionMode, SessionStarted, SpeedTier,
    StreamId, ThreadDeclared, ThreadId, ThreadKind, UpdateSemantics,
};

use super::connection::{CodexConnection, is_draining, is_missing_thread};
use super::session::{SessionState, TurnOverrides};
use super::subscription::OwnedThreads;
use super::trace::trace;
use crate::{
    CodexAppServerEndpoint, CodexProviderConfig,
    launcher::{CodexAppServerLauncher, ManagedCodexAppServerLauncher},
    optional_string, required_string,
};

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(crate) async fn setup_session(
    config: Arc<CodexProviderConfig>,
    stream_id: StreamId,
    request_config: vertebrae_harness_core::RequestConfig,
    mode: SessionMode,
    event_sink: Arc<dyn EventSink>,
    control_sink: Arc<dyn ControlSink>,
) -> Result<Arc<SessionState>, HarnessError> {
    config.validate_request(&request_config)?;
    let default_output_schema = request_config.output_schema.clone();
    // `thread/start` carries the effort for a new thread; a resumed or
    // forked thread gets it with each `turn/start` instead.
    let reasoning_effort = mode
        .source_id()
        .and(request_config.reasoning_effort.clone());
    let mut thread_params = thread_params(&config, &request_config);
    let (method, params) = match &mode {
        SessionMode::New => {
            let mut params = thread_params.clone();
            params["serviceName"] = json!("vertebrae");
            ("thread/start", params)
        }
        SessionMode::Resume(resume) => (
            "thread/resume",
            resume_params(&thread_params, resume.as_str()),
        ),
        SessionMode::Fork(source) => ("thread/fork", fork_params(&thread_params, source.as_str())),
    };
    let owned_threads = Arc::new(OwnedThreads::default());
    let (connection, response, skill_root_warnings) = attach(
        &config,
        &control_sink,
        &owned_threads,
        Some((method, &params)),
    )
    .await
    .map_err(|error| match mode.source_id() {
        Some(source) if is_missing_thread(&error) => HarnessError::SessionNotFound(format!(
            "Codex thread {source} cannot be resumed from this CODEX_HOME: {error}"
        )),
        _ => error,
    })?;
    let sink = Arc::new(SequencedEventSink::new(
        Arc::new(EventSequencer::default()),
        event_sink,
    ));
    let thread = match required_string(
        response.get("thread").unwrap_or(&response),
        &["/id", "/thread/id"],
        "thread id",
    ) {
        Ok(thread) => thread,
        Err(error) => {
            connection.close().await;
            return Err(HarnessError::Operation(error));
        }
    };
    owned_threads.insert(thread.clone());
    trace(
        Some(&thread),
        "connection.attached",
        "internal",
        None,
        "running",
        Some(&format!("method={method}; stream_id={stream_id}")),
        None,
    );
    for warning in skill_root_warnings {
        if let Err(error) = emit_direct(
            &sink,
            stream_id.clone(),
            EventCorrelation::default(),
            HarnessEventPayloadV1::Warning(warning),
        )
        .await
        {
            connection.close().await;
            return Err(error);
        }
    }
    let speed_tier = request_config.speed_tier.or_else(|| {
        crate::speed_tier::service_tier(response.get("serviceTier").and_then(Value::as_str))
    });
    if let Some(tier) = speed_tier {
        add_service_tier(&mut thread_params, Some(tier));
    }
    let model = optional_string(&response, &["/model"])
        .or(request_config.model)
        .unwrap_or_else(|| "Codex default".into());
    let root_session_id = SessionId::new(thread.clone());
    let root_thread_id = ThreadId::new(thread.clone());
    connection.set_root_thread(root_thread_id.clone());
    let provider_ref = ProviderThreadRef::new(thread.clone());
    let (closed, closed_rx) = watch::channel(false);
    let turn_overrides = Mutex::new(TurnOverrides {
        speed_tier,
        model: Some(model.clone()),
        reasoning_effort,
        permission: config.permission.clone(),
    });
    let state = Arc::new(SessionState {
        connection: Mutex::new(connection),
        reconnect_gate: AsyncMutex::new(()),
        control_sink,
        owned_threads,
        resume_params: resume_params(&thread_params, &thread),
        config,
        sink,
        root_stream_id: stream_id.clone(),
        root_session_id: root_session_id.clone(),
        root_thread_id: root_thread_id.clone(),
        default_output_schema,
        turn_overrides,
        root_turn_gate: AsyncMutex::new(()),
        cleanup: AsyncMutex::new(None),
        children: Mutex::new(HashMap::new()),
        declared_threads: Mutex::new([thread.clone()].into_iter().collect()),
        closed,
        closed_rx,
        background_commands: Mutex::default(),
        foreground_claims: watch::channel(0).0,
        connection_generation: watch::channel(0).0,
    });
    if let Err(error) = emit_direct(
        &state.sink,
        stream_id.clone(),
        state.root_correlation(None, None),
        HarnessEventPayloadV1::SessionStarted(SessionStarted {
            provider: "openai".into(),
            model: Some(model),
            provider_resume_id: Some(ProviderResumeId::new(thread.clone())),
            speed_tier_status: crate::speed_tier::requested_status(speed_tier),
            tools: Vec::new(),
        }),
    )
    .await
    {
        let _ = state
            .close(SessionCloseStatus::Failed, Some(error.to_string()))
            .await;
        return Err(error);
    }
    if let Err(error) = emit_direct(
        &state.sink,
        stream_id.clone(),
        state.root_correlation(None, None),
        HarnessEventPayloadV1::ThreadDeclared(ThreadDeclared {
            thread_id: root_thread_id,
            parent_thread_id: None,
            kind: ThreadKind::Root,
            caused_by_tool_call_id: None,
            provider_thread_ref: Some(provider_ref),
            agent_metadata: None,
        }),
    )
    .await
    {
        let _ = state
            .close(SessionCloseStatus::Failed, Some(error.to_string()))
            .await;
        return Err(error);
    }
    Ok(state)
}

fn add_developer_instructions(
    params: &mut Value,
    request_config: &vertebrae_harness_core::RequestConfig,
) {
    if let Some(instructions) = request_config
        .developer_instructions
        .as_deref()
        .map(str::trim)
        .filter(|instructions| !instructions.is_empty())
    {
        params["developerInstructions"] = json!(instructions);
    }
}

fn add_service_tier(params: &mut Value, speed_tier: Option<SpeedTier>) {
    let Some(speed_tier) = speed_tier else {
        return;
    };
    params["serviceTier"] = json!(match speed_tier {
        SpeedTier::Default => "default",
        SpeedTier::Fast => "priority",
    });
}

/// Thread parameters shared by `thread/start` and `thread/resume`. Send known
/// settings explicitly, including for older Codex versions without persisted
/// per-thread configuration.
fn thread_params(
    config: &CodexProviderConfig,
    request_config: &vertebrae_harness_core::RequestConfig,
) -> Value {
    let mut params = json!({});
    if let Some(cwd) = &request_config.working_directory {
        params["cwd"] = json!(cwd);
    }
    if let Some(model) = &request_config.model {
        params["model"] = json!(model);
    }
    if let Some(effort) = &request_config.reasoning_effort {
        params["effort"] = json!(effort);
    }
    add_service_tier(&mut params, request_config.speed_tier);
    if let Some(personality) = &request_config.personality {
        params["personality"] = json!(personality);
    }
    if let Some(provider) = config.effective_model_provider() {
        params["modelProvider"] = json!(provider);
    }
    add_developer_instructions(&mut params, request_config);
    config.permission.apply_to_params(&mut params);
    if request_config.read_only {
        // thread/start/resume use `sandbox`; turn/start uses sandboxPolicy.
        // The thread is persisted so a discussion can resume it after the
        // App Server process ends.
        params["sandbox"] = json!("read-only");
    }

    if let Some(thread_config) = thread_config(config, request_config) {
        params["config"] = thread_config;
    }
    params
}

/// `thread/resume` params. Codex pins developer instructions when a thread
/// is created and has no resume `effort` field; the effort is sent with each
/// `turn/start` instead.
fn resume_params(thread_params: &Value, thread_id: &str) -> Value {
    let mut params = thread_params.clone();
    if let Some(params) = params.as_object_mut() {
        params.remove("effort");
        params.remove("developerInstructions");
    }
    params["threadId"] = json!(thread_id);
    params["excludeTurns"] = json!(true);
    params
}

/// `thread/fork` params: the `thread/resume` params for the source thread,
/// which `thread/fork` copies into a new thread. Fork has no personality;
/// it stays pinned from the source thread.
fn fork_params(thread_params: &Value, source_id: &str) -> Value {
    let mut params = resume_params(thread_params, source_id);
    if let Some(params) = params.as_object_mut() {
        params.remove("personality");
    }
    params
}

/// Per-thread config overrides for the shared App Server daemon: the custom
/// model provider, output verbosity, and the tool-execution environment.
/// None of these may be applied to the daemon process itself.
fn thread_config(
    config: &CodexProviderConfig,
    request_config: &vertebrae_harness_core::RequestConfig,
) -> Option<Value> {
    let mut table = serde_json::Map::new();
    if request_config.read_only {
        table.insert("mcp_servers".into(), json!({}));
        // The shell tool is how Codex reads files. The native read-only
        // sandbox, with approvals disabled, rejects every write or network
        // access it attempts; other tool families stay off.
        let features = json!({
            "shell_tool": true,
            "unified_exec": false,
            "apps": false,
            "enable_mcp_apps": false,
            "codex_apps_mcp_2026_07_28": false,
            "multi_agent": false,
            "multi_agent_v2": false,
            "computer_use": false,
            "browser_use": false,
            "browser_use_external": false,
            "browser_use_full_cdp_access": false,
            "browser_annotation_api": false,
            "in_app_browser": false,
            "code_mode": false,
            "code_mode_host": false,
            "code_mode_host_grpc": false,
            "code_mode_tool_search": false,
            "code_mode_only": false,
            "code_mode_only_strict_3p_tools": false,
            "code_mode_prewarm": false,
            "deferred_executor": false,
        });

        table.insert("features".into(), features);
    }

    if let Some(provider) = &config.custom_model_provider {
        table.insert(
            "model_providers".into(),
            json!({ provider.id.clone(): provider.thread_provider_table() }),
        );
    }
    if let Some(verbosity) = request_config.verbosity {
        table.insert("model_verbosity".into(), json!(verbosity.as_str()));
    }
    let environment = tool_environment(config, request_config);
    if !environment.is_empty() {
        // `inherit = "all"` keeps Codex's default policy for the daemon's own
        // environment; `set` layers the surface and request environment on
        // top. Codex still prepends its own entries (for example
        // `~/.cargo/bin` and its codex-path directory) to PATH.
        table.insert(
            "shell_environment_policy".into(),
            json!({"inherit": "all", "set": environment}),
        );
    }
    (!table.is_empty()).then_some(Value::Object(table))
}

/// Environment for tool execution in Codex turns: surface, custom-provider,
/// and request variables plus the request PATH. Codex's default policy
/// excludes inherited variables whose names contain KEY, SECRET, or TOKEN;
/// the same names are withheld from the explicit set.
fn tool_environment(
    config: &CodexProviderConfig,
    request_config: &vertebrae_harness_core::RequestConfig,
) -> BTreeMap<String, String> {
    let mut environment = config.environment.clone();
    if let Some(provider) = &config.custom_model_provider {
        environment.extend(provider.environment.clone());
    }
    environment.extend(request_config.environment.clone());
    environment.retain(|name, _| {
        let name = name.to_ascii_uppercase();
        !["KEY", "SECRET", "TOKEN"]
            .iter()
            .any(|pattern| name.contains(pattern))
    });
    if let Some(path) = request_config.environment.get("PATH").cloned().or_else(|| {
        config
            .search_path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
    }) {
        environment.insert("PATH".into(), path);
    }
    environment
}

/// Attach to the App Server (starting the managed daemon when absent) and
/// optionally send one thread request. Connection, initialization, and
/// draining failures retry with backoff; launcher failures are final.
pub(crate) async fn attach(
    config: &CodexProviderConfig,
    control_sink: &Arc<dyn ControlSink>,
    owned_threads: &Arc<OwnedThreads>,
    request: Option<(&str, &Value)>,
) -> Result<(Arc<CodexConnection>, Value, Vec<DiagnosticEvent>), HarnessError> {
    let launcher: Arc<dyn CodexAppServerLauncher> = config
        .launcher
        .clone()
        .unwrap_or_else(|| Arc::new(ManagedCodexAppServerLauncher::new(Arc::new(config.clone()))));
    let attempts = config.launch_attempts.max(1);
    let mut attempt = 0;
    loop {
        attempt += 1;
        let launched = launcher.launch().await?;
        let error =
            match connect_and_initialize(config, &launched.endpoint, control_sink, owned_threads)
                .await
            {
                Err(error) => error,
                Ok(connection) => {
                    let warnings = register_skill_roots(config, &connection).await;
                    let Some((method, params)) = request else {
                        return Ok((connection, Value::Null, warnings));
                    };
                    match connection
                        .request_with_timeout(method, params.clone(), config.request_timeout, None)
                        .await
                    {
                        Ok(response) => return Ok((connection, response, warnings)),
                        Err(error) => {
                            connection.close().await;
                            // A draining rejection is the only request failure
                            // known not to have started work (`thread/start` is
                            // not idempotent).
                            if !is_draining(&error) {
                                return Err(error);
                            }
                            error
                        }
                    }
                }
            };
        // Whatever the launcher remembered about this endpoint is now suspect.
        launcher.endpoint_failed(&launched.endpoint).await;
        if attempt >= attempts {
            return Err(error);
        }
        log::info!("[Codex] App Server attach attempt {attempt} failed; retrying: {error}");
        tokio::time::sleep(Duration::from_millis(250 * attempt as u64)).await;
    }
}

async fn connect_and_initialize(
    config: &CodexProviderConfig,
    endpoint: &CodexAppServerEndpoint,
    control_sink: &Arc<dyn ControlSink>,
    owned_threads: &Arc<OwnedThreads>,
) -> Result<Arc<CodexConnection>, HarnessError> {
    let connection = CodexConnection::connect(
        endpoint,
        Arc::clone(control_sink),
        Arc::clone(owned_threads),
    )
    .await?;
    let initialized = async {
        connection
            .request_with_timeout(
                "initialize",
                json!({"clientInfo":{"name":config.client_name,"title":config.client_title,"version":config.client_version},"capabilities":{"experimentalApi":true}}),
                config.request_timeout,
                None,
            )
            .await?;
        connection.notify("initialized", json!({})).await
    }
    .await;
    match initialized {
        Ok(()) => Ok(connection),
        Err(error) => {
            connection.close().await;
            Err(error)
        }
    }
}

/// Registers every usable installed skill root in one request.
async fn register_skill_roots(
    config: &CodexProviderConfig,
    connection: &CodexConnection,
) -> Vec<DiagnosticEvent> {
    let (roots, invalid): (Vec<_>, Vec<_>) = config
        .installed_skills_roots
        .iter()
        .partition(|root| root.is_absolute() && root.is_dir());
    let mut warnings: Vec<DiagnosticEvent> = invalid
        .into_iter()
        .map(|root| DiagnosticEvent {
            message: format!(
                "Codex installed skill root was not registered: {}",
                root.display()
            ),
            code: Some("codex_invalid_skill_root".into()),
        })
        .collect();
    if !roots.is_empty()
        && let Err(error) = connection
            .request("skills/extraRoots/set", json!({"extraRoots": roots}))
            .await
    {
        let roots: Vec<String> = roots
            .iter()
            .map(|root| root.display().to_string())
            .collect();
        warnings.push(DiagnosticEvent {
            message: format!(
                "Codex installed skill root registration failed for {}: {error}",
                roots.join(", ")
            ),
            code: Some("codex_skill_root_registration".into()),
        });
    }
    warnings
}

async fn emit_direct(
    sink: &Arc<SequencedEventSink>,
    stream: StreamId,
    correlation: EventCorrelation,
    payload: HarnessEventPayloadV1,
) -> Result<(), HarnessError> {
    sink.emit(HarnessEventDraftV1 {
        stream_id: stream,
        correlation,
        timestamp: Utc::now(),
        semantics: UpdateSemantics::Snapshot,
        provider_sequence: None,
        payload,
    })
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        add_developer_instructions, add_service_tier, resume_params, thread_config, thread_params,
    };
    use crate::{CodexCustomModelProvider, CodexProviderConfig};
    use vertebrae_harness_core::{OutputVerbosity, SpeedTier};

    #[test]
    fn maps_additive_instructions_to_codex_developer_layer() {
        let mut params = json!({"serviceName": "vertebrae"});
        add_developer_instructions(
            &mut params,
            &vertebrae_harness_core::RequestConfig {
                verbosity: None,
                developer_instructions: Some("reference contract".into()),
                ..Default::default()
            },
        );
        assert_eq!(params["developerInstructions"], "reference contract");
    }

    #[test]
    fn discussion_thread_reads_files_only_inside_the_native_read_only_sandbox() {
        let mut config = CodexProviderConfig::default();
        config.permission.restrict_to_read_only();

        let request = vertebrae_harness_core::RequestConfig {
            read_only: true,
            ..Default::default()
        };
        let mut params = thread_params(&config, &request);
        // The inherited tool PATH depends on the host; it is not policy.
        params["config"]
            .as_object_mut()
            .expect("thread config")
            .remove("shell_environment_policy");

        // Launch oracle: literal expected thread/start parameters.
        assert_eq!(
            params,
            json!({
                "approvalPolicy": "never",
                "approvalsReviewer": "user",
                "sandboxPolicy": {"type": "readOnly"},
                "sandbox": "read-only",
                "config": {
                    "mcp_servers": {},
                    "features": {
                        "shell_tool": true,
                        "unified_exec": false,
                        "apps": false,
                        "enable_mcp_apps": false,
                        "codex_apps_mcp_2026_07_28": false,
                        "multi_agent": false,
                        "multi_agent_v2": false,
                        "computer_use": false,
                        "browser_use": false,
                        "browser_use_external": false,
                        "browser_use_full_cdp_access": false,
                        "browser_annotation_api": false,
                        "in_app_browser": false,
                        "code_mode": false,
                        "code_mode_host": false,
                        "code_mode_host_grpc": false,
                        "code_mode_tool_search": false,
                        "code_mode_only": false,
                        "code_mode_only_strict_3p_tools": false,
                        "code_mode_prewarm": false,
                        "deferred_executor": false,
                    },
                },
            })
        );
        // A turn can never escalate the read-only thread.
        let turn = config
            .permission
            .turn_override(&vertebrae_harness_core::PermissionMode::BypassPermissions);
        assert_eq!(turn.sandbox_policy, Some(json!({"type": "readOnly"})));
        assert_eq!(turn.approval_policy.as_deref(), Some("never"));
    }

    #[test]
    fn maps_speed_tiers_to_codex_service_tiers() {
        for (speed_tier, service_tier) in [
            (SpeedTier::Default, "default"),
            (SpeedTier::Fast, "priority"),
        ] {
            let mut params = json!({});
            add_service_tier(&mut params, Some(speed_tier));
            assert_eq!(params["serviceTier"], service_tier);
        }
    }

    #[test]
    fn omits_codex_service_tier_when_unset() {
        let mut params = json!({"serviceName": "vertebrae"});
        add_service_tier(&mut params, None);
        assert_eq!(params, json!({"serviceName": "vertebrae"}));
    }

    #[test]
    fn maps_verbosity_to_a_per_thread_codex_config_override() {
        let config = thread_config(
            &CodexProviderConfig {
                search_path: None,
                ..Default::default()
            },
            &vertebrae_harness_core::RequestConfig {
                verbosity: Some(OutputVerbosity::Medium),
                ..Default::default()
            },
        )
        .expect("thread config");
        assert_eq!(config, json!({"model_verbosity": "medium"}));
    }

    #[test]
    fn custom_model_provider_travels_per_thread_with_a_bearer_token() {
        let config = CodexProviderConfig {
            search_path: None,
            custom_model_provider: Some(CodexCustomModelProvider {
                id: "openrouter".into(),
                base_url: Some("https://openrouter.ai/api/v1".into()),
                api_key: Some("provider-secret".into()),
                wire_api: Some("chat".into()),
                environment: [("OPENROUTER_REFERER".to_string(), "vtb".to_string())].into(),
            }),
            ..Default::default()
        };
        let request = vertebrae_harness_core::RequestConfig {
            environment: [("PATH".to_string(), "/usr/bin:/bin".to_string())].into(),
            ..Default::default()
        };

        let params = thread_params(&config, &request);

        assert_eq!(params["modelProvider"], "openrouter");
        assert_eq!(
            params["config"]["model_providers"]["openrouter"],
            json!({
                "name": "openrouter",
                "base_url": "https://openrouter.ai/api/v1",
                "wire_api": "chat",
                "experimental_bearer_token": "provider-secret",
            })
        );
        assert_eq!(
            params["config"]["shell_environment_policy"],
            json!({
                "inherit": "all",
                "set": {"OPENROUTER_REFERER": "vtb", "PATH": "/usr/bin:/bin"},
            })
        );
        assert!(!format!("{config:?}").contains("provider-secret"));

        let resume = resume_params(&params, "root-thread");
        assert_eq!(resume["threadId"], "root-thread");
        assert_eq!(resume["excludeTurns"], true);
        assert_eq!(resume["config"], params["config"]);
        assert!(resume.get("serviceName").is_none());
    }

    #[test]
    fn tool_environment_withholds_secret_names_and_falls_back_to_the_search_path() {
        let config = CodexProviderConfig {
            search_path: Some("/opt/bin:/usr/bin".into()),
            environment: [
                ("OPENAI_API_KEY".to_string(), "sk".to_string()),
                ("GITHUB_TOKEN".to_string(), "gh".to_string()),
                ("client_secret".to_string(), "s".to_string()),
                ("LANG".to_string(), "C".to_string()),
            ]
            .into(),
            ..Default::default()
        };

        let thread_config =
            thread_config(&config, &vertebrae_harness_core::RequestConfig::default())
                .expect("thread config");

        assert_eq!(
            thread_config["shell_environment_policy"]["set"],
            json!({"LANG": "C", "PATH": "/opt/bin:/usr/bin"})
        );
    }

    #[test]
    fn omits_thread_config_when_nothing_is_overridden() {
        let config = CodexProviderConfig {
            search_path: None,
            ..Default::default()
        };
        assert!(
            thread_config(&config, &vertebrae_harness_core::RequestConfig::default()).is_none()
        );
    }
}
