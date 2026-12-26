//! Pure state machine matching `crates/daemon/model/LocalServerAuth.tla` 1-to-1.
//!
//! Used by both the runtime auth/lifecycle enforcement and the `everystate conform`
//! trace conformance test suite.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

/// Server lifecycle state matching `LocalServerAuth.tla`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ServerLifecycleState {
    Stopped,
    Running,
}

/// Per-connection authentication state matching `LocalServerAuth.tla`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ConnectionState {
    Closed,
    OpenUnauth,
    Authenticated,
    Rejected,
}

/// Multiplexed WebSocket subscription topics matching `LocalServerAuth.tla`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionTopic {
    Chat,
    Realtime,
    WorkflowHost,
}

impl SubscriptionTopic {
    pub fn as_tla_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Realtime => "realtime",
            Self::WorkflowHost => "workflow_host",
        }
    }
}

/// Snapshot of a single connection slot inside `LocalServerAuthMachine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionSlot {
    pub state: ConnectionState,
    pub epoch: u64,
    pub origin_allowed: bool,
    pub subscriptions: BTreeSet<SubscriptionTopic>,
}

impl Default for ConnectionSlot {
    fn default() -> Self {
        Self {
            state: ConnectionState::Closed,
            epoch: 0,
            origin_allowed: false,
            subscriptions: BTreeSet::new(),
        }
    }
}

/// Pure events driving `LocalServerAuthMachine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthMachineEvent {
    StartServer,
    OpenConnection {
        conn_id: String,
        origin_allowed: bool,
    },
    Authenticate {
        conn_id: String,
        token_epoch: u64,
    },
    Subscribe {
        conn_id: String,
        topic: SubscriptionTopic,
    },
    Unsubscribe {
        conn_id: String,
        topic: SubscriptionTopic,
    },
    ServeRequest {
        conn_id: String,
    },
    CloseConnection {
        conn_id: String,
    },
    ShutdownServer,
}

/// Outcome of applying an `AuthMachineEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStepOutcome {
    Accepted,
    Rejected,
    Ignored,
}

/// Optional trace record emitted for `everystate conform`.
#[derive(Debug, Clone, Serialize)]
pub struct TraceObservation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Vec<serde_json::Value>>,
    pub state: serde_json::Value,
}

/// Pure state machine tracking server epoch, connection auth, origin checks,
/// and topic subscriptions.
#[derive(Debug, Clone)]
pub struct LocalServerAuthMachine {
    server_state: ServerLifecycleState,
    session_epoch: u64,
    connections: BTreeMap<String, ConnectionSlot>,
    served_unauth: bool,
    ws_after_shutdown: bool,
}

impl Default for LocalServerAuthMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalServerAuthMachine {
    pub fn new() -> Self {
        Self {
            server_state: ServerLifecycleState::Stopped,
            session_epoch: 0,
            connections: BTreeMap::new(),
            served_unauth: false,
            ws_after_shutdown: false,
        }
    }

    pub fn server_state(&self) -> ServerLifecycleState {
        self.server_state
    }

    pub fn session_epoch(&self) -> u64 {
        self.session_epoch
    }

    pub fn slot(&self, conn_id: &str) -> ConnectionSlot {
        self.connections.get(conn_id).cloned().unwrap_or_default()
    }

    pub fn is_authenticated(&self, conn_id: &str) -> bool {
        self.connections.get(conn_id).is_some_and(|slot| {
            slot.state == ConnectionState::Authenticated
                && slot.origin_allowed
                && slot.epoch == self.session_epoch
        })
    }

    pub fn step(&mut self, event: AuthMachineEvent) -> (AuthStepOutcome, TraceObservation) {
        let (action, params, outcome) = self.apply_event(event);
        let obs = TraceObservation {
            action: Some(action.to_string()),
            params,
            state: self.tla_state(),
        };
        (outcome, obs)
    }

    fn apply_event(
        &mut self,
        event: AuthMachineEvent,
    ) -> (
        &'static str,
        Option<Vec<serde_json::Value>>,
        AuthStepOutcome,
    ) {
        match event {
            AuthMachineEvent::StartServer => ("StartServer", None, self.on_start_server()),
            AuthMachineEvent::OpenConnection {
                conn_id,
                origin_allowed,
            } => (
                "OpenConnection",
                Some(vec![conn_id.clone().into(), origin_allowed.into()]),
                self.on_open_connection(&conn_id, origin_allowed),
            ),
            AuthMachineEvent::Authenticate {
                conn_id,
                token_epoch,
            } => (
                "Authenticate",
                Some(vec![conn_id.clone().into(), token_epoch.into()]),
                self.on_authenticate(&conn_id, token_epoch),
            ),
            AuthMachineEvent::Subscribe { conn_id, topic } => (
                "Subscribe",
                Some(vec![conn_id.clone().into(), topic.as_tla_str().into()]),
                self.on_subscribe(&conn_id, topic),
            ),
            AuthMachineEvent::Unsubscribe { conn_id, topic } => (
                "Unsubscribe",
                Some(vec![conn_id.clone().into(), topic.as_tla_str().into()]),
                self.on_unsubscribe(&conn_id, topic),
            ),
            AuthMachineEvent::ServeRequest { conn_id } => (
                "ServeRequest",
                Some(vec![conn_id.clone().into()]),
                self.on_serve_request(&conn_id),
            ),
            AuthMachineEvent::CloseConnection { conn_id } => (
                "CloseConnection",
                Some(vec![conn_id.clone().into()]),
                self.on_close_connection(&conn_id),
            ),
            AuthMachineEvent::ShutdownServer => ("ShutdownServer", None, self.on_shutdown_server()),
        }
    }

    pub fn initial_observation(&self) -> TraceObservation {
        TraceObservation {
            action: None,
            params: None,
            state: self.tla_state(),
        }
    }

    pub fn tla_state(&self) -> serde_json::Value {
        let mut conn_state = serde_json::Map::new();
        let mut conn_epoch = serde_json::Map::new();
        let mut origin_allowed = serde_json::Map::new();
        let mut subscriptions = serde_json::Map::new();
        for (id, slot) in &self.connections {
            let state_str = match slot.state {
                ConnectionState::Closed => "Closed",
                ConnectionState::OpenUnauth => "OpenUnauth",
                ConnectionState::Authenticated => "Authenticated",
                ConnectionState::Rejected => "Rejected",
            };
            conn_state.insert(id.clone(), serde_json::Value::String(state_str.to_string()));
            conn_epoch.insert(id.clone(), serde_json::Value::from(slot.epoch));
            origin_allowed.insert(id.clone(), serde_json::Value::Bool(slot.origin_allowed));
            let topics = slot
                .subscriptions
                .iter()
                .map(|t| serde_json::Value::String(t.as_tla_str().to_string()))
                .collect();
            subscriptions.insert(id.clone(), serde_json::Value::Array(topics));
        }
        conn_state.insert("...".to_string(), serde_json::Value::from(0));
        conn_epoch.insert("...".to_string(), serde_json::Value::from(0));
        origin_allowed.insert("...".to_string(), serde_json::Value::from(0));
        subscriptions.insert("...".to_string(), serde_json::Value::from(0));

        serde_json::json!({
            "serverState": match self.server_state {
                ServerLifecycleState::Stopped => "Stopped",
                ServerLifecycleState::Running => "Running",
            },
            "sessionEpoch": self.session_epoch,
            "connState": conn_state,
            "connEpoch": conn_epoch,
            "originAllowed": origin_allowed,
            "subscriptions": subscriptions,
            "servedUnauth": self.served_unauth,
            "wsAfterShutdown": self.ws_after_shutdown,
        })
    }

    fn on_start_server(&mut self) -> AuthStepOutcome {
        if self.server_state != ServerLifecycleState::Stopped {
            return AuthStepOutcome::Ignored;
        }
        self.server_state = ServerLifecycleState::Running;
        self.session_epoch += 1;
        for slot in self.connections.values_mut() {
            *slot = ConnectionSlot::default();
        }
        AuthStepOutcome::Accepted
    }

    fn on_open_connection(&mut self, conn_id: &str, origin_allowed: bool) -> AuthStepOutcome {
        if self.server_state != ServerLifecycleState::Running {
            return AuthStepOutcome::Ignored;
        }
        let slot = self.connections.entry(conn_id.to_string()).or_default();
        if slot.state != ConnectionState::Closed {
            return AuthStepOutcome::Ignored;
        }
        slot.epoch = 0;
        slot.subscriptions.clear();
        if origin_allowed {
            slot.state = ConnectionState::OpenUnauth;
            slot.origin_allowed = true;
            AuthStepOutcome::Accepted
        } else {
            slot.state = ConnectionState::Rejected;
            slot.origin_allowed = false;
            AuthStepOutcome::Rejected
        }
    }

    fn on_authenticate(&mut self, conn_id: &str, token_epoch: u64) -> AuthStepOutcome {
        if self.server_state != ServerLifecycleState::Running {
            return AuthStepOutcome::Ignored;
        }
        let slot = self.connections.entry(conn_id.to_string()).or_default();
        if slot.state != ConnectionState::OpenUnauth {
            return AuthStepOutcome::Ignored;
        }
        if token_epoch == self.session_epoch && slot.origin_allowed {
            slot.state = ConnectionState::Authenticated;
            slot.epoch = token_epoch;
            AuthStepOutcome::Accepted
        } else {
            slot.state = ConnectionState::Rejected;
            slot.epoch = 0;
            AuthStepOutcome::Rejected
        }
    }

    fn on_subscribe(&mut self, conn_id: &str, topic: SubscriptionTopic) -> AuthStepOutcome {
        if self.server_state != ServerLifecycleState::Running {
            return AuthStepOutcome::Ignored;
        }
        let Some(slot) = self.connections.get_mut(conn_id) else {
            return AuthStepOutcome::Rejected;
        };
        if slot.state != ConnectionState::Authenticated || slot.subscriptions.contains(&topic) {
            return AuthStepOutcome::Rejected;
        }
        slot.subscriptions.insert(topic);
        AuthStepOutcome::Accepted
    }

    fn on_unsubscribe(&mut self, conn_id: &str, topic: SubscriptionTopic) -> AuthStepOutcome {
        let Some(slot) = self.connections.get_mut(conn_id) else {
            return AuthStepOutcome::Ignored;
        };
        if slot.state != ConnectionState::Authenticated || !slot.subscriptions.remove(&topic) {
            return AuthStepOutcome::Ignored;
        }
        AuthStepOutcome::Accepted
    }

    fn on_serve_request(&mut self, conn_id: &str) -> AuthStepOutcome {
        if self.server_state != ServerLifecycleState::Running {
            return AuthStepOutcome::Rejected;
        }
        let Some(slot) = self.connections.get(conn_id) else {
            return AuthStepOutcome::Rejected;
        };
        if slot.state != ConnectionState::Authenticated
            || !slot.origin_allowed
            || slot.epoch != self.session_epoch
        {
            return AuthStepOutcome::Rejected;
        }
        AuthStepOutcome::Accepted
    }

    fn on_close_connection(&mut self, conn_id: &str) -> AuthStepOutcome {
        let Some(slot) = self.connections.get_mut(conn_id) else {
            return AuthStepOutcome::Ignored;
        };
        if slot.state == ConnectionState::Closed {
            return AuthStepOutcome::Ignored;
        }
        *slot = ConnectionSlot::default();
        AuthStepOutcome::Accepted
    }

    fn on_shutdown_server(&mut self) -> AuthStepOutcome {
        if self.server_state != ServerLifecycleState::Running {
            return AuthStepOutcome::Ignored;
        }
        self.server_state = ServerLifecycleState::Stopped;
        for slot in self.connections.values_mut() {
            *slot = ConnectionSlot::default();
        }
        AuthStepOutcome::Accepted
    }
}
