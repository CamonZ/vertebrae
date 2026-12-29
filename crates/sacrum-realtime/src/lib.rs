//! Tauri-free Phoenix WebSocket realtime transport, generation-guarded
//! reconnect state machine, typed domain projections, and local model managers.

pub mod client;
pub mod parakeet_model;
pub mod phoenix;
pub mod projections;
pub mod state_machine;
pub mod types;
pub mod vertebrae_model;

pub use client::{AccountRealtimeClient, ClientOptions, ConnectionState, RealtimeUpdate};
pub use phoenix::{
    HEARTBEAT_INTERVAL, INITIAL_RECONNECT_DELAY, MAX_RECONNECT_DELAY, PhoenixError, PhoenixMessage,
    PhoenixSocket, endpoint_allows_cleartext, is_terminal_daemon_reason, next_backoff,
    read_message, socket_url,
};
pub use projections::{
    AccountFrame, ChannelEffect, ProjectedEvent, project_account_frame, project_phoenix_message,
};
pub use state_machine::{
    InFlightFrame, RealtimeEffect, RealtimeEventInput, RealtimePhase, RealtimeState,
    RealtimeStateMachine, TraceObservation,
};
