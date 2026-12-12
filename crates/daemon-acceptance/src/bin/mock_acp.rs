use std::{
    io::{BufRead, BufReader, Lines, Read, StdinLock, Write},
    net::TcpStream,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};

use serde_json::{Value, json};

const SESSION: &str = "mock-acp-session";
const MODEL: &str = "mock-model";
const NUDGE_PREFIX: &str = "You finished without submitting";

enum Endpoint {
    Http {
        address: String,
        authorization: String,
    },
    Stdio {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
    },
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Self::Stdio { child, .. } = self {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Agent {
    input: Lines<StdinLock<'static>>,
    http: bool,
    endpoint: Option<Endpoint>,
    pending_nudge: Vec<String>,
}

fn main() {
    let mut agent = Agent {
        input: std::io::stdin().lock().lines(),
        http: !std::env::args().any(|arg| arg == "--no-http"),
        endpoint: None,
        pending_nudge: Vec::new(),
    };

    while let Some(message) = agent.receive() {
        if let Some(reply) = agent.handle(&message) {
            send(&reply);
        }
    }
}

impl Agent {
    fn receive(&mut self) -> Option<Value> {
        let line = self.input.next()?.ok()?;

        Some(
            serde_json::from_str(&line)
                .unwrap_or_else(|_| fail(&format!("mock-acp received invalid JSON: {line}"))),
        )
    }

    fn handle(&mut self, message: &Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        let params = &message["params"];

        let result = match message["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": 1,
                "agentCapabilities": {"mcpCapabilities": {"http": self.http}}
            }),
            Some("session/new") => {
                self.endpoint = endpoint(&params["mcpServers"]);
                json!({"sessionId": SESSION, "configOptions": [model_option()]})
            }
            Some("session/set_config_option") => json!({"configOptions": [model_option()]}),
            Some("session/prompt") => self.prompt(params),
            _ => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32601, "message": "mock-acp does not implement this method"}
                }));
            }
        };

        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn prompt(&mut self, params: &Value) -> Value {
        let text = params["prompt"]
            .as_array()
            .and_then(|blocks| blocks.last())
            .and_then(|block| block["text"].as_str())
            .unwrap_or_default();

        let attempts = if text.starts_with(NUDGE_PREFIX) {
            std::mem::take(&mut self.pending_nudge)
        } else {
            self.pending_nudge = script(text, "acp-nudge=");
            script(text, "acp-attempts=")
        };

        for attempt in attempts {
            match attempt.as_str() {
                "agy-permission" => self.ask_permission(json!({
                    "toolCallId": "agy-structured-output",
                    "title": "MCP Tool StructuredOutput",
                    "kind": "execute",
                    "status": "pending",
                    "rawInput": {
                        "ServerName": "vertebrae",
                        "ToolName": "StructuredOutput",
                        "Arguments": {}
                    }
                })),
                "tool-permission" => self.ask_permission(json!({
                    "toolCallId": "run-tests",
                    "title": "Run cargo test",
                    "kind": "execute",
                    "status": "pending",
                    "rawInput": {"command": "cargo test"}
                })),
                _ => self.submit(&attempt),
            }
        }

        send(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": SESSION,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "mock-acp finished its turn"}
                }
            }
        }));
        json!({"stopReason": "end_turn"})
    }

    fn ask_permission(&mut self, tool_call: Value) {
        let id = format!(
            "permission-{}",
            tool_call["toolCallId"].as_str().unwrap_or_default()
        );
        send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": SESSION,
                "toolCall": tool_call,
                "options": [
                    {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
                ]
            }
        }));

        let Some(reply) = self.receive() else {
            fail("mock-acp lost its client while waiting for a permission answer");
        };
        let selected = json!({"outcome": "selected", "optionId": "allow"});
        if reply["id"] != json!(id) || reply["result"]["outcome"] != selected {
            fail(&format!(
                "permission for {tool_call} was answered with {reply}"
            ));
        }
    }

    fn submit(&mut self, attempt: &str) {
        let Some(endpoint) = &mut self.endpoint else {
            fail("mock-acp was asked to submit, but the session has no vertebrae MCP server");
        };
        let (arguments, rejected) = match attempt {
            "valid" => (json!({"verdict": "approved", "score": 0.92}), false),
            "invalid" => (json!({"verdict": 7}), true),
            other => fail(&format!("mock-acp does not know the attempt '{other}'")),
        };

        let reply = endpoint.call(json!({
            "jsonrpc": "2.0",
            "id": "call",
            "method": "tools/call",
            "params": {"name": "StructuredOutput", "arguments": arguments}
        }));
        if reply["result"]["isError"] != json!(rejected) {
            fail(&format!(
                "StructuredOutput answered '{attempt}' with {reply}"
            ));
        }
    }
}

impl Endpoint {
    fn call(&mut self, message: Value) -> Value {
        match self {
            Self::Http {
                address,
                authorization,
            } => {
                let body = message.to_string();
                let request = format!(
                    "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: {authorization}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );

                let mut stream = TcpStream::connect(&*address).unwrap_or_else(|error| {
                    fail(&format!("mock-acp could not reach the MCP server: {error}"))
                });
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut response = String::new();
                if let Err(error) = stream
                    .write_all(request.as_bytes())
                    .and_then(|()| stream.read_to_string(&mut response))
                {
                    fail(&format!("mock-acp MCP exchange failed: {error}"));
                }

                let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
                if !head.starts_with("HTTP/1.1 200") {
                    fail(&format!("MCP server answered {head}"));
                }
                serde_json::from_str(body).unwrap_or_else(|error| {
                    fail(&format!("MCP reply is not JSON ({error}): {body}"))
                })
            }
            Self::Stdio { stdin, stdout, .. } => {
                let line = message.to_string();
                if let Err(error) = writeln!(stdin, "{line}").and_then(|()| stdin.flush()) {
                    fail(&format!("mock-acp stdio MCP write failed: {error}"));
                }
                let mut reply = String::new();
                if let Err(error) = stdout.read_line(&mut reply) {
                    fail(&format!("mock-acp stdio MCP read failed: {error}"));
                }
                serde_json::from_str(reply.trim()).unwrap_or_else(|error| {
                    fail(&format!("stdio MCP reply is not JSON ({error}): {reply}"))
                })
            }
        }
    }
}

fn endpoint(servers: &Value) -> Option<Endpoint> {
    let server = servers
        .as_array()?
        .iter()
        .find(|server| server["name"] == "vertebrae")?;

    let mut endpoint = if server["type"] == "http" {
        let address = server["url"]
            .as_str()?
            .strip_prefix("http://")?
            .strip_suffix("/mcp")?
            .to_string();
        let authorization = server["headers"]
            .as_array()?
            .iter()
            .find(|header| header["name"] == "Authorization")?["value"]
            .as_str()?
            .to_string();
        Endpoint::Http {
            address,
            authorization,
        }
    } else {
        let command = server["command"].as_str()?;
        let args: Vec<&str> = server["args"]
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(env) = server["env"].as_array() {
            for entry in env {
                if let (Some(name), Some(value)) = (entry["name"].as_str(), entry["value"].as_str())
                {
                    cmd.env(name, value);
                }
            }
        }
        let mut child = cmd
            .spawn()
            .unwrap_or_else(|error| fail(&format!("mock-acp could not spawn stdio MCP: {error}")));
        let stdin = child
            .stdin
            .take()
            .unwrap_or_else(|| fail("stdio MCP stdin was not piped"));
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .unwrap_or_else(|| fail("stdio MCP stdout was not piped")),
        );
        Endpoint::Stdio {
            child,
            stdin,
            stdout,
        }
    };

    endpoint.call(json!({
        "jsonrpc": "2.0",
        "id": "init",
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "mock-acp", "version": "1"}
        }
    }));
    let listed = endpoint.call(json!({"jsonrpc": "2.0", "id": "list", "method": "tools/list"}));
    if listed["result"]["tools"][0]["name"] != "StructuredOutput" {
        fail(&format!(
            "MCP server did not list StructuredOutput: {listed}"
        ));
    }
    Some(endpoint)
}

fn script(text: &str, key: &str) -> Vec<String> {
    text.split_whitespace()
        .find_map(|word| word.strip_prefix(key))
        .map(|attempts| {
            attempts
                .split(',')
                .filter(|attempt| !attempt.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn model_option() -> Value {
    json!({
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": MODEL,
        "options": [{"value": MODEL, "name": "Mock model"}]
    })
}

fn send(message: &Value) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{message}");
    let _ = stdout.flush();
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}
