//! Loopback HTTP/WebSocket server for `local-server` using `hyper` 1.x and
//! `tokio-tungstenite`.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use http::{HeaderMap, Method, Request, Response, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, broadcast, watch};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::Message;
use vertebrae_chat_runtime::ChatRuntimeClient;
use vertebrae_sacrum_realtime::RealtimeUpdate;

use crate::local_server::auth::{AuthPolicyError, LocalServerConfig};
use crate::local_server::auth_state::{AuthMachineEvent, AuthStepOutcome, SubscriptionTopic};
use crate::local_server::discovery::{remove_descriptor, write_descriptor};
use crate::local_server::handlers::{LocalServerState, dispatch};
use crate::local_server::protocol::{
    ApiError, LOCAL_SERVER_PROTOCOL_VERSION, LocalServerDescriptor, LocalServerRequest,
    LocalServerResponse, WsClientFrame, WsEventPayload, WsServerFrame, WsTopic,
};

const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
const WS_AUTH_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

fn ws_topic_to_subscription(topic: WsTopic) -> SubscriptionTopic {
    match topic {
        WsTopic::Chat => SubscriptionTopic::Chat,
        WsTopic::Realtime => SubscriptionTopic::Realtime,
        WsTopic::WorkflowHost => SubscriptionTopic::WorkflowHost,
    }
}

/// Running loopback `local-server` handle.
pub struct LocalServer {
    addr: SocketAddr,
    descriptor: LocalServerDescriptor,
    discovery_path: Option<PathBuf>,
    state: Arc<LocalServerState>,
    shutdown_tx: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl LocalServer {
    /// Bind and start `local-server` on loopback.
    pub async fn bind(state: Arc<LocalServerState>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(state.config.bind_addr()).await?;
        let addr = listener.local_addr()?;
        let descriptor = LocalServerDescriptor {
            protocol_version: LOCAL_SERVER_PROTOCOL_VERSION,
            host: addr.ip().to_string(),
            port: addr.port(),
            http_url: format!("http://{addr}"),
            ws_url: format!("ws://{addr}/ws"),
            boot_epoch: state.config.boot_epoch(),
            pid: std::process::id(),
            bearer_token: state.config.bearer_token().to_string(),
        };

        let discovery_path = state.config.discovery_path().map(PathBuf::from);
        if let Some(path) = &discovery_path {
            write_descriptor(path, &descriptor)?;
        }

        state.record_auth_event(AuthMachineEvent::StartServer);

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let task = tokio::spawn(run_accept_loop(listener, Arc::clone(&state), shutdown_rx));

        Ok(Self {
            addr,
            descriptor,
            discovery_path,
            state,
            shutdown_tx,
            task,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn http_url(&self) -> &str {
        &self.descriptor.http_url
    }

    pub fn ws_url(&self) -> &str {
        &self.descriptor.ws_url
    }

    pub fn bearer_token(&self) -> &str {
        &self.descriptor.bearer_token
    }

    pub fn descriptor(&self) -> &LocalServerDescriptor {
        &self.descriptor
    }

    /// Gracefully stop accepting connections, drain active HTTP/WS tasks,
    /// transition the auth state machine to Stopped, and remove the discovery
    /// descriptor file.
    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, self.task).await;
        self.state
            .record_auth_event(AuthMachineEvent::ShutdownServer);
        if let Some(path) = &self.discovery_path {
            remove_descriptor(path);
        }
    }
}

async fn run_accept_loop(
    listener: TcpListener,
    state: Arc<LocalServerState>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let ws_tasks: Arc<Mutex<JoinSet<()>>> = Arc::new(Mutex::new(JoinSet::new()));
    let mut conn_tasks: JoinSet<()> = JoinSet::new();

    loop {
        while conn_tasks.try_join_next().is_some() {}
        if let Ok(mut ws) = ws_tasks.try_lock() {
            while ws.try_join_next().is_some() {}
        }

        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _peer)) => {
                        let conn_state = Arc::clone(&state);
                        let conn_shutdown = shutdown_rx.clone();
                        let conn_ws_tasks = Arc::clone(&ws_tasks);
                        conn_tasks.spawn(async move {
                            handle_tcp_connection(stream, conn_state, conn_shutdown, conn_ws_tasks).await;
                        });
                    }
                    Err(error) => {
                        tracing::warn!(%error, "local-server accept error");
                    }
                }
            }
        }
    }

    // Drain active TCP/HTTP connections and upgraded WebSocket tasks before
    // shutdown() completes.
    let _ = tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, async {
        while conn_tasks.join_next().await.is_some() {}
        let mut ws = ws_tasks.lock().await;
        while ws.join_next().await.is_some() {}
    })
    .await;
    conn_tasks.abort_all();
    ws_tasks.lock().await.abort_all();
}

async fn handle_tcp_connection(
    stream: TcpStream,
    state: Arc<LocalServerState>,
    mut shutdown_rx: watch::Receiver<bool>,
    ws_tasks: Arc<Mutex<JoinSet<()>>>,
) {
    let io = TokioIo::new(stream);
    let conn_shutdown = shutdown_rx.clone();
    let service = service_fn(move |req: Request<Incoming>| {
        let state = Arc::clone(&state);
        let shutdown_rx = conn_shutdown.clone();
        let ws_tasks = Arc::clone(&ws_tasks);
        async move { route_request(req, state, shutdown_rx, ws_tasks).await }
    });

    let conn = hyper::server::conn::http1::Builder::new()
        .serve_connection(io, service)
        .with_upgrades();
    tokio::pin!(conn);

    tokio::select! {
        res = &mut conn => {
            if let Err(error) = res {
                tracing::debug!(%error, "local-server connection closed");
            }
        }
        _ = shutdown_rx.changed() => {
            conn.as_mut().graceful_shutdown();
            if let Err(error) = conn.await {
                tracing::debug!(%error, "local-server connection closed on shutdown");
            }
        }
    }
}

async fn route_request(
    req: Request<Incoming>,
    state: Arc<LocalServerState>,
    shutdown_rx: watch::Receiver<bool>,
    ws_tasks: Arc<Mutex<JoinSet<()>>>,
) -> Result<Response<Full<Bytes>>, std::convert::Infallible> {
    let path = req.uri().path().to_string();
    let method = req.method().clone();

    if path == "/ws" && is_websocket_upgrade(&req) {
        return Ok(handle_ws_upgrade(req, state, shutdown_rx, ws_tasks).await);
    }

    let response = match (method, path.as_str()) {
        (Method::GET, "/health") => handle_health(&req, &state),
        (Method::GET, "/api/v1/session") => handle_session(&req, &state).await,
        (Method::POST, "/api/v1/rpc") => handle_rpc(req, &state).await,
        (Method::OPTIONS, _) => handle_preflight(&req, &state.config),
        _ => json_error(
            StatusCode::NOT_FOUND,
            None,
            ApiError::not_found(format!("Unknown endpoint: {path}")),
        ),
    };
    Ok(response)
}

fn handle_health(req: &Request<Incoming>, state: &LocalServerState) -> Response<Full<Bytes>> {
    let origin = match state.config.validate_origin(req.headers()) {
        Ok(origin) => origin,
        Err(err) => return auth_error_response(err),
    };
    json_response(StatusCode::OK, origin.as_deref(), &state.health())
}

type HttpResponse = Response<Full<Bytes>>;
type AuthOutcome<T> = Result<T, Box<HttpResponse>>;

fn authorize_http_connection(
    headers: &HeaderMap,
    state: &LocalServerState,
) -> AuthOutcome<(String, Option<String>)> {
    let conn_id = state.next_conn_id();
    let origin = match state.config.validate_origin(headers) {
        Ok(origin) => {
            state.record_auth_event(AuthMachineEvent::OpenConnection {
                conn_id: conn_id.clone(),
                origin_allowed: true,
            });
            origin
        }
        Err(err) => {
            state.record_auth_event(AuthMachineEvent::OpenConnection {
                conn_id: conn_id.clone(),
                origin_allowed: false,
            });
            state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
            return Err(Box::new(auth_error_response(err)));
        }
    };

    match header_auth_status(headers, &state.config) {
        HeaderAuth::Valid => {
            let epoch = state.auth_epoch();
            let outcome = state.record_auth_event(AuthMachineEvent::Authenticate {
                conn_id: conn_id.clone(),
                token_epoch: epoch,
            });
            if outcome != AuthStepOutcome::Accepted {
                state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
                return Err(Box::new(auth_error_response(
                    AuthPolicyError::InvalidBearerToken,
                )));
            }
            Ok((conn_id, origin))
        }
        HeaderAuth::Missing => {
            state.record_auth_event(AuthMachineEvent::Authenticate {
                conn_id: conn_id.clone(),
                token_epoch: 0,
            });
            state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
            Err(Box::new(auth_error_response(
                AuthPolicyError::MissingBearerToken,
            )))
        }
        HeaderAuth::Invalid => {
            state.record_auth_event(AuthMachineEvent::Authenticate {
                conn_id: conn_id.clone(),
                token_epoch: 0,
            });
            state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
            Err(Box::new(auth_error_response(
                AuthPolicyError::InvalidBearerToken,
            )))
        }
    }
}

async fn handle_session(
    req: &Request<Incoming>,
    state: &LocalServerState,
) -> Response<Full<Bytes>> {
    let (conn_id, origin) = match authorize_http_connection(req.headers(), state) {
        Ok(pair) => pair,
        Err(resp) => return *resp,
    };
    state.record_auth_event(AuthMachineEvent::ServeRequest {
        conn_id: conn_id.clone(),
    });
    let resp = json_response(
        StatusCode::OK,
        origin.as_deref(),
        &state.session_info().await,
    );
    state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
    resp
}

async fn handle_rpc(req: Request<Incoming>, state: &LocalServerState) -> Response<Full<Bytes>> {
    let (conn_id, origin) = match authorize_http_connection(req.headers(), state) {
        Ok(pair) => pair,
        Err(resp) => return *resp,
    };

    let body_bytes = match req.into_body().collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(err) => {
            state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
            return json_error(
                StatusCode::BAD_REQUEST,
                origin.as_deref(),
                ApiError::bad_request(format!("Failed to read request body: {err}")),
            );
        }
    };
    if body_bytes.len() > MAX_HTTP_BODY_BYTES {
        state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
        return json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            origin.as_deref(),
            ApiError::bad_request("Request body exceeds 4 MiB limit"),
        );
    }

    let rpc_req: LocalServerRequest = match serde_json::from_slice(&body_bytes) {
        Ok(parsed) => parsed,
        Err(err) => {
            state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
            return json_error(
                StatusCode::BAD_REQUEST,
                origin.as_deref(),
                ApiError::bad_request(format!("Invalid RPC request JSON: {err}")),
            );
        }
    };

    state.record_auth_event(AuthMachineEvent::ServeRequest {
        conn_id: conn_id.clone(),
    });
    let response = dispatch(state, rpc_req).await;
    let resp = json_response(StatusCode::OK, origin.as_deref(), &response);
    state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
    resp
}

fn handle_preflight(req: &Request<Incoming>, config: &LocalServerConfig) -> Response<Full<Bytes>> {
    match config.validate_origin(req.headers()) {
        Ok(Some(origin)) => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin)
            .header(header::VARY, "Origin")
            .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS")
            .header(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                "Authorization, Content-Type",
            )
            .body(Full::new(Bytes::new()))
            .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()))),
        Ok(None) => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Full::new(Bytes::new()))
            .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()))),
        Err(err) => auth_error_response(err),
    }
}

fn is_websocket_upgrade(req: &Request<Incoming>) -> bool {
    req.headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
}

fn validate_ws_upgrade_auth(
    headers: &HeaderMap,
    state: &LocalServerState,
) -> AuthOutcome<(String, bool)> {
    let conn_id = state.next_conn_id();
    // Always enforce Origin check before completing the WebSocket handshake.
    if let Err(err) = state.config.validate_origin(headers) {
        state.record_auth_event(AuthMachineEvent::OpenConnection {
            conn_id: conn_id.clone(),
            origin_allowed: false,
        });
        state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
        return Err(Box::new(auth_error_response(err)));
    }
    state.record_auth_event(AuthMachineEvent::OpenConnection {
        conn_id: conn_id.clone(),
        origin_allowed: true,
    });
    match header_auth_status(headers, &state.config) {
        HeaderAuth::Valid => Ok((conn_id, true)),
        HeaderAuth::Missing => Ok((conn_id, false)),
        HeaderAuth::Invalid => {
            state.record_auth_event(AuthMachineEvent::Authenticate {
                conn_id: conn_id.clone(),
                token_epoch: 0,
            });
            state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
            Err(Box::new(auth_error_response(
                AuthPolicyError::InvalidBearerToken,
            )))
        }
    }
}

async fn handle_ws_upgrade(
    req: Request<Incoming>,
    state: Arc<LocalServerState>,
    shutdown_rx: watch::Receiver<bool>,
    ws_tasks: Arc<Mutex<JoinSet<()>>>,
) -> Response<Full<Bytes>> {
    let (conn_id, preauthenticated) = match validate_ws_upgrade_auth(req.headers(), &state) {
        Ok(pair) => pair,
        Err(resp) => return *resp,
    };

    let Some(ws_key) = req.headers().get(header::SEC_WEBSOCKET_KEY).cloned() else {
        state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
        return json_error(
            StatusCode::BAD_REQUEST,
            None,
            ApiError::bad_request("Missing Sec-WebSocket-Key header"),
        );
    };
    let accept_key =
        tokio_tungstenite::tungstenite::handshake::derive_accept_key(ws_key.as_bytes());
    let on_upgrade = hyper::upgrade::on(req);

    ws_tasks.lock().await.spawn(async move {
        match on_upgrade.await {
            Ok(upgraded) => {
                let io = TokioIo::new(upgraded);
                let ws_stream = tokio_tungstenite::WebSocketStream::from_raw_socket(
                    io,
                    tokio_tungstenite::tungstenite::protocol::Role::Server,
                    None,
                )
                .await;
                serve_websocket(ws_stream, state, conn_id, preauthenticated, shutdown_rx).await;
            }
            Err(error) => {
                state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
                tracing::debug!(%error, "WebSocket upgrade failed");
            }
        }
    });

    Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_ACCEPT, accept_key)
        .body(Full::new(Bytes::new()))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}

enum HeaderAuth {
    Valid,
    Missing,
    Invalid,
}

fn header_auth_status(headers: &HeaderMap, config: &LocalServerConfig) -> HeaderAuth {
    let Some(raw) = headers.get(header::AUTHORIZATION) else {
        return HeaderAuth::Missing;
    };
    let Ok(text) = raw.to_str() else {
        return HeaderAuth::Invalid;
    };
    let Some(token) = text.strip_prefix("Bearer ") else {
        return HeaderAuth::Invalid;
    };
    if config.verify_token(token.trim()) {
        HeaderAuth::Valid
    } else {
        HeaderAuth::Invalid
    }
}

async fn serve_websocket<S>(
    ws_stream: tokio_tungstenite::WebSocketStream<S>,
    state: Arc<LocalServerState>,
    conn_id: String,
    preauthenticated: bool,
    shutdown_rx: watch::Receiver<bool>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut stream) = ws_stream.split();
    if !establish_ws_auth(&mut stream, &mut sink, &state, &conn_id, preauthenticated).await {
        let _ = sink.close().await;
        state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
        return;
    }
    run_ws_loop(&mut stream, &mut sink, &state, &conn_id, shutdown_rx).await;
    state.record_auth_event(AuthMachineEvent::CloseConnection { conn_id });
}

async fn run_ws_loop<S, K>(
    stream: &mut S,
    sink: &mut K,
    state: &LocalServerState,
    conn_id: &str,
    mut shutdown_rx: watch::Receiver<bool>,
) where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let mut topics: HashSet<WsTopic> = HashSet::new();
    let mut chat_rx = state.local_host.client().subscribe_events();
    let mut realtime_rx = state.subscribe_realtime();
    let mut workflow_rx = state.workflow_state_rx.clone();

    while !*shutdown_rx.borrow() {
        let keep_open = tokio::select! {
            changed = shutdown_rx.changed() => {
                let closing = changed.is_err() || *shutdown_rx.borrow();
                !closing
            }
            wf_changed = workflow_rx.changed(), if topics.contains(&WsTopic::WorkflowHost) => {
                wf_changed.is_err()
                    || forward_workflow_event(state, conn_id, &workflow_rx, sink).await.is_ok()
            }
            chat_evt = chat_rx.recv(), if topics.contains(&WsTopic::Chat) => {
                forward_chat_event(state, conn_id, chat_evt, sink).await
            }
            rt_evt = realtime_rx.recv(), if topics.contains(&WsTopic::Realtime) => {
                forward_realtime_event(state, conn_id, rt_evt, sink).await
            }
            incoming = stream.next() => {
                handle_ws_incoming(incoming, state, conn_id, &mut topics, sink).await
            }
        };
        if !keep_open {
            break;
        }
    }
    let _ = sink.close().await;
}

async fn establish_ws_auth<S, K>(
    stream: &mut S,
    sink: &mut K,
    state: &LocalServerState,
    conn_id: &str,
    preauthenticated: bool,
) -> bool
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    if !preauthenticated {
        return await_first_frame_auth(stream, sink, state, conn_id).await;
    }
    let epoch = state.auth_epoch();
    let outcome = state.record_auth_event(AuthMachineEvent::Authenticate {
        conn_id: conn_id.to_string(),
        token_epoch: epoch,
    });
    if outcome != AuthStepOutcome::Accepted {
        return false;
    }
    let ok = WsServerFrame::AuthOk {
        boot_epoch: state.config.boot_epoch(),
        protocol_version: LOCAL_SERVER_PROTOCOL_VERSION,
    };
    send_ws_frame(sink, &ok).await.is_ok()
}

async fn forward_workflow_event<K>(
    state: &LocalServerState,
    conn_id: &str,
    workflow_rx: &watch::Receiver<crate::host::WorkflowHostState>,
    sink: &mut K,
) -> Result<(), ()>
where
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    state.record_auth_event(AuthMachineEvent::ServeRequest {
        conn_id: conn_id.to_string(),
    });
    let wf = workflow_rx.borrow().clone();
    let session = state.session_info().await;
    let frame = WsServerFrame::Event {
        event: WsEventPayload::WorkflowHost {
            phase: session.workflow_host_phase,
            daemon_id: wf.daemon_id().map(ToOwned::to_owned),
        },
    };
    send_ws_frame(sink, &frame).await
}

async fn forward_chat_event<K>(
    state: &LocalServerState,
    conn_id: &str,
    result: Result<vertebrae_chat_runtime::ChatRuntimeEvent, broadcast::error::RecvError>,
    sink: &mut K,
) -> bool
where
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match result {
        Ok(event) => {
            state.record_auth_event(AuthMachineEvent::ServeRequest {
                conn_id: conn_id.to_string(),
            });
            if let Ok(payload) = serde_json::to_value(event) {
                let frame = WsServerFrame::Event {
                    event: WsEventPayload::Chat(payload),
                };
                return send_ws_frame(sink, &frame).await.is_ok();
            }
            true
        }
        Err(broadcast::error::RecvError::Lagged(skipped)) => {
            tracing::debug!(skipped, "local-server WS chat subscriber lagged");
            true
        }
        Err(broadcast::error::RecvError::Closed) => false,
    }
}

fn realtime_update_to_json(update: RealtimeUpdate) -> serde_json::Value {
    match update {
        RealtimeUpdate::StateChanged { generation, state } => serde_json::json!({
            "kind": "state_changed",
            "generation": generation,
            "state": state.as_str(),
        }),
        RealtimeUpdate::ResyncRequired {
            generation,
            connection_id,
        } => serde_json::json!({
            "kind": "resync_required",
            "generation": generation,
            "connection_id": connection_id,
        }),
        RealtimeUpdate::Projected { generation, event } => serde_json::json!({
            "kind": "projected",
            "generation": generation,
            "event_name": event.event_name,
            "body": serde_json::from_str::<serde_json::Value>(&event.body)
                .unwrap_or(serde_json::Value::String(event.body)),
        }),
        RealtimeUpdate::Catalog {
            generation,
            connection_id,
            event,
        } => {
            let catalog = match event {
                vertebrae_sacrum_realtime::types::CatalogEvent::Chat(change) => serde_json::json!({
                    "kind": "chat",
                    "project_id": change.project_id,
                    "installation_id": change.installation_id,
                    "chat_id": change.chat_id,
                    "revision": change.revision,
                    "payload": change.payload,
                }),
                vertebrae_sacrum_realtime::types::CatalogEvent::ReviewThread {
                    change,
                    deleted,
                } => {
                    serde_json::json!({
                        "kind": "review_thread",
                        "project_id": change.project_id,
                        "installation_id": change.installation_id,
                        "thread_id": change.thread_id,
                        "revision": change.revision,
                        "payload": change.payload,
                        "deleted": deleted,
                    })
                }
            };
            serde_json::json!({
                "kind": "catalog",
                "generation": generation,
                "connection_id": connection_id,
                "event": catalog,
            })
        }
    }
}

async fn forward_realtime_event<K>(
    state: &LocalServerState,
    conn_id: &str,
    result: Result<RealtimeUpdate, broadcast::error::RecvError>,
    sink: &mut K,
) -> bool
where
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match result {
        Ok(update) => {
            state.record_auth_event(AuthMachineEvent::ServeRequest {
                conn_id: conn_id.to_string(),
            });
            let payload = realtime_update_to_json(update);
            let frame = WsServerFrame::Event {
                event: WsEventPayload::Realtime(payload),
            };
            send_ws_frame(sink, &frame).await.is_ok()
        }
        Err(broadcast::error::RecvError::Lagged(skipped)) => {
            tracing::debug!(skipped, "local-server WS realtime subscriber lagged");
            true
        }
        Err(broadcast::error::RecvError::Closed) => true,
    }
}

async fn handle_ws_incoming<K>(
    incoming: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
    state: &LocalServerState,
    conn_id: &str,
    topics: &mut HashSet<WsTopic>,
    sink: &mut K,
) -> bool
where
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match incoming {
        Some(Ok(Message::Text(text))) => {
            handle_ws_text_frame(&text, state, conn_id, topics, sink).await
        }
        Some(Ok(Message::Ping(data))) => sink.send(Message::Pong(data)).await.is_ok(),
        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => false,
        Some(Ok(_)) => true,
    }
}

async fn await_first_frame_auth<S, K>(
    stream: &mut S,
    sink: &mut K,
    state: &LocalServerState,
    conn_id: &str,
) -> bool
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let next = tokio::time::timeout(WS_AUTH_TIMEOUT, stream.next()).await;
    let Ok(Some(Ok(Message::Text(text)))) = next else {
        state.record_auth_event(AuthMachineEvent::Authenticate {
            conn_id: conn_id.to_string(),
            token_epoch: 0,
        });
        let _ = send_ws_frame(
            sink,
            &WsServerFrame::AuthError {
                error: ApiError::unauthorized("Expected initial auth frame"),
            },
        )
        .await;
        return false;
    };

    match serde_json::from_str::<WsClientFrame>(&text) {
        Ok(WsClientFrame::Auth { token }) if state.config.verify_token(token.trim()) => {
            let epoch = state.auth_epoch();
            let outcome = state.record_auth_event(AuthMachineEvent::Authenticate {
                conn_id: conn_id.to_string(),
                token_epoch: epoch,
            });
            if outcome != AuthStepOutcome::Accepted {
                let _ = send_ws_frame(
                    sink,
                    &WsServerFrame::AuthError {
                        error: ApiError::unauthorized("Authentication rejected"),
                    },
                )
                .await;
                return false;
            }
            send_ws_frame(
                sink,
                &WsServerFrame::AuthOk {
                    boot_epoch: state.config.boot_epoch(),
                    protocol_version: LOCAL_SERVER_PROTOCOL_VERSION,
                },
            )
            .await
            .is_ok()
        }
        _ => {
            state.record_auth_event(AuthMachineEvent::Authenticate {
                conn_id: conn_id.to_string(),
                token_epoch: 0,
            });
            let _ = send_ws_frame(
                sink,
                &WsServerFrame::AuthError {
                    error: ApiError::unauthorized("Invalid bearer token"),
                },
            )
            .await;
            false
        }
    }
}

async fn handle_ws_text_frame<K>(
    text: &str,
    state: &LocalServerState,
    conn_id: &str,
    topics: &mut HashSet<WsTopic>,
    sink: &mut K,
) -> bool
where
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let frame = match serde_json::from_str::<WsClientFrame>(text) {
        Ok(parsed) => parsed,
        Err(err) => {
            return send_ws_frame(
                sink,
                &WsServerFrame::Error {
                    error: ApiError::bad_request(format!("Invalid WS frame: {err}")),
                },
            )
            .await
            .is_ok();
        }
    };

    let reply = match frame {
        WsClientFrame::Auth { .. } => WsServerFrame::Error {
            error: ApiError::bad_request("Connection is already authenticated"),
        },
        WsClientFrame::Subscribe { topic } => {
            let outcome = state.record_auth_event(AuthMachineEvent::Subscribe {
                conn_id: conn_id.to_string(),
                topic: ws_topic_to_subscription(topic),
            });
            if outcome == AuthStepOutcome::Accepted {
                topics.insert(topic);
                WsServerFrame::Subscribed { topic }
            } else {
                WsServerFrame::Error {
                    error: ApiError::bad_request("Subscription rejected"),
                }
            }
        }
        WsClientFrame::Unsubscribe { topic } => {
            state.record_auth_event(AuthMachineEvent::Unsubscribe {
                conn_id: conn_id.to_string(),
                topic: ws_topic_to_subscription(topic),
            });
            topics.remove(&topic);
            WsServerFrame::Unsubscribed { topic }
        }
        WsClientFrame::Rpc { id, request } => {
            state.record_auth_event(AuthMachineEvent::ServeRequest {
                conn_id: conn_id.to_string(),
            });
            let response = dispatch(state, *request).await;
            WsServerFrame::RpcResult {
                id,
                response: Box::new(response),
            }
        }
        WsClientFrame::Ping => WsServerFrame::Pong,
    };

    send_ws_frame(sink, &reply).await.is_ok()
}

async fn send_ws_frame<K>(sink: &mut K, frame: &WsServerFrame) -> Result<(), ()>
where
    K: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let json = serde_json::to_string(frame).map_err(|_| ())?;
    sink.send(Message::Text(json.into())).await.map_err(|_| ())
}

fn auth_error_response(err: AuthPolicyError) -> Response<Full<Bytes>> {
    let status = match err {
        AuthPolicyError::DisallowedOrigin(_) | AuthPolicyError::InvalidOriginHeader => {
            StatusCode::FORBIDDEN
        }
        AuthPolicyError::MissingBearerToken
        | AuthPolicyError::InvalidBearerToken
        | AuthPolicyError::EmptyToken
        | AuthPolicyError::NonLoopbackBind(_) => StatusCode::UNAUTHORIZED,
    };
    let api_err = if status == StatusCode::FORBIDDEN {
        ApiError::forbidden(err.to_string())
    } else {
        ApiError::unauthorized(err.to_string())
    };
    json_error(status, None, api_err)
}

fn json_error(status: StatusCode, origin: Option<&str>, error: ApiError) -> Response<Full<Bytes>> {
    json_response(status, origin, &LocalServerResponse::err(error))
}

fn json_response<T: serde::Serialize>(
    status: StatusCode,
    origin: Option<&str>,
    body: &T,
) -> Response<Full<Bytes>> {
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store");
    if let Some(origin) = origin {
        builder = builder
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin)
            .header(header::VARY, "Origin");
    }
    builder
        .body(Full::new(Bytes::from(bytes)))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}
