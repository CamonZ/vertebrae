//! Thin Tauri bridge over `vertebrae_sacrum_realtime::AccountRealtimeClient`.
//!
//! Forwards generation-guarded Sacrum realtime updates to Tauri window events
//! and catalog adapters while keeping Phoenix WebSocket lifecycle and domain
//! projections Tauri-free in `crates/sacrum-realtime`.

use tauri::{async_runtime::JoinHandle as ActorJoinHandle, Emitter, Manager, Runtime};
use tokio::sync::broadcast::error::RecvError;
use vertebrae_sacrum_realtime::types::CatalogEvent;
use vertebrae_sacrum_realtime::{AccountRealtimeClient, RealtimeUpdate};

pub use vertebrae_sacrum_realtime::ConnectionState;

use crate::commands::catalog_adapter;
use vertebrae_chat_runtime::account_catalog::{
    CatalogChange, ReviewThreadChange, ReviewThreadObservations,
};

pub struct SacrumSocket {
    client: AccountRealtimeClient,
    forwarder: Option<ActorJoinHandle<()>>,
}

impl SacrumSocket {
    /// Create a new Sacrum socket connection handler.
    pub fn new(base_url: String, api_token: String) -> Self {
        Self {
            client: AccountRealtimeClient::new(base_url, api_token),
            forwarder: None,
        }
    }

    /// Create a disconnected socket placeholder (for when no project is selected).
    pub fn disconnected() -> Self {
        Self {
            client: AccountRealtimeClient::disconnected(),
            forwarder: None,
        }
    }

    pub fn connect<R: Runtime>(&mut self, app_handle: &tauri::AppHandle<R>) {
        if self.is_running() {
            return;
        }
        self.ensure_forwarder(app_handle);
        self.client
            .connect_on(tauri::async_runtime::handle().inner());
    }

    /// Switch to a new backend in place without resetting the monotonic generation counter.
    pub async fn switch_backend<R: Runtime>(
        &mut self,
        base_url: String,
        api_token: String,
        app_handle: &tauri::AppHandle<R>,
    ) {
        self.ensure_forwarder(app_handle);
        self.client.switch_backend(base_url, api_token).await;
    }

    fn ensure_forwarder<R: Runtime>(&mut self, app_handle: &tauri::AppHandle<R>) {
        if self.forwarder.is_some() {
            return;
        }
        let mut updates = self.client.subscribe();
        let app = app_handle.clone();
        self.forwarder = Some(tauri::async_runtime::spawn(async move {
            loop {
                match updates.recv().await {
                    Ok(update) => forward_update(&app, update),
                    Err(RecvError::Lagged(skipped)) => {
                        log::warn!("[WebSocket] Tauri bridge lagged behind by {skipped} updates");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }));
    }

    /// Return whether this socket actor targets the same Sacrum backend credentials.
    pub fn has_backend(&self, base_url: &str, api_token: &str) -> bool {
        self.client.has_backend(base_url, api_token)
    }

    /// Return whether an actor task is currently registered for this socket.
    pub fn is_running(&self) -> bool {
        self.client.is_running()
    }

    /// Stop the actor and wait for the connection sink to close.
    pub async fn shutdown(&mut self) {
        self.client.shutdown().await;
        if let Some(forwarder) = self.forwarder.take() {
            forwarder.abort();
            let _ = forwarder.await;
        }
    }

    /// Get current connection state.
    pub async fn get_state(&self) -> ConnectionState {
        self.client.get_state().await
    }
}

fn forward_update<R: Runtime>(app: &tauri::AppHandle<R>, update: RealtimeUpdate) {
    match update {
        RealtimeUpdate::StateChanged { state, .. } => {
            let _ = app.emit("websocket-state-changed", state.as_str());
        }
        RealtimeUpdate::ResyncRequired {
            generation,
            connection_id,
        } => {
            log::info!(
                "[WebSocket] Reconnected at generation {generation} for {connection_id}; resync signalled"
            );
        }
        RealtimeUpdate::Projected { event, .. } => {
            if let Err(error) = app.emit_str(&event.event_name, event.body) {
                log::warn!("[WebSocket] {error}");
            }
        }
        RealtimeUpdate::Catalog {
            connection_id,
            event,
            ..
        } => handle_catalog_event(event, &connection_id, app),
    }
}

fn handle_catalog_event<R: Runtime>(
    event: CatalogEvent,
    connection_id: &str,
    app_handle: &tauri::AppHandle<R>,
) {
    let app_handle = app_handle.clone();
    let connection_id = connection_id.to_owned();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app_handle.try_state::<crate::commands::AppState>() else {
            return;
        };

        match event {
            CatalogEvent::Chat(change) => {
                handle_chat_catalog_change(&state, &app_handle, &connection_id, change).await;
            }
            CatalogEvent::ReviewThread { change, deleted } => {
                handle_review_thread_change(&state, &app_handle, &connection_id, change, deleted)
                    .await;
            }
        }
    });
}

async fn handle_chat_catalog_change<R: Runtime>(
    state: &crate::commands::AppState,
    app_handle: &tauri::AppHandle<R>,
    connection_id: &str,
    change: vertebrae_sacrum_realtime::types::CatalogChange,
) {
    let change = CatalogChange {
        project_id: change.project_id,
        installation_id: change.installation_id,
        chat_id: change.chat_id,
        revision: change.revision,
        payload: change.payload,
    };
    let ctx = catalog_adapter::ctx(state);
    match vertebrae_chat_runtime::account_catalog::apply_change(&ctx, connection_id, change).await {
        Ok((Some(update), fx)) => {
            catalog_adapter::emit(app_handle, fx);
            let _ = app_handle.emit("chat-catalog-entry-changed", update);
        }
        Ok((None, fx)) => catalog_adapter::emit(app_handle, fx),
        Err(_) => {
            let _ = app_handle.emit("chat-catalog-changed", ());
        }
    }
}

async fn handle_review_thread_change<R: Runtime>(
    state: &crate::commands::AppState,
    app_handle: &tauri::AppHandle<R>,
    connection_id: &str,
    change: vertebrae_sacrum_realtime::types::ReviewThreadChange,
    deleted: bool,
) {
    let project_id = change.project_id.clone();
    let change = ReviewThreadChange {
        project_id: change.project_id,
        installation_id: change.installation_id,
        thread_id: change.thread_id,
        revision: change.revision,
        payload: change.payload,
    };
    let ctx = catalog_adapter::ctx(state);
    let observations = app_handle.state::<ReviewThreadObservations>();
    match vertebrae_chat_runtime::account_catalog::apply_review_thread_change(
        &ctx,
        &observations,
        connection_id,
        change,
        deleted,
    )
    .await
    {
        Ok(fx) => catalog_adapter::emit(app_handle, fx),
        Err(_) => {
            let _ = app_handle.emit(
                "review-thread-catalog-recovery-needed",
                catalog_adapter::ReviewThreadCatalogRecoveryNeeded { project_id },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use tauri::Listener;
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;
    use tokio::time::{timeout, Duration as TokioDuration};
    use tokio_tungstenite::tungstenite::Message;

    fn build_test_app() -> tauri::App<tauri::test::MockRuntime> {
        tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap()
    }

    #[test]
    fn connect_from_non_tokio_thread_does_not_panic() {
        let app = build_test_app();
        let handle = app.handle().clone();
        let mut socket = std::thread::spawn(move || {
            let mut socket =
                SacrumSocket::new("http://127.0.0.1:9".to_string(), "sac_test".to_string());
            socket.connect(&handle);
            assert!(socket.is_running());
            socket
        })
        .join()
        .unwrap();

        tauri::async_runtime::block_on(socket.shutdown());
        assert!(!socket.is_running());
    }

    #[test]
    fn test_socket_backend_identity() {
        let socket = SacrumSocket::new("http://localhost:4000".to_string(), "sac_test".to_string());

        assert!(socket.has_backend("http://localhost:4000", "sac_test"));
        assert!(!socket.has_backend("http://localhost:4001", "sac_test"));
        assert!(!socket.has_backend("http://localhost:4000", "other_token"));
        assert!(!socket.is_running());
    }

    #[tokio::test]
    async fn account_rejoins_after_close_and_leaves_on_shutdown() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut socket = SacrumSocket::new(
            format!("http://{}", listener.local_addr().unwrap()),
            "token".into(),
        );
        let app = build_test_app();
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.listen_any("websocket-state-changed", move |e| {
            tx.send(e.payload().to_owned()).unwrap()
        });
        let (tasks, mut changes) = mpsc::unbounded_channel();
        app.listen_any("task-changed-event", move |event| {
            tasks
                .send(serde_json::from_str::<Value>(event.payload()).unwrap())
                .unwrap();
        });

        socket.connect(app.handle());
        socket.connect(app.handle());
        timeout(TokioDuration::from_secs(8), async {
            for attempt in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut peer = tokio_tungstenite::accept_async(stream).await.unwrap();
                let join: Value =
                    serde_json::from_str(&peer.next().await.unwrap().unwrap().into_text().unwrap())
                        .unwrap();
                assert_eq!(join[2], "accounts:me");
                assert_eq!(join[3], "phx_join");
                let reply = json!([join[0], join[1], join[2], "phx_reply", {"status": "ok"}]);
                assert_ne!(socket.get_state().await, ConnectionState::Connected);
                peer.send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();
                while rx.recv().await.unwrap() != r#""connected""# {}

                let row = json!({"project_id": "p", "task_id": "task"});
                let update = json!([join[0], null, join[2], "task_updated", row]);
                peer.send(Message::Text(update.to_string().into()))
                    .await
                    .unwrap();
                assert_eq!(changes.recv().await.unwrap()["task_id"], "task");

                if attempt == 0 {
                    let close = json!([join[0], null, join[2], "phx_close", {}]);
                    peer.send(Message::Text(close.to_string().into()))
                        .await
                        .unwrap();
                } else {
                    socket.shutdown().await;
                    let leave: Value = serde_json::from_str(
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
        assert_eq!(socket.get_state().await, ConnectionState::Disconnected);
    }
}
