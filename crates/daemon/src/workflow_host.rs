//! Enrollment-gated `WorkflowHost` runtime loop.
//!
//! Runs `DaemonSupervisor` independently of `LocalHost`, driving
//! `DaemonHost::transition_workflow` as the supervisor connects, reconnects,
//! refreshes credentials, waits for re-enrollment, or retires.

use std::sync::Arc;
use std::time::Duration;

use ractor::Actor;
use vertebrae_project_registry::ProjectRegistry;

use crate::actors::{DaemonConfig, DaemonMessage, DaemonSupervisor, ProjectLoader};
use crate::capabilities::SharedDaemonCapabilities;
use crate::config::{ConfigError, DaemonIdentity, EnrollmentStatus};
use crate::evidence::CapabilityMonitor;
use crate::host::{DaemonHost, WorkflowHostEvent};
use crate::renewal::{
    CredentialStatus, RENEWAL_LEAD, ReenrollmentReason, ReenrollmentSignal, credential_status,
    reenrollment_instructions,
};

pub const REENROLLMENT_POLL_INTERVAL: Duration = Duration::from_secs(2);

type IdentityLoader = Arc<dyn Fn() -> Result<Option<DaemonIdentity>, ConfigError> + Send + Sync>;
type RetiredIdLoader = Arc<dyn Fn() -> String + Send + Sync>;
type ConfigCustomizer = Arc<dyn Fn(&mut DaemonConfig) + Send + Sync>;

/// Runtime dependencies for [`run_workflow_host`].
pub struct WorkflowHostHooks {
    pub load_identity: IdentityLoader,
    pub load_retired_id: RetiredIdLoader,
    /// Read again whenever the projects served here are reconciled.
    pub load_projects: ProjectLoader,
    pub capabilities: SharedDaemonCapabilities,
    pub poll_interval: Duration,
    pub customize_config: Option<ConfigCustomizer>,
}

impl WorkflowHostHooks {
    /// Production hooks backed by `daemon.toml`, the project registry and
    /// `vtb-daemon` enrollment status.
    pub fn production(capabilities: SharedDaemonCapabilities, projects: ProjectRegistry) -> Self {
        Self {
            load_identity: Arc::new(crate::load_daemon_identity),
            load_retired_id: Arc::new(|| match crate::enrollment_status() {
                Ok(EnrollmentStatus::Retired { daemon_id, .. }) => daemon_id,
                _ => "unknown".to_string(),
            }),
            customize_config: Some({
                let registry = projects.clone();
                let evidence = Arc::<CapabilityMonitor>::default();
                Arc::new(move |config| {
                    config.registry = Some(registry.clone());
                    config.evidence = Some(Arc::clone(&evidence));
                })
            }),
            load_projects: Arc::new(move || crate::load_projects(&projects)),
            capabilities,
            poll_interval: REENROLLMENT_POLL_INTERVAL,
        }
    }
}

async fn wait_for_watch_shutdown(shutdown_rx: &mut tokio::sync::watch::Receiver<bool>) {
    if *shutdown_rx.borrow() {
        return;
    }
    let _ = shutdown_rx.wait_for(|shutting_down| *shutting_down).await;
}

/// Run the enrollment-gated `WorkflowHost` peer until `shutdown_rx` becomes `true`
/// or the identity is retired.
pub async fn run_workflow_host(
    daemon_host: Arc<DaemonHost>,
    hooks: WorkflowHostHooks,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut identity = match (hooks.load_identity)() {
        Ok(Some(identity)) => identity,
        Ok(None) => {
            tracing::info!(
                "No standalone daemon enrollment found; WorkflowHost is Unenrolled while LocalHost serves local chats"
            );
            let Some(enrolled) = wait_for_initial_enrollment(&hooks, &mut shutdown_rx).await else {
                return Ok(());
            };
            enrolled
        }
        Err(ConfigError::Retired) => {
            let retired_id = (hooks.load_retired_id)();
            daemon_host.transition_workflow(WorkflowHostEvent::IdentityRetired {
                daemon_id: retired_id.clone(),
            });
            tracing::info!(
                daemon_id = %retired_id,
                "Standalone daemon identity is retired; WorkflowHost stopped while LocalHost remains active"
            );
            return Ok(());
        }
        Err(ConfigError::LegacyCredentials) => {
            tracing::warn!(
                "Legacy daemon credentials require re-enrollment; WorkflowHost waiting while LocalHost remains active"
            );
            let Some(enrolled) = wait_for_initial_enrollment(&hooks, &mut shutdown_rx).await else {
                return Ok(());
            };
            enrolled
        }
        Err(error) => {
            tracing::error!(
                %error,
                "Failed to load daemon enrollment; WorkflowHost inactive while LocalHost remains active"
            );
            return Ok(());
        }
    };

    daemon_host.transition_workflow(WorkflowHostEvent::EnrollmentLoaded {
        daemon_id: identity.daemon_id.clone(),
    });

    let shutdown = wait_for_watch_shutdown(&mut shutdown_rx);
    tokio::pin!(shutdown);
    run_daemon_loop(&daemon_host, &mut identity, &hooks, &mut shutdown).await
}

async fn wait_for_initial_enrollment(
    hooks: &WorkflowHostHooks,
    shutdown_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Option<DaemonIdentity> {
    let mut interval = tokio::time::interval(hooks.poll_interval);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            () = wait_for_watch_shutdown(shutdown_rx) => return None,
        }
        if let Ok(Some(candidate)) = (hooks.load_identity)()
            && credential_status(
                &candidate.refresh_token_expires_at,
                chrono::Utc::now(),
                RENEWAL_LEAD,
            ) != CredentialStatus::Expired
        {
            return Some(candidate);
        }
    }
}

async fn run_supervisor_cycle(
    daemon_host: &Arc<DaemonHost>,
    identity: &mut DaemonIdentity,
    hooks: &WorkflowHostHooks,
    shutdown: &mut (impl std::future::Future<Output = ()> + Unpin),
) -> Result<Option<ReenrollmentReason>, Box<dyn std::error::Error + Send + Sync>> {
    if credential_status(
        &identity.refresh_token_expires_at,
        chrono::Utc::now(),
        RENEWAL_LEAD,
    ) == CredentialStatus::Expired
    {
        // An expired credential cannot be renewed: do not attempt a connection.
        return Ok(Some(ReenrollmentReason::Expired));
    }

    let observer_host = Arc::clone(daemon_host);
    let mut daemon_config = DaemonConfig::new(
        identity.endpoint.clone(),
        identity.clone(),
        hooks.capabilities.clone(),
    )
    .with_projects(Arc::clone(&hooks.load_projects))
    .with_reviews(daemon_host.local_host().reviews().cloned())
    .with_workspace_reader(daemon_host.local_host().workspace_reader())
    .with_resources(Arc::clone(daemon_host.local_host().resources()))
    .with_integration(Arc::clone(daemon_host.local_host().integration()))
    .with_workflow_observer(Arc::new(move |event| {
        observer_host.transition_workflow(event);
    }));
    if let Some(customize) = &hooks.customize_config {
        customize(&mut daemon_config);
    }
    let signal = daemon_config.reenrollment.clone();
    match run_supervisor(daemon_config, &signal, shutdown).await {
        Ok(SupervisorExit::Shutdown) => {
            daemon_host.transition_workflow(WorkflowHostEvent::Stopped);
            Ok(None)
        }
        Ok(SupervisorExit::Stopped) => {
            if let Some(rejected) = signal.rejected_identity() {
                *identity = rejected;
            }
            match signal.get() {
                Some(reason) => Ok(Some(reason)),
                None => {
                    daemon_host.transition_workflow(WorkflowHostEvent::Stopped);
                    Err("DaemonSupervisor stopped unexpectedly; see daemon diagnostics".into())
                }
            }
        }
        Err(error) => {
            daemon_host.transition_workflow(WorkflowHostEvent::Stopped);
            Err(error)
        }
    }
}

async fn run_daemon_loop(
    daemon_host: &Arc<DaemonHost>,
    identity: &mut DaemonIdentity,
    hooks: &WorkflowHostHooks,
    shutdown: &mut (impl std::future::Future<Output = ()> + Unpin),
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    loop {
        let Some(reason) =
            run_supervisor_cycle(daemon_host, identity, hooks, &mut *shutdown).await?
        else {
            return Ok(());
        };
        daemon_host.transition_workflow(WorkflowHostEvent::NeedsReenrollment { reason });
        if reason == ReenrollmentReason::IdentityRetired {
            // A retired identity stops only WorkflowHost; LocalHost remains active
            // until the daemon receives a shutdown signal.
            tracing::error!(
                daemon_id = %identity.daemon_id,
                "Standalone daemon identity is retired; stopping WorkflowHost while LocalHost remains active"
            );
            return Ok(());
        }
        tracing::error!(
            daemon_id = %identity.daemon_id,
            %reason,
            "Daemon re-enrollment required; not connecting. {}",
            reenrollment_instructions(&identity.endpoint, &identity.daemon_id)
        );
        match wait_for_reenrollment(identity, hooks, &mut *shutdown).await {
            Some(reenrolled) => {
                tracing::info!(
                    daemon_id = %reenrolled.daemon_id,
                    "Daemon re-enrolled; connecting with the new credential"
                );
                daemon_host.transition_workflow(WorkflowHostEvent::Reenrolled {
                    daemon_id: reenrolled.daemon_id.clone(),
                });
                *identity = reenrolled;
            }
            None => return Ok(()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SupervisorExit {
    Shutdown,
    Stopped,
}

async fn run_supervisor(
    daemon_config: DaemonConfig,
    signal: &ReenrollmentSignal,
    shutdown: impl std::future::Future<Output = ()> + Unpin,
) -> Result<SupervisorExit, Box<dyn std::error::Error + Send + Sync>> {
    let mut shutdown = shutdown;
    // Startup retries an unreachable backend, so a shutdown must interrupt it.
    let spawned = tokio::select! {
        spawned = Actor::spawn(
            None,
            DaemonSupervisor,
            daemon_config,
        ) => spawned,
        () = &mut shutdown => return Ok(SupervisorExit::Shutdown),
    };
    let (actor_ref, actor_handle) = match spawned {
        Ok(spawned) => spawned,
        Err(_) if signal.get().is_some() => return Ok(SupervisorExit::Stopped),
        Err(error) => return Err(format!("Failed to start DaemonSupervisor: {error}").into()),
    };

    tracing::info!("vtb-daemon is running. Press Ctrl+C to stop.");

    supervise_until_shutdown(actor_ref, actor_handle, shutdown).await
}

pub(crate) async fn supervise_until_shutdown(
    actor_ref: ractor::ActorRef<DaemonMessage>,
    mut actor_handle: tokio::task::JoinHandle<()>,
    shutdown: impl std::future::Future<Output = ()>,
) -> Result<SupervisorExit, Box<dyn std::error::Error + Send + Sync>> {
    tokio::select! {
        result = &mut actor_handle => {
            result?;
            return Ok(SupervisorExit::Stopped);
        }
        () = shutdown => {}
    }
    tracing::info!("Shutdown signal received, stopping daemon");
    actor_ref.cast(DaemonMessage::Shutdown)?;
    actor_handle.await?;
    tracing::info!("vtb-daemon stopped");
    Ok(SupervisorExit::Shutdown)
}

/// Stay running without connecting until `daemon.toml` holds a different,
/// unexpired credential (written by `vtb-daemon enroll --replace-existing`).
/// Returns `None` on shutdown.
pub async fn wait_for_reenrollment(
    rejected: &DaemonIdentity,
    hooks: &WorkflowHostHooks,
    shutdown: impl std::future::Future<Output = ()> + Unpin,
) -> Option<DaemonIdentity> {
    let mut shutdown = shutdown;
    let mut interval = tokio::time::interval(hooks.poll_interval);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            () = &mut shutdown => return None,
        }
        if let Ok(Some(candidate)) = (hooks.load_identity)()
            && is_reenrolled(rejected, &candidate)
        {
            return Some(candidate);
        }
    }
}

/// Returns true if `candidate` is a fresh, unexpired credential replacing `rejected`
/// (either a new token for the same `daemon_id` or a replacement `daemon_id`).
pub fn is_reenrolled(rejected: &DaemonIdentity, candidate: &DaemonIdentity) -> bool {
    (candidate.daemon_id != rejected.daemon_id || candidate.access_token != rejected.access_token)
        && credential_status(
            &candidate.refresh_token_expires_at,
            chrono::Utc::now(),
            RENEWAL_LEAD,
        ) != CredentialStatus::Expired
}

#[cfg(test)]
mod tests {
    use super::*;
    use ractor::{ActorProcessingErr, ActorRef};

    struct TestSupervisor;
    impl Actor for TestSupervisor {
        type Msg = DaemonMessage;
        type State = ();
        type Arguments = ();

        async fn pre_start(&self, _: ActorRef<Self::Msg>, _: ()) -> Result<(), ActorProcessingErr> {
            Ok(())
        }

        async fn handle(
            &self,
            myself: ActorRef<Self::Msg>,
            message: Self::Msg,
            _: &mut (),
        ) -> Result<(), ActorProcessingErr> {
            if matches!(message, DaemonMessage::Shutdown) {
                myself.stop(None);
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn supervisor_termination_is_reported_without_an_os_signal() {
        let (actor, handle) = Actor::spawn(None, TestSupervisor, ()).await.unwrap();
        actor.stop(Some("authentication rejected".to_string()));
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            supervise_until_shutdown(actor, handle, std::future::pending()),
        )
        .await
        .unwrap();
        assert_eq!(result.unwrap(), SupervisorExit::Stopped);
    }

    #[tokio::test]
    async fn requested_shutdown_waits_for_the_supervisor_and_succeeds() {
        let (actor, handle) = Actor::spawn(None, TestSupervisor, ()).await.unwrap();
        tokio::time::timeout(
            Duration::from_secs(2),
            supervise_until_shutdown(actor, handle, std::future::ready(())),
        )
        .await
        .unwrap()
        .unwrap();
    }

    fn identity(
        token: &str,
        access_token_expires_at: chrono::DateTime<chrono::Utc>,
    ) -> DaemonIdentity {
        DaemonIdentity {
            endpoint: "http://127.0.0.1:4000".to_string(),
            daemon_id: "33333333-3333-3333-3333-333333333333".to_string(),
            access_token: token.to_string(),
            refresh_token: token.to_string(),
            refresh_token_expires_at: access_token_expires_at.to_rfc3339(),
            access_token_expires_at: access_token_expires_at.to_rfc3339(),
        }
    }

    #[test]
    fn reenrollment_accepts_new_unexpired_credential_for_same_or_replacement_daemon() {
        let now = chrono::Utc::now();
        let rejected = identity("rejected-secret", now - chrono::Duration::hours(1));
        let fresh = identity("fresh-secret", now + chrono::Duration::days(30));
        assert!(is_reenrolled(&rejected, &fresh));
        assert!(!is_reenrolled(&rejected, &rejected));
        assert!(!is_reenrolled(
            &rejected,
            &identity("stale-secret", now - chrono::Duration::minutes(1))
        ));
        let other = DaemonIdentity {
            daemon_id: "44444444-4444-4444-4444-444444444444".to_string(),
            ..fresh
        };
        assert!(is_reenrolled(&rejected, &other));
        let expired_other = DaemonIdentity {
            daemon_id: "44444444-4444-4444-4444-444444444444".to_string(),
            ..rejected.clone()
        };
        assert!(!is_reenrolled(&rejected, &expired_other));
    }

    #[test]
    fn rejected_refreshed_pair_is_not_mistaken_for_a_new_enrollment() {
        let now = chrono::Utc::now();
        let original = identity("original-access", now + chrono::Duration::days(30));
        let refreshed = identity("refreshed-access", now + chrono::Duration::days(30));
        let signal = ReenrollmentSignal::default();
        signal.set_with_identity(ReenrollmentReason::CredentialRejected, &refreshed);
        let rejected = signal.rejected_identity().unwrap();
        assert_ne!(original.access_token, rejected.access_token);
        assert!(!is_reenrolled(&rejected, &refreshed));
        assert!(is_reenrolled(
            &rejected,
            &identity("reenrolled-access", now + chrono::Duration::days(30))
        ));
        assert!(!format!("{signal:?}").contains("refreshed-access"));
    }

    #[tokio::test]
    async fn reenrollment_wait_ends_on_shutdown() {
        let rejected = identity("rejected-secret", chrono::Utc::now());
        let hooks = WorkflowHostHooks {
            load_identity: Arc::new(|| Ok(None)),
            load_retired_id: Arc::new(|| "unknown".to_string()),
            load_projects: Arc::new(|| Ok(Vec::new())),
            capabilities: Arc::new(crate::DaemonCapabilities::new(
                String::new(),
                Default::default(),
                Default::default(),
                std::path::Path::new("."),
            )),
            poll_interval: Duration::from_millis(10),
            customize_config: None,
        };
        let waited = tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_reenrollment(&rejected, &hooks, std::future::ready(())),
        )
        .await
        .unwrap();
        assert!(waited.is_none());
    }
}
