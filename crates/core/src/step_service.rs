//! Step service for managing first-class workflow steps
//!
//! Provides high-level operations for step management, abstracting the
//! repository layer for use by CLI and GUI.

use crate::error::ServiceResult;
use crate::id::{StepId, WorkflowId};
use crate::models::{Step, StepUpdate};
use async_trait::async_trait;

/// Trait defining step management operations
#[async_trait]
pub trait StepService: Send + Sync {
    /// Create a new step for a workflow
    async fn create_step(&self, step: &Step) -> ServiceResult<Step>;

    /// Create a step with a specific ID
    async fn create_step_with_id(&self, id: StepId, step: &Step) -> ServiceResult<Step>;

    /// Get a step by ID
    async fn get_step(&self, id: StepId) -> ServiceResult<Option<Step>>;

    /// Resolve a short ID prefix to a full step ID.
    ///
    /// If `workflow_id` is provided, resolution is scoped to that workflow
    /// (a single backend call). When `None`, the resolver falls back to a
    /// project-wide search across all workflows.
    ///
    /// Returns the full UUID string if exactly one step matches the prefix.
    async fn resolve_short_id(
        &self,
        prefix: &str,
        workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<StepId>;

    /// Check if a step exists by ID
    async fn step_exists(&self, id: StepId) -> ServiceResult<bool>;

    /// Get a step by ID
    async fn get_step_by_id(&self, id: StepId) -> ServiceResult<Option<Step>>;

    /// List all steps for a workflow
    async fn list_steps_for_workflow(&self, workflow_id: WorkflowId) -> ServiceResult<Vec<Step>>;

    async fn update_step(&self, id: StepId, updates: &StepUpdate) -> ServiceResult<WorkflowId>;

    /// Delete a step
    async fn delete_step(&self, id: StepId) -> ServiceResult<()>;

    /// Get the initial step for a workflow
    async fn get_initial_step(&self, workflow_id: WorkflowId) -> ServiceResult<Option<Step>>;

    /// Get possible transitions from a step
    async fn get_transitions(&self, step_id: StepId) -> ServiceResult<Vec<Step>>;

    /// Get the finish steps for a workflow.
    async fn get_finish_steps(&self, workflow_id: WorkflowId) -> ServiceResult<Vec<Step>>;

    /// List all steps across all workflows
    ///
    /// # Returns
    ///
    /// A vector of all steps.
    async fn list_all_steps(&self) -> ServiceResult<Vec<Step>>;
}
