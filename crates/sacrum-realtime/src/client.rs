//! Tauri-free Phoenix `accounts:me` realtime client driven by
//! [`RealtimeStateMachine`] and built directly on [`PhoenixSocket`].

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde_json::json;
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;
use vertebrae_sacrum_client::client::connection_identity;

use crate::phoenix::{
    INITIAL_RECONNECT_DELAY, MAX_RECONNECT_DELAY, PhoenixMessage, PhoenixSocket, WsReader,
    read_message,
};
use crate::projections::{ChannelEffect, ProjectedEvent, project_phoenix_message};
use crate::state_machine::{
    InFlightFrame, RealtimeEffect, RealtimeEventInput, RealtimePhase, RealtimeStateMachine,
    TraceObservation,
};
use crate::types::CatalogEvent;

const JOIN_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);
const ACCOUNTS_TOPIC: &str = "accounts:me";
const BROADCAST_CAPACITY: usize = 512;
const DEFAULT_MAX_BACKOFF_STEPS: u64 = 9;

/// WebSocket connection state exposed to local clients and GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}

impl ConnectionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
        }
    }
}

/// Multiplexed realtime updates emitted by [`AccountRealtimeClient`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RealtimeUpdate {
    StateChanged {
        generation: u64,
        state: ConnectionState,
    },
    /// Emitted whenever a previously joined connection disconnects and
    /// subsequently rejoins, signalling consumers to resync missed state.
    ResyncRequired {
        generation: u64,
        connection_id: String,
    },
    Projected {
        generation: u64,
        event: ProjectedEvent,
    },
    Catalog {
        generation: u64,
        connection_id: String,
        event: CatalogEvent,
    },
}

/// Configuration for backoff timing and TLA+ trace recording.
#[derive(Debug, Clone, Copy)]
pub struct ClientOptions {
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
    pub max_backoff_steps: u64,
    pub join_reply_timeout: Duration,
    pub record_trace: bool,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            initial_backoff: INITIAL_RECONNECT_DELAY,
            max_backoff: MAX_RECONNECT_DELAY,
            max_backoff_steps: DEFAULT_MAX_BACKOFF_STEPS,
            join_reply_timeout: JOIN_REPLY_TIMEOUT,
            record_trace: false,
        }
    }
}

fn backoff_delay(step: u64, initial: Duration, max: Duration) -> Duration {
    let shift = step.saturating_sub(1).min(30) as u32;
    let factor = 1_u32.checked_shl(shift).unwrap_or(u32::MAX);
    initial.saturating_mul(factor).min(max)
}

#[derive(Clone)]
struct Coordinator {
    machine: Arc<StdMutex<RealtimeStateMachine>>,
    updates: broadcast::Sender<RealtimeUpdate>,
}

impl Coordinator {
    fn new(options: ClientOptions) -> Self {
        let machine = if options.record_trace {
            RealtimeStateMachine::with_trace_recording(options.max_backoff_steps)
        } else {
            RealtimeStateMachine::new(options.max_backoff_steps)
        };
        let (updates, _) = broadcast::channel(BROADCAST_CAPACITY);
        Self {
            machine: Arc::new(StdMutex::new(machine)),
            updates,
        }
    }

    fn apply(&self, event: RealtimeEventInput) -> (u64, RealtimePhase, Vec<RealtimeEffect>) {
        let mut guard = self
            .machine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let effects = guard.apply(event);
        let state = guard.state();
        (state.current_gen, state.phase, effects)
    }

    fn current_gen(&self) -> u64 {
        self.machine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state()
            .current_gen
    }

    fn connection_state(&self) -> ConnectionState {
        let guard = self
            .machine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = guard.state();
        match state.phase {
            RealtimePhase::Disconnected => ConnectionState::Disconnected,
            RealtimePhase::Connecting | RealtimePhase::Joining => {
                if state.needs_resync || state.backoff > 0 {
                    ConnectionState::Reconnecting
                } else {
                    ConnectionState::Connecting
                }
            }
            RealtimePhase::Joined => ConnectionState::Connected,
            RealtimePhase::Reconnecting | RealtimePhase::SwitchingProject => {
                ConnectionState::Reconnecting
            }
        }
    }

    fn trace(&self) -> Vec<TraceObservation> {
        self.machine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .trace()
            .to_vec()
    }

    fn publish_if_current(&self, generation: u64, update: RealtimeUpdate) {
        if self.current_gen() == generation {
            let _ = self.updates.send(update);
        }
    }

    fn publish_state(&self, generation: u64, state: ConnectionState) {
        self.publish_if_current(
            generation,
            RealtimeUpdate::StateChanged { generation, state },
        );
    }

    /// Gate an incoming frame through `RealtimeStateMachine`, dropping any
    /// frame from a stale generation (`frame.generation < current_gen`).
    fn gate_frame(&self, frame: InFlightFrame) -> bool {
        let mut guard = self
            .machine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = guard.state();
        let is_current_joined = state.phase == RealtimePhase::Joined
            && state.current_gen == frame.generation
            && state.active_project.as_deref() == Some(frame.project.as_str());
        if is_current_joined {
            guard.apply(RealtimeEventInput::ServerSendFrame);
        }
        let effects = if guard.state().phase == RealtimePhase::Joined {
            guard.apply(RealtimeEventInput::ReceiveFrame(frame))
        } else {
            guard.apply(RealtimeEventInput::DropStaleFrame(frame))
        };
        effects
            .iter()
            .any(|effect| matches!(effect, RealtimeEffect::DeliverFrame(_)))
    }
}

/// Tauri-free Sacrum account realtime client.
///
/// Driven by [`RealtimeStateMachine`] over a single [`PhoenixSocket`] transport
/// and broadcasting typed updates to all subscribers.
pub struct AccountRealtimeClient {
    coordinator: Coordinator,
    options: ClientOptions,
    actor: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
    base_url: String,
    api_token: String,
    target_label: Option<String>,
}

impl AccountRealtimeClient {
    pub fn new(base_url: String, api_token: String) -> Self {
        Self::with_options(base_url, api_token, ClientOptions::default())
    }

    pub fn with_options(base_url: String, api_token: String, options: ClientOptions) -> Self {
        Self {
            coordinator: Coordinator::new(options),
            options,
            actor: None,
            base_url,
            api_token,
            target_label: None,
        }
    }

    pub fn disconnected() -> Self {
        Self::new(String::new(), String::new())
    }

    /// Override the logical project/target label used by `RealtimeStateMachine`
    /// (useful for conformance tests matching finite TLA+ `Projects` sets).
    pub fn with_target_label(mut self, label: impl Into<String>) -> Self {
        self.target_label = Some(label.into());
        self
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RealtimeUpdate> {
        self.coordinator.updates.subscribe()
    }

    pub fn generation(&self) -> u64 {
        self.coordinator.current_gen()
    }

    pub fn trace(&self) -> Vec<TraceObservation> {
        self.coordinator.trace()
    }

    pub fn has_backend(&self, base_url: &str, api_token: &str) -> bool {
        self.base_url == base_url && self.api_token == api_token
    }

    pub fn is_running(&self) -> bool {
        self.actor.is_some()
    }

    pub async fn get_state(&self) -> ConnectionState {
        self.coordinator.connection_state()
    }

    fn effective_label(&self) -> String {
        self.target_label
            .clone()
            .unwrap_or_else(|| connection_identity(&self.base_url, &self.api_token))
    }

    pub fn connect(&mut self) {
        let handle = tokio::runtime::Handle::current();
        self.connect_on(&handle);
    }

    /// Connect using an explicit Tokio runtime handle so synchronous callers
    /// (such as a GUI main thread outside an entered runtime) never panic.
    pub fn connect_on(&mut self, handle: &tokio::runtime::Handle) {
        if self.is_running() || self.base_url.is_empty() || self.api_token.is_empty() {
            return;
        }
        let label = self.effective_label();
        let (generation, phase, _) = self
            .coordinator
            .apply(RealtimeEventInput::Connect { project: label });
        if phase != RealtimePhase::Connecting {
            return;
        }
        self.spawn_actor_on(generation, handle);
    }

    /// Switch to a new backend/credentials in place, advancing generation once
    /// via `RealtimeStateMachine` (`SwitchProject -> CompleteSwitch`) so any
    /// late frame from the retired socket is dropped.
    pub async fn switch_backend(&mut self, base_url: String, api_token: String) {
        let label = connection_identity(&base_url, &api_token);
        self.switch_backend_with_label(base_url, api_token, label)
            .await;
    }

    pub async fn switch_backend_with_label(
        &mut self,
        base_url: String,
        api_token: String,
        label: impl Into<String>,
    ) {
        let label = label.into();
        if self.has_backend(&base_url, &api_token) && self.is_running() {
            return;
        }
        if base_url.is_empty() || api_token.is_empty() {
            self.shutdown().await;
            self.base_url.clear();
            self.api_token.clear();
            self.target_label = None;
            return;
        }
        if !self.is_running() {
            self.base_url = base_url;
            self.api_token = api_token;
            self.target_label = Some(label);
            self.connect();
            return;
        }

        let (next_gen, _, _) = self.coordinator.apply(RealtimeEventInput::SwitchProject {
            project: label.clone(),
        });
        self.coordinator
            .publish_state(next_gen, ConnectionState::Reconnecting);
        self.stop_actor().await;

        self.base_url = base_url;
        self.api_token = api_token;
        self.target_label = Some(label);

        let (generation, phase, _) = self.coordinator.apply(RealtimeEventInput::CompleteSwitch);
        if phase == RealtimePhase::Connecting {
            self.spawn_actor(generation);
        }
    }

    /// Submit a raw Phoenix message tagged with a specific generation through
    /// the production generation gate. Returns `true` if delivered, `false` if
    /// dropped as stale.
    pub fn ingest_message_for_generation(
        &self,
        generation: u64,
        project: &str,
        connection_id: &str,
        msg: PhoenixMessage,
    ) -> bool {
        let frame = InFlightFrame {
            generation,
            project: project.to_owned(),
        };
        if !self.coordinator.gate_frame(frame) {
            return false;
        }
        publish_projected_message(&self.coordinator, generation, connection_id, msg);
        true
    }

    /// Record that a server frame is in flight for the current joined socket
    /// (used by tests to exercise late cross-project frame delivery).
    pub fn note_server_frame_in_flight(&self) {
        self.coordinator.apply(RealtimeEventInput::ServerSendFrame);
    }

    pub async fn shutdown(&mut self) {
        self.stop_actor().await;
        let (generation, _, _) = self.coordinator.apply(RealtimeEventInput::Shutdown);
        self.coordinator
            .publish_state(generation, ConnectionState::Disconnected);
    }

    async fn stop_actor(&mut self) {
        if let Some((stop, mut task)) = self.actor.take() {
            let _ = stop.send(());
            if tokio::time::timeout(SHUTDOWN_TIMEOUT, &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
    }

    fn spawn_actor(&mut self, initial_generation: u64) {
        let handle = tokio::runtime::Handle::current();
        self.spawn_actor_on(initial_generation, &handle);
    }

    fn spawn_actor_on(&mut self, initial_generation: u64, handle: &tokio::runtime::Handle) {
        let (stop, shutdown) = oneshot::channel();
        let params = ActorParams {
            base_url: self.base_url.clone(),
            api_token: self.api_token.clone(),
            project_label: self.effective_label(),
            initial_generation,
            coordinator: self.coordinator.clone(),
            options: self.options,
        };
        self.actor = Some((stop, handle.spawn(run_actor(params, shutdown))));
    }
}

struct ActorParams {
    base_url: String,
    api_token: String,
    project_label: String,
    initial_generation: u64,
    coordinator: Coordinator,
    options: ClientOptions,
}

enum AttemptOutcome {
    Retry(u64),
    Stopped,
}

async fn run_actor(params: ActorParams, mut shutdown: oneshot::Receiver<()>) {
    let mut generation = params.initial_generation;
    loop {
        if params.coordinator.current_gen() != generation {
            break;
        }
        let state = params.coordinator.connection_state();
        params.coordinator.publish_state(generation, state);

        match run_attempt(&params, generation, &mut shutdown).await {
            AttemptOutcome::Stopped => break,
            AttemptOutcome::Retry(backoff_step) => {
                if params.coordinator.current_gen() != generation {
                    break;
                }
                params
                    .coordinator
                    .publish_state(generation, ConnectionState::Reconnecting);
                let delay = backoff_delay(
                    backoff_step,
                    params.options.initial_backoff,
                    params.options.max_backoff,
                );
                tokio::select! {
                    () = tokio::time::sleep(delay) => {
                        if params.coordinator.current_gen() != generation {
                            break;
                        }
                        let (next_gen, phase, _) =
                            params.coordinator.apply(RealtimeEventInput::RetryConnect);
                        if phase != RealtimePhase::Connecting {
                            break;
                        }
                        generation = next_gen;
                    }
                    _ = &mut shutdown => break,
                }
            }
        }
    }
}

async fn run_attempt(
    params: &ActorParams,
    generation: u64,
    shutdown: &mut oneshot::Receiver<()>,
) -> AttemptOutcome {
    let (socket, mut reader) = match open_and_join(params, generation, shutdown).await {
        Ok(ready) => ready,
        Err(outcome) => return outcome,
    };

    if params.coordinator.current_gen() != generation {
        let _ = socket.leave_topic(ACCOUNTS_TOPIC).await;
        socket.close().await;
        return AttemptOutcome::Stopped;
    }

    let connection_id = connection_identity(&params.base_url, &params.api_token);
    emit_join_ack(&params.coordinator, generation, &connection_id);

    let outcome = serve_joined(params, generation, &connection_id, &mut reader, shutdown).await;
    if matches!(outcome, AttemptOutcome::Stopped) {
        let _ = socket.leave_topic(ACCOUNTS_TOPIC).await;
    }
    socket.close().await;
    outcome
}

async fn open_and_join(
    params: &ActorParams,
    generation: u64,
    shutdown: &mut oneshot::Receiver<()>,
) -> Result<(PhoenixSocket, WsReader), AttemptOutcome> {
    let socket = tokio::select! {
        _ = &mut *shutdown => return Err(AttemptOutcome::Stopped),
        result = PhoenixSocket::connect_account(&params.base_url, &params.api_token) => match result {
            Ok(socket) => socket,
            Err(error) => {
                tracing::warn!("[WebSocket] Connection failed: {error}");
                return Err(record_failure(&params.coordinator, generation, RealtimeEventInput::OpenFailed));
            }
        }
    };

    if params.coordinator.current_gen() != generation {
        socket.close().await;
        return Err(AttemptOutcome::Stopped);
    }

    params.coordinator.apply(RealtimeEventInput::SocketOpened);
    let join_ref = match socket
        .join_topic(ACCOUNTS_TOPIC, json!({"token": params.api_token}))
        .await
    {
        Ok((join_ref, _msg_ref)) => join_ref,
        Err(error) => {
            tracing::warn!("[WebSocket] Join send failed: {error}");
            socket.close().await;
            return Err(record_failure(
                &params.coordinator,
                generation,
                RealtimeEventInput::JoinFailed,
            ));
        }
    };

    let Some(mut reader) = socket.take_reader().await else {
        socket.close().await;
        return Err(record_failure(
            &params.coordinator,
            generation,
            RealtimeEventInput::JoinFailed,
        ));
    };

    match wait_for_join_ack(&params.options, &mut reader, &join_ref, shutdown).await {
        JoinOutcome::Stopped => {
            socket.close().await;
            Err(AttemptOutcome::Stopped)
        }
        JoinOutcome::Failed(reason) => {
            tracing::warn!("[WebSocket] Join failed: {reason}");
            socket.close().await;
            Err(record_failure(
                &params.coordinator,
                generation,
                RealtimeEventInput::JoinFailed,
            ))
        }
        JoinOutcome::Joined => Ok((socket, reader)),
    }
}

fn emit_join_ack(coordinator: &Coordinator, generation: u64, connection_id: &str) {
    let (_, _, effects) = coordinator.apply(RealtimeEventInput::JoinAck);
    coordinator.publish_state(generation, ConnectionState::Connected);
    if effects
        .iter()
        .any(|effect| matches!(effect, RealtimeEffect::EmitResync { .. }))
    {
        coordinator.publish_if_current(
            generation,
            RealtimeUpdate::ResyncRequired {
                generation,
                connection_id: connection_id.to_owned(),
            },
        );
    }
}

fn record_failure(
    coordinator: &Coordinator,
    generation: u64,
    event: RealtimeEventInput,
) -> AttemptOutcome {
    if coordinator.current_gen() != generation {
        return AttemptOutcome::Stopped;
    }
    let (_, _, effects) = coordinator.apply(event);
    let backoff_step = effects
        .into_iter()
        .find_map(|effect| match effect {
            RealtimeEffect::ScheduleReconnect { backoff_step } => Some(backoff_step),
            RealtimeEffect::OpenSocket { .. }
            | RealtimeEffect::SendJoin { .. }
            | RealtimeEffect::DeliverFrame(_)
            | RealtimeEffect::DropFrame(_)
            | RealtimeEffect::EmitResync { .. }
            | RealtimeEffect::CloseSocket => None,
        })
        .unwrap_or(1);
    AttemptOutcome::Retry(backoff_step)
}

enum JoinOutcome {
    Joined,
    Failed(String),
    Stopped,
}

async fn wait_for_join_ack(
    options: &ClientOptions,
    reader: &mut WsReader,
    expected_join_ref: &str,
    shutdown: &mut oneshot::Receiver<()>,
) -> JoinOutcome {
    let deadline = tokio::time::sleep(options.join_reply_timeout);
    tokio::pin!(deadline);

    loop {
        let msg = tokio::select! {
            biased;
            _ = &mut *shutdown => return JoinOutcome::Stopped,
            () = &mut deadline => return JoinOutcome::Failed("join reply timed out".into()),
            result = read_message(reader) => match result {
                Ok(msg) => msg,
                Err(error) => return JoinOutcome::Failed(error.to_string()),
            }
        };
        if msg.topic != ACCOUNTS_TOPIC || msg.join_ref.as_deref() != Some(expected_join_ref) {
            continue;
        }
        match msg.event.as_str() {
            "phx_error" | "phx_close" => return JoinOutcome::Failed("channel closed".into()),
            "phx_reply" => match msg.payload["status"].as_str() {
                Some("ok") => return JoinOutcome::Joined,
                Some(other) => return JoinOutcome::Failed(format!("join rejected: {other}")),
                None => {}
            },
            _ => {}
        }
    }
}

async fn serve_joined(
    params: &ActorParams,
    generation: u64,
    connection_id: &str,
    reader: &mut WsReader,
    shutdown: &mut oneshot::Receiver<()>,
) -> AttemptOutcome {
    loop {
        if params.coordinator.current_gen() != generation {
            return AttemptOutcome::Stopped;
        }
        let msg = tokio::select! {
            biased;
            _ = &mut *shutdown => return AttemptOutcome::Stopped,
            result = read_message(reader) => match result {
                Ok(msg) => msg,
                Err(error) => {
                    tracing::warn!("[WebSocket] Connection lost: {error}");
                    return record_failure(
                        &params.coordinator,
                        generation,
                        RealtimeEventInput::Disconnect,
                    );
                }
            }
        };

        if msg.topic == ACCOUNTS_TOPIC && matches!(msg.event.as_str(), "phx_close" | "phx_error") {
            return record_failure(
                &params.coordinator,
                generation,
                RealtimeEventInput::Disconnect,
            );
        }

        let frame = InFlightFrame {
            generation,
            project: params.project_label.clone(),
        };
        if !params.coordinator.gate_frame(frame) {
            return AttemptOutcome::Stopped;
        }
        publish_projected_message(&params.coordinator, generation, connection_id, msg);
    }
}

fn publish_projected_message(
    coordinator: &Coordinator,
    generation: u64,
    connection_id: &str,
    msg: PhoenixMessage,
) {
    match project_phoenix_message(msg, connection_id) {
        Ok(ChannelEffect::Catalog(event)) => {
            coordinator.publish_if_current(
                generation,
                RealtimeUpdate::Catalog {
                    generation,
                    connection_id: connection_id.to_owned(),
                    event,
                },
            );
        }
        Ok(ChannelEffect::Emit(event)) => {
            coordinator
                .publish_if_current(generation, RealtimeUpdate::Projected { generation, event });
        }
        Ok(
            ChannelEffect::Ignore
            | ChannelEffect::Joined
            | ChannelEffect::Heartbeat
            | ChannelEffect::Close,
        ) => {}
        Err(error) => tracing::warn!("[WebSocket] Invalid event: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{SinkExt, StreamExt};
    use tokio::net::TcpListener;
    use tokio::time::timeout;
    use tokio_tungstenite::tungstenite::Message;

    fn fast_options() -> ClientOptions {
        ClientOptions {
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
            max_backoff_steps: 2,
            join_reply_timeout: Duration::from_secs(2),
            record_trace: true,
        }
    }

    #[test]
    fn connect_on_succeeds_from_non_tokio_thread() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let handle = runtime.handle().clone();

        // Spawn from a plain OS thread with no entered Tokio runtime context.
        let mut client = std::thread::spawn(move || {
            let mut client =
                AccountRealtimeClient::new("http://127.0.0.1:9".into(), "token".into());
            client.connect_on(&handle);
            assert!(client.is_running());
            assert_eq!(client.generation(), 1);
            client
        })
        .join()
        .unwrap();

        runtime.block_on(client.shutdown());
        assert!(!client.is_running());
    }

    #[test]
    fn backoff_delay_doubles_and_caps() {
        let initial = Duration::from_millis(100);
        let max = Duration::from_secs(30);
        assert_eq!(backoff_delay(1, initial, max), Duration::from_millis(100));
        assert_eq!(backoff_delay(2, initial, max), Duration::from_millis(200));
        assert_eq!(backoff_delay(3, initial, max), Duration::from_millis(400));
        assert_eq!(backoff_delay(10, initial, max), max);
    }

    #[tokio::test]
    async fn disconnect_reconnect_increments_generation_and_emits_resync() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = AccountRealtimeClient::with_options(
            format!("http://{}", listener.local_addr().unwrap()),
            "token".into(),
            fast_options(),
        )
        .with_target_label("projA");
        let mut rx = client.subscribe();
        client.connect();
        assert_eq!(client.generation(), 1);

        timeout(Duration::from_secs(8), async {
            for attempt in 0..2_u64 {
                let expected_gen = attempt + 1;
                let (stream, _) = listener.accept().await.unwrap();
                let mut peer = tokio_tungstenite::accept_async(stream).await.unwrap();
                let join: serde_json::Value =
                    serde_json::from_str(&peer.next().await.unwrap().unwrap().into_text().unwrap())
                        .unwrap();
                assert_eq!(join[2], "accounts:me");
                assert_eq!(join[3], "phx_join");
                let reply = json!([join[0], join[1], join[2], "phx_reply", {"status": "ok"}]);
                peer.send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();

                let mut saw_connected = false;
                let mut saw_resync = false;
                while !saw_connected || (attempt == 1 && !saw_resync) {
                    match rx.recv().await.unwrap() {
                        RealtimeUpdate::StateChanged {
                            generation,
                            state: ConnectionState::Connected,
                        } => {
                            assert_eq!(generation, expected_gen);
                            saw_connected = true;
                        }
                        RealtimeUpdate::ResyncRequired { generation, .. } => {
                            assert_eq!(generation, expected_gen);
                            saw_resync = true;
                        }
                        _ => {}
                    }
                }
                assert_eq!(saw_resync, attempt == 1);
                assert_eq!(client.generation(), expected_gen);

                if attempt == 0 {
                    let close = json!([join[0], null, join[2], "phx_close", {}]);
                    peer.send(Message::Text(close.to_string().into()))
                        .await
                        .unwrap();
                } else {
                    client.shutdown().await;
                    let leave: serde_json::Value = serde_json::from_str(
                        &peer.next().await.unwrap().unwrap().into_text().unwrap(),
                    )
                    .unwrap();
                    assert_eq!(leave[0], join[0]);
                    assert_eq!(leave[3], "phx_leave");
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(client.get_state().await, ConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn initial_join_failure_does_not_emit_spurious_resync() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = AccountRealtimeClient::with_options(
            format!("http://{}", listener.local_addr().unwrap()),
            "token".into(),
            fast_options(),
        )
        .with_target_label("projA");
        let mut rx = client.subscribe();
        client.connect();

        timeout(Duration::from_secs(8), async {
            // Attempt 1: reject phx_join
            let (stream1, _) = listener.accept().await.unwrap();
            let mut peer1 = tokio_tungstenite::accept_async(stream1).await.unwrap();
            let join1: serde_json::Value =
                serde_json::from_str(&peer1.next().await.unwrap().unwrap().into_text().unwrap())
                    .unwrap();
            let err_reply = json!([join1[0], join1[1], join1[2], "phx_reply", {"status": "error"}]);
            peer1
                .send(Message::Text(err_reply.to_string().into()))
                .await
                .unwrap();

            // Attempt 2: accept phx_join
            let (stream2, _) = listener.accept().await.unwrap();
            let mut peer2 = tokio_tungstenite::accept_async(stream2).await.unwrap();
            let join2: serde_json::Value =
                serde_json::from_str(&peer2.next().await.unwrap().unwrap().into_text().unwrap())
                    .unwrap();
            let ok_reply = json!([join2[0], join2[1], join2[2], "phx_reply", {"status": "ok"}]);
            peer2
                .send(Message::Text(ok_reply.to_string().into()))
                .await
                .unwrap();

            loop {
                match rx.recv().await.unwrap() {
                    RealtimeUpdate::ResyncRequired { .. } => {
                        panic!("spurious ResyncRequired emitted after initial JoinFailed");
                    }
                    RealtimeUpdate::StateChanged {
                        generation,
                        state: ConnectionState::Connected,
                    } => {
                        assert_eq!(generation, 2);
                        break;
                    }
                    _ => {}
                }
            }
            client.shutdown().await;
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn switch_backend_bumps_generation_once_and_drops_stale_frames() {
        let listener_a = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let listener_b = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_a = format!("http://{}", listener_a.local_addr().unwrap());
        let url_b = format!("http://{}", listener_b.local_addr().unwrap());

        let mut client = AccountRealtimeClient::with_options(url_a, "tok_a".into(), fast_options())
            .with_target_label("projA");
        let mut rx = client.subscribe();
        client.connect();

        timeout(Duration::from_secs(8), async {
            let (stream_a, _) = listener_a.accept().await.unwrap();
            let mut peer_a = tokio_tungstenite::accept_async(stream_a).await.unwrap();
            let join_a: serde_json::Value =
                serde_json::from_str(&peer_a.next().await.unwrap().unwrap().into_text().unwrap())
                    .unwrap();
            let reply_a = json!([join_a[0], join_a[1], join_a[2], "phx_reply", {"status": "ok"}]);
            peer_a
                .send(Message::Text(reply_a.to_string().into()))
                .await
                .unwrap();
            while !matches!(
                rx.recv().await.unwrap(),
                RealtimeUpdate::StateChanged {
                    generation: 1,
                    state: ConnectionState::Connected
                }
            ) {}
            assert_eq!(client.generation(), 1);

            // Simulate a frame sent on projA before the switch completes.
            client.note_server_frame_in_flight();

            // Switch to projB — generation must advance monotonically from 1 -> 2 (not 3).
            client
                .switch_backend_with_label(url_b, "tok_b".into(), "projB")
                .await;
            assert_eq!(client.generation(), 2);

            let (stream_b, _) = listener_b.accept().await.unwrap();
            let mut peer_b = tokio_tungstenite::accept_async(stream_b).await.unwrap();
            let join_b: serde_json::Value =
                serde_json::from_str(&peer_b.next().await.unwrap().unwrap().into_text().unwrap())
                    .unwrap();
            let reply_b = json!([join_b[0], join_b[1], join_b[2], "phx_reply", {"status": "ok"}]);
            peer_b
                .send(Message::Text(reply_b.to_string().into()))
                .await
                .unwrap();
            while !matches!(
                rx.recv().await.unwrap(),
                RealtimeUpdate::StateChanged {
                    generation: 2,
                    state: ConnectionState::Connected
                }
            ) {}

            // Late frame from projA (gen 1 < current_gen 2) MUST be dropped.
            let stale_msg = PhoenixMessage {
                join_ref: Some("stale".into()),
                msg_ref: None,
                topic: "accounts:me".into(),
                event: "task_updated".into(),
                payload: json!({"project_id": "projA", "task_id": "stale-task"}),
            };
            assert!(!client.ingest_message_for_generation(1, "projA", "conn_a", stale_msg));

            // Fresh frame from projB (gen 2 == current_gen 2) MUST be delivered.
            let fresh_row = json!({"project_id": "projB", "task_id": "fresh-task"});
            let fresh_update = json!([join_b[0], null, join_b[2], "task_updated", fresh_row]);
            peer_b
                .send(Message::Text(fresh_update.to_string().into()))
                .await
                .unwrap();
            loop {
                if let RealtimeUpdate::Projected { generation, event } = rx.recv().await.unwrap() {
                    assert_eq!(generation, 2);
                    assert_eq!(event.event_name, "task-changed-event");
                    let body: serde_json::Value = serde_json::from_str(&event.body).unwrap();
                    assert_eq!(body["task_id"], "fresh-task");
                    break;
                }
            }

            client.shutdown().await;
        })
        .await
        .unwrap();
    }
}
