use std::{path::Path, sync::Arc, time::Duration};

use hegel::{Hegel, Settings, TestCase, generators as gs};
use serde_json::{Value, json};
use vertebrae_core::session::{
    CompletionStatus, HarnessError, HarnessEventPayloadV1 as Event, HarnessRuntime, RequestConfig,
    RunRequest, SendTurnRequest, SessionCloseStatus, StartSessionRequest, TurnInputProvenance,
};

use super::super::{AcpRuntime, Events, NoWorkflowControls, PolicyControls};

static ENDPOINT_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const ATTEMPTS: [&str; 3] = ["invalid", "valid", "unauthorized"];

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {"answer": {"type": "string"}, "score": {"type": "integer"}},
        "required": ["answer", "score"],
        "additionalProperties": false,
    })
}

fn agent(args: &[&str]) -> AcpRuntime {
    let fixture = format!(
        "{}/tests/acp/fixtures/structured_agent.py",
        env!("CARGO_MANIFEST_DIR")
    );
    let args = ["python3", fixture.as_str()]
        .into_iter()
        .chain(args.iter().copied());

    AcpRuntime::new(
        "/usr/bin/env".into(),
        args.map(str::to_owned).collect(),
        Default::default(),
    )
}

fn accepted(attempts: &[&str], label: &str) -> Option<Value> {
    attempts
        .iter()
        .rposition(|attempt| *attempt == "valid")
        .map(|index| json!({"answer": format!("{label}:{index}"), "score": index}))
}

async fn assert_endpoint_closed(workspace: &Path) {
    let url = std::fs::read_to_string(workspace.join("mcp-url")).unwrap();
    let address = url.trim_start_matches("http://").trim_end_matches("/mcp");

    let refused = async {
        while tokio::net::TcpStream::connect(address).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };

    tokio::time::timeout(Duration::from_secs(2), refused)
        .await
        .expect("the endpoint still accepts connections after the run ended");
}

#[derive(Debug)]
struct Scenario {
    http: bool,
    attempts: Vec<&'static str>,
    nudge: Vec<&'static str>,
    permission: bool,
    antigravity_permission: bool,
    foreign_permission: bool,
    policy_allows: bool,
    cancel: bool,
}

impl Scenario {
    fn draw(tc: &TestCase) -> Self {
        let attempts = |limit| -> Vec<&'static str> {
            let count = tc.draw(gs::integers::<usize>().max_value(limit));
            (0..count)
                .map(|_| ATTEMPTS[tc.draw(gs::integers::<usize>().max_value(2))])
                .collect()
        };

        Self {
            http: tc.draw(gs::booleans()),
            attempts: attempts(3),
            nudge: attempts(2),
            permission: tc.draw(gs::booleans()),
            antigravity_permission: tc.draw(gs::booleans()),
            foreign_permission: tc.draw(gs::booleans()),
            policy_allows: tc.draw(gs::booleans()),
            cancel: tc.draw(gs::integers::<u8>().max_value(4)) == 0,
        }
    }

    fn prompt(&self) -> String {
        json!({
            "structured": true,
            "label": "run",
            "attempts": self.attempts,
            "nudge": self.nudge,
            "permission": self.permission,
            "antigravity_permission": self.antigravity_permission,
            "foreign_permission": self.foreign_permission,
            "policy_allows": self.policy_allows,
            "ending": if self.cancel { "cancel" } else { "complete" },
        })
        .to_string()
    }

    fn expected(&self) -> (CompletionStatus, Option<Value>, bool) {
        if self.cancel {
            return (CompletionStatus::Cancelled, None, false);
        }

        match accepted(&self.attempts, "run") {
            Some(answer) => (CompletionStatus::Completed, Some(answer), false),
            None => match accepted(&self.nudge, "run-nudge") {
                Some(answer) => (CompletionStatus::Completed, Some(answer), true),
                None => (CompletionStatus::Failed, None, true),
            },
        }
    }
}

#[test]
fn generated_structured_runs_match_the_submission_model() {
    Hegel::new(|tc: TestCase| {
        let scenario = Scenario::draw(&tc);
        tc.note(&format!("{scenario:?}"));

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let _guard = ENDPOINT_TEST.lock().await;
                tokio::time::timeout(Duration::from_secs(10), check_run(&scenario))
                    .await
                    .expect("structured ACP run timed out");
            });
    })
    .settings(Settings::new().test_cases(30))
    .run();
}

async fn check_run(scenario: &Scenario) {
    let workspace = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::default());
    let args: &[&str] = if scenario.http { &[] } else { &["--no-http"] };
    let run = agent(args)
        .run_once(
            RunRequest {
                run_id: "structured-run".into(),
                stream_id: "structured-stream".into(),
                prompt: scenario.prompt(),
                config: RequestConfig {
                    working_directory: Some(workspace.path().into()),
                    output_schema: Some(schema()),
                    ..Default::default()
                },
            },
            events.clone(),
            Arc::new(PolicyControls {
                allow: scenario.policy_allows,
            }),
        )
        .await
        .unwrap();

    if scenario.cancel {
        wait_for_checkpoint(&events).await;
        run.cancel().await.unwrap();
    }

    let outcome = run.await_outcome().await.unwrap();
    let (status, structured_output, nudged) = scenario.expected();
    assert_eq!(outcome.status, status, "{outcome:?}");
    assert_eq!(outcome.structured_output, structured_output);
    if status == CompletionStatus::Failed {
        assert!(
            outcome
                .error
                .as_deref()
                .unwrap()
                .contains("StructuredOutput")
        );
    }

    let delivered = events.0.lock().await;
    let nudges = delivered
        .iter()
        .filter(|event| {
            matches!(&event.payload, Event::TurnInput(input) if input.provenance == TurnInputProvenance::System)
        })
        .count();
    assert_eq!(nudges, usize::from(nudged));
    assert_eq!(
        delivered.last().unwrap().payload,
        Event::RunFinished(outcome.clone())
    );
    assert_endpoint_closed(workspace.path()).await;
}

async fn wait_for_checkpoint(events: &Events) {
    loop {
        let changed = events.1.notified();
        if events.0.lock().await.iter().any(
            |event| matches!(&event.payload, Event::Text(text) if text.text == "cancel checkpoint"),
        ) {
            return;
        }
        changed.await;
    }
}

fn turn(id: &str, scenario: &Value, output_schema: Option<Value>) -> SendTurnRequest {
    SendTurnRequest {
        turn_id: id.into(),
        content: scenario.to_string(),
        output_schema,
        settings: Default::default(),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sessions_answer_structured_turns_with_the_schema_they_started_with() {
    let _guard = ENDPOINT_TEST.lock().await;
    tokio::time::timeout(Duration::from_secs(15), async {
        let workspace = tempfile::tempdir().unwrap();
        let session = agent(&[])
            .start_session(
                StartSessionRequest {
                    session_id: "structured-session".into(),
                    stream_id: "structured-stream".into(),
                    mode: Default::default(),
                    config: RequestConfig {
                        working_directory: Some(workspace.path().into()),
                        output_schema: Some(schema()),
                        ..Default::default()
                    },
                },
                Arc::new(Events::default()),
                Arc::new(NoWorkflowControls),
            )
            .await
            .unwrap();

        let answered = json!({"structured": true, "label": "a", "attempts": ["invalid", "valid"], "permission": true});
        let outcome = session.send(turn("a", &answered, Some(schema()))).await.unwrap().await_outcome().await.unwrap();
        assert_eq!(outcome.status, CompletionStatus::Completed);
        assert_eq!(outcome.structured_output, accepted(&["invalid", "valid"], "a"));

        let plain = json!({"structured": false, "label": "b", "attempts": ["valid"]});
        let outcome = session.send(turn("b", &plain, None)).await.unwrap().await_outcome().await.unwrap();
        assert_eq!((outcome.status, outcome.structured_output), (CompletionStatus::Completed, None));

        let other = json!({"type": "object", "properties": {}});
        let refused = session.send(turn("c", &answered, Some(other))).await;
        assert!(matches!(refused, Err(HarnessError::Unsupported(_))));

        let silent = json!({"structured": true, "label": "d", "attempts": ["invalid"], "nudge": ["unauthorized"]});
        let outcome = session.send(turn("d", &silent, Some(schema()))).await.unwrap().await_outcome().await.unwrap();
        assert_eq!((outcome.status, outcome.structured_output), (CompletionStatus::Failed, None));
        assert!(outcome.error.unwrap().contains("StructuredOutput"));

        let recovered = json!({"structured": true, "label": "e", "nudge": ["valid"]});
        let outcome = session.send(turn("e", &recovered, Some(schema()))).await.unwrap().await_outcome().await.unwrap();
        assert_eq!(outcome.structured_output, accepted(&["valid"], "e-nudge"));

        assert_eq!(session.close().await.unwrap().status, SessionCloseStatus::Closed);
        assert_endpoint_closed(workspace.path()).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn agents_without_http_mcp_servers_submit_over_stdio() {
    let _guard = ENDPOINT_TEST.lock().await;
    let workspace = tempfile::tempdir().unwrap();
    let prompt = json!({
        "structured": true,
        "label": "stdio",
        "attempts": ["invalid", "valid"],
        "permission": true,
    })
    .to_string();
    let run = agent(&["--no-http"])
        .run_once(
            RunRequest {
                run_id: "no-http".into(),
                stream_id: "no-http".into(),
                prompt,
                config: RequestConfig {
                    working_directory: Some(workspace.path().into()),
                    output_schema: Some(schema()),
                    ..Default::default()
                },
            },
            Arc::new(Events::default()),
            Arc::new(NoWorkflowControls),
        )
        .await
        .unwrap();

    let outcome = run.await_outcome().await.unwrap();
    assert_eq!(outcome.status, CompletionStatus::Completed, "{outcome:?}");
    assert_eq!(
        outcome.structured_output,
        accepted(&["invalid", "valid"], "stdio")
    );
    assert_endpoint_closed(workspace.path()).await;
}
