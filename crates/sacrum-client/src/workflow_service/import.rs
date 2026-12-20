use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::json;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::StepType;
use vertebrae_core::{
    StepAddress, StepHarness, WorkflowBundleImportResult, WorkflowBundleManifest, WorkflowRef,
};

use crate::error::SacrumClientError;
use crate::queries::workflows::IMPORT_WORKFLOW_BUNDLE;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::GraphqlClient;

/// Sacrum's reply to a workflow bundle import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowBundleImportResponse {
    #[serde(default, rename = "workflowMappings", alias = "workflow_mappings")]
    pub workflow_mappings: std::collections::BTreeMap<String, String>,
    #[serde(default, rename = "stepMappings", alias = "step_mappings")]
    pub step_mappings:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    #[serde(default, rename = "idMappings", alias = "id_mappings")]
    pub id_mappings: Option<Value>,
    #[serde(default, rename = "workflowCount", alias = "workflow_count")]
    pub workflow_count: Option<usize>,
    #[serde(default, rename = "stepCount", alias = "step_count")]
    pub step_count: Option<usize>,
    #[serde(default, rename = "stepEdgeCount", alias = "step_edge_count")]
    pub step_edge_count: Option<usize>,
    #[serde(default, rename = "workflowEdgeCount", alias = "workflow_edge_count")]
    pub workflow_edge_count: Option<usize>,
}

impl GraphqlClient {
    pub async fn import_workflow_bundle(
        &self,
        bundle: WorkflowBundleManifest,
    ) -> ServiceResult<WorkflowBundleImportResult> {
        in_memory!(self, import_workflow_bundle(bundle));
        bundle.validate().map_err(|error| {
            ServiceError::invalid_input(format!("workflow bundle validation failed: {error}"))
        })?;

        // Execute steps require an explicit null harness. Other step types
        // retain the legacy default when older manifests omit their harness.
        let mut bundle_for_import = serde_json::to_value(&bundle).map_err(|error| {
            ServiceError::invalid_input(format!("could not encode workflow bundle: {error}"))
        })?;
        for (workflow_index, workflow) in bundle.workflows.iter().enumerate() {
            for (step_index, step) in workflow.steps.iter().enumerate() {
                let harness = if step.step_type == StepType::Execute {
                    serde_json::Value::Null
                } else {
                    json!(step.harness.unwrap_or_else(|| {
                        default_import_harness(&step.step_type, step.config.as_ref())
                    }))
                };
                bundle_for_import["workflows"][workflow_index]["steps"][step_index]["harness"] =
                    harness;
            }
        }

        // Sacrum's Json scalar expects one JSON-encoded string, preserving the
        // manifest's nested metadata and step configuration as JSON objects.
        let encoded_bundle = serde_json::to_string(&bundle_for_import).map_err(|error| {
            ServiceError::invalid_input(format!("could not encode workflow bundle: {error}"))
        })?;

        let response: WorkflowBundleImportResponse = self
            .execute(
                IMPORT_WORKFLOW_BUNDLE,
                json!({
                    "project_id": self.project_id(),
                    "bundle": encoded_bundle,
                }),
                "importWorkflowBundle",
            )
            .await
            .map_err(map_import_client_error)?;

        validate_import_response(&bundle, response)
    }
}

fn default_import_harness(step_type: &StepType, config: Option<&serde_json::Value>) -> StepHarness {
    if *step_type == StepType::StructuredInference {
        return StepHarness::Typesafe;
    }

    match config
        .and_then(|config| config.get("agent_config"))
        .and_then(|agent_config| agent_config.get("provider"))
        .and_then(serde_json::Value::as_str)
    {
        Some("openai" | "codex") => StepHarness::Codex,
        Some("acp") => StepHarness::Acp,
        _ => StepHarness::Claude,
    }
}

fn map_import_client_error(error: SacrumClientError) -> ServiceError {
    match error {
        SacrumClientError::HttpError(error) => ServiceError::network_error(format!(
            "workflow bundle import transport failed; outcome is uncertain: {error}"
        )),
        SacrumClientError::ApiError { status, message } => ServiceError::api_error(
            status,
            format!("workflow bundle import rejected by Sacrum: {message}"),
        ),
        SacrumClientError::GraphqlError { messages, .. } => ServiceError::invalid_input(format!(
            "workflow bundle import rejected by Sacrum: {}",
            messages.join("; ")
        )),
        SacrumClientError::ConfigError(message) => ServiceError::config_error(message),
        SacrumClientError::SerializationError(error) => ServiceError::invalid_input(format!(
            "workflow bundle import response could not be decoded: {error}"
        )),
    }
}

fn validate_import_response(
    bundle: &WorkflowBundleManifest,
    response: WorkflowBundleImportResponse,
) -> ServiceResult<WorkflowBundleImportResult> {
    let mut seen_ids = HashSet::new();
    let workflow_mappings =
        validate_workflow_mappings(bundle, response.workflow_mappings, &mut seen_ids)?;
    let step_mappings = validate_step_mappings(bundle, response.step_mappings, &mut seen_ids)?;

    validate_count("workflow", response.workflow_count, workflow_mappings.len())?;
    validate_count("step", response.step_count, step_mappings.len())?;
    validate_count(
        "step edge",
        response.step_edge_count,
        bundle.step_edges.len(),
    )?;
    validate_count(
        "workflow edge",
        response.workflow_edge_count,
        bundle.workflow_edges.len(),
    )?;

    Ok(WorkflowBundleImportResult {
        workflow_mappings,
        step_mappings,
        warnings: Vec::new(),
    })
}

fn validate_workflow_mappings(
    bundle: &WorkflowBundleManifest,
    received: BTreeMap<String, String>,
    seen_ids: &mut HashSet<String>,
) -> ServiceResult<BTreeMap<WorkflowRef, vertebrae_core::WorkflowId>> {
    let expected: BTreeSet<&str> = bundle
        .workflows
        .iter()
        .map(|workflow| workflow.workflow_ref.as_str())
        .collect();

    if received.len() != expected.len() {
        return Err(protocol_error(format!(
            "expected {} workflow mappings, received {}",
            expected.len(),
            received.len()
        )));
    }

    let mut workflow_mappings = BTreeMap::new();
    for (workflow_ref, id) in received {
        if !expected.contains(workflow_ref.as_str()) {
            return Err(protocol_error(format!(
                "unexpected workflow mapping for ref {workflow_ref:?}"
            )));
        }
        let id = parse_generated_id("workflow", workflow_ref.as_str(), &id, seen_ids)?;
        workflow_mappings.insert(workflow_ref, id);
    }

    for workflow_ref in &expected {
        if !workflow_mappings.contains_key(*workflow_ref) {
            return Err(protocol_error(format!(
                "missing workflow mapping for ref {workflow_ref:?}"
            )));
        }
    }

    Ok(workflow_mappings)
}

fn validate_step_mappings(
    bundle: &WorkflowBundleManifest,
    received: BTreeMap<String, BTreeMap<String, String>>,
    seen_ids: &mut HashSet<String>,
) -> ServiceResult<BTreeMap<StepAddress, vertebrae_core::StepId>> {
    let expected: BTreeMap<WorkflowRef, BTreeSet<&str>> = bundle
        .workflows
        .iter()
        .map(|workflow| {
            (
                workflow.workflow_ref.clone(),
                workflow
                    .steps
                    .iter()
                    .map(|step| step.step_ref.as_str())
                    .collect(),
            )
        })
        .collect();

    if received.len() != expected.len() {
        return Err(protocol_error(format!(
            "expected step mappings for {} workflows, received {}",
            expected.len(),
            received.len()
        )));
    }

    let mut step_mappings = BTreeMap::new();
    for (workflow_ref, mappings) in received {
        let Some(expected_refs) = expected.get(&workflow_ref) else {
            return Err(protocol_error(format!(
                "unexpected step mappings for workflow ref {workflow_ref:?}"
            )));
        };

        if mappings.len() != expected_refs.len() {
            return Err(protocol_error(format!(
                "expected {} step mappings for workflow {workflow_ref:?}, received {}",
                expected_refs.len(),
                mappings.len()
            )));
        }

        for (step_ref, id) in mappings {
            if !expected_refs.contains(step_ref.as_str()) {
                return Err(protocol_error(format!(
                    "unexpected step mapping for ref {workflow_ref:?}/{step_ref:?}"
                )));
            }
            let id =
                parse_generated_id("step", &format!("{workflow_ref}/{step_ref}"), &id, seen_ids)?;
            step_mappings.insert(StepAddress::new(workflow_ref.clone(), step_ref), id);
        }

        for step_ref in expected_refs {
            let address = StepAddress::new(workflow_ref.clone(), (*step_ref).to_string());
            if !step_mappings.contains_key(&address) {
                return Err(protocol_error(format!(
                    "missing step mapping for ref {workflow_ref:?}/{step_ref:?}"
                )));
            }
        }
    }

    Ok(step_mappings)
}

fn parse_generated_id<K>(
    kind: &str,
    reference: &str,
    id: &str,
    seen_ids: &mut HashSet<String>,
) -> ServiceResult<vertebrae_core::Id<K>> {
    if id.trim().is_empty() {
        return Err(protocol_error(format!(
            "{kind} mapping for {reference:?} has an empty generated ID"
        )));
    }

    let parsed = id.parse().map_err(|error| {
        protocol_error(format!(
            "{kind} mapping for {reference:?} has invalid generated UUID {id:?}: {error}"
        ))
    })?;

    if !seen_ids.insert(id.to_string()) {
        return Err(protocol_error(format!(
            "duplicate generated UUID {id:?} in {kind} mappings"
        )));
    }

    Ok(parsed)
}

fn validate_count(kind: &str, actual: Option<usize>, expected: usize) -> ServiceResult<()> {
    if let Some(actual) = actual
        && actual != expected
    {
        return Err(protocol_error(format!(
            "expected {expected} {kind}s, Sacrum reported {actual}"
        )));
    }
    Ok(())
}

fn protocol_error(message: String) -> ServiceError {
    ServiceError::invalid_input(format!(
        "invalid workflow bundle import response: {message}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GraphqlClient;
    use crate::config::SacrumConfig;
    use serde_json::Value;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const WORKFLOW_A_ID: &str = "11111111-1111-1111-1111-111111111111";
    const WORKFLOW_B_ID: &str = "22222222-2222-2222-2222-222222222222";
    const STEP_A_ID: &str = "33333333-3333-3333-3333-333333333333";
    const STEP_B_ID: &str = "44444444-4444-4444-4444-444444444444";

    fn service(server_url: &str) -> GraphqlClient {
        GraphqlClient::new(SacrumConfig::new(
            server_url.to_string(),
            "test-token".to_string(),
            vertebrae_core::fixture_id("test-project"),
        ))
    }

    fn bundle_with_repeated_step_refs() -> WorkflowBundleManifest {
        let mut bundle = WorkflowBundleManifest::empty();
        let mut first = vertebrae_core::WorkflowManifest::new("first", "First");
        first
            .steps
            .push(vertebrae_core::StepManifest::new("review", "Review"));
        let mut second = vertebrae_core::WorkflowManifest::new("second", "Second");
        second
            .steps
            .push(vertebrae_core::StepManifest::new("review", "Review"));
        bundle.workflows = vec![first, second];
        bundle
    }

    fn import_data() -> Value {
        json!({
            "workflowMappings": {
                "first": WORKFLOW_A_ID,
                "second": WORKFLOW_B_ID
            },
            "stepMappings": {
                "first": {"review": STEP_A_ID},
                "second": {"review": STEP_B_ID}
            },
            "workflowCount": 2,
            "stepCount": 2,
            "stepEdgeCount": 0,
            "workflowEdgeCount": 0
        })
    }

    fn fixture_import_data() -> Value {
        json!({
            "workflowMappings": {
                "build": WORKFLOW_A_ID,
                "review": WORKFLOW_B_ID
            },
            "stepMappings": {
                "build": {
                    "finish": STEP_A_ID,
                    "route": "55555555-5555-5555-5555-555555555555",
                    "start": "66666666-6666-6666-6666-666666666666",
                    "wait": "99999999-9999-9999-9999-999999999999",
                    "input": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                    "pause": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
                },
                "review": {
                    "done": "77777777-7777-7777-7777-777777777777",
                    "review": "88888888-8888-8888-8888-888888888888",
                    "classify": "cccccccc-cccc-cccc-cccc-cccccccccccc"
                }
            },
            "workflowCount": 2,
            "stepCount": 9,
            "stepEdgeCount": 9,
            "workflowEdgeCount": 2
        })
    }

    #[tokio::test]
    async fn sends_one_json_scalar_mutation_and_preserves_bundle_fields() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"importWorkflowBundle": fixture_import_data()}
            })))
            .mount(&server)
            .await;

        let mut bundle: WorkflowBundleManifest = serde_json::from_str(include_str!(
            "../../../core/tests/fixtures/workflow_bundle.json"
        ))
        .unwrap();
        for (step, harness) in bundle.workflows[0].steps.iter_mut().zip([
            vertebrae_core::StepHarness::Acp,
            vertebrae_core::StepHarness::Codex,
            vertebrae_core::StepHarness::Typesafe,
        ]) {
            step.harness = Some(harness);
        }
        bundle.validate().unwrap();

        let service = service(&server.uri());
        let result = service
            .import_workflow_bundle(bundle.clone())
            .await
            .unwrap();
        assert_eq!(result.workflow_mappings["build"].to_string(), WORKFLOW_A_ID);

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let request: Value = serde_json::from_slice(&requests[0].body).unwrap();
        let query = request["query"].as_str().unwrap();
        assert!(query.contains("mutation ImportWorkflowBundle"));
        assert!(query.contains("$bundle: Json!"));
        assert!(query.contains("importWorkflowBundle"));
        assert!(query.contains("projectId: $project_id"));
        assert!(query.contains("workflowMappings"));
        assert!(!query.contains("createWorkflow"));
        assert!(!query.contains("createWorkflowStep"));
        assert_eq!(
            request["variables"]["project_id"],
            vertebrae_core::fixture_id("test-project")
        );

        let encoded = request["variables"]["bundle"].as_str().unwrap();
        let sent_bundle: Value = serde_json::from_str(encoded).unwrap();
        let mut expected_bundle = bundle;
        for workflow in &mut expected_bundle.workflows {
            for step in &mut workflow.steps {
                if step.harness.is_none() {
                    step.harness = Some(default_import_harness(
                        &step.step_type,
                        step.config.as_ref(),
                    ));
                }
            }
        }
        let original_bundle = serde_json::to_value(expected_bundle).unwrap();
        assert_eq!(sent_bundle, original_bundle);
        for workflow in sent_bundle["workflows"].as_array().unwrap() {
            for step in workflow["steps"].as_array().unwrap() {
                assert!(step["harness"].is_string());
            }
        }
        assert_eq!(
            sent_bundle["workflows"][1]["steps"][2]["harness"],
            "typesafe"
        );
        assert_eq!(
            sent_bundle["workflows"][0]["steps"][2]["config"]["prompt"],
            ""
        );
        assert_eq!(
            sent_bundle["workflows"][0]["steps"][0]["config"],
            Value::Null
        );
        assert!(sent_bundle["workflows"][0]["metadata"].is_object());
        assert!(sent_bundle["workflows"][0]["steps"][1]["config"]["route_config"].is_object());
        for (index, harness) in ["acp", "codex", "typesafe"].into_iter().enumerate() {
            assert_eq!(
                sent_bundle["workflows"][0]["steps"][index]["harness"],
                harness
            );
        }
    }

    #[tokio::test]
    async fn imports_execute_steps_with_explicit_null_harness() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"importWorkflowBundle": import_data()}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let mut bundle = bundle_with_repeated_step_refs();
        let config = json!({
            "version": 1, "script": "#{ ok: true }",
            "output_schema": {"type": "object"}
        });
        let step = &mut bundle.workflows[0].steps[0];
        step.step_type = StepType::Execute;
        step.harness = None;
        step.config = Some(config.clone());
        service(&server.uri())
            .import_workflow_bundle(bundle)
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let request: Value = serde_json::from_slice(&requests[0].body).unwrap();
        let sent: Value =
            serde_json::from_str(request["variables"]["bundle"].as_str().unwrap()).unwrap();
        let step = &sent["workflows"][0]["steps"][0];
        assert_eq!(step.get("harness"), Some(&Value::Null));
        assert_eq!(step["config"], config);
        assert_eq!(sent["workflows"][1]["steps"][0]["harness"], "claude");
    }

    #[tokio::test]
    async fn qualifies_repeated_local_step_refs_by_workflow() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"importWorkflowBundle": import_data()}
            })))
            .mount(&server)
            .await;

        let result = service(&server.uri())
            .import_workflow_bundle(bundle_with_repeated_step_refs())
            .await
            .unwrap();

        assert_eq!(
            result.step_mappings[&StepAddress::new("first", "review")].to_string(),
            STEP_A_ID
        );
        assert_eq!(
            result.step_mappings[&StepAddress::new("second", "review")].to_string(),
            STEP_B_ID
        );
    }

    #[test]
    fn rejects_missing_duplicate_and_unexpected_mappings() {
        let bundle = bundle_with_repeated_step_refs();
        let missing = WorkflowBundleImportResponse {
            workflow_mappings: BTreeMap::from([(String::from("first"), WORKFLOW_A_ID.into())]),
            step_mappings: BTreeMap::from([(
                String::from("first"),
                BTreeMap::from([(String::from("review"), STEP_A_ID.into())]),
            )]),
            id_mappings: None,
            workflow_count: None,
            step_count: None,
            step_edge_count: None,
            workflow_edge_count: None,
        };
        assert!(validate_import_response(&bundle, missing).is_err());

        let duplicate = WorkflowBundleImportResponse {
            workflow_mappings: BTreeMap::from([
                (String::from("first"), WORKFLOW_A_ID.into()),
                (String::from("second"), WORKFLOW_A_ID.into()),
            ]),
            step_mappings: BTreeMap::from([
                (
                    String::from("first"),
                    BTreeMap::from([(String::from("review"), STEP_A_ID.into())]),
                ),
                (
                    String::from("second"),
                    BTreeMap::from([(String::from("review"), STEP_B_ID.into())]),
                ),
            ]),
            id_mappings: None,
            workflow_count: None,
            step_count: None,
            step_edge_count: None,
            workflow_edge_count: None,
        };
        assert!(validate_import_response(&bundle, duplicate).is_err());

        let unexpected = WorkflowBundleImportResponse {
            workflow_mappings: BTreeMap::from([
                (String::from("first"), WORKFLOW_A_ID.into()),
                (String::from("second"), WORKFLOW_B_ID.into()),
            ]),
            step_mappings: BTreeMap::from([
                (
                    String::from("first"),
                    BTreeMap::from([(String::from("unexpected"), STEP_A_ID.into())]),
                ),
                (
                    String::from("second"),
                    BTreeMap::from([(String::from("review"), STEP_B_ID.into())]),
                ),
            ]),
            id_mappings: None,
            workflow_count: None,
            step_count: None,
            step_edge_count: None,
            workflow_edge_count: None,
        };
        assert!(validate_import_response(&bundle, unexpected).is_err());
    }

    #[tokio::test]
    async fn rejects_graphql_errors_without_treating_partial_data_as_success() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"importWorkflowBundle": import_data()},
                "errors": [{"message": "validation failed", "path": ["importWorkflowBundle"]}]
            })))
            .mount(&server)
            .await;

        let error = service(&server.uri())
            .import_workflow_bundle(bundle_with_repeated_step_refs())
            .await
            .expect_err("GraphQL errors must not be accepted with partial data");
        assert!(error.to_string().contains("validation failed"));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn rejects_invalid_bundle_locally_without_sending_a_request() {
        let server = MockServer::start().await;
        let mut bundle = WorkflowBundleManifest::empty();
        let mut workflow = vertebrae_core::WorkflowManifest::new("workflow", "Workflow");
        let mut step = vertebrae_core::StepManifest::new("finish", "Finish");
        step.step_type = vertebrae_core::StepType::Finish;
        step.config = Some(json!({"version": 1}));
        workflow.steps.push(step);
        bundle.workflows.push(workflow);

        let error = service(&server.uri())
            .import_workflow_bundle(bundle)
            .await
            .expect_err("unsupported schema versions must fail before transport");
        assert!(error.to_string().contains("config"));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn returns_transport_failures_without_retrying() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(503).set_body_string("temporarily unavailable"))
            .mount(&server)
            .await;

        let error = service(&server.uri())
            .import_workflow_bundle(bundle_with_repeated_step_refs())
            .await
            .expect_err("transport failures must be returned");
        assert!(error.to_string().contains("503"));
        assert!(matches!(error, ServiceError::ApiError { status: 503, .. }));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[test]
    fn classifies_transport_errors_as_uncertain_network_failures() {
        let request_error = reqwest::Client::new()
            .get("not a URL")
            .build()
            .expect_err("invalid URL should fail before any request");
        let error = map_import_client_error(SacrumClientError::HttpError(request_error));

        assert!(
            matches!(error, ServiceError::NetworkError(message) if message.contains("uncertain"))
        );
    }
}
