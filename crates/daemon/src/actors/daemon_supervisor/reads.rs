//! Workspace reads other machines ask of this daemon.
//!
//! A read starts only after Sacrum confirmed, on this connection, that the
//! membership it was authorized under is still the current one. It ends with
//! one answer, or with none when it is cancelled or the connection is lost.

use std::collections::HashMap;

use ractor::ActorRef;
use serde_json::{Value, json};
use uuid::Uuid;

use super::projects::project_client;
use super::{ConnectionPhase, DaemonEvent, DaemonMessage, DaemonState};
use crate::checkouts::{MEMBERSHIPS_EVENT, parse_memberships};
use crate::phoenix::PhoenixMessage;
use crate::workspace_reads::{
    AbortOnDrop, RESULT_EVENT, ReadContext, WORKSPACE_READ_VERSION, WorkspaceReadAnswer,
    WorkspaceReadOutcome, WorkspaceReadRefusal, WorkspaceReadRequest,
};

/// Reads without an answer yet. Removing one stops it.
#[derive(Default)]
pub(super) struct PendingReads(HashMap<Uuid, PendingRead>);

enum PendingRead {
    /// Waiting for the current memberships.
    Confirming {
        msg_ref: String,
        request: Box<WorkspaceReadRequest>,
    },
    Reading {
        _task: AbortOnDrop<()>,
    },
}

impl PendingReads {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    fn take_confirming(&mut self, msg_ref: Option<&str>) -> Option<Box<WorkspaceReadRequest>> {
        let id = self.0.iter().find_map(|(id, read)| match read {
            PendingRead::Confirming { msg_ref: sent, .. } if Some(sent.as_str()) == msg_ref => {
                Some(*id)
            }
            PendingRead::Confirming { .. } | PendingRead::Reading { .. } => None,
        })?;
        match self.0.remove(&id) {
            Some(PendingRead::Confirming { request, .. }) => Some(request),
            Some(PendingRead::Reading { .. }) | None => None,
        }
    }
}

pub(super) async fn begin_read(payload: &Value, state: &mut DaemonState) -> Option<DaemonEvent> {
    let request: WorkspaceReadRequest = match serde_json::from_value(payload.clone()) {
        Ok(request) => request,
        Err(error) => {
            tracing::warn!(%error, "Workspace read not understood");
            return None;
        }
    };
    let id = request.request_id;
    let is_served = state.config.workspace_reader.is_some()
        && request.version == WORKSPACE_READ_VERSION
        && state.model.phase == ConnectionPhase::Connected
        && !state.reads.0.contains_key(&id);
    if !is_served {
        tracing::warn!(%id, "Workspace read ignored");
        return None;
    }
    if state.config.identity.daemon_id.parse() != Ok(request.daemon_id) {
        return refuse(&request, state).await;
    }

    match state
        .socket
        .send_daemon_event(MEMBERSHIPS_EVENT, json!({}))
        .await
    {
        Ok(msg_ref) => {
            let request = Box::new(request);
            let read = PendingRead::Confirming { msg_ref, request };
            state.reads.0.insert(id, read);
            None
        }
        Err(error) => {
            tracing::warn!(%error, "Project membership request failed; reconnecting");
            Some(DaemonEvent::ConnectionLost)
        }
    }
}

pub(super) fn cancel_read(payload: &Value, state: &mut DaemonState) {
    let id = payload["request_id"]
        .as_str()
        .and_then(|id| id.parse().ok());
    if let Some(id) = id {
        state.reads.0.remove(&id);
    }
}

/// Start the read that `reply` confirms, or refuse it. `None` when no read
/// waits for this reply.
pub(super) async fn confirm_read(
    reply: &PhoenixMessage,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) -> Option<Option<DaemonEvent>> {
    let request = state.reads.take_confirming(reply.msg_ref.as_deref())?;
    let is_current = reply.payload["status"] == "ok"
        && parse_memberships(&reply.payload["response"]).is_ok_and(|memberships| {
            let project_id = request.target.project_id.to_string();
            memberships
                .iter()
                .any(|membership| membership.is(&project_id, &request.generation))
        });
    let Some(reader) = state.config.workspace_reader.clone().filter(|_| is_current) else {
        return Some(refuse(&request, state).await);
    };

    let id = request.request_id;
    let context = ReadContext {
        load_projects: state.config.load_projects.clone(),
        sacrum: project_client(&request.target.project_id.to_string(), state),
    };
    let supervisor = myself.clone();
    let task = tokio::spawn(async move {
        let answer = Box::new(reader.answer(&request, context).await);
        let _ = supervisor.cast(DaemonMessage::WorkspaceRead { id, answer });
    });
    let _task = AbortOnDrop(task);
    state.reads.0.insert(id, PendingRead::Reading { _task });
    Some(None)
}

/// Send a finished read's answer, unless it was cancelled meanwhile.
pub(super) async fn finish_read(
    id: Uuid,
    answer: &WorkspaceReadAnswer,
    state: &mut DaemonState,
) -> Option<DaemonEvent> {
    state.reads.0.remove(&id)?;
    send_answer(id, answer, state).await
}

async fn refuse(request: &WorkspaceReadRequest, state: &DaemonState) -> Option<DaemonEvent> {
    let answer = WorkspaceReadAnswer {
        target: request.target,
        outcome: WorkspaceReadOutcome::Refused(WorkspaceReadRefusal::OutOfScope),
    };
    send_answer(request.request_id, &answer, state).await
}

async fn send_answer(
    id: Uuid,
    answer: &WorkspaceReadAnswer,
    state: &DaemonState,
) -> Option<DaemonEvent> {
    let result = json!({
        "version": WORKSPACE_READ_VERSION,
        "request_id": id,
        "data": answer,
    });
    match state.socket.send_daemon_event(RESULT_EVENT, result).await {
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(%error, "Workspace answer not sent; reconnecting");
            Some(DaemonEvent::ConnectionLost)
        }
    }
}
