//! Where a task's active run executes, and what it waits for.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use vertebrae_core::{
    AdmissionCategory, AdmissionDiagnosis, TaskId, TaskKey, TaskRun, TaskRunId, TaskRunStatus,
};

use super::{HostRow, ResolvedPlacement};

/// A task's run that has not ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ActiveRun {
    pub id: TaskRunId,
    pub status: TaskRunStatus,
    /// Where the run executes. None before Sacrum placed it, and from a Sacrum
    /// that does not record it.
    pub runs_at: Option<ResolvedPlacement>,
    pub wait: RunWait,
}

/// What an active run waits for before its next step can start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum RunWait {
    /// It is underway or stopping.
    None,
    /// It has no step yet, and Sacrum found nothing in its way.
    Queued,
    /// It has no step yet, and this Sacrum does not record why.
    Unexplained,
    /// Sacrum could not start it at the last check.
    Blocked { blocker: StartBlocker },
}

/// Sacrum's reason for not starting a run, with names for the IDs in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StartBlocker {
    /// An open set. Decide by the category.
    pub code: String,
    pub category: AdmissionCategory,
    /// Where the run has to start. None when any eligible location will do, or
    /// when Sacrum has not looked at locations yet.
    pub expected: Option<ResolvedPlacement>,
    /// The incomplete tasks that the run waits for.
    pub tasks: Vec<BlockingTask>,
    /// What Sacrum advises, as display text.
    pub next_action: String,
    /// When false, Sacrum only checks again after an assignment changed or the
    /// task was run again.
    pub automatic_retry: bool,
    /// When Sacrum first came to this answer.
    pub since: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct BlockingTask {
    pub id: TaskId,
    pub key: Option<TaskKey>,
    /// None when the dependency was removed since Sacrum's check.
    pub title: Option<String>,
}

impl ActiveRun {
    pub(super) fn new(run: TaskRun, hosts: &[HostRow], blockers: &[BlockingTask]) -> Self {
        let has_started = run.latest_step_execution_id.is_some();

        let wait = match run.admission_diagnosis {
            _ if run.status == TaskRunStatus::Stopping => RunWait::None,
            Some(Some(diagnosis)) => RunWait::Blocked {
                blocker: StartBlocker::new(*diagnosis, hosts, blockers),
            },
            _ if has_started => RunWait::None,
            Some(None) => RunWait::Queued,
            None => RunWait::Unexplained,
        };

        Self {
            id: run.id,
            status: run.status,
            runs_at: ResolvedPlacement::find(hosts, run.actual_daemon_id, run.actual_location_id),
            wait,
        }
    }
}

impl StartBlocker {
    fn new(diagnosis: AdmissionDiagnosis, hosts: &[HostRow], blockers: &[BlockingTask]) -> Self {
        let tasks = diagnosis
            .blocker_task_ids
            .into_iter()
            .map(|id| {
                let known = blockers.iter().find(|blocker| blocker.id == id);
                known.cloned().unwrap_or(BlockingTask {
                    id,
                    key: None,
                    title: None,
                })
            })
            .collect();

        Self {
            code: diagnosis.code,
            category: diagnosis.category,
            expected: ResolvedPlacement::find(
                hosts,
                diagnosis.expected_daemon_id,
                diagnosis.expected_location_id,
            ),
            tasks,
            next_action: diagnosis.next_action,
            automatic_retry: diagnosis.automatic_retry,
            since: diagnosis.recorded_at,
        }
    }
}

#[cfg(test)]
mod tests;
