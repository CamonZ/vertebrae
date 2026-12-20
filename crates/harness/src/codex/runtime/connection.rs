use std::{collections::HashMap, pin::Pin, sync::Arc, time::Duration};

use futures::{Sink, SinkExt, Stream, StreamExt};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex as AsyncMutex, OwnedMutexGuard, mpsc, oneshot, watch},
    task::JoinHandle,
};
#[cfg(test)]
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::{tungstenite, tungstenite::Message};
use vertebrae_core::session::{ControlSink, HarnessError, ThreadId, TurnId};

use super::control::{RootTurnIdentity, control_response, dispatch_control};
use super::subscription::OwnedThreads;
use super::trace::log_raw_traffic;
use crate::codex::{CodexAppServerEndpoint, required_string};

pub(crate) type WsSink = Pin<Box<dyn Sink<Message, Error = tungstenite::Error> + Send>>;
pub(crate) type WsSource = Pin<Box<dyn Stream<Item = Result<Message, tungstenite::Error>> + Send>>;
type NotificationReceiver = mpsc::Receiver<NotificationMessage>;
#[derive(Clone)]
pub(crate) struct NotificationMessage {
    pub(super) method: String,
    pub(super) params: Value,
}

pub(crate) struct PendingResponse {
    tx: oneshot::Sender<Result<Value, HarnessError>>,
    normalized_root_turn_id: Option<TurnId>,
}
pub(crate) async fn open_websocket(
    endpoint: &CodexAppServerEndpoint,
) -> Result<(WsSink, WsSource), HarnessError> {
    let unavailable = |error: &dyn std::fmt::Display| {
        HarnessError::Unavailable(format!("failed to connect to Codex App Server: {error}"))
    };
    match endpoint {
        #[cfg(test)]
        CodexAppServerEndpoint::WebSocketUrl(url) => {
            // JSON-RPC frames are small and often back to back
            // (`initialized` then `thread/start`); Nagle would hold the second
            // until the peer's delayed ACK, stalling it by ~40ms on Linux.
            let (stream, _) = connect_async_with_config(url.as_str(), None, true)
                .await
                .map_err(|error| unavailable(&error))?;
            let (writer, reader) = stream.split();
            Ok((Box::pin(writer), Box::pin(reader)))
        }
        #[cfg(unix)]
        CodexAppServerEndpoint::UnixSocket(path) => {
            let socket = tokio::net::UnixStream::connect(path)
                .await
                .map_err(|error| unavailable(&format!("{}: {error}", path.display())))?;
            let (stream, _) = tokio_tungstenite::client_async("ws://localhost/", socket)
                .await
                .map_err(|error| unavailable(&error))?;
            let (writer, reader) = stream.split();
            Ok((Box::pin(writer), Box::pin(reader)))
        }
        #[cfg(not(unix))]
        CodexAppServerEndpoint::UnixSocket(path) => Err(HarnessError::Unavailable(format!(
            "Codex App Server control socket {} requires Unix domain sockets",
            path.display()
        ))),
    }
}

/// Codex rejects requests with `-32600 Server is draining` while the managed
/// daemon restarts; the caller reconnects and retries.
pub(crate) fn is_draining(error: &HarnessError) -> bool {
    let text = error.to_string();
    text.contains("draining") && text.contains("(-32600)")
}

/// Codex rejects `thread/resume` for a thread without a rollout under this
/// `CODEX_HOME` with `-32600 no rollout found for thread id …`.
pub(crate) fn is_missing_thread(error: &HarnessError) -> bool {
    let text = error.to_string();
    text.contains("no rollout found") && text.contains("(-32600)")
}

pub(crate) struct CodexConnection {
    writer: Arc<AsyncMutex<WsSink>>,
    pending: Arc<AsyncMutex<HashMap<String, PendingResponse>>>,
    next_id: AsyncMutex<u64>,
    notifications: Arc<AsyncMutex<NotificationReceiver>>,
    pub(crate) closed: watch::Sender<Option<String>>,
    reader: AsyncMutex<Option<JoinHandle<()>>>,
    pub(super) root_turn_identity: Arc<RootTurnIdentity>,
}

async fn send_frame(writer: &AsyncMutex<WsSink>, value: Value) -> Result<(), HarnessError> {
    let text = value.to_string();
    log_raw_traffic("send", &text);
    writer
        .lock()
        .await
        .send(Message::Text(text))
        .await
        .map_err(|error| {
            HarnessError::Operation(format!("failed to send Codex App Server message: {error}"))
        })
}

struct ReaderContext {
    writer: Arc<AsyncMutex<WsSink>>,
    pending: Arc<AsyncMutex<HashMap<String, PendingResponse>>>,
    root_turn_identity: Arc<RootTurnIdentity>,
    owned_threads: Arc<OwnedThreads>,
    notification_tx: mpsc::Sender<NotificationMessage>,
    controls: crate::runtime::controls::ControlBroker<Value>,
}

impl ReaderContext {
    async fn run(mut self, mut reader: WsSource, closed: watch::Sender<Option<String>>) {
        let failure = loop {
            let frame = tokio::select! {
                frame = reader.next() => frame,
                Some(answer) = self.controls.next(), if !self.controls.is_empty() => {
                    if let Err(error) = send_frame(&self.writer, control_response(answer)).await {
                        break error.to_string();
                    }
                    continue;
                }
            };

            let Some(frame) = frame else {
                break "Codex App Server websocket ended".to_string();
            };
            let frame = match frame {
                Ok(frame) => frame,
                Err(error) => break format!("Codex App Server websocket read failed: {error}"),
            };
            let text = match frame {
                Message::Text(text) => text.to_string(),
                Message::Close(_) => break "Codex App Server websocket closed".into(),
                Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                    continue;
                }
            };

            log_raw_traffic("recv", &text);
            let message: crate::codex::CodexRpcMessage = match serde_json::from_str(&text) {
                Ok(message) => message,
                Err(error) => break format!("malformed Codex App Server JSON: {error}"),
            };
            if let Err(reason) = self.handle_message(message).await {
                break reason;
            }
        };

        let pending = std::mem::take(&mut *self.pending.lock().await);
        let _ = closed.send(Some(failure.clone()));
        for (_, entry) in pending {
            let _ = entry.tx.send(Err(HarnessError::Operation(failure.clone())));
        }
    }

    async fn handle_message(
        &mut self,
        message: crate::codex::CodexRpcMessage,
    ) -> Result<(), String> {
        if let Some(id) = message.id {
            if message.method.is_none() {
                self.resolve_pending(&id.to_string(), message.result, message.error)
                    .await;
                return Ok(());
            }
            if let Some(method) = message.method {
                let params = message.params.unwrap_or(Value::Null);
                if let Some(response) = dispatch_control(
                    &mut self.controls,
                    &self.root_turn_identity,
                    id,
                    &method,
                    &params,
                ) {
                    send_frame(&self.writer, response)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                return Ok(());
            }
        }

        if let Some(method) = message.method {
            let params = message.params.unwrap_or(Value::Null);
            if self.owned_threads.admits(&method, &params)
                && self
                    .notification_tx
                    .send(NotificationMessage { method, params })
                    .await
                    .is_err()
            {
                return Err("Codex notification queue closed".to_string());
            }
        }
        Ok(())
    }

    async fn resolve_pending(
        &self,
        key: &str,
        result: Option<Value>,
        error: Option<crate::codex::protocol::CodexRpcError>,
    ) {
        let Some(pending) = self.pending.lock().await.remove(key) else {
            return;
        };
        let outcome = match error {
            Some(error) => Err(HarnessError::Operation(format!(
                "{} ({})",
                error.message, error.code
            ))),
            None => Ok(result.unwrap_or(Value::Null)),
        };
        if let (Some(normalized_turn_id), Ok(response)) =
            (pending.normalized_root_turn_id, &outcome)
            && let Ok(provider_turn_id) = required_string(
                response.get("turn").unwrap_or(response),
                &["/id", "/turn/id"],
                "turn/start response turn id",
            )
        {
            self.root_turn_identity
                .bind_provider_turn(&provider_turn_id, normalized_turn_id);
        }
        let _ = pending.tx.send(outcome);
    }
}

impl CodexConnection {
    pub(crate) async fn connect(
        endpoint: &CodexAppServerEndpoint,
        control_sink: Arc<dyn ControlSink>,
        owned_threads: Arc<OwnedThreads>,
    ) -> Result<Arc<Self>, HarnessError> {
        let (writer, reader) = open_websocket(endpoint).await?;
        let (notification_tx, notification_rx) = mpsc::channel(512);
        let (closed, _) = watch::channel(None);
        let root_turn_identity = Arc::new(RootTurnIdentity::default());
        let connection = Arc::new(Self {
            writer: Arc::new(AsyncMutex::new(writer)),
            pending: Arc::new(AsyncMutex::new(HashMap::new())),
            next_id: AsyncMutex::new(1),
            notifications: Arc::new(AsyncMutex::new(notification_rx)),
            closed,
            reader: AsyncMutex::new(None),
            root_turn_identity: Arc::clone(&root_turn_identity),
        });

        let context = ReaderContext {
            writer: Arc::clone(&connection.writer),
            pending: Arc::clone(&connection.pending),
            root_turn_identity,
            owned_threads,
            notification_tx,
            controls: crate::runtime::controls::ControlBroker::new("Codex", control_sink),
        };
        let reader_task = tokio::spawn(context.run(reader, connection.closed.clone()));
        *connection.reader.lock().await = Some(reader_task);
        Ok(connection)
    }

    pub(crate) async fn request(&self, method: &str, params: Value) -> Result<Value, HarnessError> {
        let id = {
            let mut next = self.next_id.lock().await;
            let id = *next;
            *next = next.saturating_add(1);
            id
        };
        let key = id.to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(
            key.clone(),
            PendingResponse {
                tx,
                normalized_root_turn_id: None,
            },
        );
        let message = json!({"id": id, "method": method, "params": params});
        if let Err(error) = self.send(message).await {
            self.pending.lock().await.remove(&key);
            return Err(error);
        }
        rx.await.map_err(|_| {
            HarnessError::Operation(format!(
                "Codex App Server response channel closed for {method}"
            ))
        })?
    }

    pub(crate) async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        normalized_root_turn_id: Option<TurnId>,
    ) -> Result<Value, HarnessError> {
        let id = {
            let mut next = self.next_id.lock().await;
            let id = *next;
            *next = next.saturating_add(1);
            id
        };
        let key = id.to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(
            key.clone(),
            PendingResponse {
                tx,
                normalized_root_turn_id,
            },
        );
        if let Err(error) = self
            .send(json!({"id": id, "method": method, "params": params}))
            .await
        {
            self.pending.lock().await.remove(&key);
            return Err(error);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(result) => result.map_err(|_| {
                HarnessError::Operation(format!(
                    "Codex App Server response channel closed for {method}"
                ))
            })?,
            Err(_) => {
                self.pending.lock().await.remove(&key);
                Err(HarnessError::Operation(format!(
                    "Codex {method} request timed out"
                )))
            }
        }
    }

    /// Sends a JSON-RPC request without retaining response state. Used for
    /// best-effort interruption, where provider terminal notification is the
    /// authoritative acknowledgement.
    pub(crate) async fn request_no_wait(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(), HarnessError> {
        let id = {
            let mut next = self.next_id.lock().await;
            let id = *next;
            *next = next.saturating_add(1);
            id
        };
        self.send(json!({"id": id, "method": method, "params": params}))
            .await
    }

    pub(crate) async fn notify(&self, method: &str, params: Value) -> Result<(), HarnessError> {
        self.send(json!({"method": method, "params": params})).await
    }

    async fn send(&self, value: Value) -> Result<(), HarnessError> {
        send_frame(&self.writer, value).await
    }

    pub(crate) async fn close(&self) {
        self.root_turn_identity.clear();
        if let Some(reader) = self.reader.lock().await.take() {
            reader.abort();
        }
        let _ = self.writer.lock().await.close().await;
        let _ = self.closed.send(Some("Codex App Server closed".into()));
        let pending = std::mem::take(&mut *self.pending.lock().await);
        for (_, pending) in pending {
            let _ = pending.tx.send(Err(HarnessError::Operation(
                "Codex App Server closed".into(),
            )));
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.borrow().is_some()
    }

    pub(crate) fn set_root_thread(&self, thread_id: ThreadId) {
        self.root_turn_identity.set_root_thread(thread_id);
    }

    pub(crate) fn bind_root_turn(&self, provider_turn_id: &str, turn_id: TurnId) {
        self.root_turn_identity
            .bind_provider_turn(provider_turn_id, turn_id);
    }

    pub(crate) async fn lock_notifications(&self) -> OwnedMutexGuard<NotificationReceiver> {
        Arc::clone(&self.notifications).lock_owned().await
    }

    pub(crate) fn begin_root_turn(&self, turn_id: TurnId) {
        self.root_turn_identity.begin_turn(turn_id);
    }

    pub(crate) fn finish_root_turn(&self, turn_id: &TurnId) {
        self.root_turn_identity.finish_turn(turn_id);
    }
}
