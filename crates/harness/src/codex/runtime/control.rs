use crate::runtime::controls::{Completion, ControlBroker};
use serde_json::{Value, json};
use std::sync::Mutex;

use vertebrae_core::session::{
    ApprovalCategory, ApprovalRequest, ControlDecision, ControlRequest, ControlRequestEnvelope,
    ControlResolution, GrantScope, SessionId, ThreadId, TurnId,
};

use super::questions::{REQUEST_USER_INPUT, encode_answers, question_presentation, user_input};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlDisposition {
    Forward,
    RejectStale,
}

struct ActiveRootTurn {
    normalized_turn_id: TurnId,
    provider_turn_id: Option<String>,
    stopping: bool,
}

#[derive(Default)]
pub(crate) struct RootTurnIdentityState {
    root_thread_id: Option<ThreadId>,
    active: Option<ActiveRootTurn>,
    recent_provider_turn_id: Option<String>,
}

#[derive(Default)]
pub(crate) struct RootTurnIdentity {
    state: Mutex<RootTurnIdentityState>,
}

impl RootTurnIdentity {
    pub(crate) fn set_root_thread(&self, thread_id: ThreadId) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .root_thread_id = Some(thread_id);
    }

    pub(crate) fn begin_turn(&self, turn_id: TurnId) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(provider_turn_id) = state
            .active
            .take()
            .and_then(|active| active.provider_turn_id)
        {
            state.recent_provider_turn_id = Some(provider_turn_id);
        }
        state.active = Some(ActiveRootTurn {
            normalized_turn_id: turn_id,
            provider_turn_id: None,
            stopping: false,
        });
    }

    pub(crate) fn bind_provider_turn(&self, provider_turn_id: &str, turn_id: TurnId) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(active) = state.active.as_mut()
            && active.normalized_turn_id == turn_id
        {
            active.provider_turn_id = Some(provider_turn_id.to_string());
        }
    }

    pub(crate) fn finish_turn(&self, turn_id: &TurnId) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state
            .active
            .as_ref()
            .is_some_and(|active| &active.normalized_turn_id == turn_id)
            && let Some(provider_turn_id) = state
                .active
                .take()
                .and_then(|active| active.provider_turn_id)
        {
            state.recent_provider_turn_id = Some(provider_turn_id);
        }
    }

    pub(super) fn disable_steering(&self, turn_id: &TurnId) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(active) = state.active.as_mut()
            && &active.normalized_turn_id == turn_id
        {
            active.stopping = true;
        }
    }

    pub(super) fn provider_turn_for(&self, turn_id: &TurnId) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .as_ref()
            .filter(|active| &active.normalized_turn_id == turn_id && !active.stopping)
            .and_then(|active| active.provider_turn_id.clone())
    }

    pub(crate) fn active_provider_turn(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .as_ref()
            .and_then(|active| active.provider_turn_id.clone())
    }

    pub(crate) fn clear(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.root_thread_id = None;
        state.active = None;
        state.recent_provider_turn_id = None;
    }

    pub(crate) fn prepare_control_request(
        &self,
        request: &mut ControlRequestEnvelope,
    ) -> ControlDisposition {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(thread_id) = request.thread_id.as_ref() else {
            return ControlDisposition::Forward;
        };
        let Some(root_thread_id) = state.root_thread_id.as_ref() else {
            return ControlDisposition::Forward;
        };
        let is_root = thread_id == root_thread_id;
        request.is_root = Some(is_root);
        if !is_root {
            return ControlDisposition::Forward;
        }

        let Some(active) = state.active.as_ref() else {
            return ControlDisposition::RejectStale;
        };
        let Some(requested_turn_id) = request.turn_id.as_ref() else {
            request.turn_id = Some(active.normalized_turn_id.clone());
            return ControlDisposition::Forward;
        };
        if requested_turn_id == &active.normalized_turn_id
            || active.provider_turn_id.as_deref() == Some(requested_turn_id.as_str())
        {
            request.turn_id = Some(active.normalized_turn_id.clone());
            return ControlDisposition::Forward;
        }
        if state.recent_provider_turn_id.as_deref() == Some(requested_turn_id.as_str()) {
            return ControlDisposition::RejectStale;
        }
        if active.provider_turn_id.is_none() {
            request.turn_id = Some(active.normalized_turn_id.clone());
            return ControlDisposition::Forward;
        }
        ControlDisposition::RejectStale
    }
}

#[derive(Debug)]
pub(crate) struct Rejection {
    code: i64,
    message: String,
}

pub(super) fn dispatch_control(
    broker: &mut ControlBroker<Value>,
    identity: &RootTurnIdentity,
    id: Value,
    method: &str,
    params: &Value,
) -> Option<Value> {
    let mut request = match control_request(method, params) {
        Ok(request) => request,
        Err(Rejection { code, message }) => {
            return Some(json!({"id": id, "error": {"code": code, "message": message}}));
        }
    };

    match identity.prepare_control_request(&mut request) {
        ControlDisposition::Forward => {
            broker.start(request, id);
            None
        }
        ControlDisposition::RejectStale => {
            Some(json!({"id": id, "result": encode_decision(&request.request, None)}))
        }
    }
}

pub(super) fn control_response(answer: Completion<Value>) -> Value {
    let id = answer.pending.meta;
    let request = answer.pending.request.request;

    match answer.result {
        Ok(ControlResolution { decision, .. }) => {
            json!({"id": id, "result": encode_decision(&request, decision.as_ref())})
        }
        Err(error) => json!({"id": id, "error": {"code": -32000, "message": error.to_string()}}),
    }
}

pub(crate) fn control_request(
    method: &str,
    params: &Value,
) -> Result<ControlRequestEnvelope, Rejection> {
    let approval = |category, title: &str| {
        ControlRequest::Approval(ApprovalRequest {
            category,
            title: title.into(),
            details: Some(params.clone()),
            modification_supported: false,
        })
    };

    let request = match method {
        "item/commandExecution/requestApproval" => approval(
            ApprovalCategory::CommandExecution,
            "Codex command execution",
        ),
        "item/fileChange/requestApproval" => {
            approval(ApprovalCategory::FileChange, "Codex file change")
        }
        "item/permissions/requestApproval" => {
            let permissions = params["permissions"].as_array().into_iter().flatten();
            ControlRequest::PermissionGrant(vertebrae_core::session::PermissionGrantRequest {
                permissions: permissions
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect(),
                scope_supported: vec![GrantScope::Turn, GrantScope::Session],
            })
        }
        REQUEST_USER_INPUT => ControlRequest::UserQuestion {
            questions: user_input(params).map_err(|message| Rejection {
                code: -32602,
                message,
            })?,
        },
        _ => {
            return Err(Rejection {
                code: -32601,
                message: format!("unsupported Codex server request '{method}'"),
            });
        }
    };

    let text = |field: &str| params.get(field).and_then(Value::as_str);
    let request_id = ["requestId", "approvalId", "itemId"]
        .into_iter()
        .find_map(text)
        .unwrap_or(method);

    Ok(ControlRequestEnvelope {
        request_id: request_id.into(),
        session_id: text("threadId").map(SessionId::new),
        turn_id: text("turnId").map(TurnId::new),
        thread_id: text("threadId").map(ThreadId::new),
        is_root: None,
        presentation: question_presentation(&request),
        request,
        timeout_ms: None,
        automatic_resolution: None,
    })
}

fn encode_decision(request: &ControlRequest, decision: Option<&ControlDecision>) -> Value {
    if matches!(request, ControlRequest::UserQuestion { .. }) {
        return encode_answers(decision);
    }

    match decision {
        Some(ControlDecision::AllowOnce) => json!({"decision": "accept"}),
        Some(ControlDecision::AllowForSession) => json!({"decision": "acceptForSession"}),
        Some(ControlDecision::Cancel) => json!({"decision": "cancel"}),
        Some(ControlDecision::Modified(value)) => {
            json!({"decision": "accept", "updatedInput": value})
        }
        Some(ControlDecision::PermissionsGranted { permissions, scope }) => {
            let permissions: serde_json::Map<_, _> = permissions
                .iter()
                .map(|permission| (permission.clone(), Value::Bool(true)))
                .collect();
            let scope = match scope {
                GrantScope::Turn => "turn",
                GrantScope::Session => "session",
            };

            json!({"permissions": permissions, "scope": scope})
        }
        Some(ControlDecision::Deny | ControlDecision::QuestionsAnswered(_)) | None => {
            json!({"decision": "decline"})
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{ControlDisposition, RootTurnIdentity, control_request};
    use vertebrae_core::session::{ThreadId, TurnId};

    fn approval(thread_id: &str, turn_id: &str) -> vertebrae_core::session::ControlRequestEnvelope {
        control_request(
            "item/commandExecution/requestApproval",
            &json!({
                "requestId": format!("approval-{thread_id}-{turn_id}"),
                "threadId": thread_id,
                "turnId": turn_id,
            }),
        )
        .expect("supported control request")
    }

    #[test]
    fn classifies_and_normalizes_early_root_controls_without_touching_children() {
        let identity = RootTurnIdentity::default();
        identity.set_root_thread(ThreadId::new("root-thread"));
        identity.begin_turn(TurnId::new("requested-root"));

        let mut early_root = approval("root-thread", "provider-root");
        assert_eq!(
            identity.prepare_control_request(&mut early_root),
            ControlDisposition::Forward
        );
        assert_eq!(early_root.turn_id, Some(TurnId::new("requested-root")));
        assert_eq!(early_root.thread_id, Some(ThreadId::new("root-thread")));
        assert_eq!(early_root.is_root, Some(true));

        let mut child = approval("child-thread", "child-turn");
        assert_eq!(
            identity.prepare_control_request(&mut child),
            ControlDisposition::Forward
        );
        assert_eq!(child.turn_id, Some(TurnId::new("child-turn")));
        assert_eq!(child.thread_id, Some(ThreadId::new("child-thread")));
        assert_eq!(child.is_root, Some(false));
    }

    #[test]
    fn root_turn_identity_is_bounded_and_rejects_the_replaced_provider_turn() {
        let identity = RootTurnIdentity::default();
        identity.set_root_thread(ThreadId::new("root-thread"));

        for index in 0..100 {
            let normalized = TurnId::new(format!("requested-{index}"));
            identity.begin_turn(normalized.clone());
            identity.bind_provider_turn(&format!("provider-{index}"), normalized.clone());
            identity.finish_turn(&normalized);
        }
        {
            let state = identity.state.lock().unwrap();
            assert!(state.active.is_none());
            assert_eq!(
                state.recent_provider_turn_id.as_deref(),
                Some("provider-99")
            );
        }

        identity.begin_turn(TurnId::new("requested-next"));
        let mut old = approval("root-thread", "provider-99");
        assert_eq!(
            identity.prepare_control_request(&mut old),
            ControlDisposition::RejectStale
        );
        assert_eq!(old.turn_id, Some(TurnId::new("provider-99")));

        identity.bind_provider_turn("provider-next", TurnId::new("requested-next"));
        let mut current = approval("root-thread", "provider-next");
        assert_eq!(
            identity.prepare_control_request(&mut current),
            ControlDisposition::Forward
        );
        assert_eq!(current.turn_id, Some(TurnId::new("requested-next")));

        identity.clear();
        let state = identity.state.lock().unwrap();
        assert!(state.active.is_none());
        assert!(state.recent_provider_turn_id.is_none());
    }
}
