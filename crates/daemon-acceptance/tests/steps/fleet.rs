//! Fleet management requests, checked against realtime events and Sacrum.
//!
//! Enrollment credentials are one-time secrets. They stay in `FleetState`,
//! which has no `Debug`, and assertions about them never print their values.

use std::time::{Duration, Instant};

use cucumber::{then, when};
use vertebrae_daemon::local_server::{
    DaemonBootstrapDto, DaemonCredentialMetadataDto, DaemonEnrollmentMetadataDto,
    DaemonNameUpdateDto, LocalServerRequest, LocalServerResult, WsEventPayload,
};
use vertebrae_sacrum_realtime::types::{Daemon, DaemonChangeType, DaemonChangedPayload};

use crate::DaemonWorld;
use crate::steps::local_api::ok;
use crate::support::local_api::projected;

const EVENT_LIMIT: Duration = Duration::from_secs(30);
const TELEMETRY_LIMIT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct FleetState {
    daemon_id: Option<String>,
    name: String,
    /// Enrollment credentials in the order they were issued.
    credentials: Vec<String>,
}

impl FleetState {
    fn daemon_id(&self) -> String {
        self.daemon_id.clone().expect("a fleet daemon exists")
    }

    fn assert_not_leaked(&self, text: &str, place: &str) {
        let leaked = self.credentials.iter().any(|secret| text.contains(secret));
        assert!(!leaked, "{place} contains an enrollment credential");
    }
}

fn unique_name(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4().simple())
}

pub(crate) async fn connection_id(world: &mut DaemonWorld) -> String {
    let request = LocalServerRequest::GetSacrumConnectionIdentity;
    let LocalServerResult::OptionalString(Some(id)) =
        ok(world.local_api.client().rpc(request).await)
    else {
        panic!("the daemon has no Sacrum connection");
    };
    id
}

/// Send a fleet request, check it reports no credential, and return its result.
async fn read(world: &mut DaemonWorld, request: LocalServerRequest) -> LocalServerResult {
    let result = ok(world.local_api.client().rpc(request).await);
    let body = serde_json::to_string(&result).expect("results serialize");
    world.fleet.assert_not_leaked(&body, "a fleet read");
    result
}

async fn list_fleet(world: &mut DaemonWorld) -> Vec<Daemon> {
    let connection_id = connection_id(world).await;
    let request = LocalServerRequest::ListDaemonFleet {
        connection_id: connection_id.clone(),
    };
    let LocalServerResult::DaemonFleet(snapshot) = read(world, request).await else {
        panic!("ListDaemonFleet did not return a fleet");
    };
    assert_eq!(snapshot.connection_id, connection_id);
    snapshot.daemons
}

async fn get_daemon(world: &mut DaemonWorld) -> Option<Daemon> {
    let connection_id = connection_id(world).await;
    let request = LocalServerRequest::GetDaemon {
        connection_id: connection_id.clone(),
        daemon_id: world.fleet.daemon_id(),
    };
    let LocalServerResult::DaemonDetail(snapshot) = read(world, request).await else {
        panic!("GetDaemon did not return a daemon snapshot");
    };
    assert_eq!(snapshot.connection_id, connection_id);
    snapshot.daemon
}

async fn enrollment(world: &mut DaemonWorld) -> DaemonEnrollmentMetadataDto {
    let request = LocalServerRequest::GetDaemonEnrollmentMetadata {
        connection_id: connection_id(world).await,
        daemon_id: world.fleet.daemon_id(),
    };
    let LocalServerResult::DaemonEnrollment(snapshot) = read(world, request).await else {
        panic!("GetDaemonEnrollmentMetadata did not return metadata");
    };
    snapshot.metadata.expect("the fleet daemon has metadata")
}

fn usable(enrollment: &DaemonEnrollmentMetadataDto) -> Vec<&DaemonCredentialMetadataDto> {
    enrollment
        .credentials
        .iter()
        .filter(|credential| credential.consumed_at.is_none() && credential.revoked_at.is_none())
        .collect()
}

/// The fleet daemon as the list, the detail and Sacrum itself report it.
async fn every_read(world: &mut DaemonWorld) -> [Daemon; 3] {
    let daemon_id = world.fleet.daemon_id();
    let mut listed = list_fleet(world).await;
    listed.retain(|daemon| daemon.id == daemon_id);
    assert_eq!(listed.len(), 1, "the fleet lists {daemon_id} once");
    let detail = get_daemon(world).await.expect("GetDaemon finds it");
    let stored = world
        .graphql()
        .get_daemon(&daemon_id)
        .await
        .expect("read the daemon from Sacrum")
        .expect("Sacrum holds the daemon");
    [listed.remove(0), detail, stored.into()]
}

fn issued(result: LocalServerResult) -> DaemonBootstrapDto {
    let LocalServerResult::DaemonBootstrap(result) = result else {
        panic!("the request did not return an enrollment credential");
    };
    assert!(
        !result.bootstrap.enrollment_token.is_empty(),
        "the issued enrollment credential is empty"
    );
    result.bootstrap
}

async fn wait_for_change(
    world: &mut DaemonWorld,
    waiting_for: &str,
    matches: impl Fn(&DaemonChangedPayload) -> bool,
) {
    let daemon_id = world.fleet.daemon_id();
    let connection_id = connection_id(world).await;
    let accept = |event: &WsEventPayload| {
        projected::<DaemonChangedPayload>(event, "daemon-changed-event").filter(|change| {
            // The desktop app ignores events from another connection.
            change.connection_id == connection_id
                && change.daemon_id == daemon_id
                && matches(change)
        })
    };
    let waiting_for = format!("daemon-changed-event {waiting_for} for {daemon_id}");
    ok(world
        .local_api
        .client()
        .wait_for_event(&waiting_for, EVENT_LIMIT, accept)
        .await);
}

async fn assert_enrollment_refused(world: &DaemonWorld, credential: &str) {
    let result = world
        .enroll_daemon_home(&world.fleet.daemon_id(), credential, &[])
        .await;
    let output = result.err().expect("the credential enrolled a machine");
    world.fleet.assert_not_leaked(&output, "enrollment output");
    assert!(
        output.contains("bootstrap credential was rejected"),
        "enrollment failed for another reason: {output}"
    );
}

#[when("I register a fleet daemon")]
pub async fn register(world: &mut DaemonWorld) {
    let name = unique_name("fleet-daemon");
    let request = LocalServerRequest::CreateDaemon {
        connection_id: connection_id(world).await,
        name: Some(name.clone()),
    };
    let bootstrap = issued(ok(world.local_api.client().rpc(request).await));
    world.created_daemon_ids.push(bootstrap.daemon.id.clone());
    assert_eq!(bootstrap.daemon.name.as_ref(), Some(&name));
    world.fleet = FleetState {
        daemon_id: Some(bootstrap.daemon.id),
        name,
        credentials: vec![bootstrap.enrollment_token],
    };
}

#[then("the fleet daemon is pending with one usable enrollment credential")]
pub async fn is_pending(world: &mut DaemonWorld) {
    for daemon in every_read(world).await {
        assert_eq!(daemon.status, "pending");
        assert_eq!(daemon.name.as_ref(), Some(&world.fleet.name));
        assert_eq!(daemon.enrolled_at, None);
        assert_eq!(daemon.daemon_version, None);
    }
    let enrollment = enrollment(world).await;
    assert_eq!(enrollment.daemon_id, world.fleet.daemon_id());
    assert_eq!(enrollment.status, "pending");
    assert_eq!(usable(&enrollment).len(), 1);
}

#[when("I rename the fleet daemon")]
pub async fn rename(world: &mut DaemonWorld) {
    let name = unique_name("renamed-daemon");
    let request = LocalServerRequest::RenameDaemon {
        connection_id: connection_id(world).await,
        daemon_id: world.fleet.daemon_id(),
        name: DaemonNameUpdateDto::Set {
            value: name.clone(),
        },
    };
    let LocalServerResult::DaemonMutation(renamed) = read(world, request).await else {
        panic!("RenameDaemon did not return the daemon");
    };
    assert_eq!(renamed.daemon.id, world.fleet.daemon_id());
    world.fleet.name = name;
}

#[then("an event and every fleet read carry the new name")]
pub async fn renamed_everywhere(world: &mut DaemonWorld) {
    let name = world.fleet.name.clone();
    wait_for_change(world, "with the new name", |change| {
        let daemon = change.daemon.as_ref();
        daemon.is_some_and(|daemon| daemon.name.as_ref() == Some(&name))
    })
    .await;
    for daemon in every_read(world).await {
        assert_eq!(daemon.name.as_ref(), Some(&name));
        assert_eq!(daemon.display_name, name);
        assert_eq!(daemon.status, "pending");
    }
}

#[when("I re-issue the fleet daemon's enrollment credential")]
pub async fn reissue(world: &mut DaemonWorld) {
    let request = LocalServerRequest::RotateDaemonCredentials {
        connection_id: connection_id(world).await,
        daemon_id: world.fleet.daemon_id(),
    };
    let bootstrap = issued(ok(world.local_api.client().rpc(request).await));
    assert_eq!(bootstrap.daemon.id, world.fleet.daemon_id());
    assert!(
        !world
            .fleet
            .credentials
            .contains(&bootstrap.enrollment_token),
        "re-issuing returned an earlier credential"
    );
    world.fleet.credentials.push(bootstrap.enrollment_token);
}

#[then("only the re-issued credential is usable")]
pub async fn only_reissued_is_usable(world: &mut DaemonWorld) {
    let enrollment = enrollment(world).await;
    assert_eq!(enrollment.credentials.len(), 2, "{enrollment:?}");
    assert_eq!(usable(&enrollment).len(), 1, "{enrollment:?}");
    let first = world.fleet.credentials[0].clone();
    assert_enrollment_refused(world, &first).await;
}

#[then("the first enrollment credential is refused")]
pub async fn first_is_refused(world: &mut DaemonWorld) {
    assert_enrollment_refused(world, &world.fleet.credentials[0]).await;
}

#[then("the latest enrollment credential is refused")]
pub async fn latest_is_refused(world: &mut DaemonWorld) {
    let latest = world.fleet.credentials.last().expect("a credential");
    assert_enrollment_refused(world, latest).await;
}

#[when("I unregister the fleet daemon")]
pub async fn unregister(world: &mut DaemonWorld) {
    let request = LocalServerRequest::UnregisterDaemon {
        connection_id: connection_id(world).await,
        daemon_id: world.fleet.daemon_id(),
    };
    let LocalServerResult::DaemonMutation(removed) = read(world, request).await else {
        panic!("UnregisterDaemon did not return the daemon");
    };
    assert_eq!(removed.daemon.id, world.fleet.daemon_id());
}

#[then("an event reports the removal and no fleet read returns the daemon")]
pub async fn is_gone(world: &mut DaemonWorld) {
    wait_for_change(world, "with its removal", |change| {
        change.change_type == DaemonChangeType::Deleted
    })
    .await;
    let daemon_id = world.fleet.daemon_id();
    let serving = world.daemon_id.clone().expect("a daemon serves the API");
    let listed: Vec<_> = list_fleet(world).await.into_iter().map(|d| d.id).collect();
    assert!(!listed.contains(&daemon_id), "the fleet still lists it");
    assert!(listed.contains(&serving), "another daemon was removed");
    let stored = world.graphql().list_fleet().await.expect("Sacrum's fleet");
    assert!(stored.iter().all(|daemon| daemon.id != daemon_id));
}

#[when("I start the fleet daemon with its latest enrollment credential")]
pub async fn start(world: &mut DaemonWorld) {
    let latest = world.fleet.credentials.last().cloned();
    world
        .start_peer_daemon(
            &world.fleet.daemon_id(),
            &latest.expect("a credential"),
            &[],
        )
        .await;
}

#[then("an event reports the fleet daemon active")]
pub async fn activation_event(world: &mut DaemonWorld) {
    wait_for_change(world, "with active status", |change| {
        let daemon = change.daemon.as_ref();
        daemon.is_some_and(|daemon| daemon.status == "active" && daemon.enrolled_at.is_some())
    })
    .await;
}

#[then("every fleet read shows its startup telemetry")]
pub async fn has_telemetry(world: &mut DaemonWorld) {
    let deadline = Instant::now() + TELEMETRY_LIMIT;
    while !every_read(world)
        .await
        .iter()
        .all(|daemon| daemon.report_version.is_some())
    {
        assert!(
            Instant::now() < deadline,
            "no telemetry report within {TELEMETRY_LIMIT:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    for daemon in every_read(world).await {
        assert_eq!(daemon.status, "active");
        assert_eq!(daemon.name.as_ref(), Some(&world.fleet.name));
        assert_eq!(daemon.connection_status.as_deref(), Some("online"));
        assert_eq!(daemon.health.as_deref(), Some("healthy"));
        assert_eq!(daemon.daemon_version.as_deref(), Some("0.1.0"));
        assert_eq!(daemon.os.as_deref(), Some("linux"));
        let capabilities = daemon.capabilities.expect("reported capabilities");
        // The inspector counts these four as "4/4 ready".
        for (group, name) in [
            ("providers", "anthropic"),
            ("providers", "openai"),
            ("harnesses", "claude_code"),
            ("harnesses", "codex"),
        ] {
            assert_eq!(capabilities[group][name], true, "{group}.{name}");
        }
    }
}

#[then("no daemon log contains an enrollment credential")]
pub async fn logs_have_no_credentials(world: &mut DaemonWorld) {
    let peer_log = world.peer_daemon.as_ref().map(|daemon| daemon.log());
    for log in [Some(world.daemon_log()), peer_log].into_iter().flatten() {
        assert!(!log.is_empty(), "a running daemon wrote no log");
        world.fleet.assert_not_leaked(&log, "a daemon log");
    }
}
