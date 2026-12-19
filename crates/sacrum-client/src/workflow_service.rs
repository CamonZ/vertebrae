use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{StepType, Task, Workflow, WorkflowTransition};
use vertebrae_core::workflow_service::{
    AssignResult, CreateWorkflowOptions, UpdateWorkflowOptions, WorkflowInfo, WorkflowStepInput,
    WorkflowTasksBundle,
};
use vertebrae_core::{StepHarness, StepId, TaskId, WorkflowId, WorkflowSummary};

use crate::client::{GraphqlClient, IdOnly, Vars};
use crate::hydration::{WorkflowIndex, WorkflowWithStepSummaries};
use crate::queries::pipeline::PIPELINE_SUMMARY;
use crate::queries::steps::{CREATE_STEP, STEP_FIELDS, SYNC_STEP_TRANSITIONS};
use crate::queries::tasks::{self, ASSIGN_WORKFLOW, UNASSIGN_WORKFLOW};
use crate::queries::workflows::{
    CREATE_WORKFLOW, CREATE_WORKFLOW_TRANSITION, DELETE_WORKFLOW, DELETE_WORKFLOW_TRANSITION,
    GET_WORKFLOW, GET_WORKFLOW_WITH_TASKS, LIST_WORKFLOWS, RESOLVE_WORKFLOW_SHORT_ID,
    UPDATE_WORKFLOW, WORKFLOW_FIELDS,
};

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

#[derive(Debug, Deserialize)]
struct WorkflowTasksCompound {
    workflow: Workflow,
    #[serde(default)]
    tasks: Vec<Task>,
    #[serde(default)]
    workflows: Vec<WorkflowWithStepSummaries>,
}

#[derive(Debug, Clone, Deserialize)]
struct AssignWorkflowResponse {
    id: TaskId,
    workflow_id: Option<WorkflowId>,
    #[allow(dead_code)]
    current_step_id: Option<StepId>,
}

impl GraphqlClient {
    pub async fn get_pipeline_summary(&self) -> ServiceResult<Vec<PipelineWorkflowResponse>> {
        Ok(self
            .execute(
                PIPELINE_SUMMARY,
                json!({ "project_id": self.project_id() }),
                "pipeline_summary",
            )
            .await?)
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

    pub(crate) async fn fetch_workflows(&self) -> ServiceResult<Vec<WorkflowWithStepSummaries>> {
        Ok(self
            .execute_with_fragments(
                LIST_WORKFLOWS,
                &[WORKFLOW_FIELDS],
                json!({ "project_id": self.project_id() }),
                "workflows",
            )
            .await?)
    }

    async fn fetch_workflow(&self, id: WorkflowId) -> ServiceResult<WorkflowWithStepSummaries> {
        Ok(self
            .execute_with_fragments(
                GET_WORKFLOW,
                &[WORKFLOW_FIELDS],
                json!({ "id": id }),
                "workflow",
            )
            .await?)
    }

    pub async fn create_workflow(
        &self,
        options: CreateWorkflowOptions,
    ) -> ServiceResult<WorkflowId> {
        in_memory!(self, create_workflow(options));

        if options.name.trim().is_empty() {
            return Err(ServiceError::validation_failed("Name cannot be empty"));
        }

        let variables = Vars::new()
            .set("project_id", self.project_id())
            .set("name", &options.name)
            .set("description", &options.description)
            .set("display_order", options.order)
            .set("is_default", options.is_default)
            .opt("kanban_column", options.kanban_column.as_ref())
            .opt("factory_name", options.factory_name.as_ref())
            .into_value();

        let id: WorkflowId = self
            .execute_id(CREATE_WORKFLOW, variables, "create_workflow")
            .await?;

        self.create_linear_steps(id, &options.steps).await?;
        Ok(id)
    }

    async fn create_linear_steps(
        &self,
        workflow_id: WorkflowId,
        steps: &[WorkflowStepInput],
    ) -> ServiceResult<()> {
        if steps.is_empty() {
            return Ok(());
        }

        let mut ids = Vec::with_capacity(steps.len());

        for (index, step) in steps.iter().enumerate() {
            let config = json!({ "agent_config": { "model": step.model } });
            let variables = json!({
                "workflow_id": workflow_id,
                "name": step.name,
                "step_type": StepType::LlmInference.as_str(),
                "harness": StepHarness::Claude.as_str(),
                "config": config.to_string(),
                "step_order": index,
            });

            let created: IdOnly<StepId> = self
                .execute_with_fragments(
                    CREATE_STEP,
                    &[STEP_FIELDS],
                    variables,
                    "create_workflow_step",
                )
                .await?;
            ids.push(created.id);
        }

        for pair in ids.windows(2) {
            let variables = json!({
                "id": pair[0],
                "transitions": [{"to_step_id": pair[1]}],
            });
            let _: Value = self
                .execute_with_fragments(
                    SYNC_STEP_TRANSITIONS,
                    &[STEP_FIELDS],
                    variables,
                    "sync_step_transitions",
                )
                .await?;
        }

        self.void_op(
            UPDATE_WORKFLOW,
            json!({ "id": workflow_id, "initial_step_id": ids[0] }),
        )
        .await
    }

    pub async fn get_workflow(&self, id: WorkflowId) -> ServiceResult<Workflow> {
        in_memory!(self, get_workflow(id));
        Ok(self.fetch_workflow(id).await?.workflow)
    }

    pub async fn get_workflow_with_tasks(
        &self,
        id: WorkflowId,
    ) -> ServiceResult<WorkflowTasksBundle> {
        in_memory!(self, get_workflow_with_tasks(id));

        let response: WorkflowTasksCompound = self
            .execute_compound_with_fragments(
                GET_WORKFLOW_WITH_TASKS,
                &[WORKFLOW_FIELDS, tasks::TASK_FIELDS],
                json!({
                    "project_id": self.project_id(),
                    "workflow_id": id,
                }),
            )
            .await?;

        let index = WorkflowIndex::new(response.workflows);

        Ok(WorkflowTasksBundle {
            workflow: response.workflow,
            tasks: index.hydrate_all(response.tasks),
        })
    }

    pub async fn resolve_workflow_id(&self, prefix: &str) -> ServiceResult<WorkflowId> {
        in_memory!(self, resolve_workflow_id(prefix));

        Ok(self
            .execute_id(
                RESOLVE_WORKFLOW_SHORT_ID,
                json!({ "project_id": self.project_id(), "prefix": prefix }),
                "resolve_workflow_short_id",
            )
            .await?)
    }

    pub async fn list_workflows(&self) -> ServiceResult<Vec<WorkflowSummary>> {
        in_memory!(self, list_workflows());

        let workflows = self.fetch_workflows().await?;
        workflows
            .iter()
            .map(WorkflowWithStepSummaries::summary)
            .collect()
    }

    pub async fn list_workflows_full(&self) -> ServiceResult<Vec<Workflow>> {
        in_memory!(self, list_workflows_full());

        let workflows = self.fetch_workflows().await?;
        Ok(workflows.into_iter().map(|w| w.workflow).collect())
    }

    pub async fn update_workflow(
        &self,
        id: WorkflowId,
        options: UpdateWorkflowOptions,
    ) -> ServiceResult<()> {
        in_memory!(self, update_workflow(id, options));

        let variables = Vars::new()
            .set("id", id)
            .opt("name", options.name.as_ref())
            .opt("description", options.description.as_ref())
            .opt("display_order", options.order)
            .opt("is_default", options.is_default)
            .opt("kanban_column", options.kanban_column.as_ref())
            .opt("factory_name", options.factory_name.as_ref())
            .into_value();

        self.void_op(UPDATE_WORKFLOW, variables).await
    }

    pub async fn delete_workflow(&self, id: WorkflowId) -> ServiceResult<()> {
        in_memory!(self, delete_workflow(id));
        self.void_op(DELETE_WORKFLOW, json!({ "id": id })).await
    }

    pub async fn assign_workflow(
        &self,
        task_id: TaskId,
        workflow_id: WorkflowId,
    ) -> ServiceResult<AssignResult> {
        in_memory!(self, assign_workflow(task_id, workflow_id));

        let response: AssignWorkflowResponse = self
            .execute(
                ASSIGN_WORKFLOW,
                json!({ "task_id": task_id, "workflow_id": workflow_id }),
                "assign_workflow",
            )
            .await?;

        Ok(AssignResult {
            task_id: response.id,
            workflow_id: response.workflow_id.unwrap_or(workflow_id),
            first_step_name: String::new(),
        })
    }

    pub async fn unassign_workflow(&self, task_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, unassign_workflow(task_id));
        self.void_op(UNASSIGN_WORKFLOW, json!({ "task_id": task_id }))
            .await
    }

    pub async fn get_workflow_info(
        &self,
        workflow_id: WorkflowId,
        current_step_id: Option<StepId>,
    ) -> ServiceResult<WorkflowInfo> {
        in_memory!(self, get_workflow_info(workflow_id, current_step_id));
        let response = self.fetch_workflow(workflow_id).await?;
        Ok(response.navigation(workflow_id, current_step_id))
    }

    pub async fn create_workflow_transition(
        &self,
        from_workflow_id: WorkflowId,
        to_workflow_id: WorkflowId,
        label: &str,
        target_step_id: Option<StepId>,
    ) -> ServiceResult<WorkflowTransition> {
        in_memory!(
            self,
            create_workflow_transition(from_workflow_id, to_workflow_id, label, target_step_id)
        );

        let variables = Vars::new()
            .set("from_workflow_id", from_workflow_id)
            .set("to_workflow_id", to_workflow_id)
            .opt("label", (!label.is_empty()).then_some(label))
            .opt("target_step_id", target_step_id)
            .into_value();

        Ok(self
            .execute(
                CREATE_WORKFLOW_TRANSITION,
                variables,
                "create_workflow_transition",
            )
            .await?)
    }

    pub async fn list_workflow_transitions(
        &self,
        from_workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<Vec<WorkflowTransition>> {
        let (transitions, _) = self
            .list_workflow_transitions_with_names(from_workflow_id)
            .await?;
        Ok(transitions)
    }

    pub async fn list_workflow_transitions_with_names(
        &self,
        from_workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<(Vec<WorkflowTransition>, HashMap<WorkflowId, String>)> {
        in_memory!(self, list_workflow_transitions_with_names(from_workflow_id));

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

    pub async fn delete_workflow_transition(
        &self,
        from_workflow_id: WorkflowId,
        to_workflow_id: WorkflowId,
    ) -> ServiceResult<()> {
        in_memory!(
            self,
            delete_workflow_transition(from_workflow_id, to_workflow_id)
        );

        let workflow = self.get_workflow(from_workflow_id).await?;
        let transition = workflow
            .transitions
            .iter()
            .find(|t| t.to_workflow == to_workflow_id)
            .ok_or_else(|| {
                ServiceError::InvalidInput(format!(
                    "No transition found from workflow {from_workflow_id} to {to_workflow_id}"
                ))
            })?;

        let transition_id = transition
            .id
            .as_ref()
            .ok_or_else(|| ServiceError::InvalidInput("Transition has no ID".to_string()))?;

        self.void_op(DELETE_WORKFLOW_TRANSITION, json!({ "id": transition_id }))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_harness::{MockGql, task_json, workflow_json};
    use vertebrae_core::{Id, fixture_id as fid};

    #[test]
    fn workflow_decoding_summary_and_transition_extraction() {
        let mut wf = workflow_json("wf-1", "Build");
        wf["description"] = json!("Main workflow");
        wf["display_order"] = json!(2);
        wf["kanban_column"] = json!("in_progress");
        wf["factory_name"] = json!("delivery");
        wf["metadata"] = json!({ "env": "prod" });
        wf["transitions"] = json!([{
            "id": fid("t-1"),
            "to_workflow_id": fid("wf-2"),
            "target_step_id": null,
            "label": "ship",
        }]);

        let decoded: WorkflowWithStepSummaries = serde_json::from_value(wf).unwrap();
        let summary = decoded.summary().unwrap();

        assert_eq!(summary.id, Id::fixture("wf-1"));
        assert_eq!(decoded.workflow.order, 2);
        assert_eq!(
            decoded.workflow.kanban_column.as_deref(),
            Some("in_progress")
        );
        assert_eq!(decoded.workflow.factory_name.as_deref(), Some("delivery"));
        assert_eq!(
            decoded.workflow.metadata.get("env").map(String::as_str),
            Some("prod")
        );

        let all = GraphqlClient::extract_transitions(std::slice::from_ref(&decoded), None);
        let filtered = GraphqlClient::extract_transitions(
            std::slice::from_ref(&decoded),
            Some(Id::fixture("wf-1")),
        );
        let empty = GraphqlClient::extract_transitions(&[decoded], Some(Id::fixture("wf-9")));

        assert_eq!(all.len(), 1);
        assert_eq!(filtered.len(), 1);
        assert!(empty.is_empty());
    }

    #[tokio::test]
    async fn workflow_create_and_linear_steps_round_trip() {
        let gql = MockGql::start().await;
        let wf_id: WorkflowId = Id::fixture("wf-1");
        assert!(
            gql.client()
                .create_workflow(CreateWorkflowOptions::new("   ", vec![]))
                .await
                .is_err()
        );

        gql.mock_ok_once(
            "CreateStep",
            "create_workflow_step",
            json!({ "id": fid("s-1") }),
        )
        .await;
        gql.mock_ok_once(
            "CreateStep",
            "create_workflow_step",
            json!({ "id": fid("s-2") }),
        )
        .await;
        gql.mock_ok_table(&[
            (
                "CreateWorkflow",
                "create_workflow",
                json!({ "id": fid("wf-1") }),
            ),
            (
                "SyncStepTransitions",
                "sync_step_transitions",
                json!({ "id": fid("s-1") }),
            ),
            (
                "UpdateWorkflow",
                "update_workflow",
                json!({ "id": fid("wf-1") }),
            ),
        ])
        .await;

        let create = CreateWorkflowOptions::new(
            "Delivery",
            vec![
                WorkflowStepInput {
                    name: "Plan".into(),
                    model: "sonnet".into(),
                },
                WorkflowStepInput {
                    name: "Ship".into(),
                    model: "opus".into(),
                },
            ],
        );
        assert_eq!(gql.client().create_workflow(create).await.unwrap(), wf_id);
    }

    #[tokio::test]
    async fn workflow_update_assign_and_delete_round_trips() {
        let gql = MockGql::start().await;
        let (wf_id, task_id) = (Id::fixture("wf-1"), Id::fixture("task-1"));
        gql.mock_ok_table(&[
            (
                "UpdateWorkflow",
                "update_workflow",
                json!({ "id": fid("wf-1") }),
            ),
            (
                "AssignWorkflow",
                "assign_workflow",
                json!({ "id": fid("task-1"), "workflow_id": fid("wf-1"), "current_step_id": null }),
            ),
            (
                "UnassignWorkflow",
                "unassign_workflow",
                json!({ "id": fid("task-1") }),
            ),
            (
                "DeleteWorkflow",
                "delete_workflow",
                json!({ "id": fid("wf-1") }),
            ),
        ])
        .await;

        let update = UpdateWorkflowOptions {
            factory_name: Some(None),
            kanban_column: Some(Some("done".into())),
            ..Default::default()
        };
        let c = gql.client();
        c.update_workflow(wf_id, update).await.unwrap();
        assert_eq!(
            c.assign_workflow(task_id, wf_id).await.unwrap().workflow_id,
            wf_id
        );
        c.unassign_workflow(task_id).await.unwrap();
        c.delete_workflow(wf_id).await.unwrap();

        let reqs = gql.requests().await;
        assert_eq!(reqs[0]["variables"]["factory_name"], Value::Null);
        assert_eq!(reqs[0]["variables"]["kanban_column"], json!("done"));
    }

    #[tokio::test]
    async fn workflow_queries_transitions_and_pipeline_summary() {
        let gql = MockGql::start().await;
        let (wf1, wf2) = (Id::fixture("wf-1"), Id::fixture("wf-2"));
        let mut wf = workflow_json("wf-1", "Main");
        wf["transitions"] = json!([{ "id": fid("tr-1"), "to_workflow_id": fid("wf-2"), "target_step_id": null, "label": "next" }]);
        wf["workflow_steps"] = json!([
            { "id": fid("s-1"), "name": "Todo", "step_type": "llm_inference", "step_order": 0 },
            { "id": fid("s-2"), "name": "Done", "step_type": "finish", "step_order": 1 },
        ]);

        gql.mock_ok_table(&[
            ("GetWorkflow(", "workflow", wf.clone()),
            ("ListWorkflows", "workflows", json!([wf.clone()])),
            ("PipelineSummary", "pipeline_summary", json!([])),
            ("CreateWorkflowTransition", "create_workflow_transition", json!({ "id": fid("tr-1"), "from_workflow_id": fid("wf-1"), "to_workflow_id": fid("wf-2"), "target_step_id": null, "label": "next" })),
            ("DeleteWorkflowTransition", "delete_workflow_transition", json!({ "id": fid("tr-1") })),
        ])
        .await;
        gql.mock_raw(
            "GetWorkflowWithTasks",
            json!({ "data": { "workflow": wf, "tasks": [task_json("t-1", "Task 1")], "workflows": [] } }),
        )
        .await;

        let c = gql.client();
        assert!(c.get_pipeline_summary().await.unwrap().is_empty());
        assert_eq!(c.list_workflows().await.unwrap().len(), 1);
        assert_eq!(c.list_workflows_full().await.unwrap().len(), 1);
        assert_eq!(c.get_workflow_with_tasks(wf1).await.unwrap().tasks.len(), 1);

        let info = c
            .get_workflow_info(wf1, Some(Id::fixture("s-1")))
            .await
            .unwrap();
        assert_eq!(
            (
                info.current_step_name.as_str(),
                info.next_step_name.as_deref()
            ),
            ("Todo", Some("Done"))
        );

        c.create_workflow_transition(wf1, wf2, "next", None)
            .await
            .unwrap();
        c.delete_workflow_transition(wf1, wf2).await.unwrap();
        assert!(
            c.delete_workflow_transition(wf1, Id::fixture("missing"))
                .await
                .is_err()
        );
    }
}
