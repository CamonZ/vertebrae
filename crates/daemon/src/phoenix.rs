//! Daemon-specific Phoenix channel routing and recovery policy built on top of
//! the unified `vertebrae_sacrum_realtime::phoenix` transport.

use std::collections::HashMap;

pub use vertebrae_sacrum_realtime::phoenix::{
    PhoenixError, PhoenixMessage, PhoenixSocket, endpoint_allows_cleartext,
    is_terminal_daemon_reason,
};

use crate::workspace_reads::{CANCEL_EVENT, READ_EVENT};

#[derive(Debug, PartialEq)]
pub enum ChannelAction {
    DaemonJoinConfirmed(String),
    DaemonJoinFailed(String, Option<String>),
    DaemonMessageAcknowledged,
    DaemonChannelInterrupted,
    NonProjectTopic,
    RouteDaemonToProject(String),
    BeginWorkspaceRead,
    CancelWorkspaceRead,
    RejectedDaemonMessage(String),
    UnknownProject(String),
}

pub(crate) fn classify_channel_message_with_join_ref<V>(
    msg: &PhoenixMessage,
    known_projects: &HashMap<String, V>,
    daemon_join_message_ref: Option<&str>,
    authenticated_daemon_id: Option<&str>,
) -> ChannelAction {
    let Some(daemon_id) = msg.daemon_id() else {
        return ChannelAction::NonProjectTopic;
    };
    let daemon_id = daemon_id.to_string();
    if authenticated_daemon_id.is_some_and(|expected| expected != daemon_id) {
        return ChannelAction::RejectedDaemonMessage(format!(
            "message received for unauthenticated daemon {daemon_id}"
        ));
    }
    match msg.event.as_str() {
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
                .and_then(|r| r.get("reason"))
                .and_then(|r| r.as_str())
                .map(str::to_string),
        ),
        "phx_error" | "phx_close" => ChannelAction::DaemonChannelInterrupted,
        "run_step" => classify_project_route(
            crate::step_dispatch::parse_run_step_payload(&msg.payload).map(|p| p.project_id),
            "run_step",
            known_projects,
        ),
        "cancel_step" => classify_project_route(
            crate::step_dispatch::parse_cancel_step_payload(&msg.payload).map(|p| p.project_id),
            "cancel_step",
            known_projects,
        ),
        READ_EVENT => ChannelAction::BeginWorkspaceRead,
        CANCEL_EVENT => ChannelAction::CancelWorkspaceRead,
        _ => ChannelAction::NonProjectTopic,
    }
}

fn classify_project_route<V>(
    parsed: Result<String, String>,
    event_name: &str,
    known_projects: &HashMap<String, V>,
) -> ChannelAction {
    match parsed {
        Ok(project_id) if !project_id.is_empty() => {
            if known_projects.contains_key(&project_id) {
                ChannelAction::RouteDaemonToProject(project_id)
            } else {
                ChannelAction::UnknownProject(project_id)
            }
        }
        Ok(_) => ChannelAction::RejectedDaemonMessage(format!(
            "{event_name} payload is missing project_id"
        )),
        Err(error) => ChannelAction::RejectedDaemonMessage(error),
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum ChannelRecovery {
    Reconnect,
    Stop(String),
    Reenroll(crate::renewal::ReenrollmentReason),
}

pub(crate) fn daemon_join_recovery(reason: Option<&str>) -> ChannelRecovery {
    use crate::renewal::ReenrollmentReason;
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
        _ => ChannelRecovery::Reconnect,
    }
}

pub(crate) fn reenrollment_reason_for(
    error: &PhoenixError,
) -> Option<crate::renewal::ReenrollmentReason> {
    use crate::renewal::ReenrollmentReason;
    match error {
        PhoenixError::AuthenticationRejected => Some(ReenrollmentReason::CredentialRejected),
        PhoenixError::StandaloneDaemonNotFound => Some(ReenrollmentReason::IdentityRetired),
        PhoenixError::WebSocket(_)
        | PhoenixError::Protocol(_)
        | PhoenixError::ConnectionTimeout
        | PhoenixError::ConnectionClosed
        | PhoenixError::Url(_)
        | PhoenixError::DaemonChannelNotJoined => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_message() {
        let raw = r#"["join1", "1", "daemon:abc", "run_step", {"id": "t1"}]"#;
        let msg = PhoenixMessage::parse(raw).unwrap();

        assert_eq!(msg.join_ref.as_deref(), Some("join1"));
        assert_eq!(msg.msg_ref.as_deref(), Some("1"));
        assert_eq!(msg.topic, "daemon:abc");
        assert_eq!(msg.event, "run_step");
        assert_eq!(msg.payload["id"].as_str().unwrap(), "t1");
    }

    #[test]
    fn is_phoenix_internal_distinguishes_control_and_app_events() {
        for event in ["phx_reply", "phx_error", "phx_close"] {
            let msg = PhoenixMessage {
                join_ref: None,
                msg_ref: None,
                topic: "any".to_string(),
                event: event.to_string(),
                payload: serde_json::Value::Null,
            };
            assert!(msg.is_phoenix_internal());
        }
        for event in ["task_created", "workflow_updated", "heartbeat"] {
            let msg = PhoenixMessage {
                join_ref: None,
                msg_ref: None,
                topic: "any".to_string(),
                event: event.to_string(),
                payload: serde_json::Value::Null,
            };
            assert!(!msg.is_phoenix_internal());
        }
    }
}
