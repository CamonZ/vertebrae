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
    let expected_workflows: BTreeSet<&str> = bundle
        .workflows
        .iter()
        .map(|workflow| workflow.workflow_ref.as_str())
        .collect();

    let mut seen_ids = HashSet::new();
    let workflow_mappings = validate_workflow_mappings(
        &expected_workflows,
        response.workflow_mappings,
        &mut seen_ids,
    )?;
    let step_mappings = validate_step_mappings(bundle, response.step_mappings, &mut seen_ids)?;

    validate_count(
        "workflow",
        response.workflow_count,
        expected_workflows.len(),
    )?;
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
    expected_workflows: &BTreeSet<&str>,
    raw_mappings: BTreeMap<WorkflowRef, String>,
    seen_ids: &mut HashSet<String>,
) -> ServiceResult<BTreeMap<WorkflowRef, vertebrae_core::WorkflowId>> {
    if raw_mappings.len() != expected_workflows.len() {
        return Err(protocol_error(format!(
            "expected {} workflow mappings, received {}",
            expected_workflows.len(),
            raw_mappings.len()
        )));
    }

    let mut workflow_mappings = BTreeMap::new();

    for (workflow_ref, id) in raw_mappings {
        if !expected_workflows.contains(workflow_ref.as_str()) {
            return Err(protocol_error(format!(
                "unexpected workflow mapping for ref {workflow_ref:?}"
            )));
        }

        let id = parse_generated_id("workflow", workflow_ref.as_str(), &id, seen_ids)?;
        workflow_mappings.insert(workflow_ref, id);
    }

    for workflow_ref in expected_workflows {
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
    raw_mappings: BTreeMap<WorkflowRef, BTreeMap<String, String>>,
    seen_ids: &mut HashSet<String>,
) -> ServiceResult<BTreeMap<StepAddress, vertebrae_core::StepId>> {
    let expected_steps: BTreeMap<WorkflowRef, BTreeSet<&str>> = bundle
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

    if raw_mappings.len() != expected_steps.len() {
        return Err(protocol_error(format!(
            "expected step mappings for {} workflows, received {}",
            expected_steps.len(),
            raw_mappings.len()
        )));
    }

    let mut step_mappings = BTreeMap::new();

    for (workflow_ref, mappings) in raw_mappings {
        let Some(expected_refs) = expected_steps.get(&workflow_ref) else {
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
    use crate::test_harness::MockGql;
    use serde_json::{Value, json};
    use vertebrae_core::{StepHarness, StepManifest, StepType, WorkflowManifest};

    const WF_A: &str = "11111111-1111-1111-1111-111111111111";
    const WF_B: &str = "22222222-2222-2222-2222-222222222222";
    const STEP_A: &str = "33333333-3333-3333-3333-333333333333";
    const STEP_B: &str = "44444444-4444-4444-4444-444444444444";

    fn two_workflow_bundle() -> WorkflowBundleManifest {
        let mut bundle = WorkflowBundleManifest::empty();
        let mut first = WorkflowManifest::new("first", "First");
        first.steps.push(StepManifest::new("review", "Review"));
        let mut second = WorkflowManifest::new("second", "Second");
        let mut exec = StepManifest::new("review", "Review");
        exec.step_type = StepType::Execute;
        exec.config =
            Some(json!({ "version": 1, "script": "1", "output_schema": { "type": "object" } }));
        second.steps.push(exec);
        bundle.workflows = vec![first, second];
        bundle
    }

    fn valid_response() -> Value {
        json!({
            "workflowMappings": { "first": WF_A, "second": WF_B },
            "stepMappings": {
                "first": { "review": STEP_A },
                "second": { "review": STEP_B }
            },
            "workflowCount": 2,
            "stepCount": 2,
            "stepEdgeCount": 0,
            "workflowEdgeCount": 0
        })
    }

    #[tokio::test]
    async fn import_sends_json_scalar_qualifies_refs_and_handles_execute_null_harness() {
        let gql = MockGql::start().await;
        gql.mock_ok(
            "ImportWorkflowBundle",
            "importWorkflowBundle",
            valid_response(),
        )
        .await;

        let bundle = two_workflow_bundle();
        let result = gql.client().import_workflow_bundle(bundle).await.unwrap();

        assert_eq!(result.workflow_mappings["first"].to_string(), WF_A);
        assert_eq!(
            result.step_mappings[&StepAddress::new("first", "review")].to_string(),
            STEP_A
        );
        assert_eq!(
            result.step_mappings[&StepAddress::new("second", "review")].to_string(),
            STEP_B
        );

        let reqs = gql.requests().await;
        assert_eq!(reqs.len(), 1);
        let sent: Value =
            serde_json::from_str(reqs[0]["variables"]["bundle"].as_str().unwrap()).unwrap();
        assert_eq!(
            sent["workflows"][0]["steps"][0]["harness"],
            json!(StepHarness::Claude)
        );
        assert_eq!(sent["workflows"][1]["steps"][0]["harness"], Value::Null);
    }

    #[tokio::test]
    async fn import_rejects_local_invalid_bundle_graphql_errors_and_bad_mappings() {
        let gql = MockGql::start().await;
        let mut bad = WorkflowBundleManifest::empty();
        bad.workflows.push(WorkflowManifest::new("dup", "A"));
        bad.workflows.push(WorkflowManifest::new("dup", "B"));
        assert!(gql.client().import_workflow_bundle(bad).await.is_err());
        assert!(gql.requests().await.is_empty());

        let bundle = two_workflow_bundle();
        let mut dup_id = valid_response();
        dup_id["stepMappings"]["second"]["review"] = json!(STEP_A);
        let parsed: WorkflowBundleImportResponse = serde_json::from_value(dup_id).unwrap();
        assert!(validate_import_response(&bundle, parsed).is_err());

        let mut wrong_count = valid_response();
        wrong_count["stepCount"] = json!(99);
        let parsed: WorkflowBundleImportResponse = serde_json::from_value(wrong_count).unwrap();
        assert!(validate_import_response(&bundle, parsed).is_err());

        gql.mock_raw(
            "ImportWorkflowBundle",
            json!({ "data": { "importWorkflowBundle": valid_response() }, "errors": [{ "message": "boom" }] }),
        )
        .await;
        assert!(gql.client().import_workflow_bundle(bundle).await.is_err());
    }
}
