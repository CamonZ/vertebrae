//! Wire shape of Sacrum's `pipelineSummary` query: workflows with preloaded
//! steps, per-step aggregates and transitions. No core model covers these
//! aggregates; the GUI maps them into its pipeline view.

use serde::{Deserialize, Serialize};
use vertebrae_core::SessionDirective;

/// Per-step task counts grouped by hierarchy level.
///
/// Returned by `pipelineSummary.workflow_steps[].task_counts`. Counts only
/// include non-archived tasks whose `current_step_id` matches the step.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PipelineTaskCountsResponse {
    #[serde(default)]
    pub epic: i32,
    #[serde(default)]
    pub ticket: i32,
    #[serde(default)]
    pub task: i32,
}

/// Canonical per-step pipeline counts grouped by hierarchy level plus active
/// TaskRun-backed work.
///
/// Returned by `pipelineSummary.workflow_steps[].pipeline_counts`.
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

/// Inter-workflow transition as returned by `pipelineSummary` (preloaded).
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

/// Intra-workflow step transition as returned nested under each workflow step
/// in `pipelineSummary`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStepTransitionResponse {
    pub id: String,
    pub from_step_id: String,
    pub to_step_id: String,
    #[serde(default)]
    pub label: Option<String>,
    /// How an llm_inference destination enters its provider conversation.
    #[serde(default)]
    pub session: Option<SessionDirective>,
}

/// Workflow step entry in the `pipelineSummary` payload — includes the
/// aggregates computed by the resolver and the preloaded list of intra-workflow
/// transitions out of this step.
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
    /// Canonical active count for the pipeline view.
    ///
    /// Prefer the new `pipeline_counts.active` contract, then the convenience
    /// `active_count` alias. `running_count` is a deprecated compatibility
    /// field whose backend semantics now match active TaskRun count.
    pub fn effective_active_count(&self) -> i32 {
        self.pipeline_counts
            .as_ref()
            .map(|counts| counts.active)
            .or(self.active_count)
            .or(self.running_count)
            .unwrap_or_default()
    }

    /// Canonical per-level task counts for the pipeline view.
    ///
    /// New Sacrum payloads include these under `pipeline_counts`; older
    /// compatibility payloads only include `task_counts`.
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

/// Workflow entry in the `pipelineSummary` payload. Carries preloaded
/// `workflow_steps` (with aggregates) and inter-workflow `transitions`.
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

    const PIPELINE_SUMMARY_JSON: &str = r#"[
            {
                "id": "wf-1",
                "name": "Backlog",
                "description": null,
                "is_default": true,
                "display_order": 0,
                "metadata": null,
                "initial_step_id": "step-1",
                "kanban_column": null,
                "project_id": "proj-1",
                "inserted_at": "2026-04-25T00:00:00Z",
                "updated_at": "2026-04-25T00:00:00Z",
                "workflow_steps": [
                    {
                        "id": "step-1",
                        "name": "todo",
                        "goal": null,
                        "step_order": 0,
                        "step_type": "execute",
                        "workflow_id": "wf-1",
                        "project_id": "proj-1",
                        "inserted_at": null,
                        "updated_at": null,
                        "task_counts": { "epic": 1, "ticket": 4, "task": 9 },
                        "pipeline_counts": { "epic": 2, "ticket": 5, "task": 10, "active": 3 },
                        "active_count": 3,
                        "running_count": 3,
                        "transitions": [
                            { "id": "t-1", "from_step_id": "step-1", "to_step_id": "step-2", "label": "next",
                              "session": { "mode": "resume", "step_id": "bb43d354-33ac-52df-ba85-5c041db5603b" } }
                        ]
                    }
                ],
                "transitions": [
                    {
                        "id": "wt-1",
                        "from_workflow_id": "wf-1",
                        "to_workflow_id": "wf-2",
                        "target_step_id": "step-x",
                        "label": "promote"
                    }
                ]
            }
        ]"#;

    fn pipeline_summary() -> PipelineWorkflowResponse {
        let mut workflows: Vec<PipelineWorkflowResponse> =
            serde_json::from_str(PIPELINE_SUMMARY_JSON).unwrap();
        assert_eq!(workflows.len(), 1);
        workflows.remove(0)
    }

    #[test]
    fn test_pipeline_summary_decodes_workflow_fields() {
        let wf = pipeline_summary();
        assert_eq!(wf.id, "wf-1");
        assert_eq!(wf.name, "Backlog");
        assert_eq!(wf.is_default, Some(true));
        assert_eq!(wf.workflow_steps.len(), 1);
        let step = &wf.workflow_steps[0];
        assert_eq!(step.id, "step-1");
        assert_eq!(step.name, "todo");
        assert_eq!(step.workflow_id, "wf-1");
    }

    #[test]
    fn test_pipeline_summary_decodes_step_counts() {
        let wf = pipeline_summary();
        let step = &wf.workflow_steps[0];
        assert_eq!(
            step.task_counts,
            PipelineTaskCountsResponse {
                epic: 1,
                ticket: 4,
                task: 9,
            }
        );
        assert_eq!(
            step.pipeline_counts,
            Some(PipelineStepCountsResponse {
                epic: 2,
                ticket: 5,
                task: 10,
                active: 3,
            })
        );
        assert_eq!(step.active_count, Some(3));
        assert_eq!(step.running_count, Some(3));
        assert_eq!(
            step.effective_task_counts(),
            PipelineTaskCountsResponse {
                epic: 2,
                ticket: 5,
                task: 10,
            }
        );
        assert_eq!(step.effective_active_count(), 3);
    }

    #[test]
    fn test_pipeline_summary_decodes_step_transitions() {
        let wf = pipeline_summary();
        let transitions = &wf.workflow_steps[0].transitions;
        assert_eq!(transitions.len(), 1);
        assert_eq!(transitions[0].from_step_id, "step-1");
        assert_eq!(transitions[0].to_step_id, "step-2");
        assert_eq!(transitions[0].label.as_deref(), Some("next"));
        assert_eq!(
            transitions[0].session,
            Some(SessionDirective {
                mode: vertebrae_core::SessionMode::Resume,
                step_id: Some(vertebrae_core::Id::fixture("step-1")),
            })
        );
    }

    #[test]
    fn test_pipeline_summary_decodes_workflow_transitions() {
        let wf = pipeline_summary();
        assert_eq!(wf.transitions.len(), 1);
        let transition = &wf.transitions[0];
        assert_eq!(transition.from_workflow_id, "wf-1");
        assert_eq!(transition.to_workflow_id, "wf-2");
        assert_eq!(transition.target_step_id.as_deref(), Some("step-x"));
        assert_eq!(transition.label.as_deref(), Some("promote"));
    }

    #[test]
    fn test_pipeline_summary_step_with_zero_aggregates() {
        let json = r#"{
            "id": "step-empty",
            "name": "review",
            "step_order": 1,
            "workflow_id": "wf-1"
        }"#;

        let step: PipelineStepResponse = serde_json::from_str(json).unwrap();
        assert_eq!(step.id, "step-empty");
        assert_eq!(step.task_counts, PipelineTaskCountsResponse::default());
        assert_eq!(
            step.effective_task_counts(),
            PipelineTaskCountsResponse::default()
        );
        assert_eq!(step.task_counts.epic, 0);
        assert_eq!(step.active_count, None);
        assert_eq!(step.running_count, None);
        assert_eq!(step.effective_active_count(), 0);
        assert!(step.transitions.is_empty());
    }

    #[test]
    fn test_pipeline_summary_compat_running_count_deserialization() {
        let json = r#"{
            "id": "step-compat",
            "name": "running alias",
            "step_order": 1,
            "workflow_id": "wf-1",
            "task_counts": { "epic": 0, "ticket": 2, "task": 0 },
            "running_count": 7
        }"#;

        let step: PipelineStepResponse = serde_json::from_str(json).unwrap();
        assert_eq!(
            step.effective_task_counts(),
            PipelineTaskCountsResponse {
                epic: 0,
                ticket: 2,
                task: 0,
            }
        );
        assert_eq!(step.effective_active_count(), 7);
    }
}
