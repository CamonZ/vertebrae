//! Reads the original history of runs and their step executions.

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::TaskRun;
use vertebrae_core::run_history::{
    ArtifactRevision, ArtifactVersion, Evidence, RouteDestination, RoutingEvidence, RunExecution,
    RunExecutionsPage, RunTreePage, SessionEvidence, StepEvidence,
};
use vertebrae_core::{ArtifactId, ProjectId, StepExecutionId, StepId, TaskRunId, WorkflowId};

use crate::client::{GraphqlClient, with_fragments};
use crate::queries::run_history::{
    ARTIFACT_REVISION, HISTORY_RUN_FIELDS, RUN_EXECUTION_FIELDS, RUN_EXECUTIONS, RUN_TREE,
    STEP_EVIDENCE,
};

/// The largest page Sacrum serves. Rows are scalar, so a full page stays small.
const PAGE_LIMIT: usize = 200;

#[derive(Deserialize)]
struct WireRunTree {
    entries: Vec<TaskRun>,
    #[serde(flatten)]
    position: WirePosition,
}

#[derive(Deserialize)]
struct WireRunExecutions {
    task_run: TaskRun,
    entries: Vec<RunExecution>,
    #[serde(flatten)]
    position: WirePosition,
}

#[derive(Deserialize)]
struct WirePosition {
    has_more: bool,
    next_cursor: Option<String>,
}

impl WirePosition {
    fn next_cursor(self) -> ServiceResult<Option<String>> {
        match (self.has_more, self.next_cursor) {
            (true, Some(cursor)) => Ok(Some(cursor)),
            (true, None) => Err(ServiceError::validation_failed(
                "Sacrum reported more history without a cursor",
            )),
            (false, _) => Ok(None),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum WireField {
    RenderedConfig,
    Session,
    NativeSessionId,
    Routing,
    SourceRevision,
    Artifacts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum WireReason {
    NotApplicable,
    NotRecorded,
}

#[derive(Deserialize)]
struct WireUnavailable {
    field: WireField,
    reason: WireReason,
}

#[derive(Deserialize)]
struct WireEvidence {
    step_execution: RunExecution,
    redacted: bool,
    rendered_config: Option<Value>,
    session: Option<SessionEvidence>,
    native_session_id: Option<String>,
    routing: Option<WireRouting>,
    source_revision: Option<String>,
    artifacts: Option<Vec<ArtifactVersion>>,
    unavailable: Vec<WireUnavailable>,
}

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum WireDestinationType {
    IntraWorkflow,
    InterWorkflow,
}

#[derive(Deserialize)]
struct WireRouting {
    mode: String,
    config_version: Option<i32>,
    matched_rule_id: Option<String>,
    used_default: Option<bool>,
    source_execution_id: StepExecutionId,
    destination_type: Option<WireDestinationType>,
    destination_id: Option<uuid::Uuid>,
    context: Option<Value>,
    session: Option<Value>,
    handoff: Option<Value>,
}

impl TryFrom<WireRouting> for RoutingEvidence {
    type Error = ServiceError;

    fn try_from(wire: WireRouting) -> ServiceResult<Self> {
        let destination = match (wire.destination_type, wire.destination_id) {
            (Some(WireDestinationType::IntraWorkflow), Some(id)) => Some(RouteDestination::Step {
                step_id: StepId::from(id),
            }),
            (Some(WireDestinationType::InterWorkflow), Some(id)) => {
                Some(RouteDestination::Workflow {
                    workflow_id: WorkflowId::from(id),
                })
            }
            (None, None) => None,
            _ => {
                return Err(ServiceError::validation_failed(
                    "Sacrum reported half of a route destination",
                ));
            }
        };

        Ok(Self {
            mode: wire.mode,
            config_version: wire.config_version,
            matched_rule_id: wire.matched_rule_id,
            used_default: wire.used_default,
            source_execution_id: wire.source_execution_id,
            destination,
            context: wire.context,
            session: wire.session,
            handoff: wire.handoff,
        })
    }
}

/// Sacrum leaves a field null exactly when `unavailable` gives the reason.
fn evidence<T>(
    value: Option<T>,
    field: WireField,
    unavailable: &[WireUnavailable],
) -> ServiceResult<Evidence<T>> {
    let mut reasons = unavailable
        .iter()
        .filter(|entry| entry.field == field)
        .map(|entry| entry.reason);

    match (value, reasons.next(), reasons.next()) {
        (Some(value), None, _) => Ok(Evidence::Recorded { value }),
        (None, Some(WireReason::NotApplicable), None) => Ok(Evidence::NotApplicable),
        (None, Some(WireReason::NotRecorded), None) => Ok(Evidence::NotRecorded),
        _ => Err(ServiceError::validation_failed(format!(
            "Sacrum contradicts itself about whether {field:?} was recorded"
        ))),
    }
}

impl TryFrom<WireEvidence> for StepEvidence {
    type Error = ServiceError;

    fn try_from(wire: WireEvidence) -> ServiceResult<Self> {
        let missing = &wire.unavailable;
        let config = evidence(wire.rendered_config, WireField::RenderedConfig, missing)?;
        let routing = wire.routing.map(RoutingEvidence::try_from).transpose()?;

        Ok(Self {
            prompt: Evidence::prompt_of(&wire.step_execution.step_type, &config),
            config,
            session: evidence(wire.session, WireField::Session, missing)?,
            native_session_id: evidence(
                wire.native_session_id,
                WireField::NativeSessionId,
                missing,
            )?,
            routing: evidence(routing, WireField::Routing, missing)?,
            source_revision: evidence(wire.source_revision, WireField::SourceRevision, missing)?,
            artifacts: evidence(wire.artifacts, WireField::Artifacts, missing)?,
            execution: wire.step_execution,
            redacted: wire.redacted,
        })
    }
}

impl GraphqlClient {
    /// A page of the runs in the tree of `root`, which may belong to any
    /// project of the connected account.
    pub async fn run_tree_page(
        &self,
        project: ProjectId,
        root: TaskRunId,
        before: Option<String>,
    ) -> ServiceResult<RunTreePage> {
        let query = with_fragments(RUN_TREE, &[HISTORY_RUN_FIELDS]);
        let variables = json!({
            "project": project, "root": root, "before": before, "limit": PAGE_LIMIT,
        });
        let page: WireRunTree = self
            .execute_run_read(&query, variables, "task_run_timeline")
            .await?;

        Ok(RunTreePage {
            runs: page.entries,
            next_cursor: page.position.next_cursor()?,
        })
    }

    /// A page of a run's step executions, including those without logs.
    pub async fn run_executions_page(
        &self,
        run: TaskRunId,
        before: Option<String>,
    ) -> ServiceResult<RunExecutionsPage> {
        let query = with_fragments(RUN_EXECUTIONS, &[HISTORY_RUN_FIELDS, RUN_EXECUTION_FIELDS]);
        let variables = json!({ "run": run, "before": before, "limit": PAGE_LIMIT });
        let page: WireRunExecutions = self
            .execute_run_read(&query, variables, "task_run_executions")
            .await?;

        Ok(RunExecutionsPage {
            run: page.task_run,
            executions: page.entries,
            next_cursor: page.position.next_cursor()?,
        })
    }

    /// What one execution of `run` originally ran with and produced.
    pub async fn step_evidence(
        &self,
        run: TaskRunId,
        execution: StepExecutionId,
    ) -> ServiceResult<StepEvidence> {
        let query = with_fragments(STEP_EVIDENCE, &[RUN_EXECUTION_FIELDS]);
        let variables = json!({ "run": run, "execution": execution });
        let wire: WireEvidence = self
            .execute(&query, variables, "step_execution_evidence")
            .await?;

        wire.try_into()
    }

    /// One version of an artifact as it was written, whatever replaced it.
    pub async fn artifact_revision(
        &self,
        artifact: ArtifactId,
        revision: i32,
    ) -> ServiceResult<ArtifactRevision> {
        let variables = json!({ "artifact": artifact, "revision": revision });

        Ok(self
            .execute(ARTIFACT_REVISION, variables, "artifact_revision")
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators as gs;
    use vertebrae_core::models::{StepType, TaskRunStatus};
    use vertebrae_core::{Id, fixture_id as fid};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const AT: &str = "2027-01-01T06:00:00.123456Z";

    async fn serving(data: Value) -> (MockServer, GraphqlClient) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": data })))
            .mount(&server)
            .await;
        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server.uri(),
            "test-token".to_string(),
            fid("selected-project").to_string(),
        ));
        (server, client)
    }

    async fn only_variables(server: &MockServer) -> Value {
        let requests = server.received_requests().await.unwrap();
        let [request] = requests.as_slice() else {
            panic!("expected one request, got {}", requests.len());
        };
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        body["variables"].clone()
    }

    fn run(name: &str, status: &str) -> Value {
        json!({
            "id": fid(name), "task_id": fid("task"), "project_id": fid("project"),
            "status": status, "parent_task_run_id": fid("root"), "root_task_run_id": fid("root"),
            "triggered_by_step_execution_id": fid("trigger"),
            "inserted_at": AT, "updated_at": AT,
        })
    }

    fn execution(step_type: &str) -> Value {
        json!({
            "id": fid("execution"), "task_id": fid("task"), "task_run_id": fid("run"),
            "workflow_id": null, "step_id": null, "step_name": "build", "step_type": step_type,
            "status": "failed", "attempt": 2, "retry_of_execution_id": fid("first"),
            "model": null, "model_provider": null, "harness": null, "duration_ms": null,
            "inserted_at": AT, "updated_at": AT,
        })
    }

    #[tokio::test]
    async fn a_tree_page_asks_for_the_given_project_and_keeps_every_status() {
        let statuses = [
            "queued",
            "executing",
            "waiting",
            "stopping",
            "stopped",
            "completed",
            "failed",
        ];
        let entries: Vec<_> = statuses.iter().map(|status| run(status, status)).collect();
        let (server, client) = serving(json!({ "task_run_timeline": {
            "entries": entries, "has_more": true, "next_cursor": "older",
        }}))
        .await;

        let page = client
            .run_tree_page(
                Id::fixture("project"),
                Id::fixture("root"),
                Some("cursor".into()),
            )
            .await
            .unwrap();

        let read: Vec<_> = page.runs.iter().map(|run| run.status.as_str()).collect();
        assert_eq!(read, statuses);
        assert_eq!(page.runs[0].status, TaskRunStatus::Queued);
        assert_eq!(
            page.runs[0].triggered_by_step_execution_id,
            Some(Id::fixture("trigger"))
        );
        assert_eq!(page.next_cursor.as_deref(), Some("older"));
        assert_eq!(
            only_variables(&server).await,
            json!({
                "project": fid("project"), "root": fid("root"),
                "before": "cursor", "limit": 200,
            })
        );
    }

    #[tokio::test]
    async fn executions_keep_attempts_after_their_workflow_is_deleted() {
        let (server, client) = serving(json!({ "task_run_executions": {
            "task_run": run("run", "failed"), "entries": [execution("llm_inference")],
            "has_more": false, "next_cursor": null,
        }}))
        .await;

        let page = client
            .run_executions_page(Id::fixture("run"), None)
            .await
            .unwrap();

        let [visit] = page.executions.as_slice() else {
            panic!("expected one execution");
        };
        assert_eq!((visit.workflow_id, visit.step_id), (None, None));
        assert_eq!(visit.attempt, 2);
        assert_eq!(visit.retry_of_execution_id, Some(Id::fixture("first")));
        assert_eq!(page.run.root_task_run_id, Some(Id::fixture("root")));
        assert_eq!(page.next_cursor, None);
        assert_eq!(
            only_variables(&server).await,
            json!({ "run": fid("run"), "before": null, "limit": 200 })
        );
    }

    #[tokio::test]
    async fn more_history_without_a_cursor_is_an_error() {
        let (_server, client) = serving(json!({ "task_run_timeline": {
            "entries": [], "has_more": true, "next_cursor": null,
        }}))
        .await;

        let page = client
            .run_tree_page(Id::fixture("project"), Id::fixture("root"), None)
            .await;

        assert!(page.is_err(), "{page:?}");
    }

    #[tokio::test]
    async fn evidence_keeps_the_route_decision_and_artifact_versions() {
        let (server, client) = serving(json!({ "step_execution_evidence": {
            "step_execution": execution("route"), "redacted": true,
            "rendered_config": { "route_config": {} }, "session": null,
            "native_session_id": null,
            "routing": {
                "mode": "deterministic", "config_version": 1, "matched_rule_id": "approved",
                "used_default": false, "source_execution_id": fid("source"),
                "destination_type": "INTER_WORKFLOW", "destination_id": fid("next"),
                "context": { "verdict": "pass" }, "session": null, "handoff": null,
            },
            "source_revision": null,
            "artifacts": [{
                "artifact_id": fid("artifact"), "revision": 3, "filename": "result.json",
                "written_at": AT,
            }],
            "unavailable": [
                { "field": "SESSION", "reason": "NOT_APPLICABLE" },
                { "field": "NATIVE_SESSION_ID", "reason": "NOT_APPLICABLE" },
                { "field": "SOURCE_REVISION", "reason": "NOT_APPLICABLE" },
            ],
        }}))
        .await;

        let evidence = client
            .step_evidence(Id::fixture("run"), Id::fixture("execution"))
            .await
            .unwrap();

        let Evidence::Recorded { value: routing } = evidence.routing else {
            panic!("the route decision was recorded");
        };
        assert_eq!(
            routing.destination,
            Some(RouteDestination::Workflow {
                workflow_id: Id::fixture("next")
            })
        );
        assert_eq!(routing.context, Some(json!({ "verdict": "pass" })));
        let Evidence::Recorded { value: artifacts } = evidence.artifacts else {
            panic!("the artifact version was recorded");
        };
        assert_eq!(artifacts[0].revision, 3);
        assert_eq!(evidence.prompt, Evidence::NotApplicable);
        assert!(evidence.redacted);
        assert_eq!(
            only_variables(&server).await,
            json!({ "run": fid("run"), "execution": fid("execution") })
        );
    }

    #[tokio::test]
    async fn a_revision_names_its_producer_only_when_one_is_known() {
        for producer in [Some(fid("execution")), None] {
            let (server, client) = serving(json!({ "artifact_revision": {
                "artifact_id": fid("artifact"), "revision": 2, "filename": "report.md",
                "body": "# Second", "written_at": AT, "producing_execution_id": producer,
            }}))
            .await;

            let read = client
                .artifact_revision(Id::fixture("artifact"), 2)
                .await
                .unwrap();

            assert_eq!(read.body, "# Second");
            assert_eq!(
                read.producing_execution_id,
                producer.map(|_| Id::fixture("execution"))
            );
            assert_eq!(
                only_variables(&server).await,
                json!({ "artifact": fid("artifact"), "revision": 2 })
            );
        }
    }

    const FIELDS: [(&str, &str); 6] = [
        ("rendered_config", "RENDERED_CONFIG"),
        ("session", "SESSION"),
        ("native_session_id", "NATIVE_SESSION_ID"),
        ("routing", "ROUTING"),
        ("source_revision", "SOURCE_REVISION"),
        ("artifacts", "ARTIFACTS"),
    ];

    /// The state each field should decode to, or `None` when the payload both
    /// has a value and a reason, has neither, or gives two reasons.
    fn expected_state(has_value: bool, reasons: &[&str]) -> Option<&'static str> {
        match (has_value, reasons) {
            (true, []) => Some("recorded"),
            (false, ["NOT_APPLICABLE"]) => Some("not_applicable"),
            (false, ["NOT_RECORDED"]) => Some("not_recorded"),
            _ => None,
        }
    }

    #[hegel::test(test_cases = 500)]
    fn evidence_is_a_value_or_one_reason(tc: hegel::TestCase) {
        let (step_type, prompt_field) = tc.draw(gs::sampled_from(vec![
            ("llm_inference", Some("prompt")),
            ("human_input", Some("question")),
            ("execute", Some("script")),
            ("structured_inference", None),
            ("route", None),
            ("wait_children", None),
            ("stop", None),
            ("finish", None),
        ]));
        let text = tc.draw(gs::text().max_size(12));
        let has_prompt = tc.draw(gs::booleans());

        let mut config = json!({ "version": 1 });
        if let Some(field) = prompt_field.filter(|_| has_prompt) {
            config[field] = json!(text);
        }
        let values = [
            config,
            json!({
                "resume_session_id": null, "conversation_root_execution_id": fid("execution"),
                "forked_from_execution_id": null,
            }),
            json!("native"),
            json!({ "mode": "deterministic", "source_execution_id": fid("source") }),
            json!("a".repeat(40)),
            json!([]),
        ];

        // Mostly consistent payloads, so that whole ones are decoded too.
        let mut wire = json!({ "step_execution": execution(step_type), "redacted": false });
        let mut unavailable = Vec::new();
        let mut expected = Vec::new();
        for ((field, name), value) in FIELDS.into_iter().zip(values) {
            let reasons = match tc.draw(gs::integers::<u8>().max_value(40)) {
                0 => vec!["NOT_RECORDED", "NOT_RECORDED"],
                1..=14 => vec!["NOT_APPLICABLE"],
                15..=27 => vec!["NOT_RECORDED"],
                _ => vec![],
            };
            let contradicts = tc.draw(gs::integers::<u8>().max_value(40)) == 0;
            let has_value = reasons.is_empty() != contradicts;

            wire[field] = if has_value { value } else { Value::Null };
            expected.push(expected_state(has_value, &reasons));
            unavailable.extend(
                reasons
                    .into_iter()
                    .map(|reason| json!({ "field": name, "reason": reason })),
            );
        }
        wire["unavailable"] = json!(unavailable);

        let decoded = StepEvidence::try_from(serde_json::from_value::<WireEvidence>(wire).unwrap());
        let Some(expected) = expected.into_iter().collect::<Option<Vec<_>>>() else {
            assert!(decoded.is_err(), "a contradiction was accepted");
            return;
        };

        let evidence = serde_json::to_value(decoded.unwrap()).unwrap();
        let states: Vec<_> = [
            "config",
            "session",
            "native_session_id",
            "routing",
            "source_revision",
            "artifacts",
        ]
        .iter()
        .map(|field| evidence[field]["state"].as_str().unwrap())
        .collect();
        assert_eq!(states, expected);

        let prompt = match (prompt_field, expected[0]) {
            (None, _) => json!({ "state": "not_applicable" }),
            (Some(_), "recorded") if has_prompt => json!({ "state": "recorded", "value": text }),
            (Some(_), "recorded") => json!({ "state": "not_recorded" }),
            (Some(_), state) => json!({ "state": state }),
        };
        assert_eq!(evidence["prompt"], prompt);
    }

    #[test]
    fn a_step_type_this_client_does_not_know_has_no_recorded_prompt() {
        let config = Evidence::Recorded {
            value: json!({ "prompt": "text" }),
        };
        let unknown = StepType::Unsupported("dance".into());

        assert_eq!(
            Evidence::prompt_of(&unknown, &config),
            Evidence::NotRecorded
        );
    }
}
