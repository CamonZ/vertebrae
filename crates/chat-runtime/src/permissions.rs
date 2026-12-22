//! Local chat permission bridge for agent approval prompts.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[cfg(unix)]
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

use vertebrae_core::session::{
    ApprovalCategory, ControlDecision, ControlRequest, ControlRequestEnvelope, ControlResolution,
    HarnessError, QuestionAnswer, ResolutionSource,
};

use crate::gate::LocalChatGateBinding;

#[cfg(unix)]
use crate::events::{PermissionRequestEvent, UserQuestion, UserQuestionOption};

pub(crate) const ASK_USER_QUESTION_TOOL: &str = "AskUserQuestion";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionBridgeError {
    NotFound(String),
    Unavailable,
    Invalid(String),
    Internal(String),
}

#[cfg(unix)]
const MAX_UNIX_SOCKET_PATH_BYTES: usize = 100;
#[cfg(unix)]
const PERMISSION_SOCKET_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPermissionDecision {
    pub behavior: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_input: Option<serde_json::Value>,
}

#[cfg(unix)]
#[derive(Debug, Deserialize)]
struct PermissionSocketRequest {
    request_id: String,
    tool_name: String,
    tool_use_id: String,
    #[serde(default)]
    input: serde_json::Value,
}

struct PendingPermission {
    session_id: String,
    tool_name: String,
    input: serde_json::Value,
    response_tx: std::sync::mpsc::Sender<LocalPermissionDecision>,
}

struct PendingHarnessControl {
    session_id: String,
    request: ControlRequestEnvelope,
    response_tx: tokio::sync::oneshot::Sender<LocalPermissionDecision>,
}

struct PendingHarnessControlCleanup {
    request_id: String,
    pending: Arc<Mutex<HashMap<String, PendingHarnessControl>>>,
}

impl Drop for PendingHarnessControlCleanup {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&self.request_id);
        }
    }
}

#[cfg(unix)]
fn required_nonempty_string(
    record: &serde_json::Map<String, serde_json::Value>,
    field: &str,
    context: &str,
) -> Result<String, String> {
    record
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| format!("{context} requires a non-empty {field}"))
}

#[cfg(unix)]
fn parse_ask_user_question_input(input: &serde_json::Value) -> Result<Vec<UserQuestion>, String> {
    let questions = input
        .get("questions")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "AskUserQuestion input must contain a questions array".to_string())?;
    if questions.is_empty() {
        return Err("AskUserQuestion questions must not be empty".to_string());
    }

    questions
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let ctx = format!("AskUserQuestion question {}", index + 1);
            let record = value
                .as_object()
                .ok_or_else(|| format!("{ctx} must be an object"))?;
            let options = record
                .get("options")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| format!("{ctx} must contain an options array"))?
                .iter()
                .enumerate()
                .map(|(opt_index, option)| {
                    let opt_ctx = format!("{ctx} option {}", opt_index + 1);
                    let option = option
                        .as_object()
                        .ok_or_else(|| format!("{opt_ctx} must be an object"))?;
                    Ok(UserQuestionOption {
                        label: required_nonempty_string(option, "label", &opt_ctx)?,
                        description: required_nonempty_string(option, "description", &opt_ctx)?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;

            Ok(UserQuestion {
                question: required_nonempty_string(record, "question", &ctx)?,
                header: required_nonempty_string(record, "header", &ctx)?,
                options,
                multi_select: match record.get("multiSelect") {
                    None => false,
                    Some(value) => value
                        .as_bool()
                        .ok_or_else(|| format!("{ctx} requires boolean multiSelect"))?,
                },
            })
        })
        .collect()
}

fn validate_ask_user_question_decision(
    original_input: &serde_json::Value,
    decision: &LocalPermissionDecision,
) -> Result<(), String> {
    if decision.behavior != "allow" {
        return Ok(());
    }
    let updated = decision
        .updated_input
        .as_ref()
        .ok_or_else(|| "AskUserQuestion allow decision requires updatedInput".to_string())?;
    if updated.get("questions") != original_input.get("questions") {
        return Err(
            "AskUserQuestion updatedInput must preserve the original questions".to_string(),
        );
    }
    let answers = updated
        .get("answers")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "AskUserQuestion updatedInput requires an answers object".to_string())?;
    let questions = original_input
        .get("questions")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "AskUserQuestion original input has no questions array".to_string())?;
    for question in questions {
        let text = question
            .get("question")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "AskUserQuestion question text is missing".to_string())?;
        if !answers.get(text).is_some_and(serde_json::Value::is_string) {
            return Err(format!(
                "AskUserQuestion answer for exact question text {text:?} must be a string"
            ));
        }
    }
    Ok(())
}

#[derive(Clone)]
pub struct PermissionBridge {
    pending_permissions: Arc<Mutex<HashMap<String, PendingPermission>>>,
    pending_harness_controls: Arc<Mutex<HashMap<String, PendingHarnessControl>>>,
    /// Gate chats by backend session ID. Their bound submission command is
    /// approved without prompting, whichever harness asks.
    gate_bindings: Arc<Mutex<HashMap<String, LocalChatGateBinding>>>,
}

#[cfg(unix)]
pub(crate) struct PermissionSocketGuard {
    path: std::path::PathBuf,
    directory: std::path::PathBuf,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(unix)]
impl PermissionSocketGuard {
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(unix)]
impl Drop for PermissionSocketGuard {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Err(err) = std::fs::remove_file(&self.path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "Failed to remove vtb-gate permission socket {:?}: {}",
                    self.path,
                    err
                );
            }
        }
        if let Err(err) = std::fs::remove_dir(&self.directory) {
            if err.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "Failed to remove vtb-gate permission socket directory {:?}: {}",
                    self.directory,
                    err
                );
            }
        }
    }
}

impl PermissionBridge {
    pub(crate) fn new() -> Self {
        Self {
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
            pending_harness_controls: Arc::new(Mutex::new(HashMap::new())),
            gate_bindings: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Approve `session_id`'s submission for `gate` without prompting.
    pub(crate) fn bind_gate(&self, session_id: &str, gate: LocalChatGateBinding) {
        if let Ok(mut bindings) = self.gate_bindings.lock() {
            bindings.insert(session_id.to_string(), gate);
        }
    }

    /// Bind `gate` unless `session_id` is already bound to its execution.
    /// Returns whether the binding changed, so a duplicate refresh for the
    /// same waiting execution delivers nothing.
    pub(crate) fn rebind_gate(&self, session_id: &str, gate: LocalChatGateBinding) -> bool {
        let Ok(mut bindings) = self.gate_bindings.lock() else {
            return false;
        };
        if bindings
            .get(session_id)
            .is_some_and(|bound| bound.execution_id == gate.execution_id)
        {
            return false;
        }
        bindings.insert(session_id.to_string(), gate);
        true
    }

    pub(crate) fn unbind_gate(&self, session_id: &str) {
        if let Ok(mut bindings) = self.gate_bindings.lock() {
            bindings.remove(session_id);
        }
    }

    #[cfg(test)]
    pub(crate) fn has_gate_binding(&self, session_id: &str) -> bool {
        self.gate_bindings
            .lock()
            .is_ok_and(|bindings| bindings.contains_key(session_id))
    }

    fn gate_allows(&self, session_id: &str, command: &str) -> bool {
        self.gate_bindings.lock().is_ok_and(|bindings| {
            bindings
                .get(session_id)
                .is_some_and(|gate| gate.allows_command(command))
        })
    }

    pub(crate) fn pending_harness_control_count_for_session(&self, session_id: &str) -> usize {
        self.pending_harness_controls
            .lock()
            .map(|pending| {
                pending
                    .values()
                    .filter(|pending| pending.session_id == session_id)
                    .count()
            })
            .unwrap_or_default()
    }

    pub fn queue_harness_control_for_tests(
        &self,
        session_id: &str,
        request: ControlRequestEnvelope,
    ) -> tokio::sync::oneshot::Receiver<LocalPermissionDecision> {
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        self.pending_harness_controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                request.request_id.to_string(),
                PendingHarnessControl {
                    session_id: session_id.to_string(),
                    request,
                    response_tx,
                },
            );
        response_rx
    }

    pub(crate) async fn request_harness_control(
        &self,
        backend_session_id: &str,
        permission_emitter: Option<crate::harness::PermissionEventEmitter>,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        if requested_command(&request)
            .is_some_and(|command| self.gate_allows(backend_session_id, command))
        {
            return local_decision_to_control_resolution(&request, allow_decision(None));
        }
        let permission_emitter = permission_emitter.ok_or_else(|| {
            HarnessError::Control(
                "Permission event emitter is unavailable for a control request".into(),
            )
        })?;
        let request_id = request.request_id.to_string();
        let event = harness_permission_event(backend_session_id, &request)?;
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        {
            let mut pending = self.pending_harness_controls.lock().map_err(|_| {
                HarnessError::Control("permission responder lock is poisoned".into())
            })?;
            if pending.contains_key(&request_id) {
                return Err(HarnessError::Control(format!(
                    "duplicate permission request id: {request_id}"
                )));
            }
            pending.insert(
                request_id.clone(),
                PendingHarnessControl {
                    session_id: backend_session_id.to_string(),
                    request: request.clone(),
                    response_tx,
                },
            );
        }
        let _cleanup = PendingHarnessControlCleanup {
            request_id: request_id.clone(),
            pending: self.pending_harness_controls.clone(),
        };
        if let Err(error) = permission_emitter(event) {
            return Err(HarnessError::Control(format!(
                "failed to emit permission request event: {error}"
            )));
        }
        let decision = response_rx
            .await
            .map_err(|_| HarnessError::Control("permission request was cancelled".to_string()))?;
        local_decision_to_control_resolution(&request, decision)
    }

    #[cfg(unix)]
    fn bind_permission_socket(
        session_id: &str,
    ) -> Result<
        (
            std::path::PathBuf,
            std::path::PathBuf,
            std::os::unix::net::UnixListener,
        ),
        String,
    > {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        let path = Self::permission_socket_path(session_id);
        let path_len = path.as_os_str().as_bytes().len();
        if path_len >= MAX_UNIX_SOCKET_PATH_BYTES {
            return Err(format!(
                "permission socket path is {path_len} bytes; must be shorter than {MAX_UNIX_SOCKET_PATH_BYTES}: {:?}",
                path
            ));
        }

        let directory = path
            .parent()
            .ok_or_else(|| format!("permission socket path has no parent: {:?}", path))?
            .to_path_buf();
        Self::prepare_permission_socket_directory(&directory)?;
        if let Err(err) = std::fs::remove_file(&path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("failed to remove stale permission socket: {err}"));
            }
        }

        let listener = UnixListener::bind(&path)
            .map_err(|err| format!("failed to bind permission socket {:?}: {err}", path))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|err| format!("failed to set permission socket mode: {err}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|err| format!("failed to set permission socket nonblocking: {err}"))?;
        Ok((path, directory, listener))
    }

    #[cfg(unix)]
    pub(crate) fn start_socket(
        &self,
        session_id: &str,
        permission_emitter: crate::harness::PermissionEventEmitter,
    ) -> Result<PermissionSocketGuard, String> {
        let (path, directory, listener) = Self::bind_permission_socket(session_id)?;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let session_id_for_listener = session_id.to_string();
        let bridge = self.clone();

        std::thread::spawn(move || {
            while !stop_for_thread.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        let permission_emitter = permission_emitter.clone();
                        let session_id = session_id_for_listener.clone();
                        let bridge = bridge.clone();
                        std::thread::spawn(move || {
                            bridge.handle_permission_socket_connection(
                                stream,
                                session_id,
                                permission_emitter,
                            );
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(err) => {
                        log::error!("vtb-gate permission socket accept failed: {}", err);
                        break;
                    }
                }
            }
        });

        Ok(PermissionSocketGuard {
            path,
            directory,
            stop,
        })
    }

    #[cfg(unix)]
    fn permission_socket_path(session_id: &str) -> std::path::PathBuf {
        use std::os::unix::ffi::OsStrExt;

        let directory_name = format!("vtbg-{}", Self::short_socket_id(session_id));
        let temp_path = std::env::temp_dir().join(&directory_name).join("p.sock");
        if temp_path.as_os_str().as_bytes().len() < MAX_UNIX_SOCKET_PATH_BYTES {
            return temp_path;
        }

        std::path::PathBuf::from("/tmp")
            .join(directory_name)
            .join("p.sock")
    }

    #[cfg(unix)]
    fn short_socket_id(session_id: &str) -> String {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in session_id.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    #[cfg(unix)]
    fn prepare_permission_socket_directory(directory: &std::path::Path) -> Result<(), String> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

        match std::fs::symlink_metadata(directory) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(format!(
                        "permission socket directory must not be a symlink: {:?}",
                        directory
                    ));
                }
                if !metadata.is_dir() {
                    return Err(format!(
                        "permission socket directory path is not a directory: {:?}",
                        directory
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                builder.mode(0o700);
                if let Err(create_err) = builder.create(directory) {
                    if create_err.kind() != std::io::ErrorKind::AlreadyExists {
                        return Err(format!(
                            "failed to create permission socket directory {:?}: {create_err}",
                            directory
                        ));
                    }
                }
            }
            Err(err) => {
                return Err(format!(
                    "failed to inspect permission socket directory {:?}: {err}",
                    directory
                ));
            }
        }

        let metadata = std::fs::symlink_metadata(directory).map_err(|err| {
            format!(
                "failed to inspect permission socket directory {:?}: {err}",
                directory
            )
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(format!(
                "permission socket directory must be a real directory: {:?}",
                directory
            ));
        }
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).map_err(|err| {
            format!(
                "failed to set permission socket directory mode {:?}: {err}",
                directory
            )
        })
    }

    #[cfg(unix)]
    fn read_permission_socket_request(
        stream: &mut std::os::unix::net::UnixStream,
    ) -> Result<PermissionSocketRequest, String> {
        stream
            .set_nonblocking(false)
            .map_err(|err| format!("failed to make permission socket blocking: {err}"))?;
        stream
            .set_read_timeout(Some(PERMISSION_SOCKET_READ_TIMEOUT))
            .map_err(|err| format!("failed to set permission socket read timeout: {err}"))?;
        let reader_stream = stream
            .try_clone()
            .map_err(|err| format!("failed to clone permission socket stream: {err}"))?;
        let mut reader = std::io::BufReader::new(reader_stream);
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|err| format!("failed to read permission socket request: {err}"))?;
        if bytes == 0 {
            return Err("permission socket closed before a request was sent".to_string());
        }
        serde_json::from_str(line.trim_end())
            .map_err(|err| format!("invalid permission socket request: {err}"))
    }

    #[cfg(unix)]
    fn socket_permission_event(
        request: PermissionSocketRequest,
        session_id: String,
    ) -> PermissionRequestEvent {
        let (questions, input_error) = if request.tool_name == ASK_USER_QUESTION_TOOL {
            match parse_ask_user_question_input(&request.input) {
                Ok(questions) => (Some(questions), None),
                Err(error) => {
                    log::warn!(
                        "Malformed AskUserQuestion permission request {}: {}",
                        request.request_id,
                        error
                    );
                    (None, Some(error))
                }
            }
        } else {
            (None, None)
        };
        PermissionRequestEvent {
            scope: None,
            question_presentation: None,
            request_id: request.request_id,
            session_id: Some(session_id),
            turn_id: None,
            thread_id: None,
            is_root: true,
            message: Some(format!("{} needs approval", request.tool_name)),
            tool_name: request.tool_name,
            tool_use_id: request.tool_use_id,
            input: request.input,
            questions,
            input_error,
        }
    }

    #[cfg(unix)]
    fn handle_permission_socket_connection(
        &self,
        mut stream: std::os::unix::net::UnixStream,
        session_id: String,
        permission_emitter: crate::harness::PermissionEventEmitter,
    ) {
        let request = match Self::read_permission_socket_request(&mut stream) {
            Ok(request) => request,
            Err(message) => {
                let _ = Self::write_permission_socket_error(&mut stream, message);
                return;
            }
        };

        if request.tool_name == "Bash"
            && request
                .input
                .get("command")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|command| self.gate_allows(&session_id, command))
        {
            let decision = allow_decision(Some(request.input));
            if let Err(err) = Self::write_permission_socket_decision(&mut stream, &decision) {
                log::warn!("Failed to approve gate submission over the permission socket: {err}");
            }
            return;
        }

        let (response_tx, response_rx) = std::sync::mpsc::channel();
        if let Err(message) = self.register_pending_request(&request, &session_id, response_tx) {
            let _ = Self::write_permission_socket_error(&mut stream, message);
            return;
        }

        let request_id = request.request_id.clone();
        let event = Self::socket_permission_event(request, session_id);
        if let Err(err) = permission_emitter(event) {
            self.remove_pending_request(&request_id);
            let _ = Self::write_permission_socket_error(
                &mut stream,
                format!("failed to emit permission request event: {err}"),
            );
            return;
        }

        self.await_permission_socket_decision(&mut stream, &request_id, response_rx);
    }

    #[cfg(unix)]
    fn await_permission_socket_decision(
        &self,
        stream: &mut std::os::unix::net::UnixStream,
        request_id: &str,
        response_rx: std::sync::mpsc::Receiver<LocalPermissionDecision>,
    ) {
        let _ = stream.set_nonblocking(true);
        let mut peer_probe = [0u8; 1];
        loop {
            match response_rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(decision) => {
                    let _ = stream.set_nonblocking(false);
                    if let Err(err) = Self::write_permission_socket_decision(stream, &decision) {
                        let _ = Self::write_permission_socket_error(
                            stream,
                            format!("failed to serialize permission decision: {err}"),
                        );
                    }
                    return;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    match std::io::Read::read(stream, &mut peer_probe) {
                        Ok(0) => {
                            self.remove_pending_request(request_id);
                            return;
                        }
                        Ok(_) => {}
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                            ) => {}
                        Err(_) => {
                            self.remove_pending_request(request_id);
                            return;
                        }
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = Self::write_permission_socket_error(
                        stream,
                        "permission request was cancelled".to_string(),
                    );
                    return;
                }
            }
        }
    }

    #[cfg(unix)]
    fn register_pending_request(
        &self,
        request: &PermissionSocketRequest,
        session_id: &str,
        response_tx: std::sync::mpsc::Sender<LocalPermissionDecision>,
    ) -> Result<(), String> {
        let mut pending = self
            .pending_permissions
            .lock()
            .map_err(|_| "permission responder lock is poisoned".to_string())?;
        if pending.contains_key(&request.request_id) {
            return Err(format!(
                "duplicate permission request id: {}",
                request.request_id
            ));
        }
        pending.insert(
            request.request_id.clone(),
            PendingPermission {
                session_id: session_id.to_string(),
                tool_name: request.tool_name.clone(),
                input: request.input.clone(),
                response_tx,
            },
        );
        Ok(())
    }

    #[cfg(unix)]
    fn remove_pending_request(&self, request_id: &str) {
        if let Ok(mut pending) = self.pending_permissions.lock() {
            pending.remove(request_id);
        }
    }

    #[cfg(unix)]
    fn write_permission_socket_error(
        stream: &mut std::os::unix::net::UnixStream,
        message: String,
    ) -> std::io::Result<()> {
        Self::write_permission_socket_decision(
            stream,
            &LocalPermissionDecision {
                behavior: "deny".to_string(),
                message: Some(message),
                updated_input: None,
            },
        )
    }

    #[cfg(unix)]
    fn write_permission_socket_decision(
        stream: &mut std::os::unix::net::UnixStream,
        decision: &LocalPermissionDecision,
    ) -> std::io::Result<()> {
        let line = serde_json::to_string(decision).map_err(std::io::Error::other)?;
        stream.write_all(line.as_bytes())?;
        stream.write_all(b"\n")?;
        stream.flush()
    }

    pub(crate) fn resolve_permission_request(
        &self,
        request_id: &str,
        decision: LocalPermissionDecision,
    ) -> Result<serde_json::Value, PermissionBridgeError> {
        let pending = {
            let mut pending = self.pending_permissions.lock().map_err(|_| {
                PermissionBridgeError::Internal("permission responder lock is poisoned".to_string())
            })?;
            let Some(request) = pending.get(request_id) else {
                drop(pending);
                return self.resolve_harness_control(request_id, decision);
            };
            if request.tool_name == ASK_USER_QUESTION_TOOL {
                validate_ask_user_question_decision(&request.input, &decision)
                    .map_err(PermissionBridgeError::Invalid)?;
            }
            pending.remove(request_id)
        }
        .ok_or_else(|| {
            PermissionBridgeError::Internal(format!(
                "permission request disappeared while resolving: {request_id}"
            ))
        })?;
        pending
            .response_tx
            .send(decision.clone())
            .map_err(|_| PermissionBridgeError::Unavailable)?;
        serde_json::to_value(decision)
            .map_err(|err| PermissionBridgeError::Internal(err.to_string()))
    }

    pub(crate) fn fail_pending_permissions_for_session(
        &self,
        session_id: &str,
        cancellation_message: impl Into<String>,
    ) {
        let cancellation_message = cancellation_message.into();
        let pending_for_session = {
            let mut pending = match self.pending_permissions.lock() {
                Ok(pending) => pending,
                Err(_) => return,
            };
            let request_ids: Vec<String> = pending
                .iter()
                .filter(|(_request_id, pending)| pending.session_id == session_id)
                .map(|(request_id, _pending)| request_id.clone())
                .collect();
            request_ids
                .into_iter()
                .filter_map(|request_id| pending.remove(&request_id))
                .collect::<Vec<_>>()
        };

        for pending in pending_for_session {
            let _ = pending.response_tx.send(LocalPermissionDecision {
                behavior: "deny".to_string(),
                message: Some(cancellation_message.clone()),
                updated_input: None,
            });
        }

        let pending_controls = {
            let mut pending = match self.pending_harness_controls.lock() {
                Ok(pending) => pending,
                Err(_) => return,
            };
            let request_ids = pending
                .iter()
                .filter(|(_, pending)| pending.session_id == session_id)
                .map(|(request_id, _)| request_id.clone())
                .collect::<Vec<_>>();
            request_ids
                .into_iter()
                .filter_map(|request_id| pending.remove(&request_id))
                .collect::<Vec<_>>()
        };
        for pending in pending_controls {
            let _ = pending.response_tx.send(LocalPermissionDecision {
                behavior: "deny".into(),
                message: Some(cancellation_message.clone()),
                updated_input: None,
            });
        }
    }

    fn resolve_harness_control(
        &self,
        request_id: &str,
        decision: LocalPermissionDecision,
    ) -> Result<serde_json::Value, PermissionBridgeError> {
        let mut pending_controls = self.pending_harness_controls.lock().map_err(|_| {
            PermissionBridgeError::Internal("permission responder lock is poisoned".into())
        })?;
        let pending = pending_controls
            .get(request_id)
            .ok_or_else(|| PermissionBridgeError::NotFound(request_id.to_string()))?;
        if matches!(pending.request.request, ControlRequest::UserQuestion { .. }) {
            validate_harness_question_decision(&pending.request, &decision)
                .map_err(PermissionBridgeError::Invalid)?;
        }
        let pending = pending_controls
            .remove(request_id)
            .ok_or_else(|| PermissionBridgeError::NotFound(request_id.to_string()))?;
        drop(pending_controls);
        pending
            .response_tx
            .send(decision.clone())
            .map_err(|_| PermissionBridgeError::Unavailable)?;
        serde_json::to_value(decision)
            .map_err(|error| PermissionBridgeError::Internal(error.to_string()))
    }
}

type RequestParts = (
    String,
    String,
    serde_json::Value,
    Option<String>,
    Option<Vec<crate::events::UserQuestion>>,
);

fn user_question_event_parts(
    request_id: &str,
    questions: &[vertebrae_core::session::UserQuestion],
) -> RequestParts {
    let provider_questions = questions
        .iter()
        .map(|question| {
            serde_json::json!({
                "question": question.prompt,
                "header": question.header.as_deref().unwrap_or("Question"),
                "options": question.options.iter().map(|option| serde_json::json!({
                    "label": option.label,
                    "description": option.description.clone().unwrap_or_default(),
                })).collect::<Vec<_>>(),
                "multiSelect": question.multiple,
            })
        })
        .collect::<Vec<_>>();
    let ui_questions = questions
        .iter()
        .map(|question| crate::events::UserQuestion {
            question: question.prompt.clone(),
            header: question.header.clone().unwrap_or_else(|| "Question".into()),
            options: question
                .options
                .iter()
                .map(|option| crate::events::UserQuestionOption {
                    label: option.label.clone(),
                    description: option.description.clone().unwrap_or_default(),
                })
                .collect(),
            multi_select: question.multiple,
        })
        .collect();
    (
        ASK_USER_QUESTION_TOOL.into(),
        request_id.to_string(),
        serde_json::json!({ "questions": provider_questions }),
        Some("Claude needs an answer".into()),
        Some(ui_questions),
    )
}

fn approval_event_parts(
    request_id: &str,
    approval: &vertebrae_core::session::ApprovalRequest,
) -> RequestParts {
    let details = approval.details.as_ref();
    let tool_name = details
        .and_then(|d| d.get("tool_name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&approval.title)
        .to_string();
    let tool_use_id = details
        .and_then(|d| d.get("tool_use_id"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(request_id)
        .to_string();
    let input = details
        .and_then(|d| d.get("input"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    (
        tool_name,
        tool_use_id,
        input,
        Some(approval.title.clone()),
        None,
    )
}

fn harness_permission_event(
    backend_session_id: &str,
    request: &ControlRequestEnvelope,
) -> Result<crate::events::PermissionRequestEvent, HarnessError> {
    let (tool_name, tool_use_id, input, message, questions) = match &request.request {
        ControlRequest::Approval(approval) => {
            approval_event_parts(request.request_id.as_str(), approval)
        }
        ControlRequest::UserQuestion { questions } => {
            user_question_event_parts(request.request_id.as_str(), questions)
        }
        ControlRequest::PermissionGrant(_) => (
            "PermissionGrant".into(),
            request.request_id.to_string(),
            serde_json::json!({}),
            Some("Claude needs additional permissions".into()),
            None,
        ),
    };
    let presentation = request.presentation.as_ref();
    Ok(crate::events::PermissionRequestEvent {
        scope: None,
        question_presentation: presentation
            .and_then(|value| value.question_presentation)
            .map(|kind| match kind {
                vertebrae_core::session::QuestionPresentation::Approval => {
                    crate::events::QuestionPresentation::Approval
                }
                vertebrae_core::session::QuestionPresentation::FixedChoice => {
                    crate::events::QuestionPresentation::FixedChoice
                }
            }),
        request_id: request.request_id.to_string(),
        session_id: Some(backend_session_id.to_string()),
        turn_id: request.turn_id.as_ref().map(ToString::to_string),
        thread_id: request.thread_id.as_ref().map(ToString::to_string),
        is_root: request.is_root.unwrap_or(true),
        tool_name: presentation
            .and_then(|value| value.tool_name.clone())
            .unwrap_or(tool_name),
        tool_use_id: presentation
            .and_then(|value| value.tool_call_id.as_ref().map(ToString::to_string))
            .unwrap_or(tool_use_id),
        input: presentation
            .and_then(|value| value.input.clone())
            .unwrap_or(input),
        message: presentation
            .and_then(|value| value.message.clone())
            .or(message),
        questions,
        input_error: None,
    })
}

fn validate_harness_question_decision(
    request: &ControlRequestEnvelope,
    decision: &LocalPermissionDecision,
) -> Result<(), String> {
    if decision.behavior != "allow" {
        return Ok(());
    }
    let answers = decision
        .updated_input
        .as_ref()
        .and_then(|input| input.get("answers"))
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "AskUserQuestion updatedInput requires an answers object".to_string())?;
    let ControlRequest::UserQuestion { questions } = &request.request else {
        return Err("question validation received a non-question request".into());
    };
    for question in questions {
        let answer = answers
            .get(&question.prompt)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                format!(
                    "AskUserQuestion answer for exact question text {:?} must be a string",
                    question.prompt
                )
            })?;
        if !question.free_form && !question.options.iter().any(|option| option.label == answer) {
            return Err("Select one of the choices supplied by the agent.".into());
        }
    }
    Ok(())
}

/// An approval, optionally replacing the tool input.
fn allow_decision(updated_input: Option<serde_json::Value>) -> LocalPermissionDecision {
    LocalPermissionDecision {
        behavior: "allow".to_string(),
        message: None,
        updated_input,
    }
}

/// The shell command a command-execution approval would run: Codex reports
/// it in the request params, Claude in the tool input.
fn requested_command(request: &ControlRequestEnvelope) -> Option<&str> {
    let ControlRequest::Approval(approval) = &request.request else {
        return None;
    };
    if approval.category != ApprovalCategory::CommandExecution {
        return None;
    }
    let details = approval.details.as_ref();
    details
        .and_then(|details| details.get("command"))
        .or_else(|| details?.get("input")?.get("command"))
        .or_else(|| {
            request
                .presentation
                .as_ref()?
                .input
                .as_ref()?
                .get("command")
        })
        .and_then(serde_json::Value::as_str)
}

pub fn local_decision_to_control_resolution(
    request: &ControlRequestEnvelope,
    decision: LocalPermissionDecision,
) -> Result<ControlResolution, HarnessError> {
    let control_decision = if decision.behavior == "allow" {
        match &request.request {
            ControlRequest::UserQuestion { questions } => {
                let answers = decision
                    .updated_input
                    .as_ref()
                    .and_then(|input| input.get("answers"))
                    .and_then(serde_json::Value::as_object)
                    .ok_or_else(|| {
                        HarnessError::Control(
                            "AskUserQuestion updatedInput requires an answers object".into(),
                        )
                    })?;
                ControlDecision::QuestionsAnswered(
                    questions
                        .iter()
                        .map(|question| {
                            let answer = answers
                                .get(&question.prompt)
                                .and_then(serde_json::Value::as_str);
                            QuestionAnswer {
                                question_id: question.id.clone(),
                                selected_option_ids: if question.free_form {
                                    Vec::new()
                                } else {
                                    question
                                        .options
                                        .iter()
                                        .filter(|option| Some(option.label.as_str()) == answer)
                                        .map(|option| option.id.clone())
                                        .collect()
                                },
                                free_form: answer.filter(|_| question.free_form).map(str::to_owned),
                            }
                        })
                        .collect(),
                )
            }
            ControlRequest::Approval(_) | ControlRequest::PermissionGrant(_) => decision
                .updated_input
                .map(ControlDecision::Modified)
                .unwrap_or(ControlDecision::AllowOnce),
        }
    } else {
        ControlDecision::Deny
    };
    Ok(ControlResolution {
        request_id: request.request_id.clone(),
        source: ResolutionSource::Consumer,
        decision: Some(control_decision),
        message: decision.message,
    })
}

#[cfg(test)]
mod tests;
