use serde::{Deserialize, Serialize};
use vertebrae_core::SessionDirective;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PipelineTaskCountsResponse {
    #[serde(default)]
    pub epic: i32,
    #[serde(default)]
    pub ticket: i32,
    #[serde(default)]
    pub task: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PipelineStepCountsResponse {
    #[serde(default)]
    pub epic: i32,
    #[serde(default)]
    pub ticket: i32,
    #[serde(default)]
    pub task: i32,
    #[serde(default)]
    pub active: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineWorkflowTransitionResponse {
    pub id: String,
    pub from_workflow_id: String,
    pub to_workflow_id: String,
    #[serde(default)]
    pub target_step_id: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStepTransitionResponse {
    pub id: String,
    pub from_step_id: String,
    pub to_step_id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub session: Option<SessionDirective>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStepResponse {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub step_order: i32,
    #[serde(default)]
    pub step_type: Option<String>,
    pub workflow_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub inserted_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub task_counts: PipelineTaskCountsResponse,
    #[serde(default)]
    pub pipeline_counts: Option<PipelineStepCountsResponse>,
    #[serde(default)]
    pub active_count: Option<i32>,
    #[serde(default)]
    pub running_count: Option<i32>,
    #[serde(default)]
    pub transitions: Vec<PipelineStepTransitionResponse>,
}

impl PipelineStepResponse {
    pub fn effective_active_count(&self) -> i32 {
        self.pipeline_counts
            .as_ref()
            .map(|counts| counts.active)
            .or(self.active_count)
            .or(self.running_count)
            .unwrap_or_default()
    }

    pub fn effective_task_counts(&self) -> PipelineTaskCountsResponse {
        self.pipeline_counts
            .as_ref()
            .map(|counts| PipelineTaskCountsResponse {
                epic: counts.epic,
                ticket: counts.ticket,
                task: counts.task,
            })
            .unwrap_or_else(|| self.task_counts.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineWorkflowResponse {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub is_default: Option<bool>,
    #[serde(default)]
    pub display_order: Option<i32>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
    #[serde(default)]
    pub initial_step_id: Option<String>,
    #[serde(default)]
    pub kanban_column: Option<String>,
    #[serde(default)]
    pub factory_name: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub inserted_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub workflow_steps: Vec<PipelineStepResponse>,
    #[serde(default)]
    pub transitions: Vec<PipelineWorkflowTransitionResponse>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_summary_decodes_fields_counts_transitions_and_defaults() {
        let workflows: Vec<PipelineWorkflowResponse> = serde_json::from_str(
            r#"[{"id":"wf-1","name":"Backlog","is_default":true,"display_order":0,"initial_step_id":"step-1","project_id":"proj-1","workflow_steps":[{"id":"step-1","name":"todo","step_order":0,"step_type":"execute","workflow_id":"wf-1","task_counts":{"epic":1,"ticket":4,"task":9},"pipeline_counts":{"epic":2,"ticket":5,"task":10,"active":3},"active_count":3,"running_count":3,"transitions":[{"id":"t-1","from_step_id":"step-1","to_step_id":"step-2","label":"next","session":{"mode":"resume","step_id":"bb43d354-33ac-52df-ba85-5c041db5603b"}}]}],"transitions":[{"id":"wt-1","from_workflow_id":"wf-1","to_workflow_id":"wf-2","target_step_id":"step-x","label":"promote"}]}]"#,
        )
        .unwrap();
        let step = &workflows[0].workflow_steps[0];

        assert_eq!(workflows[0].transitions[0].to_workflow_id, "wf-2");
        assert_eq!(step.effective_active_count(), 3);
        assert_eq!(step.effective_task_counts().task, 10);
        assert_eq!(
            step.transitions[0].session,
            Some(SessionDirective {
                mode: vertebrae_core::SessionMode::Resume,
                step_id: Some(vertebrae_core::Id::fixture("step-1")),
            })
        );

        let empty: PipelineStepResponse = serde_json::from_str(
            r#"{"id":"s-0","name":"empty","step_order":1,"workflow_id":"wf-1"}"#,
        )
        .unwrap();
        assert_eq!(empty.effective_active_count(), 0);
        assert_eq!(
            empty.effective_task_counts(),
            PipelineTaskCountsResponse::default()
        );

        let compat: PipelineStepResponse = serde_json::from_str(
            r#"{"id":"s-1","name":"compat","step_order":1,"workflow_id":"wf-1","running_count":7}"#,
        )
        .unwrap();
        assert_eq!(compat.effective_active_count(), 7);
    }
}
