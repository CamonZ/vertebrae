//! Pure generation-guarded state machine for Sacrum realtime connections.
//!
//! Mirrors `verification/sacrum-realtime/RealtimeReconnect.tla`:
//! `Disconnected -> Connecting(gen) -> Joining(gen) -> Joined(gen) -> Reconnecting(backoff) | SwitchingProject(gen+1)`
//!
//! Guarantees:
//! 1. Monotonic join generation (`last_joined_gen <= current_gen`).
//! 2. Any frame with `gen < current_gen` (or mismatched project) is dropped —
//!    zero cross-project event leakage.
//! 3. Every `Joined -> Reconnecting -> ... -> Joined` transition emits an
//!    explicit `EmitResync` signal so missed events during disconnect are recovered.
//! 4. Bounded reconnect backoff (`backoff <= max_backoff`).

use serde::Serialize;
use std::collections::BTreeSet;

/// Lifecycle phase of the realtime connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RealtimePhase {
    Disconnected,
    Connecting,
    Joining,
    Joined,
    Reconnecting,
    SwitchingProject,
}

impl RealtimePhase {
    pub fn as_tla_str(self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting",
            Self::Joining => "Joining",
            Self::Joined => "Joined",
            Self::Reconnecting => "Reconnecting",
            Self::SwitchingProject => "SwitchingProject",
        }
    }
}

/// An in-flight WebSocket frame tagged with the generation and project it originated from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct InFlightFrame {
    #[serde(rename = "gen")]
    pub generation: u64,
    pub project: String,
}

/// Pure state of the realtime connection state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealtimeState {
    pub phase: RealtimePhase,
    pub current_gen: u64,
    pub last_joined_gen: u64,
    pub active_project: Option<String>,
    pub backoff: u64,
    pub max_backoff: u64,
    pub needs_resync: bool,
    pub missed_events: bool,
    pub resync_count: u64,
    pub stale_leaked: bool,
    pub in_flight: BTreeSet<InFlightFrame>,
}

impl RealtimeState {
    pub fn new(max_backoff: u64) -> Self {
        Self {
            phase: RealtimePhase::Disconnected,
            current_gen: 0,
            last_joined_gen: 0,
            active_project: None,
            backoff: 0,
            max_backoff,
            needs_resync: false,
            missed_events: false,
            resync_count: 0,
            stale_leaked: false,
            in_flight: BTreeSet::new(),
        }
    }
}

/// Inputs that drive `RealtimeStateMachine::step`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealtimeEventInput {
    Connect { project: String },
    SocketOpened,
    OpenFailed,
    JoinAck,
    JoinFailed,
    Disconnect,
    MissEventDuringDisconnect,
    RetryConnect,
    SwitchProject { project: String },
    CompleteSwitch,
    ServerSendFrame,
    ReceiveFrame(InFlightFrame),
    DropStaleFrame(InFlightFrame),
    Shutdown,
}

/// Pure side-effects produced by a state machine transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealtimeEffect {
    OpenSocket { generation: u64, project: String },
    SendJoin { generation: u64, project: String },
    ScheduleReconnect { backoff_step: u64 },
    DeliverFrame(InFlightFrame),
    DropFrame(InFlightFrame),
    EmitResync { generation: u64, project: String },
    CloseSocket,
}

/// TLA+ conformance observation matching `RealtimeReconnect.tla`.
#[derive(Debug, Clone, Serialize)]
pub struct TraceObservation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<&'static str>,
    pub state: TraceStateSnapshot,
}

#[derive(Debug, Clone, Serialize)]
pub struct TraceStateSnapshot {
    pub phase: &'static str,
    pub current_gen: u64,
    pub last_joined_gen: u64,
    pub active_project: String,
    pub backoff: u64,
    pub needs_resync: bool,
    pub missed_events: bool,
    pub resync_count: u64,
    pub stale_leaked: bool,
    pub in_flight: Vec<InFlightFrame>,
}

impl RealtimeState {
    pub fn snapshot(&self) -> TraceStateSnapshot {
        TraceStateSnapshot {
            phase: self.phase.as_tla_str(),
            current_gen: self.current_gen,
            last_joined_gen: self.last_joined_gen,
            active_project: self
                .active_project
                .clone()
                .unwrap_or_else(|| "none".to_string()),
            backoff: self.backoff,
            needs_resync: self.needs_resync,
            missed_events: self.missed_events,
            resync_count: self.resync_count,
            stale_leaked: self.stale_leaked,
            in_flight: self.in_flight.iter().cloned().collect(),
        }
    }
}

/// Stateful wrapper around `step()` that optionally records TLA+ conformance traces.
#[derive(Debug, Clone)]
pub struct RealtimeStateMachine {
    state: RealtimeState,
    trace: Vec<TraceObservation>,
    recording: bool,
}

impl RealtimeStateMachine {
    pub fn new(max_backoff: u64) -> Self {
        Self {
            state: RealtimeState::new(max_backoff),
            trace: Vec::new(),
            recording: false,
        }
    }

    pub fn with_trace_recording(max_backoff: u64) -> Self {
        let state = RealtimeState::new(max_backoff);
        let init = TraceObservation {
            action: None,
            state: state.snapshot(),
        };
        Self {
            state,
            trace: vec![init],
            recording: true,
        }
    }

    pub fn state(&self) -> &RealtimeState {
        &self.state
    }

    pub fn trace(&self) -> &[TraceObservation] {
        &self.trace
    }

    pub fn apply(&mut self, event: RealtimeEventInput) -> Vec<RealtimeEffect> {
        let (next, effects, action_name) = step(self.state.clone(), event);
        self.state = next;
        if self.recording
            && let Some(action) = action_name
        {
            self.trace.push(TraceObservation {
                action: Some(action),
                state: self.state.snapshot(),
            });
        }
        effects
    }
}

fn next_backoff_step(current: u64, max_backoff: u64) -> u64 {
    if current == 0 {
        1.min(max_backoff)
    } else {
        (current + 1).min(max_backoff)
    }
}

/// Pure transition function matching `verification/sacrum-realtime/RealtimeReconnect.tla`.
pub fn step(
    mut state: RealtimeState,
    event: RealtimeEventInput,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    match event {
        RealtimeEventInput::Connect { project } => step_connect(state, project),
        RealtimeEventInput::SocketOpened => step_socket_opened(state),
        RealtimeEventInput::OpenFailed => {
            step_failure(state, RealtimePhase::Connecting, "OpenFailed")
        }
        RealtimeEventInput::JoinAck => step_join_ack(state),
        RealtimeEventInput::JoinFailed => step_failure(state, RealtimePhase::Joining, "JoinFailed"),
        RealtimeEventInput::Disconnect => step_disconnect(state),
        RealtimeEventInput::MissEventDuringDisconnect => step_miss_event(state),
        RealtimeEventInput::RetryConnect => step_retry_connect(state),
        RealtimeEventInput::SwitchProject { project } => step_switch_project(state, project),
        RealtimeEventInput::CompleteSwitch => step_complete_switch(state),
        RealtimeEventInput::ServerSendFrame => step_server_send_frame(state),
        RealtimeEventInput::ReceiveFrame(frame) => step_receive_frame(state, frame),
        RealtimeEventInput::DropStaleFrame(frame) => step_drop_stale_frame(state, frame),
        RealtimeEventInput::Shutdown => {
            if state.phase == RealtimePhase::Disconnected {
                return (state, Vec::new(), None);
            }
            state.phase = RealtimePhase::Disconnected;
            state.active_project = None;
            state.backoff = 0;
            state.needs_resync = false;
            state.missed_events = false;
            (state, vec![RealtimeEffect::CloseSocket], Some("Shutdown"))
        }
    }
}

fn step_connect(
    mut state: RealtimeState,
    project: String,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != RealtimePhase::Disconnected {
        return (state, Vec::new(), None);
    }
    state.current_gen += 1;
    state.phase = RealtimePhase::Connecting;
    state.active_project = Some(project.clone());
    state.backoff = 0;
    let effect = RealtimeEffect::OpenSocket {
        generation: state.current_gen,
        project,
    };
    (state, vec![effect], Some("Connect"))
}

fn step_socket_opened(
    mut state: RealtimeState,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != RealtimePhase::Connecting {
        return (state, Vec::new(), None);
    }
    let Some(project) = state.active_project.clone() else {
        return (state, Vec::new(), None);
    };
    state.phase = RealtimePhase::Joining;
    let effect = RealtimeEffect::SendJoin {
        generation: state.current_gen,
        project,
    };
    (state, vec![effect], Some("SocketOpened"))
}

fn step_failure(
    mut state: RealtimeState,
    expected_phase: RealtimePhase,
    action_name: &'static str,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != expected_phase {
        return (state, Vec::new(), None);
    }
    state.phase = RealtimePhase::Reconnecting;
    state.backoff = next_backoff_step(state.backoff, state.max_backoff);
    let effect = RealtimeEffect::ScheduleReconnect {
        backoff_step: state.backoff,
    };
    (state, vec![effect], Some(action_name))
}

fn step_join_ack(
    mut state: RealtimeState,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != RealtimePhase::Joining {
        return (state, Vec::new(), None);
    }
    let Some(project) = state.active_project.clone() else {
        return (state, Vec::new(), None);
    };
    state.phase = RealtimePhase::Joined;
    state.last_joined_gen = state.current_gen;
    state.backoff = 0;
    let mut effects = Vec::new();
    if state.needs_resync {
        state.resync_count += 1;
        state.needs_resync = false;
        state.missed_events = false;
        effects.push(RealtimeEffect::EmitResync {
            generation: state.current_gen,
            project,
        });
    }
    (state, effects, Some("JoinAck"))
}

fn step_disconnect(
    mut state: RealtimeState,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != RealtimePhase::Joined {
        return (state, Vec::new(), None);
    }
    state.phase = RealtimePhase::Reconnecting;
    state.backoff = 1.min(state.max_backoff);
    state.needs_resync = true;
    let effects = vec![
        RealtimeEffect::CloseSocket,
        RealtimeEffect::ScheduleReconnect {
            backoff_step: state.backoff,
        },
    ];
    (state, effects, Some("Disconnect"))
}

fn step_miss_event(
    mut state: RealtimeState,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if !matches!(
        state.phase,
        RealtimePhase::Reconnecting | RealtimePhase::Connecting | RealtimePhase::Joining
    ) || !state.needs_resync
    {
        return (state, Vec::new(), None);
    }
    state.missed_events = true;
    (state, Vec::new(), Some("MissEventDuringDisconnect"))
}

fn step_retry_connect(
    mut state: RealtimeState,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != RealtimePhase::Reconnecting {
        return (state, Vec::new(), None);
    }
    let Some(project) = state.active_project.clone() else {
        return (state, Vec::new(), None);
    };
    state.current_gen += 1;
    state.phase = RealtimePhase::Connecting;
    let effect = RealtimeEffect::OpenSocket {
        generation: state.current_gen,
        project,
    };
    (state, vec![effect], Some("RetryConnect"))
}

fn step_switch_project(
    mut state: RealtimeState,
    project: String,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if !matches!(
        state.phase,
        RealtimePhase::Connecting
            | RealtimePhase::Joining
            | RealtimePhase::Joined
            | RealtimePhase::Reconnecting
    ) || state.active_project.as_deref() == Some(project.as_str())
    {
        return (state, Vec::new(), None);
    }
    state.phase = RealtimePhase::SwitchingProject;
    state.active_project = Some(project);
    state.current_gen += 1;
    state.backoff = 0;
    (
        state,
        vec![RealtimeEffect::CloseSocket],
        Some("SwitchProject"),
    )
}

fn step_complete_switch(
    mut state: RealtimeState,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != RealtimePhase::SwitchingProject {
        return (state, Vec::new(), None);
    }
    let Some(project) = state.active_project.clone() else {
        return (state, Vec::new(), None);
    };
    state.phase = RealtimePhase::Connecting;
    let effect = RealtimeEffect::OpenSocket {
        generation: state.current_gen,
        project,
    };
    (state, vec![effect], Some("CompleteSwitch"))
}

fn step_server_send_frame(
    mut state: RealtimeState,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != RealtimePhase::Joined {
        return (state, Vec::new(), None);
    }
    let Some(project) = state.active_project.clone() else {
        return (state, Vec::new(), None);
    };
    state.in_flight.insert(InFlightFrame {
        generation: state.current_gen,
        project,
    });
    (state, Vec::new(), Some("ServerSendFrame"))
}

fn step_receive_frame(
    mut state: RealtimeState,
    frame: InFlightFrame,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase != RealtimePhase::Joined || !state.in_flight.remove(&frame) {
        return (state, Vec::new(), None);
    }
    if frame.generation < state.current_gen
        || state.active_project.as_deref() != Some(&frame.project)
    {
        return (
            state,
            vec![RealtimeEffect::DropFrame(frame)],
            Some("ReceiveFrame"),
        );
    }
    (
        state,
        vec![RealtimeEffect::DeliverFrame(frame)],
        Some("ReceiveFrame"),
    )
}

fn step_drop_stale_frame(
    mut state: RealtimeState,
    frame: InFlightFrame,
) -> (RealtimeState, Vec<RealtimeEffect>, Option<&'static str>) {
    if state.phase == RealtimePhase::Joined || !state.in_flight.remove(&frame) {
        return (state, Vec::new(), None);
    }
    (
        state,
        vec![RealtimeEffect::DropFrame(frame)],
        Some("DropStaleFrame"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_frame_from_previous_project_is_dropped_after_switch() {
        let mut sm = RealtimeStateMachine::new(3);
        sm.apply(RealtimeEventInput::Connect {
            project: "projA".into(),
        });
        sm.apply(RealtimeEventInput::SocketOpened);
        sm.apply(RealtimeEventInput::JoinAck);
        assert_eq!(sm.state().current_gen, 1);

        sm.apply(RealtimeEventInput::ServerSendFrame);
        let stale = InFlightFrame {
            generation: 1,
            project: "projA".into(),
        };

        sm.apply(RealtimeEventInput::SwitchProject {
            project: "projB".into(),
        });
        sm.apply(RealtimeEventInput::CompleteSwitch);
        sm.apply(RealtimeEventInput::SocketOpened);
        sm.apply(RealtimeEventInput::JoinAck);
        assert_eq!(sm.state().current_gen, 2);

        let effects = sm.apply(RealtimeEventInput::ReceiveFrame(stale.clone()));
        assert_eq!(effects, vec![RealtimeEffect::DropFrame(stale)]);
        assert!(!sm.state().stale_leaked);
    }

    #[test]
    fn disconnect_and_reconnect_always_emits_resync() {
        let mut sm = RealtimeStateMachine::new(3);
        sm.apply(RealtimeEventInput::Connect {
            project: "projA".into(),
        });
        sm.apply(RealtimeEventInput::SocketOpened);
        assert!(sm.apply(RealtimeEventInput::JoinAck).is_empty());

        sm.apply(RealtimeEventInput::Disconnect);
        assert!(sm.state().needs_resync);
        sm.apply(RealtimeEventInput::MissEventDuringDisconnect);
        assert!(sm.state().missed_events);

        sm.apply(RealtimeEventInput::RetryConnect);
        sm.apply(RealtimeEventInput::SocketOpened);
        let effects = sm.apply(RealtimeEventInput::JoinAck);
        assert_eq!(
            effects,
            vec![RealtimeEffect::EmitResync {
                generation: 2,
                project: "projA".into(),
            }]
        );
        assert!(!sm.state().needs_resync);
        assert!(!sm.state().missed_events);
        assert_eq!(sm.state().resync_count, 1);
    }
}
