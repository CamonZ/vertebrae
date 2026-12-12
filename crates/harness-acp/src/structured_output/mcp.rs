use std::{
    convert::Infallible,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::{
    HeaderMap, Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::{self, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinSet};

use super::{OutputSchema, SERVER_NAME, SubmissionState, TOOL_NAME};

const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_CONNECTIONS: usize = 16;

type Reply = Response<Full<Bytes>>;

pub(super) struct Endpoint {
    schema: OutputSchema,
    authorization: String,
    state: Arc<Mutex<SubmissionState>>,
}

impl Endpoint {
    pub(super) fn new(
        schema: OutputSchema,
        authorization: String,
        state: Arc<Mutex<SubmissionState>>,
    ) -> Self {
        Self {
            schema,
            authorization,
            state,
        }
    }

    async fn respond(&self, request: Request<Incoming>) -> Reply {
        if request.uri().path() != "/mcp" {
            return empty(StatusCode::NOT_FOUND);
        }
        if !self.authorized(request.headers()) {
            return empty(StatusCode::UNAUTHORIZED);
        }
        if request.method() != Method::POST {
            let mut reply = empty(StatusCode::METHOD_NOT_ALLOWED);
            reply
                .headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("POST"));
            return reply;
        }

        let body = match Limited::new(request.into_body(), MAX_BODY_BYTES)
            .collect()
            .await
        {
            Ok(body) => body.to_bytes(),
            Err(error) if error.is::<LengthLimitError>() => {
                return empty(StatusCode::PAYLOAD_TOO_LARGE);
            }
            Err(_) => return empty(StatusCode::BAD_REQUEST),
        };

        let Ok(message) = serde_json::from_slice::<Value>(&body) else {
            return json_reply(
                StatusCode::BAD_REQUEST,
                &failure(&Value::Null, -32700, "Parse error"),
            );
        };

        match self.handle(&message) {
            Some(reply) => json_reply(StatusCode::OK, &reply),
            None => empty(StatusCode::ACCEPTED),
        }
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::AUTHORIZATION)
            .is_some_and(|value| same_bytes(value.as_bytes(), self.authorization.as_bytes()))
    }

    fn handle(&self, message: &Value) -> Option<Value> {
        if !message.is_object() {
            return Some(failure(&Value::Null, -32600, "Invalid Request"));
        }

        let id = message.get("id").filter(|id| !id.is_null())?;
        let method = message["method"].as_str()?;
        let params = &message["params"];

        let result = match method {
            "initialize" => Ok(initialize(params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": [self.tool()]})),
            "tools/call" => self.call(params),
            _ => Err((-32601, "Method not found")),
        };

        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => failure(id, code, message),
        })
    }

    fn tool(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Submit the final answer. The arguments are the answer and must match this input schema.",
            "inputSchema": self.schema.schema,
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false,
            },
        })
    }

    fn call(&self, params: &Value) -> Result<Value, (i64, &'static str)> {
        if params["name"] != TOOL_NAME {
            return Err((-32602, "Unknown tool"));
        }

        let arguments = params
            .get("arguments")
            .filter(|arguments| !arguments.is_null())
            .cloned()
            .unwrap_or_else(|| json!({}));

        Ok(match self.schema.check(&arguments) {
            Ok(()) => {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.accepted = Some(arguments);
                state.last_rejection = None;
                text_result("StructuredOutput accepted your answer.", false)
            }
            Err(diagnostics) => {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.last_rejection = Some(diagnostics.clone());
                text_result(&diagnostics, true)
            }
        })
    }
}

pub(super) async fn serve(listener: TcpListener, endpoint: Endpoint) {
    let endpoint = Arc::new(endpoint);
    let mut connections = JoinSet::new();

    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };

        while connections.try_join_next().is_some() {}
        if connections.len() >= MAX_CONNECTIONS {
            continue;
        }

        let endpoint = endpoint.clone();
        connections.spawn(async move {
            let service = service_fn(move |request| {
                let endpoint = endpoint.clone();
                async move { Ok::<_, Infallible>(endpoint.respond(request).await) }
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

fn initialize(params: &Value) -> Value {
    let requested = params["protocolVersion"].as_str();
    let version = PROTOCOL_VERSIONS
        .into_iter()
        .find(|version| Some(*version) == requested)
        .unwrap_or(PROTOCOL_VERSIONS[0]);

    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
    })
}

fn text_result(text: &str, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn same_bytes(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0, |difference, (left, right)| difference | (left ^ right))
            == 0
}

fn empty(status: StatusCode) -> Reply {
    let mut reply = Response::new(Full::new(Bytes::new()));
    *reply.status_mut() = status;
    reply
}

fn json_reply(status: StatusCode, body: &Value) -> Reply {
    let mut reply = Response::new(Full::new(Bytes::from(body.to_string())));
    *reply.status_mut() = status;
    reply.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    reply
}
