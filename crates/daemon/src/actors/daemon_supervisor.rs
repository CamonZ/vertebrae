//! DaemonSupervisor - root supervisor actor for the workflow execution daemon.
//!
//! Manages the daemon lifecycle:
//! - Maintains a single Phoenix WebSocket connection to Sacrum
//! - Joins the enrolled `daemon:{id}` channel
//! - Demuxes daemon-channel messages by their payload project ID
//! - Routes messages to the corresponding ProjectSupervisor actor
//! - Uses OneForOne supervision: project failures are isolated
//! - Owns one script-worker capacity shared by every project and step executor

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::future::join_all;
use ractor::{Actor, ActorProcessingErr, ActorRef, SupervisionEvent};
use tokio_tungstenite::tungstenite::Message;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig, SharedBearerToken};

use crate::actors::project_supervisor::{
    ProjectConfig, ProjectMessage, ProjectSupervisor, parse_cancel_step_payload,
    parse_run_step_payload,
};
use crate::capabilities::{DaemonCapabilities, SharedDaemonCapabilities};
use crate::connection::{INITIAL_RECONNECT_DELAY, MAX_RECONNECT_DELAY, next_backoff, reconnect};
use crate::phoenix::{PhoenixMessage, PhoenixSocket, is_terminal_daemon_reason};
use crate::renewal::{
    CredentialRenewer, CredentialStatus, ReenrollmentReason, ReenrollmentSignal, RenewalOutcome,
    RenewalPolicy, SacrumCredentialRenewer, credential_status, renew_with_retry,
};
use crate::telemetry::{DaemonReport, HEARTBEAT_INTERVAL};

/// Result of classifying an incoming channel message.
#[derive(Debug, PartialEq)]
pub enum ChannelAction {
    DaemonJoinConfirmed(String),
    DaemonJoinFailed(String, Option<String>),
    DaemonMessageAcknowledged,
    DaemonChannelInterrupted,
    /// Message is for a topic the daemon does not own (for example `phoenix`) —
    /// skip.
    NonProjectTopic,
    /// A daemon-channel execution command addressed to a configured project.
    RouteDaemonToProject(String),
    /// A daemon-channel execution command could not be safely routed.
    RejectedDaemonMessage(String),
    /// Message is for a project we don't track — skip.
    UnknownProject(String),
}

/// Classify an incoming channel message into an action the supervisor should take.
///
/// This is a pure function so it can be tested without an actor or socket.
/// Accepts any `HashMap<String, V>` so tests can use a lightweight value type.
#[cfg(test)]
fn classify_channel_message<V>(
    msg: &PhoenixMessage,
    known_projects: &HashMap<String, V>,
) -> ChannelAction {
    classify_channel_message_with_join_ref(msg, known_projects, None, None)
}

fn classify_channel_message_with_join_ref<V>(
    msg: &PhoenixMessage,
    known_projects: &HashMap<String, V>,
    daemon_join_message_ref: Option<&str>,
    authenticated_daemon_id: Option<&str>,
) -> ChannelAction {
    if let Some(daemon_id) = msg.daemon_id() {
        let daemon_id = daemon_id.to_string();
        if authenticated_daemon_id.is_some_and(|expected| expected != daemon_id) {
            return ChannelAction::RejectedDaemonMessage(format!(
                "message received for unauthenticated daemon {daemon_id}"
            ));
        }
        return match msg.event.as_str() {
            "phx_reply"
                if daemon_join_message_ref.is_some()
                    && msg.msg_ref.as_deref() != daemon_join_message_ref =>
            {
                ChannelAction::DaemonMessageAcknowledged
            }
            "phx_reply" if msg.payload.get("status").and_then(|v| v.as_str()) == Some("ok") => {
                ChannelAction::DaemonJoinConfirmed(daemon_id)
            }
            "phx_reply" => ChannelAction::DaemonJoinFailed(
                daemon_id,
                msg.payload
                    .get("response")
                    .and_then(|response| response.get("reason"))
                    .and_then(|reason| reason.as_str())
                    .map(str::to_string),
            ),
            "phx_error" | "phx_close" => ChannelAction::DaemonChannelInterrupted,
            "run_step" => match parse_run_step_payload(&msg.payload) {
                Ok(payload) if !payload.project_id.is_empty() => {
                    if known_projects.contains_key(&payload.project_id) {
                        ChannelAction::RouteDaemonToProject(payload.project_id)
                    } else {
                        ChannelAction::UnknownProject(payload.project_id)
                    }
                }
                Ok(_) => ChannelAction::RejectedDaemonMessage(
                    "run_step payload is missing project_id".to_string(),
                ),
                Err(error) => ChannelAction::RejectedDaemonMessage(error),
            },
            "cancel_step" => match parse_cancel_step_payload(&msg.payload) {
                Ok(payload) if !payload.project_id.is_empty() => {
                    if known_projects.contains_key(&payload.project_id) {
                        ChannelAction::RouteDaemonToProject(payload.project_id)
                    } else {
                        ChannelAction::UnknownProject(payload.project_id)
                    }
                }
                Ok(_) => ChannelAction::RejectedDaemonMessage(
                    "cancel_step payload is missing project_id".to_string(),
                ),
                Err(error) => ChannelAction::RejectedDaemonMessage(error),
            },
            _ => ChannelAction::NonProjectTopic,
        };
    }

    ChannelAction::NonProjectTopic
}

#[derive(Debug, PartialEq)]
enum ChannelRecovery {
    Reconnect,
    Stop(String),
    Reenroll(ReenrollmentReason),
}

fn daemon_join_recovery(reason: Option<&str>) -> ChannelRecovery {
    match reason {
        Some(reason) if is_terminal_daemon_reason(reason) => {
            ChannelRecovery::Reenroll(ReenrollmentReason::IdentityRetired)
        }
        Some("invalid_credentials") => {
            ChannelRecovery::Reenroll(ReenrollmentReason::CredentialRejected)
        }
        Some("identity_mismatch" | "invalid_registration" | "unsupported_operation") => {
            ChannelRecovery::Stop(
                "daemon registration configuration is incompatible with the backend".to_string(),
            )
        }
        // Includes already_connected: an old connection can remain registered
        // until the backend notices a network interruption. Rotation cannot fix that.
        _ => ChannelRecovery::Reconnect,
    }
}

/// Configuration needed to start the DaemonSupervisor.
#[derive(Clone)]
pub struct DaemonConfig {
    /// Sacrum base URL (e.g. "http://localhost:4000").
    pub base_url: String,
    /// Enrolled daemon identity used for the Phoenix socket and GraphQL
    /// reporting. Its reconnect credential is redacted by `Debug`.
    pub identity: crate::config::DaemonIdentity,
    /// Immutable provider, path, skill, and Claude compatibility discovery
    /// captured before this actor starts.
    pub capabilities: SharedDaemonCapabilities,
    /// Automatic credential renewal timing. Renewal is always on.
    pub renewal: RenewalPolicy,
    /// Obtains and persists renewed credentials.
    pub renewer: Arc<dyn CredentialRenewer>,
    /// Set when the supervisor stops because re-enrollment is required.
    pub reenrollment: ReenrollmentSignal,
}

impl DaemonConfig {
    /// A configuration with automatic renewal through Sacrum and `daemon.toml`.
    pub fn new(
        base_url: String,
        identity: crate::config::DaemonIdentity,
        capabilities: SharedDaemonCapabilities,
    ) -> Self {
        Self {
            base_url,
            identity,
            capabilities,
            renewal: RenewalPolicy::default(),
            renewer: Arc::new(SacrumCredentialRenewer::default()),
            reenrollment: ReenrollmentSignal::default(),
        }
    }
}

impl std::fmt::Debug for DaemonConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DaemonConfig")
            .field("base_url", &self.base_url)
            .field("identity", &self.identity)
            .field("capabilities", &self.capabilities)
            .field("renewal", &self.renewal)
            .finish_non_exhaustive()
    }
}

const PROJECT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(20);

async fn stop_projects(
    projects: impl IntoIterator<Item = (String, ActorRef<ProjectMessage>)>,
    reason: &str,
) {
    let reason = reason.to_string();
    let results = join_all(projects.into_iter().map(|(project_id, actor_ref)| {
        let reason = reason.clone();
        async move {
            let result = actor_ref
                .stop_and_wait(Some(reason.clone()), Some(PROJECT_SHUTDOWN_TIMEOUT))
                .await;
            (project_id, reason, result)
        }
    }))
    .await;
    for (project_id, reason, result) in results {
        if let Err(error) = result {
            tracing::error!(
                "ProjectSupervisor for {project_id} did not finish {reason}: {error:?}"
            );
        }
    }
}

/// Messages the DaemonSupervisor can receive.
pub enum DaemonMessage {
    /// Register a configured local project mapping.
    AddProject {
        /// The Sacrum project ID (UUID string).
        project_id: String,
        /// The project root directory (for running Claude Code CLI).
        project_root: std::path::PathBuf,
    },
    /// Unregister a project mapping and stop its ProjectSupervisor.
    RemoveProject {
        /// The Sacrum project ID (UUID string).
        project_id: String,
    },
    /// An incoming channel message from the WebSocket reader pump.
    ChannelMessage(PhoenixMessage),
    /// The WebSocket reader pump has exited (connection lost).
    ConnectionLost,
    /// A reconnection attempt succeeded — carries the new socket.
    Reconnected(Box<PhoenixSocket>),
    ReconnectFailed(String),
    /// Wall-clock credential check: renew when the lead window is reached.
    CheckCredential,
    CredentialCheckComplete,
    /// A renewed credential was saved to `daemon.toml`.
    CredentialRenewed(crate::config::DaemonIdentity),
    /// The credential is expired, rejected, or the identity is gone.
    ReenrollmentRequired(ReenrollmentReason),
    /// Publish the application-level liveness heartbeat on a standalone
    /// daemon channel. Phoenix protocol heartbeats are not sufficient for
    /// Sacrum's daemon metrics.
    PublishHeartbeat,
    /// Initiate graceful shutdown: stop children, close the daemon channel, then self.
    Shutdown,
}

impl std::fmt::Debug for DaemonMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AddProject {
                project_id,
                project_root,
            } => f
                .debug_struct("AddProject")
                .field("project_id", project_id)
                .field("project_root", project_root)
                .finish(),
            Self::RemoveProject { project_id } => f
                .debug_struct("RemoveProject")
                .field("project_id", project_id)
                .finish(),
            Self::ChannelMessage(msg) => f.debug_tuple("ChannelMessage").field(msg).finish(),
            Self::ConnectionLost => write!(f, "ConnectionLost"),
            Self::Reconnected(_) => write!(f, "Reconnected(<PhoenixSocket>)"),
            Self::ReconnectFailed(reason) => {
                f.debug_tuple("ReconnectFailed").field(reason).finish()
            }
            Self::CredentialCheckComplete => write!(f, "CredentialCheckComplete"),
            Self::CheckCredential => write!(f, "CheckCredential"),
            Self::CredentialRenewed(identity) => {
                f.debug_tuple("CredentialRenewed").field(identity).finish()
            }
            Self::ReenrollmentRequired(reason) => {
                f.debug_tuple("ReenrollmentRequired").field(reason).finish()
            }
            Self::PublishHeartbeat => write!(f, "PublishHeartbeat"),
            Self::Shutdown => write!(f, "Shutdown"),
        }
    }
}

/// Runtime state held by the DaemonSupervisor actor.
pub struct DaemonState {
    script_worker: Arc<crate::script_worker::ScriptWorker>,
    /// Shared by every project so cold starts are bounded daemon-wide.
    harness_startups: Arc<crate::startup_gate::HarnessStartups>,
    /// The Phoenix WebSocket connection.
    socket: PhoenixSocket,
    /// Saved config (needed for reconnection).
    config: DaemonConfig,
    /// Map from project_id to its ProjectSupervisor actor ref.
    projects: HashMap<String, ActorRef<ProjectMessage>>,
    /// Handle to the WebSocket reader pump task.
    reader_handle: Option<tokio::task::JoinHandle<()>>,
    /// Handle to an in-flight reconnection task, if any.
    reconnect_handle: Option<tokio::task::JoinHandle<()>>,
    /// Reset only after registration is confirmed, not merely after TCP connects.
    reconnect_delay: Duration,
    /// Set to true once shutdown is initiated so we don't attempt reconnection.
    shutting_down: bool,
    daemon_join_message_ref: Option<String>,
    telemetry_handle: Option<tokio::task::JoinHandle<()>>,
    /// Process start time reused in every report, including reconnects.
    started_at: DateTime<Utc>,
    /// Current access token shared by every project GraphQL client.
    credential: SharedBearerToken,
    coordinator: Arc<CredentialCoordinator>,
    /// The single in-flight renewal, if any.
    renewal_handle: Option<tokio::task::JoinHandle<()>>,
    credential_check_handle: Option<tokio::task::JoinHandle<()>>,
    /// Starts the Codex App Server ahead of the first Codex step.
    codex_prewarm_handle: Option<tokio::task::JoinHandle<()>>,
}

/// Serializes all refresh causes. The saved pair is the commit point; no
/// successor is published before that point, including on cancellation.
struct CredentialCoordinator {
    identity: tokio::sync::Mutex<crate::config::DaemonIdentity>,
    token: SharedBearerToken,
    renewer: Arc<dyn CredentialRenewer>,
    policy: RenewalPolicy,
    signal: ReenrollmentSignal,
    actor: ActorRef<DaemonMessage>,
}

impl CredentialCoordinator {
    async fn refresh(
        &self,
        rejected: Option<&str>,
    ) -> Result<crate::config::DaemonIdentity, ReenrollmentReason> {
        let mut current = self.identity.lock().await;
        if let Some(reason) = self.signal.get() {
            return Err(reason);
        }

        let needed = match rejected {
            Some(token) => current.access_token == token,
            None => {
                credential_status(
                    &current.access_token_expires_at,
                    Utc::now(),
                    self.policy.lead,
                ) != CredentialStatus::Valid
            }
        };
        if !needed {
            return Ok(current.clone());
        }

        match renew_with_retry(self.renewer.as_ref(), &current, &self.policy).await {
            RenewalOutcome::Renewed(next) => {
                *current = next.clone();
                self.token.set(next.access_token.clone());

                let _ = self
                    .actor
                    .cast(DaemonMessage::CredentialRenewed(next.clone()));

                Ok(next)
            }
            RenewalOutcome::ReenrollmentRequired(reason) => {
                self.signal.set_with_identity(reason, &current);
                self.token.set("");

                let _ = self.actor.cast(DaemonMessage::ReenrollmentRequired(reason));

                Err(reason)
            }
        }
    }
}

#[async_trait::async_trait]
impl vertebrae_sacrum_client::DaemonCredentialRecovery for CredentialCoordinator {
    async fn recover(
        &self,
        rejected: &str,
    ) -> Result<(), vertebrae_sacrum_client::SacrumClientError> {
        let refreshed = self.refresh(Some(rejected)).await;

        refreshed
            .map(|_| ())
            .map_err(|_| vertebrae_sacrum_client::SacrumClientError::ApiError {
                status: 401,
                message: "daemon re-enrollment required".into(),
            })
    }
}

/// The root supervisor actor.
///
/// Owns the single Phoenix WebSocket connection and manages per-project
/// child actors via OneForOne supervision (project failures are isolated).
pub struct DaemonSupervisor;

impl Actor for DaemonSupervisor {
    type Msg = DaemonMessage;
    type State = DaemonState;
    type Arguments = DaemonConfig;

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn pre_start(
        &self,
        myself: ActorRef<Self::Msg>,
        mut args: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        tracing::info!(
            "DaemonSupervisor starting, connecting to Sacrum at {}",
            args.base_url
        );

        if credential_status(
            &args.identity.access_token_expires_at,
            Utc::now(),
            args.renewal.lead,
        ) == CredentialStatus::Expired
        {
            match renew_with_retry(args.renewer.as_ref(), &args.identity, &args.renewal).await {
                RenewalOutcome::Renewed(identity) => args.identity = identity,
                RenewalOutcome::ReenrollmentRequired(reason) => {
                    args.reenrollment.set_with_identity(reason, &args.identity);
                    return Err("daemon re-enrollment required".into());
                }
            }
        }

        // Startup while Sacrum is unreachable retries like a reconnect rather
        // than exiting into a service-manager restart loop.
        let mut connected = reconnect(
            &args.base_url,
            &args.identity,
            INITIAL_RECONNECT_DELAY,
            MAX_RECONNECT_DELAY,
        )
        .await;
        if matches!(
            connected,
            Err(crate::phoenix::PhoenixError::AuthenticationRejected)
        ) {
            match renew_with_retry(args.renewer.as_ref(), &args.identity, &args.renewal).await {
                RenewalOutcome::Renewed(identity) => args.identity = identity,
                RenewalOutcome::ReenrollmentRequired(reason) => {
                    args.reenrollment.set_with_identity(reason, &args.identity);
                    return Err("daemon re-enrollment required".into());
                }
            }
            connected = reconnect(
                &args.base_url,
                &args.identity,
                INITIAL_RECONNECT_DELAY,
                MAX_RECONNECT_DELAY,
            )
            .await;
        }
        let socket = match connected {
            Ok(socket) => socket,
            Err(error) => {
                if let Some(reason) = reenrollment_reason_for(&error) {
                    if reason == ReenrollmentReason::IdentityRetired {
                        retire_standalone_identity(&args.identity);
                    }
                    args.reenrollment.set_with_identity(reason, &args.identity);
                }
                return Err(format!("Failed to connect to Sacrum WebSocket: {error}").into());
            }
        };

        let daemon_join_message_ref = Some(
            socket
                .join_daemon(&args.identity.daemon_id)
                .await
                .map_err(|e| format!("Failed to register daemon identity: {e}"))?,
        );

        // Take the reader half and spawn a pump task that forwards messages to our actor.
        let reader = socket
            .take_reader()
            .await
            .ok_or("WebSocket reader already taken")?;

        let myself_clone = myself.clone();
        let reader_handle = tokio::spawn(Self::ws_reader_pump(reader, myself_clone));
        let credential_check_handle = Some(spawn_credential_checks(
            myself.clone(),
            args.renewal.check_interval,
        ));
        let credential = SharedBearerToken::new(args.identity.access_token.clone());

        let coordinator = Arc::new(CredentialCoordinator {
            identity: tokio::sync::Mutex::new(args.identity.clone()),
            token: credential.clone(),
            renewer: args.renewer.clone(),
            policy: args.renewal,
            signal: args.reenrollment.clone(),
            actor: myself,
        });
        let harness_startups = Arc::<crate::startup_gate::HarnessStartups>::default();
        let codex_prewarm_handle = prewarm_codex_app_server(&args.capabilities, &harness_startups);
        Ok(DaemonState {
            script_worker: Arc::new(crate::script_worker::ScriptWorker::default()),
            harness_startups,
            socket,
            config: args,
            projects: HashMap::new(),
            reader_handle: Some(reader_handle),
            reconnect_handle: None,
            reconnect_delay: INITIAL_RECONNECT_DELAY,
            shutting_down: false,
            daemon_join_message_ref,
            telemetry_handle: None,
            started_at: Utc::now(),
            credential,
            coordinator,
            renewal_handle: None,
            credential_check_handle,
            codex_prewarm_handle,
        })
    }

    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn handle(
        &self,
        myself: ActorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        match message {
            DaemonMessage::AddProject {
                project_id,
                project_root,
            } => {
                self.handle_add_project(&myself, &project_id, &project_root, state)
                    .await?;
            }
            DaemonMessage::RemoveProject { project_id } => {
                self.handle_remove_project(&project_id, state).await?;
            }
            DaemonMessage::ChannelMessage(msg) => match self
                .handle_channel_message(msg, myself.clone(), state)
                .await
            {
                Some(ChannelRecovery::Stop(reason)) => {
                    tracing::error!(%reason, "Daemon registration rejected");
                    myself.stop(Some(reason));
                }
                Some(ChannelRecovery::Reenroll(ReenrollmentReason::CredentialRejected)) => {
                    if state.renewal_handle.is_none() {
                        let coordinator = state.coordinator.clone();
                        let rejected = state.config.identity.access_token.clone();
                        let actor = myself.clone();
                        state.renewal_handle = Some(tokio::spawn(async move {
                            let _ = coordinator.refresh(Some(&rejected)).await;
                            let _ = actor.cast(DaemonMessage::CredentialCheckComplete);
                        }));
                    }
                }
                Some(ChannelRecovery::Reenroll(reason)) => {
                    self.handle_reenrollment_required(&myself, reason, state);
                }
                Some(ChannelRecovery::Reconnect) => {
                    self.handle_connection_lost(myself, state).await
                }
                None => {}
            },
            DaemonMessage::ConnectionLost => {
                self.handle_connection_lost(myself, state).await;
            }
            DaemonMessage::Reconnected(new_socket) => {
                self.handle_reconnected(*new_socket, myself, state).await?;
            }
            DaemonMessage::ReconnectFailed(reason) => {
                tracing::error!(%reason, "Daemon cannot reconnect");
                myself.stop(Some(reason));
            }
            DaemonMessage::CredentialCheckComplete => {
                state.renewal_handle = None;
            }
            DaemonMessage::CheckCredential => self.check_credential(&myself, state),
            DaemonMessage::CredentialRenewed(identity) => {
                self.handle_credential_renewed(myself, identity, state)
                    .await;
            }
            DaemonMessage::ReenrollmentRequired(reason) => {
                state.renewal_handle = None;
                self.handle_reenrollment_required(&myself, reason, state);
            }
            DaemonMessage::PublishHeartbeat => {
                if state.telemetry_handle.is_some() {
                    let previous = DaemonReport::from_capabilities(
                        &state.config.identity.daemon_id,
                        &state.config.capabilities,
                        state.started_at,
                    );
                    self.refresh_provider_metadata(state).await;
                    let report = DaemonReport::from_capabilities(
                        &state.config.identity.daemon_id,
                        &state.config.capabilities,
                        state.started_at,
                    );
                    if report.capabilities != previous.capabilities {
                        match report.payload() {
                            Ok(payload) => {
                                if let Err(error) = state.socket.send_daemon_report(payload).await {
                                    tracing::warn!(%error, "Provider capability update failed; reconnecting");
                                    self.handle_connection_lost(myself, state).await;
                                    return Ok(());
                                }
                            }
                            Err(error) => {
                                tracing::warn!(%error, "Could not serialize provider capability update")
                            }
                        }
                    }
                    if let Err(error) = state.socket.send_daemon_heartbeat().await {
                        tracing::warn!(%error, "Daemon telemetry heartbeat send failed");
                        self.handle_connection_lost(myself, state).await;
                    }
                }
            }
            DaemonMessage::Shutdown => {
                self.handle_shutdown(myself, state).await?;
            }
        }
        Ok(())
    }

    async fn handle_supervisor_evt(
        &self,
        _myself: ActorRef<Self::Msg>,
        message: SupervisionEvent,
        _state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        // OneForOne strategy: log the event but do NOT stop self when a child dies.
        // Each project is isolated.
        match &message {
            SupervisionEvent::ActorStarted(cell) => {
                tracing::info!(
                    "Child actor started: {:?} (id={})",
                    cell.get_name(),
                    cell.get_id()
                );
            }
            SupervisionEvent::ActorTerminated(cell, _state, reason) => {
                tracing::warn!(
                    "Child actor terminated: {:?} (id={}), reason: {:?}",
                    cell.get_name(),
                    cell.get_id(),
                    reason
                );
                // OneForOne: do not propagate the stop to self.
                // Future enhancement: could restart the ProjectSupervisor here.
            }
            SupervisionEvent::ActorFailed(cell, err) => {
                tracing::error!(
                    "Child actor failed: {:?} (id={}), error: {}",
                    cell.get_name(),
                    cell.get_id(),
                    err
                );
                // OneForOne: do not propagate the failure to self.
                // Future enhancement: could restart the ProjectSupervisor here.
            }
            SupervisionEvent::ProcessGroupChanged(change) => {
                tracing::debug!(
                    "Process group changed: {} in scope {}",
                    change.get_group(),
                    change.get_scope()
                );
            }
        }
        Ok(())
    }

    async fn post_stop(
        &self,
        _myself: ActorRef<Self::Msg>,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        tracing::info!("DaemonSupervisor stopping, cleaning up");

        stop_telemetry(state);
        stop_credential_tasks(state);
        if let Some(handle) = state.codex_prewarm_handle.take() {
            handle.abort();
        }

        stop_projects(
            std::mem::take(&mut state.projects),
            "daemon post-stop cleanup",
        )
        .await;

        // Abort the reader pump
        if let Some(handle) = state.reader_handle.take() {
            handle.abort();
        }

        // Abort any in-flight reconnection attempt
        if let Some(handle) = state.reconnect_handle.take() {
            handle.abort();
        }

        // Close the WebSocket connection
        state.socket.close().await;

        tracing::info!("DaemonSupervisor stopped");
        Ok(())
    }
}

impl DaemonSupervisor {
    /// WebSocket reader pump: reads frames from the WebSocket and forwards
    /// parsed Phoenix messages to the actor as `DaemonMessage::ChannelMessage`.
    async fn ws_reader_pump(
        mut reader: futures::stream::SplitStream<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
        >,
        myself: ActorRef<DaemonMessage>,
    ) {
        use futures::StreamExt;

        while let Some(frame) = reader.next().await {
            match frame {
                Ok(Message::Text(text)) => match PhoenixMessage::parse(&text) {
                    Ok(msg) => {
                        // Only skip messages on the "phoenix" topic (heartbeat replies).
                        // Daemon-channel replies and execution commands must reach
                        // the actor so it can confirm registration and route work.
                        if msg.topic == "phoenix" {
                            tracing::debug!(
                                "Phoenix internal: event={}, topic={}",
                                msg.event,
                                msg.topic
                            );
                            continue;
                        }
                        if let Err(e) = myself.cast(DaemonMessage::ChannelMessage(msg)) {
                            tracing::error!("Failed to forward channel message to actor: {e}");
                            break;
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Failed to parse Phoenix message: {e}");
                    }
                },
                Ok(Message::Close(_)) => {
                    tracing::info!("WebSocket closed by server");
                    break;
                }
                Ok(_) => {
                    // Ignore ping/pong/binary frames
                }
                Err(e) => {
                    tracing::error!("WebSocket read error: {e}");
                    break;
                }
            }
        }

        tracing::info!("WebSocket reader pump exited");

        // Notify the actor that the connection was lost so it can attempt reconnection.
        let _ = myself.cast(DaemonMessage::ConnectionLost);
    }

    /// Handle AddProject: preserve the local mapping and spawn a ProjectSupervisor.
    async fn handle_add_project(
        &self,
        myself: &ActorRef<DaemonMessage>,
        project_id: &str,
        project_root: &std::path::Path,
        state: &mut DaemonState,
    ) -> Result<(), ActorProcessingErr> {
        if state.projects.contains_key(project_id) {
            tracing::warn!("Project {} already registered, skipping", project_id);
            return Ok(());
        }

        let identity = &state.config.identity;
        tracing::info!("Registered daemon project mapping {}", project_id);

        let sacrum_config = SacrumConfig::new(
            state.config.base_url.clone(),
            state.credential.get(),
            project_id.to_string(),
        );
        // Renewal replaces the shared credential in place for running projects.
        let client = Arc::new(
            GraphqlClient::new_with_daemon_credential(
                sacrum_config,
                &identity.daemon_id,
                state.credential.clone(),
            )
            .with_daemon_credential_recovery(state.coordinator.clone()),
        );

        let project = std::path::Path::new(project_id);
        if !matches!(project.components().next(), Some(std::path::Component::Normal(name)) if name == project_id)
        {
            return Err("Invalid project id for execution receipts".into());
        }
        let project_config = ProjectConfig {
            receipt_dir: crate::config::daemon_config_path()
                .map_err(|error| error.to_string())?
                .with_file_name("execution-receipts")
                .join(project),
            script_worker: Arc::clone(&state.script_worker),
            harness_startups: Arc::clone(&state.harness_startups),
            project_id: project_id.to_string(),
            services: client,
            project_root: project_root.to_path_buf(),
            capabilities: state.config.capabilities.clone(),
        };

        let (child_ref, _handle) = Actor::spawn_linked(
            Some(format!("project-{project_id}")),
            ProjectSupervisor,
            project_config,
            myself.get_cell(),
        )
        .await
        .map_err(|e| format!("Failed to spawn ProjectSupervisor for {project_id}: {e}"))?;

        state.projects.insert(project_id.to_string(), child_ref);

        Ok(())
    }

    /// Handle RemoveProject: stop the child actor and clean up the local mapping.
    async fn handle_remove_project(
        &self,
        project_id: &str,
        state: &mut DaemonState,
    ) -> Result<(), ActorProcessingErr> {
        let Some(actor_ref) = state.projects.remove(project_id) else {
            tracing::warn!("Project {} not registered, nothing to remove", project_id);
            return Ok(());
        };

        stop_projects(vec![(project_id.to_string(), actor_ref)], "project removed").await;

        tracing::info!("Removed project {}", project_id);
        Ok(())
    }

    /// Demux an incoming daemon-channel message by payload project ID.
    async fn handle_channel_message(
        &self,
        msg: PhoenixMessage,
        myself: ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) -> Option<ChannelRecovery> {
        match classify_channel_message_with_join_ref(
            &msg,
            &state.projects,
            state.daemon_join_message_ref.as_deref(),
            Some(state.config.identity.daemon_id.as_str()),
        ) {
            ChannelAction::RouteDaemonToProject(project_id) => {
                if let Some(actor_ref) = state.projects.get(&project_id) {
                    if let Err(error) = actor_ref.cast(ProjectMessage::ChannelEvent(msg)) {
                        tracing::error!(
                            "Failed to route daemon message to project {}: {}",
                            project_id,
                            error
                        );
                    }
                } else {
                    tracing::warn!("No local supervisor for daemon project {}", project_id);
                }
            }
            ChannelAction::NonProjectTopic => {
                tracing::debug!("Ignoring message for non-daemon topic: {}", msg.topic);
            }
            ChannelAction::UnknownProject(project_id) => {
                tracing::warn!(
                    "Received message for unknown project {}: event={}",
                    project_id,
                    msg.event
                );
            }
            ChannelAction::DaemonJoinConfirmed(daemon_id) => {
                state.reconnect_delay = INITIAL_RECONNECT_DELAY;
                tracing::info!(daemon_id = %daemon_id, "Standalone daemon identity registered");
                // Every (re)connect checks whether renewal is due.
                self.check_credential(&myself, state);
                self.start_daemon_telemetry(myself, state).await;
            }
            ChannelAction::DaemonJoinFailed(_, reason) => {
                return Some(daemon_join_recovery(reason.as_deref()));
            }
            ChannelAction::DaemonMessageAcknowledged => {
                tracing::debug!("Daemon telemetry message acknowledged");
            }
            ChannelAction::DaemonChannelInterrupted => return Some(ChannelRecovery::Reconnect),
            ChannelAction::RejectedDaemonMessage(reason) => {
                tracing::warn!(%reason, "Rejecting daemon-channel execution message");
            }
        }
        None
    }

    /// Handle connection loss: abort old reader pump, spawn a reconnection task.
    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn handle_connection_lost(
        &self,
        myself: ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) {
        if state.shutting_down {
            tracing::debug!("Ignoring ConnectionLost during shutdown");
            return;
        }

        stop_telemetry(state);
        state.daemon_join_message_ref = None;

        // One reconnect owner also absorbs duplicate close/error notifications.
        if state.reconnect_handle.is_some() {
            return;
        }
        if let Some(handle) = state.reader_handle.take() {
            handle.abort();
        }
        // Release the previous registration before opening another socket.
        let _ = tokio::time::timeout(Duration::from_secs(5), state.socket.close()).await;
        tracing::warn!("Connection lost, starting reconnection with exponential backoff");
        let initial_delay = state.reconnect_delay;
        state.reconnect_delay = next_backoff(initial_delay, MAX_RECONNECT_DELAY);
        let config = state.config.clone();
        let actor_ref = myself;
        let coordinator = state.coordinator.clone();

        let handle = tokio::spawn(async move {
            let identity = match coordinator.refresh(None).await {
                Ok(identity) => identity,
                Err(_) => return,
            };
            let mut result = reconnect(
                &config.base_url,
                &identity,
                initial_delay,
                MAX_RECONNECT_DELAY,
            )
            .await;
            if matches!(
                result,
                Err(crate::phoenix::PhoenixError::AuthenticationRejected)
            ) {
                let identity = match coordinator.refresh(Some(&identity.access_token)).await {
                    Ok(identity) => identity,
                    Err(_) => return,
                };
                result = reconnect(
                    &config.base_url,
                    &identity,
                    initial_delay,
                    MAX_RECONNECT_DELAY,
                )
                .await;
            }
            match result {
                Ok(socket) => {
                    let _ = actor_ref.cast(DaemonMessage::Reconnected(Box::new(socket)));
                }
                Err(error) => {
                    let message = match reenrollment_reason_for(&error) {
                        Some(reason) => DaemonMessage::ReenrollmentRequired(reason),
                        None => DaemonMessage::ReconnectFailed(
                            "invalid daemon connection configuration".to_string(),
                        ),
                    };
                    let _ = actor_ref.cast(message);
                }
            }
        });

        state.reconnect_handle = Some(handle);
    }

    /// Handle successful reconnection: replace socket, start a reader pump, and rejoin the daemon channel.
    async fn handle_reconnected(
        &self,
        new_socket: PhoenixSocket,
        myself: ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) -> Result<(), ActorProcessingErr> {
        state.reconnect_handle = None;
        // The reconnect owner has already closed the old socket.
        // Replace with the new socket.
        state.socket = new_socket;

        // Start a new reader pump.
        let reader = state
            .socket
            .take_reader()
            .await
            .ok_or("WebSocket reader already taken on reconnect")?;

        let myself_clone = myself.clone();
        state.reader_handle = Some(tokio::spawn(Self::ws_reader_pump(reader, myself_clone)));

        match state
            .socket
            .join_daemon(&state.config.identity.daemon_id)
            .await
        {
            Ok(message_ref) => state.daemon_join_message_ref = Some(message_ref),
            Err(error) => {
                tracing::warn!(%error, "Registration send failed; reconnecting");
                self.handle_connection_lost(myself, state).await;
            }
        }

        Ok(())
    }

    /// Handle graceful shutdown: stop all children, close the daemon channel, then stop self.
    async fn handle_shutdown(
        &self,
        myself: ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) -> Result<(), ActorProcessingErr> {
        tracing::info!("Graceful shutdown initiated");

        state.shutting_down = true;
        stop_telemetry(state);
        stop_credential_tasks(state);

        // Abort any in-flight reconnection attempt.
        if let Some(handle) = state.reconnect_handle.take() {
            handle.abort();
        }

        let entries: Vec<(String, ActorRef<ProjectMessage>)> = state.projects.drain().collect();
        stop_projects(entries, "daemon shutdown").await;

        // Stop self — this triggers post_stop which cleans up the WebSocket.
        myself.stop(Some("shutdown requested".to_string()));

        Ok(())
    }
}

/// Starts the managed Codex App Server daemon so the first Codex step only
/// attaches to it. Nothing to do when Codex is not installed.
fn prewarm_codex_app_server(
    capabilities: &DaemonCapabilities,
    startups: &crate::startup_gate::HarnessStartups,
) -> Option<tokio::task::JoinHandle<()>> {
    let codex = capabilities.provider_binaries.openai.clone()?;
    let factory =
        vertebrae_harness::HarnessRuntimeFactory::new(vertebrae_harness::HarnessFactoryConfig {
            codex: vertebrae_harness::CodexSettings {
                executable: vertebrae_harness::ExecutableState::Configured(codex),
                endpoints: Arc::clone(&startups.codex_endpoints),
            },
            search_path: Some(capabilities.shell_path.clone().into()),
            ..Default::default()
        });
    Some(tokio::spawn(async move {
        factory.prewarm_codex_app_server().await;
    }))
}

fn stop_telemetry(state: &mut DaemonState) {
    if let Some(handle) = state.telemetry_handle.take() {
        handle.abort();
    }
}

fn stop_credential_tasks(state: &mut DaemonState) {
    for handle in [
        state.renewal_handle.take(),
        state.credential_check_handle.take(),
    ]
    .into_iter()
    .flatten()
    {
        handle.abort();
    }
}

fn spawn_credential_checks(
    actor_ref: ActorRef<DaemonMessage>,
    period: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        loop {
            interval.tick().await;
            if actor_ref.cast(DaemonMessage::CheckCredential).is_err() {
                break;
            }
        }
    })
}

/// Socket errors that no reconnect attempt can fix.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn reenrollment_reason_for(error: &crate::phoenix::PhoenixError) -> Option<ReenrollmentReason> {
    match error {
        crate::phoenix::PhoenixError::AuthenticationRejected => {
            Some(ReenrollmentReason::CredentialRejected)
        }
        crate::phoenix::PhoenixError::StandaloneDaemonNotFound => {
            Some(ReenrollmentReason::IdentityRetired)
        }
        _ => None,
    }
}

impl DaemonSupervisor {
    /// Start a renewal when due. At most one renewal runs at a time, so
    /// concurrent triggers (timer, reconnect) produce a single request.
    fn check_credential(&self, myself: &ActorRef<DaemonMessage>, state: &mut DaemonState) {
        if state.shutting_down || state.renewal_handle.is_some() {
            return;
        }
        let coordinator = state.coordinator.clone();
        let actor = myself.clone();
        state.renewal_handle = Some(tokio::spawn(async move {
            let _ = coordinator.refresh(None).await;
            let _ = actor.cast(DaemonMessage::CredentialCheckComplete);
        }));
    }

    /// Adopt a saved successor and reconnect with it. The first use of the
    /// successor retires the predecessor in Sacrum.
    async fn handle_credential_renewed(
        &self,
        myself: ActorRef<DaemonMessage>,
        identity: crate::config::DaemonIdentity,
        state: &mut DaemonState,
    ) {
        if identity.access_token == state.config.identity.access_token {
            return;
        }
        if identity.daemon_id != state.config.identity.daemon_id {
            tracing::error!("Ignoring renewed credential for a different daemon identity");
            return;
        }
        tracing::info!(
            daemon_id = %identity.daemon_id,
            access_token_expires_at = %identity.access_token_expires_at,
            "Adopting refreshed daemon credentials; reconnecting"
        );
        state.credential.set(identity.access_token.clone());
        state.config.identity = identity;
        if state.shutting_down {
            return;
        }
        // An in-flight reconnect captured the predecessor; restart it.
        if let Some(handle) = state.reconnect_handle.take() {
            handle.abort();
        }
        state.reconnect_delay = INITIAL_RECONNECT_DELAY;
        self.handle_connection_lost(myself, state).await;
    }

    fn handle_reenrollment_required(
        &self,
        myself: &ActorRef<DaemonMessage>,
        reason: ReenrollmentReason,
        state: &mut DaemonState,
    ) {
        if reason == ReenrollmentReason::IdentityRetired {
            retire_standalone_identity(&state.config.identity);
        }
        // The process reports the recovery steps once, when it starts waiting.
        state.credential.set("");
        state
            .config
            .reenrollment
            .set_with_identity(reason, &state.config.identity);
        myself.stop(Some(format!("re-enrollment required: {reason}")));
    }
}

impl DaemonSupervisor {
    async fn refresh_provider_metadata(&self, state: &mut DaemonState) {
        match state.config.capabilities.latest_provider_metadata().await {
            Ok(capabilities) => state.config.capabilities = Arc::new(capabilities),
            Err(error) => {
                tracing::warn!(%error, "Provider configuration unavailable; not advertising custom providers");
                let mut unavailable = (*state.config.capabilities).clone();
                unavailable.provider_profiles.clear();
                state.config.capabilities = Arc::new(unavailable);
            }
        }
    }

    async fn start_daemon_telemetry(
        &self,
        myself: ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) {
        if state.telemetry_handle.is_some() {
            return;
        }

        self.refresh_provider_metadata(state).await;
        let report = DaemonReport::from_capabilities(
            &state.config.identity.daemon_id,
            &state.config.capabilities,
            state.started_at,
        );
        let payload = match report.payload() {
            Ok(payload) => payload,
            Err(error) => {
                tracing::error!(%error, "Failed to serialize daemon telemetry report");
                return;
            }
        };
        if let Err(error) = state.socket.send_daemon_report(payload).await {
            tracing::warn!(%error, "Daemon telemetry report send failed; reconnecting");
            self.handle_connection_lost(myself, state).await;
            return;
        }

        let actor_ref = myself;
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + HEARTBEAT_INTERVAL,
            HEARTBEAT_INTERVAL,
        );
        state.telemetry_handle = Some(tokio::spawn(async move {
            loop {
                interval.tick().await;
                if actor_ref.cast(DaemonMessage::PublishHeartbeat).is_err() {
                    break;
                }
            }
        }));
    }
}

fn retire_standalone_identity(identity: &crate::config::DaemonIdentity) {
    if let Err(error) = crate::config::retire_daemon_identity(&identity.daemon_id) {
        tracing::error!(
            daemon_id = %identity.daemon_id,
            %error,
            "Failed to persist retired standalone daemon state"
        );
    }
}

#[cfg(test)]
mod tests;
