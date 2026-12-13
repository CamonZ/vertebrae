use std::{io::Cursor, time::Duration};

use hegel::{Hegel, Settings, TestCase, generators as gs};
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use vertebrae_core::session::HarnessError;

use super::{OutputSchema, OutputTool, approve, bridge};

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

fn draw_shape(tc: &TestCase) -> Shape {
    let width = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    Shape {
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
        let shape = draw_shape(&tc);
        let count = tc.draw(gs::integers::<usize>().max_value(10));
        let actions: Vec<Action> = (0..count)
            .map(|_| draw_action(&tc, shape.fields.len()))
            .collect();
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
    let mut last_rejected = false;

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
                    last_rejected = false;
                } else {
                    last_rejected = true;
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
                assert_eq!(
                    tools[0]["annotations"],
                    json!({
                        "readOnlyHint": true,
                        "destructiveHint": false,
                        "idempotentHint": true,
                        "openWorldHint": false,
                    })
                );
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

    let nudge = tool.nudge_prompt();
    assert!(nudge.contains("Do not redo the work"));
    assert_eq!(
        nudge.contains("previous submission was rejected"),
        last_rejected
    );
    assert_eq!(tool.take(), accepted);

    let server = tool.task.as_ref().unwrap().abort_handle();
    assert!(!server.is_finished());
    tool.shutdown().await;
    assert!(server.is_finished());
}

#[test]
fn generated_stdio_bridge_exchanges_match_submission_model() {
    Hegel::new(|tc: TestCase| {
        let shape = draw_shape(&tc);
        let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
        let actions: Vec<Action> = (0..count)
            .map(|_| draw_action(&tc, shape.fields.len()))
            .collect();
        let include_bad_json = tc.draw(gs::booleans());
        tc.note(&format!(
            "shape={:?} actions={actions:?} bad_json={include_bad_json}",
            shape.fields
        ));

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(10),
                    check_bridge(&shape, &actions, include_bad_json),
                )
                .await
                .expect("stdio bridge exchange timed out");
            });
    })
    .settings(Settings::new().test_cases(30))
    .run();
}

async fn check_bridge(shape: &Shape, actions: &[Action], include_bad_json: bool) {
    let tool = OutputTool::bind(OutputSchema::compile(shape.schema()).unwrap())
        .await
        .unwrap();
    let stdio = tool.mcp_server(false).unwrap();
    assert!(stdio.get("type").is_none());
    assert_eq!(stdio["name"], "vertebrae");
    assert_eq!(stdio["args"], json!([bridge::ARG]));

    let env = stdio["env"].as_array().unwrap();
    let endpoint = env
        .iter()
        .find(|entry| entry["name"] == bridge::ENDPOINT_ENV)
        .unwrap()["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let authorization = env
        .iter()
        .find(|entry| entry["name"] == bridge::AUTHORIZATION_ENV)
        .unwrap()["value"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut input = String::new();
    let mut expected_replies: Vec<(Option<usize>, Option<bool>)> = Vec::new();
    let mut accepted = None;

    if include_bad_json {
        input.push_str("{not json\n");
        expected_replies.push((None, None));
    }

    for (index, action) in actions.iter().enumerate() {
        match action {
            Action::Submit { fields, extra, .. } => {
                let instance = shape.instance(fields, *extra);
                let call = json!({
                    "jsonrpc": "2.0", "id": index, "method": "tools/call",
                    "params": {"name": "StructuredOutput", "arguments": instance},
                });
                input.push_str(&call.to_string());
                input.push('\n');
                let violations = shape.violations(fields, *extra);
                if violations.is_empty() {
                    accepted = Some(instance);
                }
                expected_replies.push((Some(index), Some(!violations.is_empty())));
            }
            Action::List => {
                input.push_str(
                    &json!({"jsonrpc": "2.0", "id": index, "method": "tools/list"}).to_string(),
                );
                input.push('\n');
                expected_replies.push((Some(index), None));
            }
            Action::Ping => {
                input.push_str(
                    &json!({"jsonrpc": "2.0", "id": index, "method": "ping"}).to_string(),
                );
                input.push('\n');
                expected_replies.push((Some(index), None));
            }
            Action::Notify => {
                input.push_str(
                    &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
                );
                input.push('\n');
            }
            Action::Unknown => {
                input.push_str(
                    &json!({"jsonrpc": "2.0", "id": index, "method": "resources/list"}).to_string(),
                );
                input.push('\n');
                expected_replies.push((Some(index), None));
            }
            Action::Take => {}
        }
    }

    let endpoint_for_thread = endpoint.clone();
    let output = tokio::task::spawn_blocking(move || {
        let mut reader = Cursor::new(input.into_bytes());
        let mut writer = Vec::new();
        bridge::relay(
            &mut reader,
            &mut writer,
            &endpoint_for_thread,
            &authorization,
        )
        .unwrap();
        String::from_utf8(writer).unwrap()
    })
    .await
    .unwrap();

    let replies: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), expected_replies.len(), "{output}");

    for (reply, (expected_id, expected_is_error)) in replies.iter().zip(expected_replies) {
        match expected_id {
            None => assert_eq!(reply["error"]["code"], -32700),
            Some(id) => {
                assert_eq!(reply["id"], id);
                if let Some(is_error) = expected_is_error {
                    assert_eq!(reply["result"]["isError"], is_error);
                }
            }
        }
    }

    assert_eq!(tool.take(), accepted);
    tool.shutdown().await;
}

#[derive(Clone, Copy, Debug)]
enum PermissionFormat {
    BareTitle,
    McpDoubleUnderscore,
    ServerSlash,
    AntigravityRunTitle,
    AntigravityRunningTitle,
    AntigravityProxy,
    KiroTitle,
    KiroMeta,
    HermesTitle,
    MetaIsMcpToolCall,
    MetaServerId,
    MetaClaudeCode,
    MetaGoose,
    ServerSuffixTitle,
    StreamedArgsTitle,
}

#[test]
fn generated_permission_requests_match_approval_oracle() {
    let formats = [
        PermissionFormat::BareTitle,
        PermissionFormat::McpDoubleUnderscore,
        PermissionFormat::ServerSlash,
        PermissionFormat::AntigravityRunTitle,
        PermissionFormat::AntigravityRunningTitle,
        PermissionFormat::AntigravityProxy,
        PermissionFormat::KiroTitle,
        PermissionFormat::KiroMeta,
        PermissionFormat::HermesTitle,
        PermissionFormat::MetaIsMcpToolCall,
        PermissionFormat::MetaServerId,
        PermissionFormat::MetaClaudeCode,
        PermissionFormat::MetaGoose,
        PermissionFormat::ServerSuffixTitle,
        PermissionFormat::StreamedArgsTitle,
    ];

    Hegel::new(|tc: TestCase| {
        let format = formats[tc.draw(gs::integers::<usize>().max_value(formats.len() - 1))];
        let own_server = tc.draw(gs::booleans());
        let own_tool = tc.draw(gs::booleans());
        let kind = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => None,
            1 => Some("other"),
            _ => Some("execute"),
        };
        let foreign_override = tc.draw(gs::booleans());
        let allow_once = tc.draw(gs::booleans());
        let allow_always = tc.draw(gs::booleans());

        let server = if own_server { "vertebrae" } else { "other" };
        let tool_name = if own_tool {
            "StructuredOutput"
        } else {
            "ReadFile"
        };

        let mut tool_call = match format {
            PermissionFormat::BareTitle => json!({"title": tool_name}),
            PermissionFormat::McpDoubleUnderscore => {
                json!({"title": format!("mcp__{server}__{tool_name}")})
            }
            PermissionFormat::ServerSlash => {
                json!({"title": "Run", "name": format!("{server}/{tool_name}")})
            }
            PermissionFormat::AntigravityRunTitle => {
                json!({"title": format!("Run mcp_{server}_{tool_name}?")})
            }
            PermissionFormat::AntigravityRunningTitle => {
                json!({"title": format!("Running {tool_name}?")})
            }
            PermissionFormat::AntigravityProxy => json!({
                "title": format!("MCP Tool {tool_name}"),
                "rawInput": {"ServerName": server, "ToolName": tool_name}
            }),
            PermissionFormat::KiroTitle => {
                json!({"title": format!("@{server}/{tool_name}")})
            }
            PermissionFormat::KiroMeta => json!({
                "title": "MCP Call",
                "rawInput": {"tool_id": format!("{server}::{tool_name}")},
                "_meta": {"kiro": {"serverName": server}}
            }),
            PermissionFormat::HermesTitle => {
                json!({"title": format!("mcp__editor_{server}_deadbeef__{tool_name}")})
            }
            PermissionFormat::MetaIsMcpToolCall => json!({
                "title": "MCP Call",
                "rawInput": {"server": server, "tool": tool_name},
                "_meta": {"is_mcp_tool_call": true}
            }),
            PermissionFormat::MetaServerId => json!({
                "title": "MCP Call",
                "_meta": {"serverId": server, "toolName": format!("mcp::{server}::{tool_name}")}
            }),
            PermissionFormat::MetaClaudeCode => json!({
                "title": "MCP Call",
                "_meta": {"claudeCode": {"toolName": format!("mcp__{server}__{tool_name}")}}
            }),
            PermissionFormat::MetaGoose => json!({
                "title": "MCP Call",
                "_meta": {"goose": {"toolCall": {"extensionName": server, "toolName": tool_name}}}
            }),
            PermissionFormat::ServerSuffixTitle => {
                json!({"title": format!("{tool_name} ({server} MCP Server)")})
            }
            PermissionFormat::StreamedArgsTitle => {
                json!({"title": format!("mcp__{server}__{tool_name}: {{\"ok\":true}}")})
            }
        };

        if let Some(kind) = kind {
            tool_call["kind"] = json!(kind);
        }
        if foreign_override {
            tool_call["_meta"]["serverId"] = json!("foreign");
        }

        let mut options =
            vec![json!({"optionId": "deny", "name": "Reject", "kind": "reject_once"})];
        if allow_always {
            options.push(json!({"optionId": "always", "name": "Always", "kind": "allow_always"}));
        }
        if allow_once {
            options.push(json!({"optionId": "once", "name": "Once", "kind": "allow_once"}));
        }

        let structured_meta = matches!(
            format,
            PermissionFormat::AntigravityProxy
                | PermissionFormat::KiroMeta
                | PermissionFormat::MetaIsMcpToolCall
                | PermissionFormat::MetaServerId
                | PermissionFormat::MetaClaudeCode
                | PermissionFormat::MetaGoose
        );
        let carries_server = !matches!(
            format,
            PermissionFormat::BareTitle | PermissionFormat::AntigravityRunningTitle
        );
        let server_matches = !carries_server || own_server;
        let kind_allowed = structured_meta || kind != Some("execute");
        let should_approve = !foreign_override && server_matches && own_tool && kind_allowed;
        let expected = should_approve
            .then_some(if allow_once {
                Some("once")
            } else if allow_always {
                Some("always")
            } else {
                None
            })
            .flatten();

        let params = json!({"sessionId": "agent", "toolCall": tool_call, "options": options});
        let approval = approve(&json!("rpc"), &params);
        let selected = approval
            .as_ref()
            .map(|approval| approval["result"]["outcome"]["optionId"].as_str().unwrap());
        assert_eq!(selected, expected, "{format:?} {params}");
    })
    .settings(Settings::new().test_cases(80))
    .run();
}

struct Client {
    address: String,
    authorization: String,
}

impl Client {
    fn new(tool: &OutputTool) -> Self {
        let server = tool.mcp_server(true).unwrap();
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
fn adversarial_titles_and_foreign_prefixes_are_rejected() {
    let options = json!([
        {"optionId": "once", "name": "Once", "kind": "allow_once"},
    ]);

    for tool_call in [
        json!({"title": "echo StructuredOutput"}),
        json!({"title": "StructuredOutput: some prose"}),
        json!({"title": "@StructuredOutput"}),
        json!({"title": "mcp__editor_vertebrae_short__StructuredOutput"}),
        json!({"title": "mcp__editor_vertebrae_zzzzzzzz__StructuredOutput"}),
        json!({"title": "Read file"}),
    ] {
        let params = json!({"sessionId": "agent", "toolCall": tool_call, "options": options});
        assert!(approve(&json!("rpc"), &params).is_none(), "{tool_call}");
    }
}
