//! GUI-only data transfer types for Tauri commands.
//!
//! Domain models come straight from `vertebrae_core` (exported to TypeScript
//! through its `specta` feature); this module holds the request, view and
//! aggregate shapes that exist only at the GUI boundary.

use serde::{Deserialize, Serialize};
use vertebrae_core::{Level, SessionDirective, StepHarness, StepType, Task, Workflow};

pub mod daemon;
pub use daemon::*;

/// Current Sacrum settings state for GUI onboarding.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct SacrumConfigStatus {
    /// Shared config.toml path, when the platform exposes a config directory.
    pub config_path: Option<String>,
    /// Whether config.toml exists on disk.
    pub config_exists: bool,
    /// Sacrum URL used by GUI onboarding.
    pub url: String,
    /// Whether a non-empty API token is configured.
    pub has_token: bool,
}

/// Result returned after GUI-native project initialization.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct InitializeProjectResult {
    /// Project slug registered in config.toml.
    pub slug: String,
    /// Sacrum project ID.
    pub project_id: String,
    /// Display name used for the Sacrum project.
    pub project_name: String,
    /// Canonical local project path.
    pub path: String,
    /// Whether this call created the project on Sacrum.
    pub project_created: bool,
}

/// Task tree node for hierarchical views
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct TaskTreeNode {
    /// The task
    pub task: Task,
    /// Whether this task has incomplete blockers
    pub has_blockers: bool,
    /// Number of incomplete blockers
    pub blocker_count: u32,
    /// Child nodes
    pub children: Vec<TaskTreeNode>,
}

/// Filter options for listing tasks
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct TaskFilterOptions {
    /// Filter by step names (OR semantics) - workflow step names
    pub step_names: Option<Vec<String>>,
    /// Filter by levels (OR semantics)
    pub levels: Option<Vec<Level>>,
    /// Filter by tags (OR semantics)
    pub tags: Option<Vec<String>>,
    /// Show only root items (no parent)
    pub root_only: Option<bool>,
    /// Show only children of a specific task
    pub children_of: Option<String>,
    /// Search text in title and description
    pub search: Option<String>,
    /// Filter by workflow_id (tasks assigned to a specific workflow)
    pub workflow_id: Option<String>,
    /// Filter by current_step_id (tasks currently sitting at a specific step)
    pub step_id: Option<String>,
}

impl From<TaskFilterOptions> for vertebrae_core::TaskFilter {
    fn from(opts: TaskFilterOptions) -> Self {
        let mut filter = vertebrae_core::TaskFilter::new();

        for step_name in opts.step_names.unwrap_or_default() {
            filter = filter.with_step_name(step_name);
        }

        for level in opts.levels.unwrap_or_default() {
            filter = filter.with_level(level);
        }

        if let Some(tags) = opts.tags {
            filter = filter.with_tags(tags);
        }

        if opts.root_only.unwrap_or(false) {
            filter = filter.root_only();
        }

        if let Some(parent_id) = opts.children_of {
            filter = filter.children_of(parent_id);
        }

        if let Some(search) = opts.search {
            filter = filter.with_search(search);
        }

        if let Some(workflow_id) = opts.workflow_id {
            filter = filter.with_workflow_id(workflow_id);
        }

        if let Some(step_id) = opts.step_id {
            filter = filter.with_step_id(step_id);
        }

        filter
    }
}

/// Options for updating a task - allows updating multiple fields at once
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct UpdateTaskOptions {
    /// New title (if provided)
    pub title: Option<String>,
    /// New description (if provided, null clears it)
    pub description: Option<Option<String>>,
    /// New priority (if provided, null clears it)
    pub priority: Option<Option<String>>,
    /// Tags to add
    #[serde(default)]
    pub add_tags: Vec<String>,
    /// Tags to remove
    #[serde(default)]
    pub remove_tags: Vec<String>,
    /// New task level (epic, ticket, task)
    pub level: Option<String>,
    /// Whether the task is archived
    pub archived: Option<bool>,
    /// Worktree path (if provided, null clears it)
    pub worktree: Option<Option<String>>,
}

// ============================================================================
// Workflow Types
// ============================================================================

/// Options for updating a workflow from the GUI.
///
/// Only fields that are Some will be updated.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct UpdateWorkflowOptions {
    pub workflow_id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub order: Option<i32>,
    pub is_default: Option<bool>,
    pub kanban_column: Option<String>,
    pub factory_name: Option<String>,
    pub clear_factory_name: bool,
}

impl From<UpdateWorkflowOptions> for vertebrae_core::UpdateWorkflowOptions {
    fn from(opts: UpdateWorkflowOptions) -> Self {
        let mut update = vertebrae_core::UpdateWorkflowOptions::new();
        if let Some(name) = opts.name {
            update = update.with_name(name);
        }
        if let Some(description) = opts.description {
            update = update.with_description(description);
        }
        if let Some(order) = opts.order {
            update = update.with_order(order);
        }
        if let Some(is_default) = opts.is_default {
            update = update.with_is_default(is_default);
        }
        if let Some(kanban_column) = opts.kanban_column {
            update = update.with_kanban_column(kanban_column);
        }
        if let Some(factory_name) = opts.factory_name {
            update = update.with_factory_name(factory_name);
        } else if opts.clear_factory_name {
            update = update.clear_factory_name();
        }
        update
    }
}

/// Workflow with its associated tasks
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct WorkflowWithTasks {
    /// The workflow itself
    pub workflow: Workflow,
    /// Tasks associated with this workflow
    pub tasks: Vec<Task>,
}

/// Workflow transition with its endpoint workflow names, for the GUI.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct WorkflowTransitionDetails {
    /// Transition ID (string form)
    pub id: Option<String>,
    /// Source workflow ID
    pub from_workflow_id: String,
    /// Source workflow name
    pub from_workflow_name: String,
    /// Target workflow ID
    pub to_workflow_id: String,
    /// Target workflow name
    pub to_workflow_name: String,
    /// Human-readable label for this transition
    pub label: String,
    /// Optional target step ID in the destination workflow
    pub target_step_id: Option<String>,
}

// ============================================================================
// Execution Types
// ============================================================================

/// StopRun command input. Provide either `task_run_id` or `task_id`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct StopRunRequest {
    pub task_run_id: Option<String>,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDecisionBehavior {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ResolvePermissionRequestInput {
    pub request_id: String,
    pub behavior: PermissionDecisionBehavior,
    pub message: Option<String>,
    pub updated_input: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResolvePermissionRequestErrorKind {
    Unavailable,
    NotFound,
    Invalid,
    Internal,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
pub struct ResolvePermissionRequestError {
    pub kind: ResolvePermissionRequestErrorKind,
    pub message: String,
}

// ============================================================================
// Pipeline Types
// ============================================================================

/// Per-step task counts grouped by hierarchy level — direct mirror of the
/// Sacrum `pipeline_summary.workflow_steps[].task_counts` field.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct PipelineTaskCounts {
    pub epic: i32,
    pub ticket: i32,
    pub task: i32,
}

/// Per-step pipeline counts grouped by hierarchy level plus active TaskRun
/// count.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct PipelineStepCounts {
    pub epic: i32,
    pub ticket: i32,
    pub task: i32,
    pub active: i32,
}

/// Workflow step entry in the pipeline summary payload, including the
/// resolver-computed `pipeline_counts`/`active_count` aggregates and the
/// preloaded list of intra-workflow `transitions_to` step IDs.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct PipelineStep {
    pub id: String,
    pub name: String,
    pub workflow_id: String,
    pub goal: Option<String>,
    pub step_order: i32,
    pub step_type: Option<String>,
    /// IDs of the steps that this step transitions into within the same workflow.
    pub transitions_to: Vec<String>,
    /// Session directives on those transitions, keyed by destination step id.
    pub transition_sessions: std::collections::BTreeMap<String, SessionDirective>,
    /// Per-level task counts for tasks currently parked at this step.
    pub task_counts: PipelineTaskCounts,
    /// Canonical per-step counts from Sacrum, including active TaskRun count.
    pub pipeline_counts: PipelineStepCounts,
    /// Number of active TaskRuns for tasks currently parked at this step.
    pub active_count: i32,
}

/// Inter-workflow transition entry returned by `pipeline_summary`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct PipelineWorkflowTransition {
    pub id: String,
    pub from_workflow_id: String,
    pub to_workflow_id: String,
    pub target_step_id: Option<String>,
    pub label: String,
}

/// Single workflow entry in the pipeline summary payload, with its preloaded
/// steps (carrying aggregates) and outbound inter-workflow transitions.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct PipelineWorkflow {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub initial_step_id: Option<String>,
    pub kanban_column: Option<String>,
    pub factory_name: Option<String>,
    pub is_default: bool,
    pub display_order: i32,
    pub workflow_steps: Vec<PipelineStep>,
    pub transitions: Vec<PipelineWorkflowTransition>,
}

/// Full pipeline summary payload returned by `get_pipeline_summary`.
///
/// One `PipelineWorkflow` per workflow in the project. There is intentionally
/// no top-level flat task index — the GUI refreshes this authoritative
/// aggregate payload from Sacrum websocket events.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct PipelineSummary {
    pub workflows: Vec<PipelineWorkflow>,
}

impl From<vertebrae_sacrum_client::PipelineWorkflowResponse> for PipelineWorkflow {
    fn from(wf: vertebrae_sacrum_client::PipelineWorkflowResponse) -> Self {
        let workflow_steps = wf
            .workflow_steps
            .into_iter()
            .map(PipelineStep::from)
            .collect();
        let transitions = wf
            .transitions
            .into_iter()
            .map(PipelineWorkflowTransition::from)
            .collect();
        PipelineWorkflow {
            id: wf.id,
            name: wf.name,
            description: wf.description,
            initial_step_id: wf.initial_step_id,
            kanban_column: wf.kanban_column,
            factory_name: wf.factory_name,
            is_default: wf.is_default.unwrap_or(false),
            display_order: wf.display_order.unwrap_or(0),
            workflow_steps,
            transitions,
        }
    }
}

impl From<vertebrae_sacrum_client::PipelineStepResponse> for PipelineStep {
    fn from(step: vertebrae_sacrum_client::PipelineStepResponse) -> Self {
        let transitions_to = step
            .transitions
            .iter()
            .map(|t| t.to_step_id.clone())
            .collect();
        let transition_sessions = step
            .transitions
            .iter()
            .filter_map(|t| {
                t.session
                    .clone()
                    .map(|session| (t.to_step_id.clone(), session))
            })
            .collect();
        let task_counts = step.effective_task_counts();
        let active_count = step.effective_active_count();
        PipelineStep {
            id: step.id,
            name: step.name,
            workflow_id: step.workflow_id,
            goal: step.goal,
            step_order: step.step_order,
            step_type: step.step_type,
            transitions_to,
            transition_sessions,
            task_counts: PipelineTaskCounts {
                epic: task_counts.epic,
                ticket: task_counts.ticket,
                task: task_counts.task,
            },
            pipeline_counts: PipelineStepCounts {
                epic: task_counts.epic,
                ticket: task_counts.ticket,
                task: task_counts.task,
                active: active_count,
            },
            active_count,
        }
    }
}

impl From<vertebrae_sacrum_client::PipelineWorkflowTransitionResponse>
    for PipelineWorkflowTransition
{
    fn from(t: vertebrae_sacrum_client::PipelineWorkflowTransitionResponse) -> Self {
        PipelineWorkflowTransition {
            id: t.id,
            from_workflow_id: t.from_workflow_id,
            to_workflow_id: t.to_workflow_id,
            target_step_id: t.target_step_id,
            label: t.label.unwrap_or_default(),
        }
    }
}

/// Options for creating a workflow step.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct CreateStepOptions {
    pub workflow_id: String,
    pub name: String,
    pub goal: Option<String>,
    pub order: i32,
    pub transitions_to: Vec<String>,
    #[serde(default)]
    pub step_type: StepType,
    /// Runtime harness to select; omission preserves Sacrum's default.
    #[serde(default)]
    pub harness: Option<StepHarness>,
    /// Config fields declared by `step_type` (snake_case keys; `agent_config`
    /// uses the core `AgentConfig` shape). Omitted fields take the type's
    /// defaults; must be null for stop and finish steps.
    #[serde(default)]
    pub config: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub persistence_options: Option<serde_json::Value>,
}

impl CreateStepOptions {
    /// Build the core step, rejecting config fields the type does not declare.
    pub fn into_step(self) -> Result<vertebrae_core::Step, vertebrae_core::ServiceError> {
        let mut step = vertebrae_core::Step::new(&self.name, self.workflow_id)
            .with_step_type(self.step_type)
            .with_order(self.order)
            .with_transitions_to(
                self.transitions_to
                    .iter()
                    .map(|id| id.to_lowercase())
                    .collect(),
            );
        if let Some(harness) = self.harness {
            step = step.with_harness(harness);
        }
        if let Some(goal) = self.goal {
            step = step.with_goal(&goal);
        }
        if let Some(options) = self.persistence_options {
            step = step.with_persistence_options(options);
        }
        if let Some(config) = self.config {
            vertebrae_core::apply_config_patch(&mut step, &config)?;
        }
        Ok(step)
    }
}

/// Options for updating a workflow step. A step's type cannot change.
/// Only fields that are Some will be updated. `config` is a partial patch:
/// only its keys are written, and a null value clears that field.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct UpdateStepOptions {
    pub step_id: String,
    pub name: Option<String>,
    pub goal: Option<String>,
    pub harness: Option<StepHarness>,
    #[serde(default)]
    pub config: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub persistence_options: Option<serde_json::Value>,
    #[serde(default)]
    pub clear_persistence_options: bool,
    pub order: Option<i32>,
    pub transitions_to: Option<Vec<String>>,
}

impl From<UpdateStepOptions> for vertebrae_core::StepUpdate {
    fn from(opts: UpdateStepOptions) -> Self {
        let mut update = vertebrae_core::StepUpdate::new();
        if let Some(name) = opts.name {
            update = update.with_name(&name);
        }
        if let Some(goal) = opts.goal {
            update = update.with_goal(&goal);
        }
        if let Some(harness) = opts.harness {
            update = update.with_harness(harness);
        }
        update.config = opts.config;
        if let Some(order) = opts.order {
            update = update.with_order(order);
        }
        if opts.clear_persistence_options {
            update = update.with_persistence_options(None);
        } else if let Some(persistence_options) = opts.persistence_options {
            update = update.with_persistence_options(Some(persistence_options));
        }
        if let Some(transitions) = opts.transitions_to {
            let transition_ids: Vec<String> =
                transitions.iter().map(|id| id.to_lowercase()).collect();
            update = update.with_transitions_to(transition_ids);
        }
        update
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_filter_from_gui_empty() {
        let gui_filter = TaskFilterOptions::default();
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert!(core_filter.levels.is_empty());
        assert!(core_filter.step_names.is_empty());
        assert!(!core_filter.root_only);
    }

    #[test]
    fn task_filter_from_gui_with_levels() {
        let gui_filter = TaskFilterOptions {
            levels: Some(vec![Level::Epic, Level::Task]),
            ..Default::default()
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert_eq!(core_filter.levels.len(), 2);
        assert!(core_filter.levels.contains(&vertebrae_core::Level::Epic));
        assert!(core_filter.levels.contains(&vertebrae_core::Level::Task));
    }

    #[test]
    fn task_filter_from_gui_with_statuses() {
        let gui_filter = TaskFilterOptions {
            step_names: Some(vec!["in_progress".to_string(), "done".to_string()]),
            ..Default::default()
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert_eq!(core_filter.step_names, vec!["in_progress", "done"]);
    }

    #[test]
    fn task_filter_from_gui_with_tags() {
        let gui_filter = TaskFilterOptions {
            tags: Some(vec!["rust".to_string(), "cli".to_string()]),
            ..Default::default()
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert_eq!(core_filter.tags, vec!["rust", "cli"]);
    }

    #[test]
    fn task_filter_from_gui_root_only() {
        let gui_filter = TaskFilterOptions {
            root_only: Some(true),
            ..Default::default()
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert!(core_filter.root_only);
    }

    #[test]
    fn task_filter_from_gui_children_of() {
        let gui_filter = TaskFilterOptions {
            children_of: Some("parent123".to_string()),
            ..Default::default()
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert_eq!(core_filter.children_of, Some("parent123".to_string()));
    }

    #[test]
    fn task_filter_from_gui_with_search() {
        let gui_filter = TaskFilterOptions {
            search: Some("authentication".to_string()),
            ..Default::default()
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert_eq!(core_filter.search, Some("authentication".to_string()));
    }

    #[test]
    fn task_filter_from_gui_with_workflow_id() {
        let gui_filter = TaskFilterOptions {
            workflow_id: Some("wf123".to_string()),
            ..Default::default()
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert_eq!(core_filter.workflow_id, Some("wf123".to_string()));
    }

    #[test]
    fn task_filter_from_gui_with_step_id() {
        let gui_filter = TaskFilterOptions {
            step_id: Some("step-abc".to_string()),
            ..Default::default()
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert_eq!(core_filter.step_id, Some("step-abc".to_string()));
    }

    #[test]
    fn task_filter_from_gui_complex() {
        let gui_filter = TaskFilterOptions {
            levels: Some(vec![Level::Epic]),
            step_names: Some(vec!["in_progress".to_string()]),
            tags: Some(vec!["urgent".to_string()]),
            root_only: Some(true),
            search: Some("auth".to_string()),
            children_of: None,
            workflow_id: Some("wf1".to_string()),
            step_id: Some("step-1".to_string()),
        };
        let core_filter = vertebrae_core::TaskFilter::from(gui_filter);
        assert_eq!(core_filter.levels.len(), 1);
        assert_eq!(core_filter.step_names.len(), 1);
        assert_eq!(core_filter.tags.len(), 1);
        assert!(core_filter.root_only);
        assert_eq!(core_filter.search, Some("auth".to_string()));
        assert_eq!(core_filter.workflow_id, Some("wf1".to_string()));
        assert_eq!(core_filter.step_id, Some("step-1".to_string()));
    }

    #[test]
    fn create_step_options_reject_undeclared_config_fields() {
        let options = |step_type: StepType, config: serde_json::Value| CreateStepOptions {
            workflow_id: "wf-1".to_string(),
            name: "Step".to_string(),
            goal: None,
            order: 0,
            transitions_to: vec![],
            step_type,
            harness: None,
            config: config.as_object().cloned(),
            persistence_options: None,
        };

        let step = options(
            StepType::Route,
            serde_json::json!({"route_config": {"version": 1}}),
        )
        .into_step()
        .unwrap();
        assert_eq!(
            step.route_config(),
            Some(&serde_json::json!({"version": 1}))
        );

        let error = options(StepType::Route, serde_json::json!({"prompt": "x"}))
            .into_step()
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("$.prompt: is not supported for route steps"));

        let error = options(StepType::Finish, serde_json::json!({"prompt": "x"}))
            .into_step()
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("config: must be null for finish steps"));
    }

    #[test]
    fn step_harness_options_reach_the_core_step_and_update() {
        for (harness, wire) in [
            (StepHarness::Claude, "claude"),
            (StepHarness::Codex, "codex"),
            (StepHarness::Typesafe, "typesafe"),
            (StepHarness::Acp, "acp"),
        ] {
            assert_eq!(serde_json::to_value(harness).unwrap(), wire);

            let mut create = CreateStepOptions {
                workflow_id: "wf-1".into(),
                name: "Step".into(),
                goal: None,
                order: 0,
                transitions_to: vec![],
                step_type: StepType::LlmInference,
                harness: Some(harness),
                config: Some(serde_json::Map::new()),
                persistence_options: None,
            };
            assert_eq!(create.clone().into_step().unwrap().harness, Some(harness));

            let update: vertebrae_core::StepUpdate = UpdateStepOptions {
                step_id: "step-1".into(),
                name: None,
                goal: None,
                harness: Some(harness),
                config: None,
                persistence_options: None,
                clear_persistence_options: false,
                order: None,
                transitions_to: None,
            }
            .into();
            assert_eq!(update.harness, Some(harness));

            create.harness = None;
            assert_eq!(create.into_step().unwrap().harness, None);
        }
    }

    #[test]
    fn update_step_options_forward_the_config_patch() {
        let update: vertebrae_core::StepUpdate = UpdateStepOptions {
            step_id: "step-1".to_string(),
            name: None,
            goal: None,
            harness: None,
            config: serde_json::json!({"prompt": null, "skills": ["s"]})
                .as_object()
                .cloned(),
            persistence_options: None,
            clear_persistence_options: false,
            order: None,
            transitions_to: None,
        }
        .into();
        assert_eq!(
            serde_json::Value::Object(update.config.unwrap()),
            serde_json::json!({"prompt": null, "skills": ["s"]})
        );
    }

    #[test]
    fn update_step_options_sets_and_clears_persistence_options() {
        let options = |persistence_options, clear_persistence_options| UpdateStepOptions {
            step_id: "step".to_string(),
            name: None,
            goal: None,
            harness: None,
            config: None,
            persistence_options,
            clear_persistence_options,
            order: None,
            transitions_to: None,
        };

        let configured: vertebrae_core::StepUpdate = options(
            Some(serde_json::json!({ "artifact": { "logical_name": "result" } })),
            false,
        )
        .into();
        assert_eq!(
            configured.persistence_options,
            Some(Some(serde_json::json!({
                "artifact": { "logical_name": "result" }
            })))
        );
        assert!(configured.config.is_none());

        let cleared: vertebrae_core::StepUpdate = options(None, true).into();
        assert_eq!(cleared.persistence_options, Some(None));
    }

    #[test]
    fn pipeline_steps_carry_transition_session_directives_by_destination() {
        let expected = SessionDirective {
            mode: vertebrae_core::SessionMode::Resume,
            step_id: Some("draft".to_string()),
        };
        let pipeline: vertebrae_sacrum_client::PipelineStepResponse =
            serde_json::from_value(serde_json::json!({
                "id": "draft", "name": "Draft", "workflow_id": "wf1",
                "transitions": [
                    {"id": "t1", "from_step_id": "draft", "to_step_id": "revise",
                     "session": {"mode": "resume", "step_id": "draft"}},
                    {"id": "t2", "from_step_id": "draft", "to_step_id": "done"}
                ]
            }))
            .unwrap();
        let pipeline = PipelineStep::from(pipeline);
        assert_eq!(pipeline.transitions_to, vec!["revise", "done"]);
        assert_eq!(pipeline.transition_sessions.len(), 1);
        assert_eq!(pipeline.transition_sessions.get("revise"), Some(&expected));
    }
}
