//! DaemonSupervisor - root supervisor actor for the workflow execution daemon.
//!
//! Pure, zero-I/O connection/renewal state machine (`daemon_step`) driven by a
//! thin `ractor::Actor` runner that owns the Phoenix socket, child projects,
//! and background tasks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::future::join_all;
use ractor::{Actor, ActorProcessingErr, ActorRef, SupervisionEvent};
use tokio_tungstenite::tungstenite::Message;
use vertebrae_project_registry::ProjectRegistry;
use vertebrae_sacrum_client::SharedBearerToken;

use crate::actors::project_supervisor::ProjectMessage;
use crate::capabilities::SharedDaemonCapabilities;
use crate::checkouts::{Membership, Observation};
use crate::config::{ConfigError, DaemonIdentity, ProjectEntry};
use crate::connection::{INITIAL_RECONNECT_DELAY, MAX_RECONNECT_DELAY, next_backoff, reconnect};
use crate::evidence::CapabilityMonitor;
use crate::host::WorkflowHostEvent;
use crate::inference::INFERENCE_VERSION;
use crate::integration::{Freshness, IntegrationBranches};
pub use crate::phoenix::ChannelAction;
use crate::phoenix::{
    ChannelRecovery, PhoenixError, PhoenixMessage, PhoenixSocket, classify_channel_message,
    daemon_join_recovery, reenrollment_reason_for,
};
use crate::renewal::{
    CredentialRenewer, CredentialStatus, ReenrollmentReason, ReenrollmentSignal, RenewalOutcome,
    RenewalPolicy, SacrumCredentialRenewer, credential_status, renew_with_retry,
};
use crate::resources::ResourceMonitor;
use crate::reviews::ReviewService;
use crate::revisions::ReadableRevisions;
use crate::script_worker::ScriptWorker;
use crate::telemetry::{CapabilityReport, DaemonReport, HEARTBEAT_INTERVAL};
use crate::workspace_reads::{WORKSPACE_READ_VERSION, WorkspaceReadAnswer, WorkspaceReader};
use crate::workspaces::Workspaces;

mod discovery;
mod evidence;
mod freshness;
mod projects;
mod reads;
mod revisions;

use discovery::CheckoutDiscovery;
use evidence::CapabilityEvidence;
use freshness::FreshnessObservations;
use projects::{
    CheckoutObservations, LocalProject, MembershipFetch, forget_project, handle_reply,
    reconcile_projects, report_checkout, sync_projects,
};
use reads::{PendingReads, begin_read, cancel_read, confirm_read, finish_read};
use revisions::RevisionSearch;

const PROJECT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------
// Pure, zero-I/O daemon supervisor state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConnectionPhase {
    Joining { join_ref: String },
    Connected,
    Reconnecting,
    ShuttingDown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DaemonModel {
    pub phase: ConnectionPhase,
    pub daemon_id: String,
    pub access_token: String,
    pub reconnect_delay: Duration,
    pub renewal_in_flight: bool,
    pub telemetry_active: bool,
}

impl DaemonModel {
    pub(crate) fn new(daemon_id: String, access_token: String, join_ref: String) -> Self {
        Self {
            phase: ConnectionPhase::Joining { join_ref },
            daemon_id,
            access_token,
            reconnect_delay: INITIAL_RECONNECT_DELAY,
            renewal_in_flight: false,
            telemetry_active: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DaemonEvent {
    JoinConfirmed,
    JoinFailed {
        reason: Option<String>,
    },
    ConnectionLost,
    Reconnected {
        join_ref: String,
    },
    ReconnectFailed(String),
    CheckCredential,
    CredentialCheckComplete,
    CredentialRenewed {
        daemon_id: String,
        access_token: String,
    },
    ReenrollmentRequired(ReenrollmentReason),
    PublishHeartbeat,
    TelemetryFailed,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DaemonEffect {
    StartCredentialCheck {
        rejected_token: Option<String>,
    },
    StartTelemetry,
    StopTelemetry,
    PublishTelemetryHeartbeat,
    StartReconnect {
        delay: Duration,
        abort_existing: bool,
    },
    AdoptCredential,
    Reenroll(ReenrollmentReason),
    Stop(String),
    Shutdown,
}

/// Pure transition function for `DaemonSupervisor` (zero I/O, exhaustive).
pub(crate) fn daemon_step(model: &mut DaemonModel, event: DaemonEvent) -> Vec<DaemonEffect> {
    let mut effects = Vec::new();
    match event {
        DaemonEvent::JoinConfirmed if matches!(model.phase, ConnectionPhase::Joining { .. }) => {
            apply_join_confirmed(model, &mut effects);
        }
        DaemonEvent::JoinFailed { reason } => {
            apply_join_failed(model, reason.as_deref(), &mut effects);
        }
        DaemonEvent::ConnectionLost => start_reconnect(model, false, &mut effects),
        DaemonEvent::Reconnected { join_ref } if model.phase != ConnectionPhase::ShuttingDown => {
            model.phase = ConnectionPhase::Joining { join_ref };
        }
        DaemonEvent::ReconnectFailed(reason) => {
            model.phase = ConnectionPhase::ShuttingDown;
            effects.push(DaemonEffect::Stop(reason));
        }
        DaemonEvent::CheckCredential => {
            if model.phase != ConnectionPhase::ShuttingDown && !model.renewal_in_flight {
                model.renewal_in_flight = true;
                effects.push(DaemonEffect::StartCredentialCheck {
                    rejected_token: None,
                });
            }
        }
        DaemonEvent::CredentialCheckComplete => model.renewal_in_flight = false,
        DaemonEvent::CredentialRenewed {
            daemon_id,
            access_token,
        } => apply_credential_renewed(model, daemon_id, access_token, &mut effects),
        DaemonEvent::ReenrollmentRequired(reason) => {
            model.renewal_in_flight = false;
            model.phase = ConnectionPhase::ShuttingDown;
            effects.push(DaemonEffect::Reenroll(reason));
        }
        DaemonEvent::PublishHeartbeat if model.telemetry_active => {
            effects.push(DaemonEffect::PublishTelemetryHeartbeat);
        }
        DaemonEvent::TelemetryFailed => model.telemetry_active = false,
        DaemonEvent::Shutdown => {
            model.phase = ConnectionPhase::ShuttingDown;
            model.telemetry_active = false;
            effects.push(DaemonEffect::Shutdown);
        }
        DaemonEvent::JoinConfirmed
        | DaemonEvent::Reconnected { .. }
        | DaemonEvent::PublishHeartbeat => {}
    }
    effects
}

fn apply_join_confirmed(model: &mut DaemonModel, effects: &mut Vec<DaemonEffect>) {
    model.phase = ConnectionPhase::Connected;
    model.reconnect_delay = INITIAL_RECONNECT_DELAY;
    if !model.renewal_in_flight {
        model.renewal_in_flight = true;
        effects.push(DaemonEffect::StartCredentialCheck {
            rejected_token: None,
        });
    }
    if !model.telemetry_active {
        model.telemetry_active = true;
        effects.push(DaemonEffect::StartTelemetry);
    }
}

fn apply_credential_renewed(
    model: &mut DaemonModel,
    daemon_id: String,
    access_token: String,
    effects: &mut Vec<DaemonEffect>,
) {
    if access_token == model.access_token || daemon_id != model.daemon_id {
        return;
    }
    model.access_token = access_token;
    effects.push(DaemonEffect::AdoptCredential);
    if model.phase != ConnectionPhase::ShuttingDown {
        model.reconnect_delay = INITIAL_RECONNECT_DELAY;
        start_reconnect(model, true, effects);
    }
}

fn apply_join_failed(
    model: &mut DaemonModel,
    reason: Option<&str>,
    effects: &mut Vec<DaemonEffect>,
) {
    match daemon_join_recovery(reason) {
        ChannelRecovery::Stop(msg) => {
            model.phase = ConnectionPhase::ShuttingDown;
            effects.push(DaemonEffect::Stop(msg));
        }
        ChannelRecovery::Reenroll(ReenrollmentReason::CredentialRejected) => {
            if !model.renewal_in_flight {
                model.renewal_in_flight = true;
                effects.push(DaemonEffect::StartCredentialCheck {
                    rejected_token: Some(model.access_token.clone()),
                });
            }
        }
        ChannelRecovery::Reenroll(other) => {
            model.phase = ConnectionPhase::ShuttingDown;
            effects.push(DaemonEffect::Reenroll(other));
        }
        ChannelRecovery::Reconnect => start_reconnect(model, false, effects),
    }
}

fn start_reconnect(model: &mut DaemonModel, abort_existing: bool, effects: &mut Vec<DaemonEffect>) {
    if model.phase == ConnectionPhase::ShuttingDown {
        return;
    }
    if model.telemetry_active {
        model.telemetry_active = false;
        effects.push(DaemonEffect::StopTelemetry);
    }
    if model.phase == ConnectionPhase::Reconnecting && !abort_existing {
        return;
    }
    let delay = model.reconnect_delay;
    model.reconnect_delay = next_backoff(delay, MAX_RECONNECT_DELAY);
    model.phase = ConnectionPhase::Reconnecting;
    effects.push(DaemonEffect::StartReconnect {
        delay,
        abort_existing,
    });
}

// ---------------------------------------------------------------------------
// Public configuration & messages
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct DaemonConfig {
    pub base_url: String,
    pub identity: DaemonIdentity,
    pub capabilities: SharedDaemonCapabilities,
    pub renewal: RenewalPolicy,
    pub renewer: Arc<dyn CredentialRenewer>,
    pub reenrollment: ReenrollmentSignal,
    pub workflow_observer: Option<Arc<dyn Fn(WorkflowHostEvent) + Send + Sync>>,
    /// What `vtb::reviews` calls: the service local clients use too.
    pub reviews: Option<Arc<ReviewService>>,
    /// Answers reads from other machines; without it none are offered.
    pub workspace_reader: Option<Arc<WorkspaceReader>>,
    pub load_projects: ProjectLoader,
    pub resources: Arc<ResourceMonitor>,
    /// Shared with the local server, so that the two never fetch the same
    /// branch at once.
    pub integration: Arc<IntegrationBranches>,
    /// Where discovered checkouts are kept; without it none are looked for.
    pub registry: Option<ProjectRegistry>,
    /// Checks tools and services; without it none are run.
    pub evidence: Option<Arc<CapabilityMonitor>>,
}

/// Reads the projects mapped to a checkout on this machine.
pub type ProjectLoader = Arc<dyn Fn() -> Result<Vec<ProjectEntry>, ConfigError> + Send + Sync>;

impl DaemonConfig {
    pub fn new(
        base_url: String,
        identity: DaemonIdentity,
        capabilities: SharedDaemonCapabilities,
    ) -> Self {
        Self {
            base_url,
            identity,
            capabilities,
            renewal: RenewalPolicy::default(),
            renewer: Arc::new(SacrumCredentialRenewer::default()),
            reenrollment: ReenrollmentSignal::default(),
            workflow_observer: None,
            reviews: None,
            workspace_reader: None,
            load_projects: Arc::new(|| Ok(Vec::new())),
            resources: Arc::default(),
            integration: Arc::default(),
            registry: None,
            evidence: None,
        }
    }

    pub fn with_projects(mut self, load_projects: ProjectLoader) -> Self {
        self.load_projects = load_projects;
        self
    }

    pub fn with_reviews(mut self, reviews: Option<Arc<ReviewService>>) -> Self {
        self.reviews = reviews;
        self
    }

    pub fn with_workspace_reader(mut self, reader: Option<Arc<WorkspaceReader>>) -> Self {
        self.workspace_reader = reader;
        self
    }

    pub fn with_resources(mut self, resources: Arc<ResourceMonitor>) -> Self {
        self.resources = resources;
        self
    }

    pub fn with_integration(mut self, integration: Arc<IntegrationBranches>) -> Self {
        self.integration = integration;
        self
    }

    fn join_payload(&self) -> serde_json::Value {
        let mut payload = serde_json::json!({ "inference_version": INFERENCE_VERSION });
        if self.workspace_reader.is_some() {
            payload["workspace_read_version"] = WORKSPACE_READ_VERSION.into();
        }
        payload
    }

    pub fn with_workflow_observer(
        mut self,
        observer: Arc<dyn Fn(WorkflowHostEvent) + Send + Sync>,
    ) -> Self {
        self.workflow_observer = Some(observer);
        self
    }

    pub(crate) fn notify_workflow(&self, event: WorkflowHostEvent) {
        if let Some(observer) = &self.workflow_observer {
            observer(event);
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

#[derive(Debug)]
pub enum DaemonMessage {
    ChannelMessage(PhoenixMessage),
    CheckoutObserved {
        membership: Membership,
        /// Where it was observed; `None` without a configured checkout.
        root: Option<PathBuf>,
        observation: Observation,
    },
    CheckoutsDiscovered(discovery::Round),
    FreshnessObserved {
        project_id: String,
        root: PathBuf,
        freshness: Box<Freshness>,
    },
    /// A read asked for by another machine is done.
    WorkspaceRead {
        id: uuid::Uuid,
        answer: Box<WorkspaceReadAnswer>,
    },
    /// The tools and services were checked again.
    PublishEvidence,
    /// The checkouts were searched for the commits that tickets need.
    RevisionsFound(ReadableRevisions),
    ConnectionLost,
    Reconnected(Box<PhoenixSocket>),
    ReconnectFailed(String),
    CheckCredential,
    CredentialCheckComplete,
    CredentialRenewed(DaemonIdentity),
    ReenrollmentRequired(ReenrollmentReason),
    PublishHeartbeat,
    Shutdown,
    /// Answers whether the credential is being checked or renewed, when every
    /// message sent before this one has been handled.
    #[cfg(test)]
    IsCheckingCredential(ractor::RpcReplyPort<bool>),
}

// ---------------------------------------------------------------------------
// Credential coordinator & thin async actor runner
// ---------------------------------------------------------------------------

struct CredentialCoordinator {
    identity: tokio::sync::Mutex<DaemonIdentity>,
    token: SharedBearerToken,
    renewer: Arc<dyn CredentialRenewer>,
    policy: RenewalPolicy,
    signal: ReenrollmentSignal,
    actor: ActorRef<DaemonMessage>,
}

impl CredentialCoordinator {
    async fn refresh(&self, rejected: Option<&str>) -> Result<DaemonIdentity, ReenrollmentReason> {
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
        self.refresh(Some(rejected)).await.map(|_| ()).map_err(|_| {
            vertebrae_sacrum_client::SacrumClientError::ApiError {
                status: 401,
                message: "daemon re-enrollment required".into(),
            }
        })
    }
}

pub struct DaemonState {
    model: DaemonModel,
    script_worker: Arc<ScriptWorker>,
    harness_startups: Arc<crate::startup_gate::HarnessStartups>,
    socket: PhoenixSocket,
    config: DaemonConfig,
    projects: HashMap<String, LocalProject>,
    memberships: MembershipFetch,
    checkouts: CheckoutObservations,
    discovery: CheckoutDiscovery,
    freshness: FreshnessObservations,
    evidence: CapabilityEvidence,
    revisions: RevisionSearch,
    reads: PendingReads,
    reader_handle: Option<tokio::task::JoinHandle<()>>,
    reconnect_handle: Option<tokio::task::JoinHandle<()>>,
    telemetry_handle: Option<tokio::task::JoinHandle<()>>,
    started_at: DateTime<Utc>,
    /// What Sacrum last received on the current or an earlier connection.
    published_capabilities: Option<CapabilityReport>,
    credential: SharedBearerToken,
    coordinator: Arc<CredentialCoordinator>,
    renewal_handle: Option<tokio::task::JoinHandle<()>>,
    credential_check_handle: Option<tokio::task::JoinHandle<()>>,
    codex_prewarm_handle: Option<tokio::task::JoinHandle<()>>,
    login_check_handle: Option<tokio::task::JoinHandle<()>>,
}

pub struct DaemonSupervisor;

impl Actor for DaemonSupervisor {
    type Msg = DaemonMessage;
    type State = DaemonState;
    type Arguments = DaemonConfig;

    async fn pre_start(
        &self,
        myself: ActorRef<Self::Msg>,
        mut args: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        let url = &args.base_url;
        tracing::info!("DaemonSupervisor starting, connecting to Sacrum at {url}");
        let socket = connect_initial_socket(&mut args).await?;
        let join_ref = socket
            .join_daemon(&args.identity.daemon_id, args.join_payload())
            .await
            .map_err(|e| format!("Failed to register daemon identity: {e}"))?;
        let reader = socket
            .take_reader()
            .await
            .ok_or("WebSocket reader already taken")?;
        let reader_handle = tokio::spawn(Self::ws_reader_pump(reader, myself.clone()));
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
        let harness_startups = Arc::new(args.capabilities.harness_startups());
        let codex_prewarm_handle = harness_startups.prewarm_codex_app_server(&args.capabilities);
        let workspaces = Workspaces::new(Arc::clone(&args.integration));
        Ok(DaemonState {
            model: DaemonModel::new(
                args.identity.daemon_id.clone(),
                args.identity.access_token.clone(),
                join_ref,
            ),
            script_worker: Arc::new(ScriptWorker::new(args.reviews.clone(), workspaces)),
            harness_startups,
            socket,
            freshness: FreshnessObservations::new(Arc::clone(&args.integration)),
            config: args,
            projects: HashMap::new(),
            memberships: MembershipFetch::default(),
            checkouts: CheckoutObservations::default(),
            discovery: CheckoutDiscovery::default(),
            evidence: CapabilityEvidence::default(),
            revisions: RevisionSearch::default(),
            reads: PendingReads::default(),
            reader_handle: Some(reader_handle),
            reconnect_handle: None,
            telemetry_handle: None,
            started_at: Utc::now(),
            published_capabilities: None,
            credential,
            coordinator,
            renewal_handle: None,
            credential_check_handle,
            codex_prewarm_handle,
            login_check_handle: None,
        })
    }

    async fn post_start(
        &self,
        myself: ActorRef<Self::Msg>,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        sync_projects(&myself, state).await;
        Ok(())
    }

    async fn handle(
        &self,
        myself: ActorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let event = match message {
            DaemonMessage::CheckoutObserved {
                membership,
                root,
                observation,
            } => report_checkout(membership, root, observation, &myself, state).await,
            DaemonMessage::CheckoutsDiscovered(round) => {
                discovery::finish_round(round, &myself, state).await
            }
            DaemonMessage::FreshnessObserved {
                project_id,
                root,
                freshness,
            } => {
                freshness::keep(&project_id, root, *freshness, &myself, state);
                None
            }
            DaemonMessage::PublishEvidence => evidence::publish(state).await,
            DaemonMessage::RevisionsFound(found) => revisions::publish(&found, state).await,
            DaemonMessage::WorkspaceRead { id, answer } => finish_read(id, &answer, state).await,
            DaemonMessage::Reconnected(new_socket) => {
                self.handle_reconnected(*new_socket, &myself, state).await?;
                None
            }
            DaemonMessage::ChannelMessage(msg) => {
                if msg.event == "run_step" {
                    sync_projects(&myself, state).await;
                    freshness::observe_for_step(&msg.payload, &myself, state);
                }
                self.classify_and_route(msg, &myself, state).await
            }
            DaemonMessage::CredentialRenewed(identity) => {
                let event = DaemonEvent::CredentialRenewed {
                    daemon_id: identity.daemon_id.clone(),
                    access_token: identity.access_token.clone(),
                };
                self.drive(event, Some(identity), &myself, state).await;
                None
            }
            #[cfg(test)]
            DaemonMessage::IsCheckingCredential(reply) => {
                reply.send(state.model.renewal_in_flight)?;
                None
            }
            DaemonMessage::ConnectionLost
            | DaemonMessage::ReconnectFailed(_)
            | DaemonMessage::CheckCredential
            | DaemonMessage::CredentialCheckComplete
            | DaemonMessage::ReenrollmentRequired(_)
            | DaemonMessage::PublishHeartbeat
            | DaemonMessage::Shutdown => map_simple_daemon_event(message, state),
        };
        if let Some(event) = event {
            self.drive(event, None, &myself, state).await;
        }
        Ok(())
    }

    async fn handle_supervisor_evt(
        &self,
        _myself: ActorRef<Self::Msg>,
        message: SupervisionEvent,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        match &message {
            SupervisionEvent::ActorStarted(c) => {
                tracing::info!("Child started: {:?}", c.get_name())
            }
            SupervisionEvent::ActorTerminated(c, _, r) => {
                tracing::warn!("Child terminated: {:?} ({r:?})", c.get_name());
                forget_project(c, state);
            }
            SupervisionEvent::ActorFailed(c, e) => {
                tracing::error!("Child failed: {:?} ({e})", c.get_name());
                forget_project(c, state);
            }
            SupervisionEvent::ProcessGroupChanged(c) => {
                tracing::debug!("Process group changed: {}", c.get_group());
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
        abort_handle(&mut state.telemetry_handle);
        abort_handle(&mut state.renewal_handle);
        abort_handle(&mut state.credential_check_handle);
        abort_handle(&mut state.codex_prewarm_handle);
        abort_handle(&mut state.login_check_handle);
        stop_projects(
            std::mem::take(&mut state.projects),
            "daemon post-stop cleanup",
        )
        .await;
        abort_handle(&mut state.reader_handle);
        abort_handle(&mut state.reconnect_handle);
        state.socket.close().await;
        tracing::info!("DaemonSupervisor stopped");
        Ok(())
    }
}

fn adopt_renewed_credential(identity: Option<DaemonIdentity>, state: &mut DaemonState) {
    if let Some(identity) = identity {
        tracing::info!(
            daemon_id = %identity.daemon_id,
            access_token_expires_at = %identity.access_token_expires_at,
            "Adopting refreshed daemon credentials; reconnecting"
        );
        state.credential.set(identity.access_token.clone());
        state.config.identity = identity;
    }
}

fn trigger_reenrollment(
    reason: ReenrollmentReason,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) {
    if reason == ReenrollmentReason::IdentityRetired {
        retire_standalone_identity(&state.config.identity);
    }
    state.credential.set("");
    state
        .config
        .reenrollment
        .set_with_identity(reason, &state.config.identity);
    myself.stop(Some(format!("re-enrollment required: {reason}")));
}

fn map_simple_daemon_event(msg: DaemonMessage, state: &mut DaemonState) -> Option<DaemonEvent> {
    match msg {
        DaemonMessage::ConnectionLost => Some(DaemonEvent::ConnectionLost),
        DaemonMessage::ReconnectFailed(reason) => Some(DaemonEvent::ReconnectFailed(reason)),
        DaemonMessage::CheckCredential => Some(DaemonEvent::CheckCredential),
        DaemonMessage::CredentialCheckComplete => {
            state.renewal_handle = None;
            Some(DaemonEvent::CredentialCheckComplete)
        }
        DaemonMessage::ReenrollmentRequired(reason) => {
            state.renewal_handle = None;
            Some(DaemonEvent::ReenrollmentRequired(reason))
        }
        DaemonMessage::PublishHeartbeat => Some(DaemonEvent::PublishHeartbeat),
        DaemonMessage::Shutdown => Some(DaemonEvent::Shutdown),
        DaemonMessage::CheckoutObserved { .. }
        | DaemonMessage::CheckoutsDiscovered(_)
        | DaemonMessage::FreshnessObserved { .. }
        | DaemonMessage::PublishEvidence
        | DaemonMessage::RevisionsFound(_)
        | DaemonMessage::WorkspaceRead { .. }
        | DaemonMessage::ChannelMessage(_)
        | DaemonMessage::Reconnected(_)
        | DaemonMessage::CredentialRenewed(_) => None,
        #[cfg(test)]
        DaemonMessage::IsCheckingCredential(_) => None,
    }
}

impl DaemonSupervisor {
    async fn drive(
        &self,
        initial: DaemonEvent,
        mut renewed_identity: Option<DaemonIdentity>,
        myself: &ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) {
        let mut queue = std::collections::VecDeque::from([initial]);
        while let Some(event) = queue.pop_front() {
            let effects = daemon_step(&mut state.model, event);
            for effect in effects {
                if let Some(follow_up) = self
                    .run_effect(effect, &mut renewed_identity, myself, state)
                    .await
                {
                    queue.push_back(follow_up);
                }
            }
        }
    }

    async fn run_effect(
        &self,
        effect: DaemonEffect,
        renewed_identity: &mut Option<DaemonIdentity>,
        myself: &ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) -> Option<DaemonEvent> {
        match effect {
            DaemonEffect::StartCredentialCheck { rejected_token } => {
                let coordinator = state.coordinator.clone();
                let actor = myself.clone();
                state.renewal_handle = Some(tokio::spawn(async move {
                    let _ = coordinator.refresh(rejected_token.as_deref()).await;
                    let _ = actor.cast(DaemonMessage::CredentialCheckComplete);
                }));
                None
            }
            DaemonEffect::StartTelemetry => {
                state.config.notify_workflow(WorkflowHostEvent::Connected {
                    endpoint: state.config.base_url.clone(),
                });
                state.memberships = MembershipFetch::default();
                discovery::reset(state);
                self.start_daemon_telemetry(myself, state).await
            }
            DaemonEffect::StopTelemetry => {
                abort_handle(&mut state.telemetry_handle);
                None
            }
            DaemonEffect::PublishTelemetryHeartbeat => self.publish_heartbeat(myself, state).await,
            DaemonEffect::StartReconnect {
                delay,
                abort_existing,
            } => {
                state
                    .config
                    .notify_workflow(WorkflowHostEvent::Disconnected);
                self.spawn_reconnect(delay, abort_existing, myself, state)
                    .await;
                None
            }
            DaemonEffect::AdoptCredential => {
                adopt_renewed_credential(renewed_identity.take(), state);
                None
            }
            DaemonEffect::Reenroll(reason) => {
                trigger_reenrollment(reason, myself, state);
                None
            }
            DaemonEffect::Stop(reason) => {
                tracing::error!(%reason, "DaemonSupervisor stopping");
                myself.stop(Some(reason));
                None
            }
            DaemonEffect::Shutdown => {
                self.execute_shutdown(myself, state).await;
                None
            }
        }
    }

    async fn execute_shutdown(&self, myself: &ActorRef<DaemonMessage>, state: &mut DaemonState) {
        tracing::info!("Graceful shutdown initiated");
        abort_handle(&mut state.telemetry_handle);
        abort_handle(&mut state.renewal_handle);
        abort_handle(&mut state.credential_check_handle);
        abort_handle(&mut state.reconnect_handle);
        stop_projects(
            state.projects.drain().collect::<Vec<_>>(),
            "daemon shutdown",
        )
        .await;
        myself.stop(Some("shutdown requested".to_string()));
    }

    async fn classify_and_route(
        &self,
        msg: PhoenixMessage,
        myself: &ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) -> Option<DaemonEvent> {
        match classify_channel_message(
            &msg,
            &state.projects,
            &state.model.phase,
            &state.config.identity.daemon_id,
        ) {
            ChannelAction::RouteDaemonToProject(project_id) => {
                if let Some(project) = state.projects.get(&project_id) {
                    if let Err(error) = project.actor.cast(ProjectMessage::ChannelEvent(msg)) {
                        tracing::error!(
                            "Failed to route daemon message to project {project_id}: {error}"
                        );
                    }
                } else {
                    tracing::warn!("No local supervisor for daemon project {project_id}");
                }
                None
            }
            ChannelAction::BeginWorkspaceRead => begin_read(&msg.payload, state).await,
            ChannelAction::CancelWorkspaceRead => {
                cancel_read(&msg.payload, state);
                None
            }
            ChannelAction::NonProjectTopic => {
                tracing::debug!("Ignoring message for non-daemon topic: {}", msg.topic);
                None
            }
            ChannelAction::UnknownProject(project_id) => {
                tracing::warn!(
                    "Received message for unknown project {project_id}: event={}",
                    msg.event
                );
                None
            }
            ChannelAction::DaemonJoinConfirmed(daemon_id) => {
                tracing::info!(daemon_id = %daemon_id, "Standalone daemon identity registered");
                Some(DaemonEvent::JoinConfirmed)
            }
            ChannelAction::DaemonJoinFailed(_, reason) => Some(DaemonEvent::JoinFailed { reason }),
            ChannelAction::DaemonReply => {
                if let Some(event) = confirm_read(&msg, myself, state).await {
                    return event;
                }
                if !discovery::handle_reply(&msg, myself, state) {
                    handle_reply(&msg, myself, state);
                }
                None
            }
            ChannelAction::UnexpectedDaemonReply => {
                tracing::debug!("Ignoring a reply this connection does not wait for");
                None
            }
            ChannelAction::DaemonChannelInterrupted => Some(DaemonEvent::ConnectionLost),
            ChannelAction::RejectedDaemonMessage(reason) => {
                tracing::warn!(%reason, "Rejecting daemon-channel message");
                None
            }
        }
    }

    async fn spawn_reconnect(
        &self,
        initial_delay: Duration,
        abort_existing: bool,
        myself: &ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) {
        if abort_existing {
            abort_handle(&mut state.reconnect_handle);
        }
        abort_handle(&mut state.reader_handle);
        state.reads.clear();
        let _ = tokio::time::timeout(Duration::from_secs(5), state.socket.close()).await;
        tracing::warn!("Connection lost, starting reconnection with exponential backoff");
        let base_url = state.config.base_url.clone();
        let actor_ref = myself.clone();
        let coordinator = state.coordinator.clone();
        state.reconnect_handle = Some(tokio::spawn(async move {
            run_reconnect_task(base_url, initial_delay, coordinator, actor_ref).await;
        }));
    }

    async fn handle_reconnected(
        &self,
        new_socket: PhoenixSocket,
        myself: &ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) -> Result<(), ActorProcessingErr> {
        state.reconnect_handle = None;
        // A read that arrived just before the connection was lost.
        state.reads.clear();
        state.socket = new_socket;
        let reader = state
            .socket
            .take_reader()
            .await
            .ok_or("WebSocket reader already taken on reconnect")?;
        state.reader_handle = Some(tokio::spawn(Self::ws_reader_pump(reader, myself.clone())));
        match state
            .socket
            .join_daemon(
                &state.config.identity.daemon_id,
                state.config.join_payload(),
            )
            .await
        {
            Ok(join_ref) => {
                self.drive(DaemonEvent::Reconnected { join_ref }, None, myself, state)
                    .await;
            }
            Err(error) => {
                tracing::warn!(%error, "Registration send failed; reconnecting");
                self.drive(DaemonEvent::ConnectionLost, None, myself, state)
                    .await;
            }
        }
        Ok(())
    }

    async fn publish_heartbeat(
        &self,
        myself: &ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) -> Option<DaemonEvent> {
        let report = self.current_report(state).await;
        self.start_login_check(myself, state);
        let heartbeat = report.heartbeat_payload();
        if state.published_capabilities.as_ref() != Some(&report.capabilities) {
            match report.payload() {
                Ok(payload) => {
                    if let Err(error) = state.socket.send_daemon_report(payload).await {
                        tracing::warn!(%error, "Capability update failed; reconnecting");
                        return Some(DaemonEvent::ConnectionLost);
                    }
                    state.published_capabilities = Some(report.capabilities);
                }
                Err(error) => {
                    tracing::warn!(%error, "Could not serialize capability update")
                }
            }
        }
        if let Err(error) = state.socket.send_daemon_heartbeat(heartbeat).await {
            tracing::warn!(%error, "Daemon telemetry heartbeat send failed");
            return Some(DaemonEvent::ConnectionLost);
        }
        if let Some(lost) = reconcile_projects(myself, state).await {
            return Some(lost);
        }
        discovery::advance(myself, state).await
    }

    async fn start_daemon_telemetry(
        &self,
        myself: &ActorRef<DaemonMessage>,
        state: &mut DaemonState,
    ) -> Option<DaemonEvent> {
        if state.telemetry_handle.is_some() {
            return None;
        }
        let report = self.current_report(state).await;
        let payload = match report.payload() {
            Ok(payload) => payload,
            Err(error) => {
                tracing::error!(%error, "Failed to serialize daemon telemetry report");
                return Some(DaemonEvent::TelemetryFailed);
            }
        };
        if let Err(error) = state.socket.send_daemon_report(payload).await {
            tracing::warn!(%error, "Daemon telemetry report send failed; reconnecting");
            return Some(DaemonEvent::ConnectionLost);
        }
        state.published_capabilities = Some(report.capabilities);
        self.start_login_check(myself, state);
        let actor_ref = myself.clone();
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
        if let Some(lost) = reconcile_projects(myself, state).await {
            return Some(lost);
        }
        discovery::advance(myself, state).await
    }

    async fn current_report(&self, state: &mut DaemonState) -> DaemonReport {
        self.refresh_provider_metadata(state).await;
        let limits = state.config.capabilities.resource_limits.as_ref();
        let resources = state.config.resources.report(limits).await;

        DaemonReport::from_capabilities(
            &state.config.identity.daemon_id,
            &state.config.capabilities,
            state.started_at,
            resources,
        )
    }

    /// Providers can take long to answer, so the result arrives with an extra
    /// heartbeat, and only when it changed.
    fn start_login_check(&self, myself: &ActorRef<DaemonMessage>, state: &mut DaemonState) {
        let running = state.login_check_handle.as_ref();
        if running.is_some_and(|check| !check.is_finished()) {
            return;
        }

        let capabilities = Arc::clone(&state.config.capabilities);
        let actor_ref = myself.clone();
        state.login_check_handle = Some(tokio::spawn(async move {
            if capabilities.refresh_logins().await {
                let _ = actor_ref.cast(DaemonMessage::PublishHeartbeat);
            }
        }));
    }

    async fn refresh_provider_metadata(&self, state: &mut DaemonState) {
        match state.config.capabilities.latest_provider_metadata().await {
            Ok(capabilities) => state.config.capabilities = Arc::new(capabilities),
            Err(error) => {
                tracing::warn!(%error, "Provider configuration unavailable; not advertising custom providers, resources or checked capabilities");
                let mut unavailable = (*state.config.capabilities).clone();
                unavailable.provider_profiles.clear();
                unavailable.resource_limits = None;
                unavailable.capability_checks = None;
                state.config.capabilities = Arc::new(unavailable);
            }
        }
    }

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
                    Ok(msg) if msg.topic == "phoenix" => {
                        tracing::debug!(
                            "Phoenix internal: event={}, topic={}",
                            msg.event,
                            msg.topic
                        );
                    }
                    Ok(msg) => {
                        if let Err(e) = myself.cast(DaemonMessage::ChannelMessage(msg)) {
                            tracing::error!("Failed to forward channel message to actor: {e}");
                            break;
                        }
                    }
                    Err(e) => tracing::warn!("Failed to parse Phoenix message: {e}"),
                },
                Ok(Message::Close(_)) => {
                    tracing::info!("WebSocket closed by server");
                    break;
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::error!("WebSocket read error: {e}");
                    break;
                }
            }
        }
        tracing::info!("WebSocket reader pump exited");
        let _ = myself.cast(DaemonMessage::ConnectionLost);
    }
}

// ---------------------------------------------------------------------------
// Connection, task, and shutdown helpers
// ---------------------------------------------------------------------------

async fn connect_initial_socket(
    args: &mut DaemonConfig,
) -> Result<PhoenixSocket, ActorProcessingErr> {
    if credential_status(
        &args.identity.access_token_expires_at,
        Utc::now(),
        args.renewal.lead,
    ) == CredentialStatus::Expired
    {
        renew_initial_identity(args).await?;
    }
    let mut connected = reconnect(
        &args.base_url,
        &args.identity,
        INITIAL_RECONNECT_DELAY,
        MAX_RECONNECT_DELAY,
    )
    .await;
    if matches!(connected, Err(PhoenixError::AuthenticationRejected)) {
        renew_initial_identity(args).await?;
        connected = reconnect(
            &args.base_url,
            &args.identity,
            INITIAL_RECONNECT_DELAY,
            MAX_RECONNECT_DELAY,
        )
        .await;
    }
    match connected {
        Ok(socket) => Ok(socket),
        Err(error) => {
            if let Some(reason) = reenrollment_reason_for(&error) {
                if reason == ReenrollmentReason::IdentityRetired {
                    retire_standalone_identity(&args.identity);
                }
                args.reenrollment.set_with_identity(reason, &args.identity);
            }
            Err(format!("Failed to connect to Sacrum WebSocket: {error}").into())
        }
    }
}

async fn renew_initial_identity(args: &mut DaemonConfig) -> Result<(), ActorProcessingErr> {
    match renew_with_retry(args.renewer.as_ref(), &args.identity, &args.renewal).await {
        RenewalOutcome::Renewed(identity) => {
            args.identity = identity;
            Ok(())
        }
        RenewalOutcome::ReenrollmentRequired(reason) => {
            args.reenrollment.set_with_identity(reason, &args.identity);
            Err("daemon re-enrollment required".into())
        }
    }
}

async fn run_reconnect_task(
    base_url: String,
    initial_delay: Duration,
    coordinator: Arc<CredentialCoordinator>,
    actor_ref: ActorRef<DaemonMessage>,
) {
    let Ok(identity) = coordinator.refresh(None).await else {
        return;
    };
    let mut result = reconnect(&base_url, &identity, initial_delay, MAX_RECONNECT_DELAY).await;
    if matches!(result, Err(PhoenixError::AuthenticationRejected)) {
        let Ok(identity) = coordinator.refresh(Some(&identity.access_token)).await else {
            return;
        };
        result = reconnect(&base_url, &identity, initial_delay, MAX_RECONNECT_DELAY).await;
    }
    match result {
        Ok(socket) => {
            let _ = actor_ref.cast(DaemonMessage::Reconnected(Box::new(socket)));
        }
        Err(error) => {
            let message = match reenrollment_reason_for(&error) {
                Some(reason) => DaemonMessage::ReenrollmentRequired(reason),
                None => {
                    DaemonMessage::ReconnectFailed("invalid daemon connection configuration".into())
                }
            };
            let _ = actor_ref.cast(message);
        }
    }
}

async fn stop_projects(projects: impl IntoIterator<Item = (String, LocalProject)>, reason: &str) {
    let reason = reason.to_string();
    let results = join_all(projects.into_iter().map(|(project_id, project)| {
        let reason = reason.clone();
        async move {
            let result = project
                .actor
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

fn abort_handle(slot: &mut Option<tokio::task::JoinHandle<()>>) {
    if let Some(handle) = slot.take() {
        handle.abort();
    }
}

fn retire_standalone_identity(identity: &DaemonIdentity) {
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
