//! Scenarios for the local API driver itself.

use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use vertebrae_daemon::local_server::{
    CreateTaskRequest, LocalServerRequest, LocalServerResult, WsEventPayload, WsTopic,
};
use vertebrae_sacrum_realtime::types::TaskChangedPayload;

use crate::DaemonWorld;
use crate::steps::setup::{configured_daemon_environment, create_daemon, create_project};
use crate::support::local_api::{
    LocalApiClient, LocalApiEndpoint, LocalApiError, RpcId, projected,
};

pub const EVENT_LIMIT: Duration = Duration::from_secs(30);
/// Appears in every task title, so a leaked payload is recognizable.
const CONTENT_MARKER: &str = "local-api-task-content";

#[derive(Default)]
pub struct LocalApiState {
    endpoint: Option<LocalApiEndpoint>,
    client: Option<LocalApiClient>,
    peer: Option<Peer>,
    /// Requests sent but not read, with the title each one asked for.
    requests: Vec<(RpcId, String)>,
    /// `(task_id, title)` pairs from the replies.
    tasks: Vec<(String, String)>,
    failed_wait: Option<(LocalApiError, Duration)>,
}

struct Peer {
    daemon_id: String,
    project_id: String,
    home: std::path::PathBuf,
    endpoint: LocalApiEndpoint,
}

impl LocalApiState {
    /// Drop the connection. A later step can connect again.
    pub(crate) fn disconnect(&mut self) {
        self.client = None;
    }

    fn endpoint(&self) -> &LocalApiEndpoint {
        self.endpoint.as_ref().expect("local API was discovered")
    }

    pub fn client(&mut self) -> &mut LocalApiClient {
        self.client.as_mut().expect("connected to the local API")
    }

    fn peer(&self) -> &Peer {
        self.peer.as_ref().expect("peer daemon was started")
    }
}

pub fn ok<T>(result: Result<T, LocalApiError>) -> T {
    result.unwrap_or_else(|error| panic!("{error}"))
}

fn new_title() -> String {
    format!("{CONTENT_MARKER}-{}", uuid::Uuid::new_v4().simple())
}

pub(crate) fn project_id(world: &DaemonWorld) -> String {
    world.project_id.clone().expect("project configured")
}

/// Accept a change to `task_id` in `project_id`.
fn task_change(
    project_id: &str,
    task_id: &str,
) -> impl Fn(&WsEventPayload) -> Option<TaskChangedPayload> {
    move |event| {
        projected::<TaskChangedPayload>(event, "task-changed-event")
            .filter(|change| change.scope.project_id == project_id && change.task_id == task_id)
    }
}

async fn assert_credential_rejected(endpoint: &LocalApiEndpoint, credential: &LocalApiEndpoint) {
    match LocalApiClient::connect(&endpoint.with_credential_of(credential)).await {
        Err(LocalApiError::Unauthorized { code }) => assert_eq!(code, "unauthorized"),
        Err(error) => panic!("expected an authentication failure: {error}"),
        Ok(_) => panic!("the daemon accepted a foreign credential"),
    }
}

async fn assert_unreachable(endpoint: &LocalApiEndpoint) {
    match LocalApiClient::connect(endpoint).await {
        Err(LocalApiError::Connect(_)) => {}
        Err(error) => panic!("expected no listener: {error}"),
        Ok(_) => panic!("{endpoint:?} still accepts its credential"),
    }
}

#[given("a daemon with local API access")]
pub async fn daemon_with_local_api(world: &mut DaemonWorld) {
    world.daemon_has_account_token = true;
    configured_daemon_environment(world).await;
}

#[given("a peer daemon with its own home and project")]
pub async fn peer_daemon(world: &mut DaemonWorld) {
    let project_id = create_project(world).await;
    let (daemon_id, enrollment_token) = create_daemon(world).await;
    world
        .start_peer_daemon(&daemon_id, &enrollment_token, &[(&project_id, "/app")])
        .await;
    let daemon = world.peer_daemon.as_ref().expect("peer daemon started");
    let peer = Peer {
        daemon_id,
        project_id,
        home: daemon.home().to_path_buf(),
        endpoint: ok(daemon.local_api_endpoint().await),
    };
    world.local_api.endpoint = Some(ok(world.standalone_daemon().local_api_endpoint().await));
    world.local_api.peer = Some(peer);
}

#[when("I connect to the local API")]
pub async fn connect(world: &mut DaemonWorld) {
    let endpoint = ok(world.standalone_daemon().local_api_endpoint().await);
    world.local_api.client = Some(ok(LocalApiClient::connect(&endpoint).await));
    world.local_api.endpoint = Some(endpoint);
}

#[then("the local API acknowledges the running daemon")]
pub async fn acknowledges_daemon(world: &mut DaemonWorld) {
    let endpoint = world.local_api.endpoint();
    let expected = (endpoint.boot_epoch(), endpoint.protocol_version());
    assert_eq!(world.local_api.client().session(), expected);
}

#[then("every local API subscription is acknowledged")]
pub async fn subscriptions_acknowledged(world: &mut DaemonWorld) {
    let client = world.local_api.client();
    for topic in [WsTopic::Chat, WsTopic::WorkflowHost] {
        ok(client.subscribe(topic).await);
    }
    ok(client.subscribe_realtime().await);
}

#[when("I subscribe to realtime changes")]
pub async fn subscribe_realtime(world: &mut DaemonWorld) {
    ok(world.local_api.client().subscribe_realtime().await);
}

#[when("I create two tasks with overlapping local API requests")]
pub async fn create_overlapping(world: &mut DaemonWorld) {
    for _ in 0..2 {
        let title = new_title();
        let request = LocalServerRequest::CreateTask {
            request: CreateTaskRequest {
                title: title.clone(),
                ..Default::default()
            },
        };
        let id = ok(world.local_api.client().send_rpc(request).await);
        world.local_api.requests.push((id, title));
    }
}

#[then("each reply answers its own request when read in reverse order")]
pub async fn replies_in_reverse(world: &mut DaemonWorld) {
    let client = world.local_api.client();
    let session = ok(client.send_rpc(LocalServerRequest::SessionInfo).await);
    assert!(matches!(
        ok(client.reply(session).await),
        LocalServerResult::SessionInfo(_)
    ));
    while let Some((id, title)) = world.local_api.requests.pop() {
        let LocalServerResult::TaskId(task_id) = ok(world.local_api.client().reply(id).await)
        else {
            panic!("task creation did not return a task ID");
        };
        world.created_task_ids.push(task_id.clone());
        world.local_api.tasks.push((task_id, title));
    }
}

#[then("the task events arrive in between later replies")]
pub async fn events_between_replies(world: &mut DaemonWorld) {
    let project_id = project_id(world);
    let tasks = world.local_api.tasks.clone();
    let client = world.local_api.client();
    let deadline = Instant::now() + EVENT_LIMIT;
    // Only replies are awaited here, so the events must be buffered on the way.
    while !tasks
        .iter()
        .all(|(task_id, _)| client.has_buffered_event(task_change(&project_id, task_id)))
    {
        assert!(
            Instant::now() < deadline,
            "task events were not buffered within {EVENT_LIMIT:?}"
        );
        ok(client.rpc(LocalServerRequest::Health).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for (task_id, title) in &tasks {
        let change = ok(client
            .wait_for_event(
                &format!("task-changed-event for {task_id}"),
                EVENT_LIMIT,
                task_change(&project_id, task_id),
            )
            .await);
        assert_eq!(change.task.map(|task| task.title), Some(title.clone()));
    }
}

#[then("each created task has exactly the title its request sent")]
pub async fn tasks_persisted(world: &mut DaemonWorld) {
    for (task_id, title) in world.local_api.tasks.clone() {
        let task = world
            .run_vtb_json(&["show", &task_id])
            .await
            .expect("vtb show JSON");
        assert_eq!(task["title"], title, "title of {task_id}");
    }
}

#[when("I create a task and wait for its event")]
#[then("I create a task and wait for its event")]
pub async fn create_task_and_wait(world: &mut DaemonWorld) {
    let task_id = crate::steps::hierarchy::create_task(world, &new_title(), None).await;
    let project_id = project_id(world);
    ok(world
        .local_api
        .client()
        .wait_for_event(
            &format!("task-changed-event for {task_id}"),
            EVENT_LIMIT,
            task_change(&project_id, &task_id),
        )
        .await);
}

#[when(expr = "I wait {int} seconds for an event that never comes")]
pub async fn wait_for_missing_event(world: &mut DaemonWorld, seconds: u64) {
    let project_id = project_id(world);
    let missing = uuid::Uuid::new_v4().to_string();
    let limit = Duration::from_secs(seconds);
    let started = Instant::now();
    let result = world
        .local_api
        .client()
        .wait_for_event(
            "task-changed-event for a missing task",
            limit,
            task_change(&project_id, &missing),
        )
        .await;
    let error = result.expect_err("an event arrived for a task that does not exist");
    world.local_api.failed_wait = Some((error, started.elapsed()));
}

#[then("the wait fails on time and names the frames it saw")]
pub async fn wait_failed_on_time(world: &mut DaemonWorld) {
    let (error, elapsed) = world.local_api.failed_wait.as_ref().expect("a wait failed");
    let LocalApiError::Timeout { limit, frames, .. } = error else {
        panic!("expected a timeout: {error}");
    };
    assert!(
        *elapsed >= *limit && *elapsed < *limit + Duration::from_secs(2),
        "a {limit:?} wait took {elapsed:?}"
    );
    for expected in [
        "auth_ok",
        "subscribed realtime",
        "event realtime projected task-changed-event",
    ] {
        assert!(
            frames.iter().any(|frame| frame == expected),
            "{expected:?} is missing from {frames:#?}"
        );
    }
}

#[then("the failure contains no credential or task content")]
pub async fn failure_is_redacted(world: &mut DaemonWorld) {
    let (error, _) = world.local_api.failed_wait.as_ref().expect("a wait failed");
    let endpoint = world.local_api.endpoint();
    for text in [
        format!("{error}"),
        format!("{error:?}"),
        format!("{endpoint:?}"),
        world.daemon_log(),
    ] {
        assert!(!endpoint.is_leaked_by(&text), "local API credential leaked");
        assert!(!text.contains(&world.sacrum_token), "account token leaked");
    }
    assert!(!format!("{error:?}").contains(CONTENT_MARKER));
}

#[then("the earlier connection is closed")]
pub async fn earlier_connection_closed(world: &mut DaemonWorld) {
    ok(world
        .local_api
        .client()
        .wait_closed(Duration::from_secs(5))
        .await);
}

#[then("the earlier endpoint is unreachable")]
pub async fn earlier_endpoint_unreachable(world: &mut DaemonWorld) {
    assert_unreachable(world.local_api.endpoint()).await;
}

#[then("the restarted daemon rejects the earlier credential")]
pub async fn restarted_rejects_earlier(world: &mut DaemonWorld) {
    let current = ok(world.standalone_daemon().local_api_endpoint().await);
    let earlier = world.local_api.endpoint();
    assert_ne!(current.boot_epoch(), earlier.boot_epoch());
    assert_credential_rejected(&current, earlier).await;
}

#[then("each daemon rejects the other's credential")]
pub async fn credentials_are_separate(world: &mut DaemonWorld) {
    let first = world.local_api.endpoint();
    let peer = &world.local_api.peer().endpoint;
    assert_credential_rejected(first, peer).await;
    assert_credential_rejected(peer, first).await;
}

#[then("each daemon serves only its own project and identity")]
pub async fn projects_are_separate(world: &mut DaemonWorld) {
    let peer = world.local_api.peer();
    let daemon_id = world.daemon_id.clone().expect("daemon was enrolled");
    for (endpoint, project_id, daemon_id) in [
        (world.local_api.endpoint(), project_id(world), daemon_id),
        (
            &peer.endpoint,
            peer.project_id.clone(),
            peer.daemon_id.clone(),
        ),
    ] {
        let mut client = ok(LocalApiClient::connect(endpoint).await);
        let LocalServerResult::Projects(projects) =
            ok(client.rpc(LocalServerRequest::ListProjects).await)
        else {
            panic!("ListProjects did not return projects");
        };
        let ids: Vec<_> = projects.iter().map(|project| &project.project_id).collect();
        assert_eq!(ids, [&project_id]);
        let LocalServerResult::SessionInfo(session) =
            ok(client.rpc(LocalServerRequest::SessionInfo).await)
        else {
            panic!("SessionInfo did not return a session");
        };
        assert_eq!(session.active_project_id, Some(project_id));
        assert_eq!(session.workflow_daemon_id, Some(daemon_id));
    }
}

#[when("I remove the peer daemon")]
pub async fn remove_peer(world: &mut DaemonWorld) {
    let mut peer = world.peer_daemon.take().expect("peer daemon started");
    peer.stop().await;
}

#[then("the peer's home and endpoint are gone")]
pub async fn peer_is_gone(world: &mut DaemonWorld) {
    let peer = world.local_api.peer();
    assert!(!peer.home.exists(), "the peer's home was left behind");
    assert_unreachable(&peer.endpoint).await;
}

#[then("the first daemon still answers")]
pub async fn first_still_answers(world: &mut DaemonWorld) {
    assert!(world.standalone_daemon().home().exists());
    let mut client = ok(LocalApiClient::connect(world.local_api.endpoint()).await);
    assert!(matches!(
        ok(client.rpc(LocalServerRequest::Health).await),
        LocalServerResult::Health(_)
    ));
}
