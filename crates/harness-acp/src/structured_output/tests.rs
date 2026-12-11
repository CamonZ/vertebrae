use std::time::Duration;

use hegel::{Hegel, Settings, TestCase, generators as gs};
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use vertebrae_core::session::HarnessError;

use super::{OutputSchema, OutputTool, approve};

#[derive(Clone, Copy, Debug)]
enum Kind {
    Text,
    Integer,
    Flag,
}

#[derive(Clone, Copy, Debug)]
enum Field {
    Valid,
    Missing,
    WrongType,
}

#[derive(Clone, Copy, Debug)]
enum Auth {
    Bearer,
    Missing,
    Wrong,
}

#[derive(Clone, Debug)]
enum Action {
    Submit {
        fields: Vec<Field>,
        extra: bool,
        auth: Auth,
    },
    List,
    Ping,
    Notify,
    Unknown,
    Take,
}

struct Shape {
    fields: Vec<(Kind, bool)>,
}

impl Shape {
    fn name(index: usize) -> String {
        format!("field_{index}")
    }

    fn schema(&self) -> Value {
        let properties: Map<String, Value> = self
            .fields
            .iter()
            .enumerate()
            .map(|(index, (kind, _))| {
                let kind = match kind {
                    Kind::Text => "string",
                    Kind::Integer => "integer",
                    Kind::Flag => "boolean",
                };
                (Self::name(index), json!({"type": kind}))
            })
            .collect();
        let required: Vec<String> = self
            .fields
            .iter()
            .enumerate()
            .filter(|(_, (_, required))| *required)
            .map(|(index, _)| Self::name(index))
            .collect();

        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    }

    fn instance(&self, fields: &[Field], extra: bool) -> Value {
        let mut instance: Map<String, Value> = self
            .fields
            .iter()
            .zip(fields)
            .enumerate()
            .filter_map(|(index, ((kind, _), field))| {
                let value = match (field, kind) {
                    (Field::Missing, _) => return None,
                    (Field::Valid, Kind::Text) | (Field::WrongType, Kind::Integer) => {
                        json!(format!("value {index}"))
                    }
                    (Field::Valid, Kind::Integer) | (Field::WrongType, Kind::Flag) => {
                        json!(index)
                    }
                    (Field::Valid, Kind::Flag) | (Field::WrongType, Kind::Text) => json!(true),
                };
                Some((Self::name(index), value))
            })
            .collect();
        if extra {
            instance.insert("unexpected".into(), json!(null));
        }
        Value::Object(instance)
    }

    fn violations(&self, fields: &[Field], extra: bool) -> Vec<String> {
        let mut pointers: Vec<String> = self
            .fields
            .iter()
            .zip(fields)
            .enumerate()
            .filter_map(|(index, ((_, required), field))| match field {
                Field::WrongType => Some(format!("at \"/{}\"", Self::name(index))),
                Field::Missing if *required => Some("at \"\"".into()),
                Field::Missing | Field::Valid => None,
            })
            .collect();
        if extra {
            pointers.push("at \"\"".into());
        }
        pointers
    }
}

fn draw_action(tc: &TestCase, width: usize) -> Action {
    match tc.draw(gs::integers::<u8>().max_value(9)) {
        0..=4 => Action::Submit {
            fields: (0..width)
                .map(|_| match tc.draw(gs::integers::<u8>().max_value(3)) {
                    0 => Field::Missing,
                    1 => Field::WrongType,
                    _ => Field::Valid,
                })
                .collect(),
            extra: tc.draw(gs::integers::<u8>().max_value(4)) == 0,
            auth: match tc.draw(gs::integers::<u8>().max_value(5)) {
                0 => Auth::Missing,
                1 => Auth::Wrong,
                _ => Auth::Bearer,
            },
        },
        5 => Action::List,
        6 => Action::Ping,
        7 => Action::Notify,
        8 => Action::Unknown,
        _ => Action::Take,
    }
}

#[test]
fn generated_mcp_exchanges_match_the_submission_model() {
    Hegel::new(|tc: TestCase| {
        let width = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let shape = Shape {
            fields: (0..width)
                .map(|_| {
                    let kind = match tc.draw(gs::integers::<u8>().max_value(2)) {
                        0 => Kind::Text,
                        1 => Kind::Integer,
                        _ => Kind::Flag,
                    };
                    (kind, tc.draw(gs::booleans()))
                })
                .collect(),
        };
        let count = tc.draw(gs::integers::<usize>().max_value(10));
        let actions: Vec<Action> = (0..count).map(|_| draw_action(&tc, width)).collect();
        tc.note(&format!("shape={:?} actions={actions:?}", shape.fields));

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), check(&shape, &actions))
                    .await
                    .expect("structured output exchange timed out");
            });
    })
    .settings(Settings::new().test_cases(40))
    .run();
}

async fn check(shape: &Shape, actions: &[Action]) {
    let tool = OutputTool::bind(OutputSchema::compile(shape.schema()).unwrap())
        .await
        .unwrap();
    let client = Client::new(&tool);
    let mut accepted = None;

    for (index, action) in actions.iter().enumerate() {
        match action {
            Action::Submit {
                fields,
                extra,
                auth,
            } => {
                let instance = shape.instance(fields, *extra);
                let call = json!({
                    "jsonrpc": "2.0", "id": index, "method": "tools/call",
                    "params": {"name": "StructuredOutput", "arguments": instance},
                });
                let (status, reply) = client.post(&call, *auth).await;
                if !matches!(auth, Auth::Bearer) {
                    assert_eq!(status, 401);
                    continue;
                }

                assert_eq!(status, 200);
                assert_eq!(reply["id"], index);
                let violations = shape.violations(fields, *extra);
                let result = &reply["result"];
                assert_eq!(result["isError"], !violations.is_empty());
                if violations.is_empty() {
                    accepted = Some(instance);
                } else {
                    let text = result["content"][0]["text"].as_str().unwrap();
                    for pointer in violations {
                        assert!(text.contains(&pointer), "{pointer} missing from {text}");
                    }
                }
            }
            Action::List => {
                let (status, reply) = client
                    .post(
                        &json!({"jsonrpc": "2.0", "id": index, "method": "tools/list"}),
                        Auth::Bearer,
                    )
                    .await;
                assert_eq!(status, 200);
                let tools = reply["result"]["tools"].as_array().unwrap();
                assert_eq!(tools.len(), 1);
                assert_eq!(tools[0]["name"], "StructuredOutput");
                assert_eq!(tools[0]["inputSchema"], shape.schema());
            }
            Action::Ping => {
                let (status, reply) = client
                    .post(
                        &json!({"jsonrpc": "2.0", "id": index, "method": "ping"}),
                        Auth::Bearer,
                    )
                    .await;
                assert_eq!((status, &reply["result"]), (200, &json!({})));
            }
            Action::Notify => {
                let notification = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
                assert_eq!(client.post(&notification, Auth::Bearer).await.0, 202);
            }
            Action::Unknown => {
                let (status, reply) = client
                    .post(
                        &json!({"jsonrpc": "2.0", "id": index, "method": "resources/list"}),
                        Auth::Bearer,
                    )
                    .await;
                assert_eq!((status, &reply["error"]["code"]), (200, &json!(-32601)));
            }
            Action::Take => assert_eq!(tool.take(), accepted.take()),
        }
    }

    assert_eq!(tool.take(), accepted);
    tool.shutdown().await;
    assert!(TcpStream::connect(&client.address).await.is_err());
}

struct Client {
    address: String,
    authorization: String,
}

impl Client {
    fn new(tool: &OutputTool) -> Self {
        let server = tool.mcp_server();
        assert_eq!(server["type"], "http");
        assert_eq!(server["headers"][0]["name"], "Authorization");
        let url = server["url"].as_str().unwrap();
        let address = url
            .strip_prefix("http://")
            .and_then(|rest| rest.strip_suffix("/mcp"))
            .unwrap();
        assert!(address.starts_with("127.0.0.1:"));

        Self {
            address: address.to_owned(),
            authorization: server["headers"][0]["value"].as_str().unwrap().to_owned(),
        }
    }

    async fn post(&self, message: &Value, auth: Auth) -> (u16, Value) {
        let authorization = match auth {
            Auth::Bearer => format!("Authorization: {}\r\n", self.authorization),
            Auth::Missing => String::new(),
            Auth::Wrong => format!(
                "Authorization: {}x\r\n",
                &self.authorization[..self.authorization.len() - 1]
            ),
        };
        let body = message.to_string();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {}\r\n{authorization}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.address,
            body.len()
        );

        let mut stream = TcpStream::connect(&self.address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();

        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }
}

#[test]
fn schemas_are_checked_before_an_endpoint_opens() {
    for (schema, unsupported) in [
        (json!({}), true),
        (json!({"type": "array"}), true),
        (
            json!({"type": "object", "properties": {"name": {"type": "nope"}}}),
            false,
        ),
    ] {
        let error = OutputSchema::compile(schema).err().unwrap();
        assert_eq!(matches!(error, HarnessError::Unsupported(_)), unsupported);
        assert_eq!(
            matches!(error, HarnessError::InvalidRequest(_)),
            !unsupported
        );
    }
}

#[test]
fn only_requests_to_call_the_output_tool_are_approved() {
    let options = json!([
        {"optionId": "never", "name": "Reject", "kind": "reject_once"},
        {"optionId": "always", "name": "Always", "kind": "allow_always"},
        {"optionId": "once", "name": "Once", "kind": "allow_once"},
    ]);
    for (tool_call, options, expected) in [
        (
            json!({"title": "StructuredOutput"}),
            options.clone(),
            Some("once"),
        ),
        (
            json!({"title": "mcp__vertebrae__StructuredOutput", "kind": "other"}),
            options.clone(),
            Some("once"),
        ),
        (
            json!({"title": "Run", "name": "vertebrae/StructuredOutput"}),
            options.clone(),
            Some("once"),
        ),
        (
            json!({"title": "StructuredOutput"}),
            json!([options[0], options[1]]),
            Some("always"),
        ),
        (
            json!({"title": "StructuredOutput"}),
            json!([options[0]]),
            None,
        ),
        (
            json!({"title": "StructuredOutput", "kind": "execute"}),
            options.clone(),
            None,
        ),
        (
            json!({
                "title": "MCP Tool StructuredOutput",
                "kind": "execute",
                "rawInput": {"ServerName": "vertebrae", "ToolName": "StructuredOutput"}
            }),
            options.clone(),
            Some("once"),
        ),
        (
            json!({
                "title": "MCP Tool StructuredOutput",
                "kind": "execute",
                "rawInput": {"ServerName": "other", "ToolName": "StructuredOutput"}
            }),
            options.clone(),
            None,
        ),
        (
            json!({"title": "echo StructuredOutput"}),
            options.clone(),
            None,
        ),
        (
            json!({"title": "mcp__other__StructuredOutput"}),
            options.clone(),
            None,
        ),
        (json!({"title": "Read file"}), options.clone(), None),
    ] {
        let params = json!({"sessionId": "agent", "toolCall": tool_call, "options": options});
        let approval = approve(&json!("rpc"), &params);
        let selected = approval
            .as_ref()
            .map(|approval| approval["result"]["outcome"]["optionId"].as_str().unwrap());
        assert_eq!(selected, expected, "{tool_call}");
        if let Some(approval) = approval {
            assert_eq!(approval["id"], "rpc");
            assert_eq!(approval["result"]["outcome"]["outcome"], "selected");
        }
    }
}
