//! WorkflowService implementation for Sacrum GraphQL API
//!
//! Implements the WorkflowService trait by making GraphQL calls to the Sacrum API.
//! Uses the GraphqlClient with query strings from crate::queries::workflows.

use async_trait::async_trait;
use serde_json::json;
use std::collections::HashMap;
use vertebrae_core::StepHarness;
use vertebrae_core::WorkflowSummary;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{StepType, Workflow, WorkflowTransition};
use vertebrae_core::service::TaskService;
use vertebrae_core::workflow_service::{
    AssignResult, CreateWorkflowOptions, UpdateWorkflowOptions, WorkflowBundleImportInput,
    WorkflowBundleImportResult, WorkflowInfo, WorkflowService, WorkflowTasksBundle,
};

use serde::Deserialize;
use vertebrae_core::models::Task;

use crate::client::{GraphqlClient, IdOnly, with_fragments};
use crate::queries::pipeline::PIPELINE_SUMMARY;
use crate::queries::steps::{CREATE_STEP, STEP_FIELDS, SYNC_STEP_TRANSITIONS};
use crate::queries::tasks::{self, ASSIGN_WORKFLOW, UNASSIGN_WORKFLOW};
use crate::queries::workflows::{
    CREATE_WORKFLOW, CREATE_WORKFLOW_TRANSITION, DELETE_WORKFLOW, DELETE_WORKFLOW_TRANSITION,
    GET_WORKFLOW, GET_WORKFLOW_WITH_TASKS, LIST_WORKFLOWS, RESOLVE_WORKFLOW_SHORT_ID,
    UPDATE_WORKFLOW, WORKFLOW_FIELDS,
};
use crate::task_service::SacrumTaskService;
use vertebrae_core::{StepId, TaskId, WorkflowId};

mod export;
mod export_types;
mod import;
mod pipeline;

pub use export_types::{
    WorkflowExport, WorkflowExportSnapshot, WorkflowExportStep, WorkflowExportStepTransition,
    WorkflowExportTransition,
};
pub use import::WorkflowBundleImportResponse;
pub use pipeline::{
    PipelineStepCountsResponse, PipelineStepResponse, PipelineStepTransitionResponse,
    PipelineTaskCountsResponse, PipelineWorkflowResponse, PipelineWorkflowTransitionResponse,
};

/// The step selection of `WorkflowFields`: enough to name and order steps
/// without decoding their configs.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct StepSummary {
    pub(crate) id: StepId,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) step_type: Option<String>,
    #[serde(default)]
    pub(crate) step_order: i32,
}

/// A `WorkflowFields` payload: the core workflow plus its step summaries.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct WorkflowWithStepSummaries {
    #[serde(flatten)]
    pub(crate) workflow: Workflow,
    #[serde(default)]
    pub(crate) workflow_steps: Vec<StepSummary>,
}

impl WorkflowWithStepSummaries {
    pub(crate) fn id(&self) -> ServiceResult<WorkflowId> {
        self.workflow.id.ok_or_else(|| {
            ServiceError::validation_failed(format!(
                "Workflow payload {:?} has no id",
                self.workflow.name
            ))
        })
    }

    fn summary(&self) -> ServiceResult<WorkflowSummary> {
        Ok(WorkflowSummary {
            id: self.id()?,
            name: self.workflow.name.clone(),
            description: self.workflow.description.clone(),
            step_count: self.workflow_steps.len(),
            is_default: self.workflow.is_default,
        })
    }
}

/// The roots of `GET_WORKFLOW_WITH_TASKS`.
#[derive(Debug, Deserialize)]
struct WorkflowTasksCompound {
    workflow: Workflow,
    #[serde(default)]
    tasks: Vec<Task>,
    #[serde(default)]
    workflows: Vec<WorkflowWithStepSummaries>,
}

/// Intermediate type for deserializing ASSIGN_WORKFLOW responses.
#[derive(Debug, Clone, serde::Deserialize)]
struct AssignWorkflowResponse {
    id: TaskId,
    workflow_id: Option<WorkflowId>,
    #[allow(dead_code)]
    current_step_id: Option<StepId>,
}

/// WorkflowService implementation for Sacrum GraphQL client
pub struct SacrumWorkflowService {
    client: GraphqlClient,
}

impl SacrumWorkflowService {
    /// Create a new SacrumWorkflowService
    pub fn new(client: GraphqlClient) -> Self {
        Self { client }
    }

    /// Fetch the entire pipeline summary in a single GraphQL round-trip.
    ///
    /// The resolver runs at most 4 SQL queries regardless of workflow / step /
    /// task count. Returns workflows with preloaded `workflow_steps` (each
    /// carrying `pipeline_counts`/`active_count` aggregates plus their outgoing
    /// intra-workflow transitions) and the inter-workflow
    /// `transitions` list.
    ///
    /// This is the data backing the All Workflows pipeline view; the GUI is
    /// expected to refresh from authoritative WebSocket events unless Sacrum
    /// adds a dedicated aggregate-change payload.
    pub async fn get_pipeline_summary(&self) -> ServiceResult<Vec<PipelineWorkflowResponse>> {
        let variables = json!({ "project_id": self.client.project_id() });
        let workflows: Vec<PipelineWorkflowResponse> = self
            .client
            .execute(PIPELINE_SUMMARY, variables, "pipeline_summary")
            .await?;
        Ok(workflows)
    }

    fn extract_transitions(
        workflows: &[WorkflowWithStepSummaries],
        from_workflow_id: Option<WorkflowId>,
    ) -> Vec<WorkflowTransition> {
        workflows
            .iter()
            .map(|w| &w.workflow)
            .filter(|w| from_workflow_id.is_none_or(|from| w.id == Some(from)))
            .flat_map(|w| w.transitions.iter().cloned())
            .collect()
    }

    async fn fetch_workflows(&self) -> ServiceResult<Vec<WorkflowWithStepSummaries>> {
        let query = with_fragments(LIST_WORKFLOWS, &[WORKFLOW_FIELDS]);
        let variables = json!({ "project_id": self.client.project_id() });
        Ok(self.client.execute(&query, variables, "workflows").await?)
    }

    async fn fetch_workflow(&self, id: WorkflowId) -> ServiceResult<WorkflowWithStepSummaries> {
        let query = with_fragments(GET_WORKFLOW, &[WORKFLOW_FIELDS]);
        let variables = json!({ "id": id });
        Ok(self.client.execute(&query, variables, "workflow").await?)
    }
}

#[async_trait]
impl WorkflowService for SacrumWorkflowService {
    async fn export_workflow_bundle(
        &self,
        workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<vertebrae_core::WorkflowBundleManifest> {
        SacrumWorkflowService::export_workflow_bundle(self, workflow_id).await
    }

    async fn export_workflow_bundle_for(
        &self,
        workflow_ids: &[WorkflowId],
    ) -> ServiceResult<vertebrae_core::WorkflowBundleManifest> {
        SacrumWorkflowService::export_workflow_bundle_for(self, workflow_ids).await
    }

    async fn import_workflow_bundle(
        &self,
        bundle: WorkflowBundleImportInput,
    ) -> ServiceResult<WorkflowBundleImportResult> {
        SacrumWorkflowService::import_workflow_bundle(self, bundle).await
    }

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn create_workflow(&self, options: CreateWorkflowOptions) -> ServiceResult<WorkflowId> {
        if options.name.trim().is_empty() {
            return Err(ServiceError::validation_failed("Name cannot be empty"));
        }

        let query = CREATE_WORKFLOW;
        let mut variables = json!({
            "project_id": self.client.project_id(),
            "name": options.name,
            "description": options.description,
            "display_order": options.order,
            "is_default": options.is_default,
        });

        if let Some(ref kanban_column) = options.kanban_column {
            variables["kanban_column"] = json!(kanban_column);
        }
        if let Some(ref factory_name) = options.factory_name {
            variables["factory_name"] = json!(factory_name);
        }

        let response: IdOnly<WorkflowId> = self
            .client
            .execute(query, variables, "create_workflow")
            .await?;

        let workflow_id = response.id;

        // Create steps if any were provided
        if !options.steps.is_empty() {
            let step_query = with_fragments(CREATE_STEP, &[STEP_FIELDS]);
            let mut created_step_ids: Vec<StepId> = Vec::new();

            for (i, step) in options.steps.iter().enumerate() {
                let config =
                    serde_json::to_string(&json!({ "agent_config": { "model": step.model } }))
                        .unwrap_or_default();
                let step_variables = json!({
                    "workflow_id": workflow_id,
                    "name": step.name,
                    "step_type": StepType::LlmInference.as_str(),
                    "harness": StepHarness::Claude.as_str(),
                    "config": config,
                    "step_order": i as i32,
                });

                let resp: IdOnly<StepId> = self
                    .client
                    .execute(&step_query, step_variables, "create_workflow_step")
                    .await?;
                created_step_ids.push(resp.id);
            }

            // Set up linear transitions between consecutive steps
            if created_step_ids.len() > 1 {
                let sync_query = with_fragments(SYNC_STEP_TRANSITIONS, &[STEP_FIELDS]);
                for i in 0..created_step_ids.len() - 1 {
                    let from_id = &created_step_ids[i];
                    let to_id = &created_step_ids[i + 1];
                    let sync_vars = json!({
                        "id": from_id,
                        "transitions": [{"to_step_id": to_id}],
                    });
                    let _: serde_json::Value = self
                        .client
                        .execute(&sync_query, sync_vars.clone(), "sync_step_transitions")
                        .await?;
                }
            }

            let initial_step_variables = json!({
                "id": workflow_id,
                "initial_step_id": created_step_ids[0],
            });
            self.client
                .execute_void(UPDATE_WORKFLOW, initial_step_variables)
                .await?;
        }

        Ok(response.id)
    }

    async fn get_workflow(&self, id: WorkflowId) -> ServiceResult<Workflow> {
        Ok(self.fetch_workflow(id).await?.workflow)
    }

    async fn get_workflow_with_tasks(
        &self,
        _tasks: &dyn TaskService,
        id: WorkflowId,
    ) -> ServiceResult<WorkflowTasksBundle> {
        let query = with_fragments(
            GET_WORKFLOW_WITH_TASKS,
            &[WORKFLOW_FIELDS, tasks::TASK_FIELDS],
        );
        let variables = json!({
            "project_id": self.client.project_id(),
            "workflow_id": id,
        });

        let response: WorkflowTasksCompound =
            self.client.execute_compound(&query, variables).await?;
        let (workflow_names, step_names, step_types) =
            SacrumTaskService::lookups_from_workflows(&response.workflows);
        let mut tasks = response.tasks;
        for task in &mut tasks {
            SacrumTaskService::hydrate_task(
                task,
                Some(&workflow_names),
                Some(&step_names),
                Some(&step_types),
            );
        }

        Ok(WorkflowTasksBundle {
            workflow: response.workflow,
            tasks,
        })
    }

    async fn resolve_short_id(&self, prefix: &str) -> ServiceResult<WorkflowId> {
        let variables = json!({
            "project_id": self.client.project_id(),
            "prefix": prefix,
        });

        let response: IdOnly<WorkflowId> = self
            .client
            .execute(
                RESOLVE_WORKFLOW_SHORT_ID,
                variables,
                "resolve_workflow_short_id",
            )
            .await?;

        Ok(response.id)
    }

    async fn list_workflows(&self) -> ServiceResult<Vec<WorkflowSummary>> {
        let workflows = self.fetch_workflows().await?;
        workflows
            .iter()
            .map(WorkflowWithStepSummaries::summary)
            .collect()
    }

    async fn list_workflows_full(&self) -> ServiceResult<Vec<Workflow>> {
        let workflows = self.fetch_workflows().await?;
        Ok(workflows.into_iter().map(|w| w.workflow).collect())
    }

    async fn update_workflow(
        &self,
        id: WorkflowId,
        options: UpdateWorkflowOptions,
    ) -> ServiceResult<()> {
        let query = UPDATE_WORKFLOW;
        let mut variables = json!({ "id": id });

        if let Some(name) = &options.name {
            variables["name"] = json!(name);
        }
        if let Some(desc) = &options.description {
            variables["description"] = json!(desc);
        }
        if let Some(order) = options.order {
            variables["display_order"] = json!(order);
        }
        if let Some(is_default) = options.is_default {
            variables["is_default"] = json!(is_default);
        }
        if let Some(ref kanban_opt) = options.kanban_column {
            match kanban_opt {
                Some(col) => variables["kanban_column"] = json!(col),
                None => variables["kanban_column"] = serde_json::Value::Null,
            }
        }
        if let Some(ref factory_opt) = options.factory_name {
            match factory_opt {
                Some(factory_name) => variables["factory_name"] = json!(factory_name),
                None => variables["factory_name"] = serde_json::Value::Null,
            }
        }

        self.client.execute_void(query, variables).await?;
        Ok(())
    }

    async fn delete_workflow(&self, id: WorkflowId) -> ServiceResult<()> {
        let query = DELETE_WORKFLOW;
        let variables = json!({ "id": id });

        self.client.execute_void(query, variables).await?;
        Ok(())
    }

    async fn workflow_exists(&self, id: WorkflowId) -> ServiceResult<bool> {
        match self.get_workflow(id).await {
            Ok(_) => Ok(true),
            Err(ServiceError::WorkflowNotFound { workflow_id: _ }) => Ok(false),
            Err(ServiceError::TaskNotFound { task_id: _ }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    async fn assign_workflow(
        &self,
        task_id: TaskId,
        workflow_id: WorkflowId,
    ) -> ServiceResult<AssignResult> {
        let variables = json!({
            "task_id": task_id,
            "workflow_id": workflow_id,
        });

        let response: AssignWorkflowResponse = self
            .client
            .execute(ASSIGN_WORKFLOW, variables, "assign_workflow")
            .await?;

        Ok(AssignResult {
            task_id: response.id,
            workflow_id: response.workflow_id.unwrap_or(workflow_id),
            first_step_name: String::new(),
        })
    }

    async fn unassign_workflow(&self, task_id: TaskId) -> ServiceResult<()> {
        let variables = json!({ "task_id": task_id });

        self.client
            .execute_void(UNASSIGN_WORKFLOW, variables)
            .await?;
        Ok(())
    }

    async fn get_workflow_info(
        &self,
        workflow_id: WorkflowId,
        current_step_id: Option<StepId>,
    ) -> ServiceResult<WorkflowInfo> {
        let response = self.fetch_workflow(workflow_id).await?;

        let workflow = response.workflow;
        let steps = &response.workflow_steps;
        let total_steps = steps.len();

        // Find current step index and names
        let mut current_step_index = 0;
        let mut current_step_name = String::new();
        let mut current_step_id_resolved = None;
        let mut prev_step_name = None;
        let mut next_step_name = None;

        // Sort steps by step_order for proper navigation
        let mut sorted_steps: Vec<&StepSummary> = steps.iter().collect();
        sorted_steps.sort_by_key(|s| s.step_order);

        if let Some(step_id) = current_step_id {
            for (i, step) in sorted_steps.iter().enumerate() {
                if step.id == step_id {
                    current_step_index = i;
                    current_step_name = step.name.clone();
                    current_step_id_resolved = Some(step.id);
                    if i > 0 {
                        prev_step_name = Some(sorted_steps[i - 1].name.clone());
                    }
                    if i + 1 < sorted_steps.len() {
                        next_step_name = Some(sorted_steps[i + 1].name.clone());
                    }
                    break;
                }
            }
        } else if let Some(first_step) = sorted_steps.first() {
            current_step_name = first_step.name.clone();
            current_step_id_resolved = Some(first_step.id);
            if sorted_steps.len() > 1 {
                next_step_name = Some(sorted_steps[1].name.clone());
            }
        }

        Ok(WorkflowInfo {
            id: workflow.id.unwrap_or(workflow_id),
            name: workflow.name,
            current_step_id: current_step_id_resolved,
            current_step_name,
            current_step_index,
            total_steps,
            prev_step_name,
            next_step_name,
        })
    }

    async fn create_workflow_transition(
        &self,
        from_workflow_id: WorkflowId,
        to_workflow_id: WorkflowId,
        label: &str,
        target_step_id: Option<StepId>,
    ) -> ServiceResult<WorkflowTransition> {
        let mut variables = json!({
            "from_workflow_id": from_workflow_id,
            "to_workflow_id": to_workflow_id,
        });

        if !label.is_empty() {
            variables["label"] = json!(label);
        }

        if let Some(step_id) = target_step_id {
            variables["target_step_id"] = json!(step_id);
        }

        Ok(self
            .client
            .execute(
                CREATE_WORKFLOW_TRANSITION,
                variables,
                "create_workflow_transition",
            )
            .await?)
    }

    async fn list_workflow_transitions(
        &self,
        from_workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<Vec<WorkflowTransition>> {
        let (transitions, _) = self
            .list_workflow_transitions_with_names(from_workflow_id)
            .await?;
        Ok(transitions)
    }

    async fn list_workflow_transitions_with_names(
        &self,
        from_workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<(Vec<WorkflowTransition>, HashMap<WorkflowId, String>)> {
        let workflows = self.fetch_workflows().await?;

        let workflow_names = workflows
            .iter()
            .filter_map(|w| Some((w.workflow.id?, w.workflow.name.clone())))
            .collect();
        Ok((
            Self::extract_transitions(&workflows, from_workflow_id),
            workflow_names,
        ))
    }

    async fn get_transitions_from_workflow(
        &self,
        workflow_id: WorkflowId,
    ) -> ServiceResult<Vec<WorkflowTransition>> {
        self.list_workflow_transitions(Some(workflow_id)).await
    }

    async fn get_transitions_to_workflow(
        &self,
        workflow_id: WorkflowId,
    ) -> ServiceResult<Vec<WorkflowTransition>> {
        let all = self.list_workflow_transitions(None).await?;
        Ok(all
            .into_iter()
            .filter(|t| t.to_workflow == workflow_id)
            .collect())
    }

    async fn delete_workflow_transition(
        &self,
        from_workflow_id: WorkflowId,
        to_workflow_id: WorkflowId,
    ) -> ServiceResult<()> {
        // Find the transition ID by looking at transitions on the source workflow
        let workflow = self.get_workflow(from_workflow_id).await?;
        let transition = workflow
            .transitions
            .iter()
            .find(|t| t.to_workflow == to_workflow_id)
            .ok_or_else(|| {
                ServiceError::InvalidInput(format!(
                    "No transition found from workflow {} to {}",
                    from_workflow_id, to_workflow_id
                ))
            })?;

        let transition_id = transition
            .id
            .as_ref()
            .ok_or_else(|| ServiceError::InvalidInput("Transition has no ID".to_string()))?;

        let variables = json!({ "id": transition_id });
        self.client
            .execute_void(DELETE_WORKFLOW_TRANSITION, variables)
            .await?;
        Ok(())
    }

    async fn workflow_transition_exists(
        &self,
        from_workflow_id: WorkflowId,
        to_workflow_id: WorkflowId,
    ) -> ServiceResult<bool> {
        let workflow = self.get_workflow(from_workflow_id).await?;
        Ok(workflow
            .transitions
            .iter()
            .any(|t| t.to_workflow == to_workflow_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SacrumConfig;
    use vertebrae_core::WorkflowStepInput;
    use vertebrae_core::{Id, fixture_id as fid};

    fn create_test_client() -> GraphqlClient {
        GraphqlClient::new(SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "test-token".to_string(),
            fid("test-proj"),
        ))
    }

    /// A Sacrum `WorkflowFields` payload with every optional field null.
    fn make_workflow_response(id: &str, name: &str) -> serde_json::Value {
        let id = &fid(id);
        json!({
            "id": id,
            "name": name,
            "description": null,
            "is_default": null,
            "display_order": null,
            "metadata": null,
            "initial_step_id": null,
            "kanban_column": null,
            "factory_name": null,
            "project_id": fid("test-proj"),
            "workflow_steps": [],
            "transitions": null,
            "inserted_at": null,
            "updated_at": null,
        })
    }

    fn make_transition(id: &str, to_workflow_id: &str) -> serde_json::Value {
        let id = &fid(id);
        let to_workflow_id = &fid(to_workflow_id);
        json!({
            "id": id,
            "to_workflow_id": to_workflow_id,
            "target_step_id": null,
            "label": null,
        })
    }

    fn decode(value: serde_json::Value) -> WorkflowWithStepSummaries {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn test_new_creates_service() {
        let client = create_test_client();
        let service = SacrumWorkflowService::new(client);
        assert!(!service.client.project_id().is_empty());
    }

    #[test]
    fn test_workflow_summary_conversion() {
        let response = make_workflow_response("wf-1", "Test Workflow");

        let summary = decode(response).summary().unwrap();

        assert_eq!(summary.id, Id::fixture("wf-1"));
        assert_eq!(summary.name, "Test Workflow");
        assert_eq!(summary.description, None);
        assert_eq!(summary.step_count, 0);
    }

    #[test]
    fn test_workflow_summary_with_description() {
        let mut response = make_workflow_response("wf-2", "Complex Workflow");
        response["description"] = json!("A workflow with multiple steps");

        let summary = decode(response).summary().unwrap();

        assert_eq!(summary.id, Id::fixture("wf-2"));
        assert_eq!(summary.name, "Complex Workflow");
        assert_eq!(
            summary.description,
            Some("A workflow with multiple steps".to_string())
        );
    }

    #[test]
    fn test_decode_workflow_conversion() {
        let mut response = make_workflow_response("wf-4", "Domain Workflow");
        response["description"] = json!("For domain objects");
        response["display_order"] = json!(3);
        response["initial_step_id"] = json!(fid("step-1"));

        let workflow = decode(response).workflow;

        assert_eq!(workflow.id, Some(Id::fixture("wf-4")));
        assert_eq!(workflow.name, "Domain Workflow");
        assert_eq!(workflow.description, Some("For domain objects".to_string()));
        assert_eq!(workflow.order, 3);
        assert_eq!(workflow.initial_step, Some(Id::fixture("step-1")));
    }

    #[test]
    fn test_decode_workflow_minimal() {
        let response = make_workflow_response("wf-5", "Minimal");

        let workflow = decode(response).workflow;

        assert_eq!(workflow.id, Some(Id::fixture("wf-5")));
        assert_eq!(workflow.name, "Minimal");
        assert_eq!(workflow.description, None);
        assert_eq!(workflow.order, 0);
        assert!(workflow.initial_step.is_none());
    }

    #[test]
    fn test_decode_workflow_with_metadata() {
        let mut response = make_workflow_response("wf-meta", "Metadata Workflow");
        response["metadata"] = json!({"key1": "value1", "key2": "value2"});

        let workflow = decode(response).workflow;

        assert_eq!(workflow.metadata.get("key1").unwrap(), "value1");
        assert_eq!(workflow.metadata.get("key2").unwrap(), "value2");
    }

    #[test]
    fn test_decode_workflow_with_timestamps() {
        let mut response = make_workflow_response("wf-ts", "Timestamped");
        response["inserted_at"] = json!("2024-01-01T00:00:00Z");
        response["updated_at"] = json!("2024-01-02T00:00:00Z");

        let workflow = decode(response).workflow;

        assert!(workflow.created_at.is_some());
        assert!(workflow.updated_at.is_some());
    }

    #[test]
    fn test_multiple_service_instances() {
        let client1 = create_test_client();
        let client2 = create_test_client();

        let _service1 = SacrumWorkflowService::new(client1);
        let _service2 = SacrumWorkflowService::new(client2);
    }

    #[test]
    fn test_summary_and_workflow_consistency() {
        let mut response = make_workflow_response("consistency-test", "Consistent Workflow");
        response["description"] = json!("Test consistency");

        let decoded = decode(response);
        let summary = decoded.summary().unwrap();
        let workflow = decoded.workflow;

        assert_eq!(Some(summary.id), workflow.id);
        assert_eq!(summary.name, workflow.name);
        assert_eq!(summary.description, workflow.description);
    }

    #[test]
    fn test_extract_transitions_from_workflows_with_transitions() {
        let mut wf = make_workflow_response("wf-1", "Source");
        wf["transitions"] = json!([
            {
                "id": fid("t-1"),
                "to_workflow_id": fid("wf-2"),
                "target_step_id": fid("step-5"),
                "label": "on_done",
            },
            make_transition("t-2", "wf-3"),
        ]);

        let result = SacrumWorkflowService::extract_transitions(&[decode(wf)], None);

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].id, Some(Id::fixture("t-1")));
        assert_eq!(result[0].from_workflow, Id::fixture("wf-1"));
        assert_eq!(result[0].to_workflow, Id::fixture("wf-2"));
        assert_eq!(result[0].label, "on_done");
        assert_eq!(result[0].target_step, Some(Id::fixture("step-5")));

        assert_eq!(result[1].id, Some(Id::fixture("t-2")));
        assert_eq!(result[1].from_workflow, Id::fixture("wf-1"));
        assert_eq!(result[1].to_workflow, Id::fixture("wf-3"));
        assert_eq!(result[1].label, "");
        assert_eq!(result[1].target_step, None);
    }

    #[test]
    fn test_extract_transitions_no_transitions() {
        let wf = make_workflow_response("wf-1", "No Transitions");

        let result = SacrumWorkflowService::extract_transitions(&[decode(wf)], None);

        assert!(result.is_empty());
    }

    #[test]
    fn test_extract_transitions_empty_transitions_list() {
        let mut wf = make_workflow_response("wf-1", "Empty List");
        wf["transitions"] = json!([]);

        let result = SacrumWorkflowService::extract_transitions(&[decode(wf)], None);

        assert!(result.is_empty());
    }

    #[test]
    fn test_extract_transitions_filters_by_from_workflow_id() {
        let mut wf1 = make_workflow_response("wf-1", "Source A");
        wf1["transitions"] = json!([make_transition("t-1", "wf-3")]);

        let mut wf2 = make_workflow_response("wf-2", "Source B");
        wf2["transitions"] = json!([make_transition("t-2", "wf-3")]);

        let result = SacrumWorkflowService::extract_transitions(
            &[decode(wf1), decode(wf2)],
            Some(Id::fixture("wf-2")),
        );

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].from_workflow, Id::fixture("wf-2"));
        assert_eq!(result[0].id, Some(Id::fixture("t-2")));
    }

    #[test]
    fn test_extract_transitions_filter_no_match() {
        let mut wf = make_workflow_response("wf-1", "Source");
        wf["transitions"] = json!([make_transition("t-1", "wf-2")]);

        let result = SacrumWorkflowService::extract_transitions(
            &[decode(wf)],
            Some(Id::fixture("wf-nonexistent")),
        );

        assert!(result.is_empty());
    }

    #[test]
    fn test_extract_transitions_multiple_workflows() {
        let mut wf1 = make_workflow_response("wf-1", "First");
        wf1["transitions"] = json!([make_transition("t-1", "wf-2")]);

        let mut wf2 = make_workflow_response("wf-2", "Second");
        wf2["transitions"] = json!([
            make_transition("t-2", "wf-3"),
            make_transition("t-3", "wf-1"),
        ]);

        let wf3 = make_workflow_response("wf-3", "Third");

        let result = SacrumWorkflowService::extract_transitions(
            &[decode(wf1), decode(wf2), decode(wf3)],
            None,
        );

        assert_eq!(result.len(), 3);
        assert_eq!(result[0].from_workflow, Id::fixture("wf-1"));
        assert_eq!(result[0].to_workflow, Id::fixture("wf-2"));
        assert_eq!(result[1].from_workflow, Id::fixture("wf-2"));
        assert_eq!(result[1].to_workflow, Id::fixture("wf-3"));
        assert_eq!(result[2].from_workflow, Id::fixture("wf-2"));
        assert_eq!(result[2].to_workflow, Id::fixture("wf-1"));
    }

    // =========================================================================
    // Wiremock integration tests for workflow GraphQL methods
    // =========================================================================

    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn create_wiremock_service(server_url: &str) -> SacrumWorkflowService {
        let client = GraphqlClient::new(SacrumConfig::new(
            server_url.to_string(),
            "test-token".to_string(),
            fid("test-proj"),
        ));
        SacrumWorkflowService::new(client)
    }

    fn create_wiremock_task_service(server_url: &str) -> SacrumTaskService {
        let client = GraphqlClient::new(SacrumConfig::new(
            server_url.to_string(),
            "test-token".to_string(),
            fid("test-proj"),
        ));
        SacrumTaskService::new(client)
    }

    fn gql_task_data(id: &str, title: &str, workflow_id: &str) -> serde_json::Value {
        let id = &fid(id);
        let workflow_id = &fid(workflow_id);
        json!({
            "id": id,
            "project_id": fid("test-proj"),
            "title": title,
            "level": "task",
            "tags": [],
            "workflow_id": workflow_id,
            "dependency_ids": [],
            "sections": [],
            "code_refs": [],
            "blockers": [],
            "dependents": [],
            "children": []
        })
    }

    fn gql_export_workflow(id: &str, name: &str) -> serde_json::Value {
        let id = &fid(id);
        let first_step_id = format!("{id}-step-1");
        let second_step_id = format!("{id}-step-2");
        json!({
            "id": id,
            "name": name,
            "description": "Portable workflow",
            "is_default": true,
            "display_order": 4,
            "metadata": {
                "nested": {"owner": "workflow-export", "id": "not-a-reference"},
                "empty": []
            },
            "initial_step_id": first_step_id,
            "kanban_column": "In Progress",
            "factory_name": "factory-a",
            "project_id": fid("test-proj"),
            "inserted_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-02T00:00:00Z",
            "workflow_steps": [
                {
                    "id": first_step_id,
                    "name": "implement",
                    "goal": "make the change",
                    "step_type": "llm_inference",
                    "config": {
                        "version": 1,
                        "prompt": "",
                        "output_schema": {"type": "object", "properties": {"ok": {"type": "boolean"}}},
                        "agents": ["agent-a"],
                        "skills": ["rust"],
                        "agent_config": {"model": "sonnet"}
                    },
                    "persistence_options": null,
                    "step_order": 0,
                    "workflow_id": id,
                    "project_id": fid("test-proj"),
                    "inserted_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-02T00:00:00Z",
                    "transitions": [
                        {"id": fid("step-edge"), "to_step_id": second_step_id, "label": "done"}
                    ]
                },
                {
                    "id": second_step_id,
                    "name": "review",
                    "goal": null,
                    "step_type": "route",
                    "config": {
                        "version": 1,
                        "route_config": {"rules": [{"transition": {"step_id": "opaque-id"}}]}
                    },
                    "persistence_options": {"artifact": {"logical_name": "review"}},
                    "step_order": 1,
                    "workflow_id": id,
                    "project_id": fid("test-proj"),
                    "inserted_at": null,
                    "updated_at": null,
                    "transitions": []
                }
            ],
            "transitions": [
                {
                    "id": fid("workflow-edge"),
                    "to_workflow_id": id,
                    "target_step_id": second_step_id,
                    "label": "on_done"
                }
            ]
        })
    }

    fn gql_empty_export_workflow(id: &str, name: &str) -> serde_json::Value {
        let id = &fid(id);
        json!({
            "id": id,
            "name": name,
            "description": null,
            "is_default": false,
            "display_order": 0,
            "metadata": {},
            "initial_step_id": null,
            "kanban_column": null,
            "factory_name": null,
            "project_id": fid("test-proj"),
            "inserted_at": null,
            "updated_at": null,
            "workflow_steps": [],
            "transitions": []
        })
    }

    #[tokio::test]
    async fn test_export_execute_step_preserves_authored_config() {
        let server = MockServer::start().await;
        let config = json!({
            "version": 1,
            "script": "#{ ok: true }",
            "output_schema": {"type": "object", "properties": {"ok": {"type": "boolean"}}}
        });
        let mut workflow = gql_empty_export_workflow("wf-execute", "Execute export");
        workflow["workflow_steps"] = json!([{
            "id": fid("step-execute"), "name": "Transform", "goal": null,
            "step_type": "execute", "harness": null, "config": config,
            "persistence_options": null, "step_order": 0,
            "workflow_id": fid("wf-execute"), "project_id": fid("test-proj"),
            "inserted_at": null, "updated_at": null, "transitions": []
        }]);
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains(
                "... on ExecuteStepConfig { version script output_schema }",
            ))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"workflow": workflow}})),
            )
            .expect(1)
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let bundle = service
            .export_workflow_bundle(Some(Id::fixture("wf-execute")))
            .await
            .unwrap();
        let exported = &bundle.workflows[0].steps[0];
        assert_eq!(exported.step_type, vertebrae_core::StepType::Execute);
        assert_eq!(exported.harness, None);
        assert_eq!(exported.config.as_ref(), Some(&config));
        assert!(exported.config.as_ref().unwrap().get("context").is_none());
        bundle.validate().unwrap();
    }

    #[tokio::test]
    async fn test_export_workflow_snapshot_preserves_complete_wire_graph() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ExportWorkflow"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"data": {"workflow": gql_export_workflow("wf-1", "Exported")}}),
            ))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let snapshot = service
            .export_workflow_snapshot(Some(Id::fixture("wf-1")))
            .await
            .unwrap();

        assert_eq!(snapshot.project_id, fid("test-proj"));
        assert_eq!(snapshot.workflows.len(), 1);
        let workflow = &snapshot.workflows[0];
        assert_eq!(
            workflow.metadata.as_ref().unwrap()["nested"]["owner"],
            "workflow-export"
        );
        assert_eq!(workflow.workflow_steps[0].prompt(), Some(""));
        assert_eq!(workflow.workflow_steps[1].prompt(), None);
        assert_eq!(
            workflow.workflow_steps[0]
                .config_field("output_schema")
                .unwrap()["type"],
            "object"
        );
        assert_eq!(
            workflow.workflow_steps[1]
                .persistence_options
                .as_ref()
                .unwrap()["artifact"]["logical_name"],
            "review"
        );
        assert_eq!(
            workflow.workflow_steps[1]
                .config_field("route_config")
                .unwrap()["rules"][0]["transition"]["step_id"],
            "opaque-id"
        );
        assert_eq!(
            workflow.workflow_steps[0].transitions[0].label,
            Some("done".into())
        );
        assert_eq!(
            workflow.transitions[0].target_step_id,
            Some(format!("{}-step-2", fid("wf-1")))
        );

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let query = String::from_utf8_lossy(&requests[0].body);
        assert!(query.contains("... on LlmInferenceStepConfig"));
        assert!(query.contains("... on StructuredInferenceStepConfig"));
        assert!(query.contains("... on RouteStepConfig"));
        assert!(query.contains("... on WaitChildrenStepConfig"));
        assert!(query.contains("... on HumanInputStepConfig"));
        assert!(query.contains("persistence_options"));
        assert!(query.contains("target_step_id"));
        assert!(query.contains("query ExportWorkflow"));
        assert!(!query.contains("mutation"));
    }

    #[tokio::test]
    async fn test_export_project_snapshot_reads_each_workflow_and_preserves_order() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListWorkflowExportIds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflows": [{"id": fid("wf-2")}, {"id": fid("wf-1")}]}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ExportWorkflow"))
            .and(body_string_contains(fid("wf-2")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": gql_empty_export_workflow("wf-2", "Second")}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ExportWorkflow"))
            .and(body_string_contains(fid("wf-1")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": gql_empty_export_workflow("wf-1", "First")}
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let snapshot = service.export_workflow_snapshot(None).await.unwrap();

        assert_eq!(
            snapshot
                .workflows
                .iter()
                .map(|workflow| workflow.id.clone())
                .collect::<Vec<_>>(),
            vec![fid("wf-2"), fid("wf-1")]
        );
        assert_eq!(snapshot.workflows[0].workflow_steps.len(), 0);
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn test_export_selected_workflows_includes_internal_edges_and_is_deterministic() {
        let server = MockServer::start().await;
        let mut first = gql_empty_export_workflow("wf-1", "First");
        first["transitions"] = json!([{
            "id": fid("handoff"),
            "to_workflow_id": fid("wf-2"),
            "target_step_id": null,
            "label": "handoff"
        }]);
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains(
                "\"id\":\"6dc04bc4-8ae6-5c6d-9a1d-43be9203ab57\"",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": first}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains(
                "\"id\":\"b6ac63a3-7b75-5ea3-a27c-568c2b5e247d\"",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": gql_empty_export_workflow("wf-2", "Second")}
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let workflow_ids = vec![Id::fixture("wf-1"), Id::fixture("wf-2")];
        let bundle = service
            .export_workflow_bundle_for(&workflow_ids)
            .await
            .unwrap();
        bundle.validate().unwrap();
        assert_eq!(bundle.workflows.len(), 2);
        assert_eq!(bundle.workflow_edges.len(), 1);
        let canonical_json = bundle.canonical_json().unwrap();

        let reversed_ids = vec![Id::fixture("wf-2"), Id::fixture("wf-1")];
        let reversed_bundle = service
            .export_workflow_bundle_for(&reversed_ids)
            .await
            .unwrap();
        assert_eq!(reversed_bundle.canonical_json().unwrap(), canonical_json);
        assert_eq!(server.received_requests().await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn test_export_selected_workflows_rejects_references_outside_the_selection() {
        let server = MockServer::start().await;
        let mut first = gql_empty_export_workflow("wf-1", "First");
        first["transitions"] = json!([{
            "id": fid("handoff"),
            "to_workflow_id": fid("wf-3"),
            "target_step_id": null,
            "label": "handoff"
        }]);
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains(
                "\"id\":\"6dc04bc4-8ae6-5c6d-9a1d-43be9203ab57\"",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": first}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains(
                "\"id\":\"b6ac63a3-7b75-5ea3-a27c-568c2b5e247d\"",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": gql_empty_export_workflow("wf-2", "Second")}
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let workflow_ids = vec![Id::fixture("wf-1"), Id::fixture("wf-2")];
        let result = service.export_workflow_bundle_for(&workflow_ids).await;

        assert!(matches!(
            result,
            Err(ServiceError::InvalidInput(message))
                if message.contains("missing destination")
                    && message.contains(&fid("wf-3"))
        ));
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn test_export_selected_workflows_rejects_empty_or_duplicate_ids_before_requests() {
        let server = MockServer::start().await;
        let service = create_wiremock_service(&server.uri());

        let empty = service.export_workflow_bundle_for(&[]).await;
        assert!(matches!(
            empty,
            Err(ServiceError::InvalidInput(message))
                if message.contains("at least one")
        ));
        let duplicate = service
            .export_workflow_bundle_for(&[Id::fixture("wf-1"), Id::fixture("wf-1")])
            .await;
        assert!(matches!(
            duplicate,
            Err(ServiceError::InvalidInput(message))
                if message.contains("duplicate workflow IDs")
        ));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_export_snapshot_rejects_missing_workflow_and_graph_references() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ExportWorkflow"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": null}
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let missing = service
            .export_workflow_snapshot(Some(Id::fixture("missing")))
            .await;
        assert!(matches!(
            missing,
            Err(ServiceError::WorkflowNotFound { workflow_id })
                if workflow_id == fid("missing")
        ));

        let server = MockServer::start().await;
        let mut workflow = gql_empty_export_workflow("wf-1", "Incomplete");
        workflow["initial_step_id"] = json!(fid("missing-step"));
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": workflow}
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let incomplete = service
            .export_workflow_snapshot(Some(Id::fixture("wf-1")))
            .await;
        assert!(
            matches!(incomplete, Err(ServiceError::InvalidInput(message)) if message.contains("missing initial step"))
        );
    }

    #[tokio::test]
    async fn test_export_project_snapshot_fails_on_later_graph_read() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListWorkflowExportIds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflows": [{"id": fid("wf-1")}, {"id": fid("wf-2")}]}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ExportWorkflow"))
            .and(body_string_contains(fid("wf-1")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"workflow": gql_empty_export_workflow("wf-1", "First")}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ExportWorkflow"))
            .and(body_string_contains(fid("wf-2")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "errors": [{"message": "permission denied"}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.export_workflow_snapshot(None).await;
        assert!(
            matches!(result, Err(ServiceError::InvalidInput(message)) if message.contains("permission denied"))
        );
    }

    #[tokio::test]
    async fn test_create_workflow_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_workflow": {
                        "id": fid("wf-new")
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let opts = CreateWorkflowOptions::new("Test Workflow", vec![]).with_factory_name("Factory");
        let id = service.create_workflow(opts).await.unwrap();

        assert_eq!(id, Id::fixture("wf-new"));

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["variables"]["factory_name"], "Factory");
    }

    #[tokio::test]
    async fn test_create_workflow_with_steps_sets_initial_step() {
        let server = MockServer::start().await;

        // First call: create_workflow returns the workflow ID
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_workflow": {
                        "id": fid("wf-with-steps")
                    }
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateWorkflow"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "update_workflow": {
                        "id": fid("wf-with-steps")
                    }
                }
            })))
            .mount(&server)
            .await;

        // Second call: create_workflow_step for step 1
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_workflow_step": {
                        "id": fid("step-1"),
                        "name": "implement",
                        "goal": null,
                        "agents": [],
                        "skills": [],
                        "agent_config": {"model": "sonnet"},
                        "step_order": 0,
                        "workflow_id": fid("wf-with-steps"),
                        "project_id": fid("test-proj"),
                        "inserted_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-01-01T00:00:00Z",
                        "transitions": []
                    }
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        // Third call: create_workflow_step for step 2
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_workflow_step": {
                        "id": fid("step-2"),
                        "name": "review",
                        "goal": null,
                        "agents": [],
                        "skills": [],
                        "agent_config": {"model": "haiku"},
                        "step_order": 1,
                        "workflow_id": fid("wf-with-steps"),
                        "project_id": fid("test-proj"),
                        "inserted_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-01-01T00:00:00Z",
                        "transitions": []
                    }
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        // Fourth call: sync_step_transitions for step-1 -> step-2
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "sync_step_transitions": {
                        "id": fid("step-1"),
                        "name": "implement",
                        "goal": null,
                        "agents": [],
                        "skills": [],
                        "agent_config": {"model": "sonnet"},
                        "step_order": 0,
                        "workflow_id": fid("wf-with-steps"),
                        "project_id": fid("test-proj"),
                        "inserted_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-01-01T00:00:00Z",
                        "transitions": [{"id": fid("t-1"), "to_step_id": fid("step-2"), "label": null}]
                    }
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let steps = vec![
            WorkflowStepInput::new("implement", "sonnet"),
            WorkflowStepInput::new("review", "haiku"),
        ];
        let opts = CreateWorkflowOptions::new("Workflow With Steps", steps);
        let id = service.create_workflow(opts).await.unwrap();

        assert_eq!(id, Id::fixture("wf-with-steps"));

        let requests = server.received_requests().await.unwrap();
        let create_step_requests = requests
            .iter()
            .filter(|request| String::from_utf8_lossy(&request.body).contains("CreateStep"))
            .collect::<Vec<_>>();
        assert_eq!(create_step_requests.len(), 2);
        for request in create_step_requests {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["variables"]["harness"], "claude");
            assert!(
                body["query"]
                    .as_str()
                    .unwrap()
                    .contains("$harness: String!")
            );
        }
        let update_request = requests
            .iter()
            .find(|request| String::from_utf8_lossy(&request.body).contains("UpdateWorkflow"))
            .expect("workflow initial step update request");
        let body: serde_json::Value = serde_json::from_slice(&update_request.body).unwrap();
        assert_eq!(body["variables"]["id"], fid("wf-with-steps"));
        assert_eq!(body["variables"]["initial_step_id"], fid("step-1"));
    }

    #[tokio::test]
    async fn test_create_workflow_empty_name_rejected() {
        let server = MockServer::start().await;
        let service = create_wiremock_service(&server.uri());

        let opts = CreateWorkflowOptions::new("  ", vec![]);
        let result = service.create_workflow(opts).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_get_workflow_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow": {
                        "id": fid("wf-1"),
                        "name": "Dev Workflow",
                        "description": "Development process",
                        "display_order": 1,
                        "initial_step_id": fid("step-1"),
                        "workflow_steps": [
                            {
                                "id": fid("step-1"),
                                "name": "backlog",
                                "step_order": 0,
                                "workflow_id": fid("wf-1"),
                                "agents": [],
                                "skills": []
                            }
                        ]
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let workflow = service.get_workflow(Id::fixture("wf-1")).await.unwrap();

        assert_eq!(workflow.id, Some(Id::fixture("wf-1")));
        assert_eq!(workflow.name, "Dev Workflow");
        assert_eq!(
            workflow.description,
            Some("Development process".to_string())
        );
        assert_eq!(workflow.order, 1);
    }

    #[tokio::test]
    async fn test_get_workflow_with_tasks_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetWorkflowWithTasks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow": {
                        "id": fid("wf-1"),
                        "name": "Board Workflow",
                        "workflow_steps": [
                            { "id": fid("step-1"), "name": "Backlog", "step_order": 0 }
                        ]
                    },
                    "tasks": [
                        gql_task_data("task-1", "First task", "wf-1"),
                        gql_task_data("task-2", "Second task", "wf-1")
                    ],
                    "workflows": [
                        {
                            "id": fid("wf-1"),
                            "name": "Board Workflow",
                            "workflow_steps": [
                                { "id": fid("step-1"), "name": "Backlog", "step_order": 0 }
                            ]
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let task_service = create_wiremock_task_service(&server.uri());
        let bundle = service
            .get_workflow_with_tasks(&task_service, Id::fixture("wf-1"))
            .await
            .unwrap();

        assert_eq!(bundle.workflow.name, "Board Workflow");
        assert_eq!(bundle.tasks.len(), 2);
        assert_eq!(bundle.tasks[0].title, "First task");
        assert_eq!(
            bundle.tasks[1].workflow_name.as_deref(),
            Some("Board Workflow")
        );
    }

    #[tokio::test]
    async fn test_list_workflows_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflows": [
                        { "id": fid("wf-1"), "name": "First" },
                        { "id": fid("wf-2"), "name": "Second", "description": "The second one" }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let summaries = service.list_workflows().await.unwrap();

        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].id, Id::fixture("wf-1"));
        assert_eq!(summaries[0].name, "First");
        assert_eq!(summaries[1].id, Id::fixture("wf-2"));
        assert_eq!(summaries[1].name, "Second");
        assert_eq!(summaries[1].description, Some("The second one".to_string()));
    }

    #[tokio::test]
    async fn test_list_workflows_full_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflows": [
                        {
                            "id": fid("wf-1"),
                            "name": "Full Workflow",
                            "display_order": 2,
                            "transitions": [
                                { "id": fid("t-1"), "to_workflow_id": fid("wf-2"), "label": "on_done" }
                            ]
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let workflows = service.list_workflows_full().await.unwrap();

        assert_eq!(workflows.len(), 1);
        assert_eq!(workflows[0].name, "Full Workflow");
        assert_eq!(workflows[0].order, 2);
        assert_eq!(workflows[0].transitions.len(), 1);
    }

    #[tokio::test]
    async fn test_update_workflow_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "update_workflow": { "id": fid("wf-1") }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let opts = UpdateWorkflowOptions::new()
            .with_name("Updated Name")
            .with_factory_name("Updated Factory");
        let result = service.update_workflow(Id::fixture("wf-1"), opts).await;

        assert!(result.is_ok());

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["variables"]["factory_name"], "Updated Factory");
    }

    #[tokio::test]
    async fn test_update_workflow_can_clear_factory_name() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "update_workflow": { "id": fid("wf-1") }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        service
            .update_workflow(
                Id::fixture("wf-1"),
                UpdateWorkflowOptions::new().clear_factory_name(),
            )
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert!(body["variables"]["factory_name"].is_null());
    }

    #[tokio::test]
    async fn test_delete_workflow_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "delete_workflow": { "id": fid("wf-1") }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.delete_workflow(Id::fixture("wf-1")).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_assign_workflow_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "assign_workflow": {
                        "id": fid("task-1"),
                        "workflow_id": fid("wf-1"),
                        "current_step_id": fid("step-1")
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .assign_workflow(Id::fixture("task-1"), Id::fixture("wf-1"))
            .await
            .unwrap();

        assert_eq!(result.task_id, Id::fixture("task-1"));
        assert_eq!(result.workflow_id, Id::fixture("wf-1"));
    }

    #[tokio::test]
    async fn test_unassign_workflow_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "unassign_workflow": { "id": fid("task-1") }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.unassign_workflow(Id::fixture("task-1")).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_create_workflow_transition_with_all_fields() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_workflow_transition": {
                        "id": fid("t-new"),
                        "from_workflow_id": fid("wf-source"),
                        "to_workflow_id": fid("wf-target"),
                        "label": "promote",
                        "target_step_id": fid("step-5")
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .create_workflow_transition(
                Id::fixture("wf-source"),
                Id::fixture("wf-target"),
                "promote",
                Some(Id::fixture("step-5")),
            )
            .await
            .unwrap();

        assert_eq!(result.id, Some(Id::fixture("t-new")));
        assert_eq!(result.from_workflow, Id::fixture("wf-source"));
        assert_eq!(result.to_workflow, Id::fixture("wf-target"));
        assert_eq!(result.label, "promote");
        assert_eq!(result.target_step, Some(Id::fixture("step-5")));
    }

    #[tokio::test]
    async fn test_create_workflow_transition_minimal() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_workflow_transition": {
                        "id": fid("t-1"),
                        "from_workflow_id": fid("wf-a"),
                        "to_workflow_id": fid("wf-b"),
                        "label": null,
                        "target_step_id": null
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .create_workflow_transition(Id::fixture("wf-a"), Id::fixture("wf-b"), "", None)
            .await
            .unwrap();

        assert_eq!(result.id, Some(Id::fixture("t-1")));
        assert_eq!(result.from_workflow, Id::fixture("wf-a"));
        assert_eq!(result.to_workflow, Id::fixture("wf-b"));
        assert_eq!(result.label, "");
        assert_eq!(result.target_step, None);
    }

    #[tokio::test]
    async fn test_delete_workflow_transition_success() {
        let server = MockServer::start().await;

        // First call: GET workflow to find the transition ID
        // Second call: DELETE the transition
        // Both go to /graphql as POST, so we use respond sequentially
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow": {
                        "id": fid("wf-source"),
                        "name": "Source",
                        "transitions": [
                            { "id": fid("t-99"), "to_workflow_id": fid("wf-target"), "label": "go", "target_step_id": null }
                        ],
                        "workflow_steps": []
                    }
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "delete_workflow_transition": { "id": fid("t-99") }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .delete_workflow_transition(Id::fixture("wf-source"), Id::fixture("wf-target"))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_delete_workflow_transition_not_found() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow": {
                        "id": fid("wf-source"),
                        "name": "Source",
                        "transitions": [],
                        "workflow_steps": []
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .delete_workflow_transition(Id::fixture("wf-source"), Id::fixture("wf-nonexistent"))
            .await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_workflow_transition_exists_true() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow": {
                        "id": fid("wf-1"),
                        "name": "Source",
                        "transitions": [
                            { "id": fid("t-1"), "to_workflow_id": fid("wf-2"), "label": null, "target_step_id": null }
                        ],
                        "workflow_steps": []
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let exists = service
            .workflow_transition_exists(Id::fixture("wf-1"), Id::fixture("wf-2"))
            .await
            .unwrap();

        assert!(exists);
    }

    #[tokio::test]
    async fn test_workflow_transition_exists_false() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow": {
                        "id": fid("wf-1"),
                        "name": "Source",
                        "transitions": [],
                        "workflow_steps": []
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let exists = service
            .workflow_transition_exists(Id::fixture("wf-1"), Id::fixture("wf-999"))
            .await
            .unwrap();

        assert!(!exists);
    }

    #[tokio::test]
    async fn test_get_workflow_info_with_steps() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow": {
                        "id": fid("wf-1"),
                        "name": "Dev Flow",
                        "workflow_steps": [
                            { "id": fid("s-1"), "name": "backlog", "step_order": 0, "workflow_id": fid("wf-1"), "agents": [], "skills": [] },
                            { "id": fid("s-2"), "name": "in_progress", "step_order": 1, "workflow_id": fid("wf-1"), "agents": [], "skills": [] },
                            { "id": fid("s-3"), "name": "done", "step_order": 2, "workflow_id": fid("wf-1"), "agents": [], "skills": [] }
                        ]
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let info = service
            .get_workflow_info(Id::fixture("wf-1"), Some(Id::fixture("s-2")))
            .await
            .unwrap();

        assert_eq!(info.id, Id::fixture("wf-1"));
        assert_eq!(info.name, "Dev Flow");
        assert_eq!(info.current_step_name, "in_progress");
        assert_eq!(info.current_step_index, 1);
        assert_eq!(info.total_steps, 3);
        assert_eq!(info.prev_step_name, Some("backlog".to_string()));
        assert_eq!(info.next_step_name, Some("done".to_string()));
    }

    #[tokio::test]
    async fn test_get_workflow_info_no_current_step() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow": {
                        "id": fid("wf-1"),
                        "name": "Dev Flow",
                        "workflow_steps": [
                            { "id": fid("s-1"), "name": "backlog", "step_order": 0, "workflow_id": fid("wf-1"), "agents": [], "skills": [] },
                            { "id": fid("s-2"), "name": "done", "step_order": 1, "workflow_id": fid("wf-1"), "agents": [], "skills": [] }
                        ]
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let info = service
            .get_workflow_info(Id::fixture("wf-1"), None)
            .await
            .unwrap();

        assert_eq!(info.id, Id::fixture("wf-1"));
        assert_eq!(info.current_step_name, "backlog");
        assert_eq!(info.current_step_index, 0);
        assert_eq!(info.total_steps, 2);
        assert!(info.prev_step_name.is_none());
        assert_eq!(info.next_step_name, Some("done".to_string()));
    }

    #[tokio::test]
    async fn test_list_workflow_transitions_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflows": [
                        {
                            "id": fid("wf-1"),
                            "name": "First",
                            "transitions": [
                                { "id": fid("t-1"), "to_workflow_id": fid("wf-2"), "label": "on_done" }
                            ]
                        },
                        {
                            "id": fid("wf-2"),
                            "name": "Second",
                            "transitions": []
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let transitions = service.list_workflow_transitions(None).await.unwrap();

        assert_eq!(transitions.len(), 1);
        assert_eq!(transitions[0].from_workflow, Id::fixture("wf-1"));
        assert_eq!(transitions[0].to_workflow, Id::fixture("wf-2"));
        assert_eq!(transitions[0].label, "on_done");
    }

    #[tokio::test]
    async fn test_get_pipeline_summary_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "pipeline_summary": [
                        {
                            "id": fid("wf-1"),
                            "name": "Backlog",
                            "is_default": true,
                            "display_order": 0,
                            "workflow_steps": [
                                {
                                    "id": fid("step-1"),
                                    "name": "todo",
                                    "step_order": 0,
                                    "workflow_id": fid("wf-1"),
                                    "task_counts": { "epic": 1, "ticket": 2, "task": 3 },
                                    "pipeline_counts": { "epic": 1, "ticket": 2, "task": 3, "active": 4 },
                                    "active_count": 4,
                                    "running_count": 4,
                                    "transitions": [
                                        { "id": fid("t-1"), "from_step_id": "step-1", "to_step_id": fid("step-2"), "label": null }
                                    ]
                                },
                                {
                                    "id": fid("step-2"),
                                    "name": "done",
                                    "step_order": 1,
                                    "workflow_id": fid("wf-1"),
                                    "task_counts": { "epic": 0, "ticket": 0, "task": 0 },
                                    "pipeline_counts": { "epic": 0, "ticket": 0, "task": 0, "active": 0 },
                                    "active_count": 0,
                                    "running_count": 0,
                                    "transitions": []
                                }
                            ],
                            "transitions": [
                                {
                                    "id": fid("wt-1"),
                                    "from_workflow_id": fid("wf-1"),
                                    "to_workflow_id": fid("wf-2"),
                                    "target_step_id": null,
                                    "label": "promote"
                                }
                            ]
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let workflows = service.get_pipeline_summary().await.unwrap();

        assert_eq!(workflows.len(), 1);
        let wf = &workflows[0];
        assert_eq!(wf.id, fid("wf-1"));
        assert_eq!(wf.name, "Backlog");
        assert_eq!(wf.is_default, Some(true));
        assert_eq!(wf.workflow_steps.len(), 2);

        let step1 = &wf.workflow_steps[0];
        assert_eq!(step1.id, fid("step-1"));
        assert_eq!(step1.effective_task_counts().epic, 1);
        assert_eq!(step1.effective_task_counts().ticket, 2);
        assert_eq!(step1.effective_task_counts().task, 3);
        assert_eq!(step1.effective_active_count(), 4);
        assert_eq!(step1.transitions.len(), 1);
        assert_eq!(step1.transitions[0].to_step_id, fid("step-2"));

        let step2 = &wf.workflow_steps[1];
        assert_eq!(step2.id, fid("step-2"));
        assert_eq!(step2.effective_task_counts().epic, 0);
        assert_eq!(step2.effective_active_count(), 0);
        assert!(step2.transitions.is_empty());

        assert_eq!(wf.transitions.len(), 1);
        assert_eq!(wf.transitions[0].from_workflow_id, fid("wf-1"));
        assert_eq!(wf.transitions[0].to_workflow_id, fid("wf-2"));
        assert_eq!(wf.transitions[0].label.as_deref(), Some("promote"));
    }

    #[tokio::test]
    async fn test_get_pipeline_summary_empty() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "pipeline_summary": [] }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let workflows = service.get_pipeline_summary().await.unwrap();
        assert!(workflows.is_empty());
    }

    #[test]
    fn test_decode_workflow_maps_kanban_column() {
        let mut response = make_workflow_response("wf-kanban", "Kanban Workflow");
        response["kanban_column"] = json!("In Progress");

        let workflow = decode(response).workflow;
        assert_eq!(workflow.kanban_column, Some("In Progress".to_string()));
    }

    #[test]
    fn test_decode_workflow_maps_factory_name() {
        let mut response = make_workflow_response("wf-factory", "Factory Workflow");
        response["factory_name"] = json!("Factory");

        let workflow = decode(response).workflow;
        assert_eq!(workflow.factory_name, Some("Factory".to_string()));
    }

    #[test]
    fn test_decode_workflow_maps_null_kanban_column() {
        let response = make_workflow_response("wf-null", "No Kanban Workflow");

        let workflow = decode(response).workflow;
        assert_eq!(workflow.kanban_column, None);
    }
}
