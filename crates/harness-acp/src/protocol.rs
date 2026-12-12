use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};
use tokio_util::codec::{FramedRead, LinesCodec, LinesCodecError};
use vertebrae_core::session::HarnessError;
use vertebrae_harness_runtime::{ReapMode, reap_process_tree, signal_process_group};

const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

pub(crate) struct Process {
    pending_title: Option<Value>,
    child: Child,
    stdin: ChildStdin,
    stdout: FramedRead<ChildStdout, LinesCodec>,
    stderr: Option<tokio::task::JoinHandle<Option<&'static str>>>,
}

impl Process {
    #[expect(
        clippy::expect_used,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(crate) fn spawn(
        executable: &Path,
        args: &[String],
        environment: &BTreeMap<String, String>,
        cwd: &Path,
    ) -> Result<Self, HarnessError> {
        let mut command = Command::new(executable);
        command
            .args(args)
            .envs(environment)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(|error| {
            HarnessError::Unavailable(format!("Could not launch ACP agent: {error}"))
        })?;
        let stdin = child.stdin.take().expect("stdin was piped");
        let stdout = child.stdout.take().expect("stdout was piped");
        let mut stderr = child.stderr.take().expect("stderr was piped");
        let stderr = tokio::spawn(async move {
            // Retain a bounded prefix for classification. Agent stderr can
            // contain credentials, so only fixed diagnostic labels leave here.
            let mut prefix = Vec::new();
            let mut chunk = [0; 4096];
            while let Ok(size @ 1..) = stderr.read(&mut chunk).await {
                let retain = size.min(8192usize.saturating_sub(prefix.len()));
                prefix.extend_from_slice(&chunk[..retain]);
            }
            let text = String::from_utf8_lossy(&prefix).to_ascii_lowercase();
            if [
                "unknown option",
                "unrecognized argument",
                "unexpected argument",
            ]
            .iter()
            .any(|phrase| text.contains(phrase))
            {
                Some("check the configured agent arguments")
            } else if ["authentication", "unauthorized", "api key"]
                .iter()
                .any(|phrase| text.contains(phrase))
            {
                Some("check the agent's sign-in and credential configuration")
            } else if !text.is_empty() {
                Some("the agent wrote to stderr; check its local logs")
            } else {
                None
            }
        });
        Ok(Self {
            pending_title: None,
            stderr: Some(stderr),
            child,
            stdin,
            stdout: FramedRead::new(stdout, LinesCodec::new_with_max_length(MAX_MESSAGE_BYTES)),
        })
    }

    pub(crate) async fn read(&mut self) -> Result<Value, HarnessError> {
        if let Some(message) = self.pending_title.take() {
            return Ok(message);
        }
        self.read_wire().await
    }

    async fn read_wire(&mut self) -> Result<Value, HarnessError> {
        let Some(line) = self.stdout.next().await else {
            let outcome = reap_process_tree(
                &mut self.child,
                Duration::from_millis(250),
                ReapMode::WaitThenSignal,
            )
            .await;
            let hint = match self.stderr.take() {
                Some(mut task) => match timeout(Duration::from_millis(250), &mut task).await {
                    Ok(Ok(hint)) => hint,
                    Ok(Err(_)) => None,
                    Err(_) => {
                        task.abort();
                        None
                    }
                },
                None => None,
            };
            let status = outcome
                .status
                .filter(|_| !outcome.forced)
                .map_or_else(String::new, |status| format!(" ({status})"));
            let hint = hint.map_or_else(String::new, |hint| format!("; {hint}"));
            return Err(operation(format!(
                "ACP agent closed its output{status}{hint}"
            )));
        };
        let line = line.map_err(|error| match error {
            LinesCodecError::MaxLineLengthExceeded => {
                operation("ACP message exceeds the size limit")
            }
            LinesCodecError::Io(error) => operation(format!("Could not read ACP output: {error}")),
        })?;
        let message: Value = serde_json::from_str(&line)
            .map_err(|_| operation("ACP agent returned invalid JSON"))?;
        if message["jsonrpc"] != "2.0" {
            return Err(operation("ACP agent returned an invalid JSON-RPC envelope"));
        }
        Ok(message)
    }

    pub(crate) async fn write(&mut self, value: Value) -> Result<(), HarnessError> {
        let mut bytes =
            serde_json::to_vec(&value).map_err(|_| operation("Could not encode ACP message"))?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(operation("ACP message exceeds the size limit"));
        }
        bytes.push(b'\n');
        timeout(Duration::from_secs(5), self.stdin.write_all(&bytes))
            .await
            .map_err(|_| operation("ACP agent stopped reading input"))?
            .map_err(|_| operation("Could not write to ACP agent"))
    }

    pub(crate) async fn reject(&mut self, id: &Value) -> Result<(), HarnessError> {
        self.write(json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": -32601, "message": "Client method unavailable" }
        }))
        .await
    }

    pub(crate) async fn request(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
    ) -> Result<Value, HarnessError> {
        self.request_observing(id, method, params, |_| Ok(())).await
    }

    pub(crate) async fn request_observing(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        mut observe: impl FnMut(&Value) -> Result<(), HarnessError>,
    ) -> Result<Value, HarnessError> {
        let settings_session = match method {
            "session/set_config_option" | "session/set_mode" => params["sessionId"].as_str(),
            _ => None,
        };
        self.write(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .await?;
        loop {
            let message = self.read_wire().await?;
            if message["id"].as_u64() == Some(id) && message.get("method").is_none() {
                return response(message, method);
            }
            if message.get("method").is_some()
                && let Some(id) = message.get("id")
            {
                self.reject(id).await?;
            } else if message.get("method").is_some() {
                observe(&message)?;
                let params = &message["params"];
                let update = &params["update"];
                if settings_session.is_some_and(|id| params["sessionId"] == id)
                    && message["method"] == "session/update"
                    && update["sessionUpdate"] == "session_info_update"
                    && super::updates::session_title(update).is_some()
                {
                    self.pending_title = Some(message);
                }
            }
        }
    }

    pub(crate) async fn reap(&mut self) {
        let _ = reap_process_tree(
            &mut self.child,
            Duration::from_secs(2),
            ReapMode::SignalFirst,
        )
        .await;
        if let Some(task) = self.stderr.take() {
            task.abort();
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        signal_process_group(self.child.id(), true);
        if let Some(task) = self.stderr.take() {
            task.abort();
        }
    }
}

pub(crate) fn response(mut message: Value, method: &str) -> Result<Value, HarnessError> {
    if let Some(error) = message.get("error") {
        let code = error
            .get("code")
            .and_then(Value::as_i64)
            .ok_or_else(|| operation(format!("ACP {method} returned an invalid error code")))?;
        if !error.get("message").is_some_and(Value::is_string) {
            return Err(operation(format!(
                "ACP {method} returned a malformed error message"
            )));
        }
        if code == -32000 {
            return Err(operation(
                "ACP agent requires authentication. Sign in using the agent, then retry.",
            ));
        }
        if code == -32002 && matches!(method, "session/load" | "session/resume" | "session/fork") {
            return Err(operation(
                "The ACP adapter no longer has this saved session. Start a new chat to continue.",
            ));
        }
        // Provider error text can contain credentials or private request data.
        return Err(operation(format!("ACP {method} failed (code {code})")));
    }
    message
        .as_object_mut()
        .and_then(|fields| fields.remove("result"))
        .ok_or_else(|| operation(format!("ACP {method} response is missing its result")))
}

pub(crate) fn operation(message: impl Into<String>) -> HarnessError {
    HarnessError::Operation(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_saved_session_has_a_redacted_actionable_error() {
        for method in ["session/load", "session/resume", "session/fork"] {
            let error = response(
                json!({"error": {"code": -32002, "message": "private data"}}),
                method,
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("Start a new chat"));
            assert!(!error.contains("private data"));
        }
    }

    #[test]
    fn distinguishes_malformed_codes_from_zero_without_exposing_agent_text() {
        for error in [
            json!({"message": "bad"}),
            json!({"code": "0", "message": "bad"}),
        ] {
            let error = response(json!({"error": error}), "initialize").unwrap_err();
            assert!(error.to_string().contains("invalid error code"));
        }
        let error = response(
            json!({"error": {"code": 0, "message": "private data"}}),
            "initialize",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("code 0"));
        assert!(!error.contains("private data"));
    }
}
