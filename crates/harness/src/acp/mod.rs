//! ACP v1 interactive sessions and one-shot runs over newline-delimited JSON-RPC.
mod config;
mod negotiation;
mod protocol;
mod session;
mod structured_output;
mod updates;

use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::timeout;
use vertebrae_core::session::{
    ControlSink, EventSink, HarnessCapabilities, HarnessError, HarnessEventPayloadV1,
    HarnessRuntime, RequestConfig, RunHandle, RunRequest, SessionHandle, StartSessionRequest,
    TurnSettings,
};

pub use config::{Discovery, SessionConfig};
pub use structured_output::{run_stdio_bridge, run_stdio_bridge_if_requested};

/// A text message recovered from an adapter's session history.
#[derive(Debug, PartialEq, Eq)]
pub struct HistoryMessage {
    pub user: bool,
    pub text: String,
}
use crate::Login;
use negotiation::{AgentCapabilities, Attach};
use protocol::{Process, is_signed_out, operation};
use structured_output::{OutputSchema, OutputTool};

type HistoryObserver<'a> = dyn FnMut(&Value) -> Result<(), HarnessError> + Send + 'a;

struct AgentSession {
    id: String,
    config: SessionConfig,
    capabilities: AgentCapabilities,
    initial_events: Vec<HarnessEventPayloadV1>,
    output: Option<OutputTool>,
}

struct Launch {
    runtime: AcpRuntime,
    directory: Option<PathBuf>,
    settings: TurnSettings,
    instructions: Option<String>,
    output: Option<OutputSchema>,
}

#[derive(Default)]
struct Opening<'a, 'h> {
    directory: Option<PathBuf>,
    attach: Attach<'a>,
    history: Option<&'a mut HistoryObserver<'h>>,
    cancel: Option<&'a mut tokio::sync::watch::Receiver<bool>>,
    output: Option<OutputTool>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AcpRuntime {
    executable: PathBuf,
    args: Vec<String>,
    environment: BTreeMap<String, String>,
}

impl AcpRuntime {
    pub fn new(
        executable: PathBuf,
        args: Vec<String>,
        environment: BTreeMap<String, String>,
    ) -> Self {
        Self {
            executable,
            args,
            environment,
        }
    }

    fn launch(&self, mut config: RequestConfig) -> Result<Launch, HarnessError> {
        let mut environment = std::mem::take(&mut config.environment);
        environment.extend(self.environment.clone());

        let launch = Launch {
            runtime: Self {
                environment,
                ..self.clone()
            },
            directory: config.working_directory.take(),
            settings: TurnSettings {
                model: config.model.take(),
                reasoning_effort: config.reasoning_effort.take(),
                speed_tier: config.speed_tier.take(),
                ..Default::default()
            },
            instructions: config
                .developer_instructions
                .take()
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty()),
            output: config
                .output_schema
                .take()
                .map(OutputSchema::compile)
                .transpose()?,
        };

        if config != RequestConfig::default() {
            return Err(HarnessError::Unsupported(
                "ACP does not support read-only mode, personality, or verbosity".into(),
            ));
        }
        Ok(launch)
    }

    /// Probe a throwaway session for connection settings and model-dependent choices.
    pub async fn discover(&self) -> Result<Discovery, HarnessError> {
        let (_directory, mut process, session) = self.open_throwaway().await?;
        let AgentSession {
            id,
            config,
            capabilities,
            ..
        } = session;
        let mut current = config.clone();
        let mut model_options = Vec::new();
        let _ = timeout(Duration::from_secs(10), async {
            for (index, choice) in config.choices("model").enumerate() {
                if current
                    .set(
                        &mut process,
                        index as u64 + 3,
                        &id,
                        ("model", &choice.value),
                    )
                    .await
                    .is_ok()
                {
                    model_options.push((choice.value.clone(), current.clone()));
                }
            }
            if let Some(initial) = config.current("model") {
                let _ = current
                    .set(
                        &mut process,
                        config.choices("model").count() as u64 + 3,
                        &id,
                        ("model", initial),
                    )
                    .await;
            }
        })
        .await;
        process.reap().await;
        Ok(Discovery {
            config,
            model_options,
            supports_steering: capabilities.steering,
            supports_resume: capabilities.restores(),
        })
    }

    /// Agents only tell whether they are signed in by opening a session or
    /// refusing to.
    pub(crate) async fn check_login(&self) -> Login {
        match self.open_throwaway().await {
            Ok((_directory, mut process, _)) => {
                process.reap().await;
                Login::SignedIn
            }
            Err(error) if is_signed_out(&error) => Login::SignedOut,
            Err(_) => Login::Unknown,
        }
    }

    /// A session without a prompt, in a directory that lasts as long as its guard.
    async fn open_throwaway(&self) -> Result<(TempDir, Process, AgentSession), HarnessError> {
        let directory = tokio::task::spawn_blocking(tempfile::tempdir)
            .await
            .map_err(|_| operation("Could not prepare an ACP discovery workspace"))?
            .map_err(|error| {
                operation(format!(
                    "Could not create an ACP discovery workspace: {error}"
                ))
            })?;

        let (process, session) = self
            .open(Opening {
                directory: Some(directory.path().into()),
                ..Default::default()
            })
            .await?;
        Ok((directory, process, session))
    }

    /// Recover text for a previously cataloged chat that has no local transcript.
    pub async fn load_history(
        &self,
        directory: Option<PathBuf>,
        id: &str,
    ) -> Result<Vec<HistoryMessage>, HarnessError> {
        let mut messages: Vec<HistoryMessage> = Vec::new();
        let mut previous_id = None;
        let mut size = 0;
        let mut can_append = false;
        let mut record = |message: &Value| {
            let params = &message["params"];
            if message["method"] != "session/update" || params["sessionId"] != id {
                return Ok(());
            }
            let update = &params["update"];
            let user = match update["sessionUpdate"].as_str() {
                Some("user_message_chunk") => true,
                Some("agent_message_chunk") => false,
                Some("tool_call" | "tool_call_update") => {
                    can_append = false;
                    return Ok(());
                }
                _ => return Ok(()),
            };
            if update["content"]["type"] != "text" {
                return Ok(());
            }
            let Some(text) = update["content"]["text"].as_str() else {
                return Ok(());
            };
            size += text.len();
            if size > 16 * 1024 * 1024 || messages.len() >= 10_000 {
                return Err(operation("ACP history exceeds the replay limit"));
            }
            let message_id = update["messageId"].as_str();
            if let Some(previous) = messages.last_mut()
                && previous.user == user
                && previous_id.as_deref() == message_id
                && (can_append || message_id.is_some())
            {
                previous.text.push_str(text);
            } else {
                messages.push(HistoryMessage {
                    user,
                    text: text.to_owned(),
                });
            }
            previous_id = message_id.map(str::to_owned);
            can_append = true;
            Ok(())
        };
        let (mut process, _) = self
            .open(Opening {
                directory,
                attach: Attach::Resume(id),
                history: Some(&mut record),
                ..Default::default()
            })
            .await?;
        process.reap().await;
        updates::strip_instruction_frames(&mut messages);
        Ok(messages)
    }

    async fn open(
        &self,
        opening: Opening<'_, '_>,
    ) -> Result<(Process, AgentSession), HarnessError> {
        let Opening {
            directory,
            attach,
            history,
            cancel,
            output,
        } = opening;

        let cwd = tokio::task::spawn_blocking(move || {
            directory
                .map_or_else(std::env::current_dir, Ok)
                .and_then(std::fs::canonicalize)
        })
        .await
        .map_err(|_| operation("Could not resolve ACP working directory"))?
        .map_err(|error| {
            HarnessError::InvalidRequest(format!("Invalid ACP working directory: {error}"))
        })?;
        let mut process =
            Process::spawn(&self.executable, &self.args, &self.environment, &cwd).await?;
        let initialize = timeout(
            Duration::from_secs(30),
            initialize_session(&mut process, &cwd, attach, history, output.as_ref()),
        );
        let result = tokio::select! {
            biased;
            _ = async {
                match cancel {
                    Some(cancel) => session::wait_for_signal(cancel).await,
                    None => std::future::pending().await,
                }
            } => Err(operation("ACP agent startup interrupted")),
            result = initialize => result.unwrap_or_else(|_| Err(operation("ACP agent startup timed out"))),
        };
        match result {
            Ok(session) => Ok((process, AgentSession { output, ..session })),
            Err(error) => {
                process.reap().await;
                Err(error)
            }
        }
    }
}

async fn initialize_session(
    process: &mut Process,
    cwd: &std::path::Path,
    attach: Attach<'_>,
    mut history: Option<&mut HistoryObserver<'_>>,
    output: Option<&OutputTool>,
) -> Result<AgentSession, HarnessError> {
    let initialized = process
        .request(
            1,
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {"name":"vertebrae", "title":"Vertebrae", "version":env!("CARGO_PKG_VERSION")}
            }),
        )
        .await?;
    if initialized["protocolVersion"] != 1 {
        return Err(HarnessError::Unsupported(
            "ACP agent did not negotiate protocol version 1".into(),
        ));
    }

    let capabilities = AgentCapabilities::negotiate(&initialized);
    let method = attach.method(capabilities, history.is_some())?;
    let mcp_servers: Vec<Value> = output
        .map(|tool| tool.mcp_server(capabilities.mcp_http))
        .transpose()?
        .into_iter()
        .collect();
    let params = match attach.source() {
        Some(id) => json!({"cwd":cwd, "sessionId":id, "mcpServers":mcp_servers}),
        None => json!({"cwd":cwd, "mcpServers":mcp_servers}),
    };

    let mut initial_usage = None;
    let mut titles = BTreeMap::new();
    let session = process
        .request_observing(2, method, params, |message| {
            if let Some(record) = &mut history {
                record(message)?;
            }
            observe_initial_update(message, attach, &mut initial_usage, &mut titles);
            Ok(())
        })
        .await?;

    let id = attach.session_id(&session)?;
    let mut config = SessionConfig::default();
    config.replace(&session);
    let initial_usage = initial_usage
        .filter(|(session_id, _)| session_id == &id)
        .map(|(_, usage)| usage);
    let title = updates::session_title(&session).or_else(|| titles.remove(&id));
    Ok(AgentSession {
        id,
        config,
        capabilities,
        initial_events: initial_usage.into_iter().chain(title).collect(),
        output: None,
    })
}

fn observe_initial_update(
    message: &Value,
    attach: Attach<'_>,
    initial_usage: &mut Option<(String, HarnessEventPayloadV1)>,
    titles: &mut BTreeMap<String, HarnessEventPayloadV1>,
) {
    let params = &message["params"];
    if message["method"] == "session/update"
        && let Some(session_id) = params["sessionId"].as_str()
        && attach.reports(session_id)
        && let Some(event) = updates::session_snapshot(&params["update"])
    {
        if matches!(event, HarnessEventPayloadV1::Usage(_)) {
            *initial_usage = Some((session_id.to_owned(), event));
        } else {
            titles.insert(session_id.to_owned(), event);
        }
    }
}

#[async_trait]
impl HarnessRuntime for AcpRuntime {
    async fn capabilities(&self) -> Result<HarnessCapabilities, HarnessError> {
        Ok(HarnessCapabilities {
            provider: "acp".into(),
            available: true,
            unavailable_reason: None,
            persistent_sessions: true,
            one_shot_runs: true,
            structured_inference: false,
            session_resumption: false,
            default_model: None,
            models: Vec::new(),
            default_permission_mode: None,
            permission_modes: Vec::new(),
            approval_categories: Default::default(),
            questions: Default::default(),
        })
    }

    async fn start_session(
        &self,
        request: StartSessionRequest,
        events: Arc<dyn EventSink>,
        controls: Arc<dyn ControlSink>,
    ) -> Result<Arc<dyn SessionHandle>, HarnessError> {
        let StartSessionRequest {
            session_id,
            stream_id,
            mode,
            config,
        } = request;
        let Launch {
            runtime,
            directory,
            settings,
            instructions,
            output,
        } = self.launch(config)?;
        let output = match output {
            Some(schema) => Some(OutputTool::bind(schema).await?),
            None => None,
        };

        let (process, session) = runtime
            .open(Opening {
                directory,
                attach: Attach::from(&mode),
                output,
                ..Default::default()
            })
            .await?;
        session::start(session::StartSession {
            process,
            session_id,
            stream_id,
            initial_instructions: instructions,
            settings: &settings,
            session,
            events,
            controls,
        })
        .await
    }

    async fn run_once(
        &self,
        request: RunRequest,
        events: Arc<dyn EventSink>,
        controls: Arc<dyn ControlSink>,
    ) -> Result<Arc<dyn RunHandle>, HarnessError> {
        session::run_once(self, request, events, controls)
    }
}

#[cfg(test)]
mod properties;
