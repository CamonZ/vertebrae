//! Why an active TaskRun has not been placed on a machine yet.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

use crate::id::TaskId;

/// What kind of obstacle keeps a run from starting. Decide by this; the codes
/// are an open set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum AdmissionCategory {
    /// Tasks that block this one are incomplete.
    #[serde(alias = "DEPENDENCY")]
    Dependency,
    /// Assignments disagree or name a machine that cannot be used.
    #[serde(alias = "OWNER_CONFLICT")]
    OwnerConflict,
    /// A report that the decision needs is absent, stale or does not match.
    #[serde(alias = "MISSING_EVIDENCE")]
    MissingEvidence,
    /// No suitable machine is connected and healthy.
    #[serde(alias = "HEALTH")]
    Health,
    /// Slots or requested resources are in use.
    #[serde(alias = "CAPACITY")]
    Capacity,
    /// Sacrum failed unexpectedly and logged the details.
    #[serde(alias = "INTERNAL")]
    Internal,
    /// A category that this version does not know.
    #[serde(other)]
    Unrecognized,
}

/// Sacrum's answer to why a run could not start at its last check. It belongs
/// to the run, so it exists before the run has any step execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AdmissionDiagnosis {
    pub code: String,
    pub category: AdmissionCategory,
    /// Where the task's workspace is.
    pub assigned_daemon_id: Option<Uuid>,
    pub assigned_location_id: Option<Uuid>,
    /// Where this run has to start. None when any eligible location will do,
    /// or when Sacrum has not looked at locations yet.
    pub expected_daemon_id: Option<Uuid>,
    pub expected_location_id: Option<Uuid>,
    pub pinned_location_id: Option<Uuid>,
    /// The incomplete tasks that directly block this one.
    pub blocker_task_ids: Vec<TaskId>,
    /// Advice for the operator, as display text.
    pub next_action: String,
    /// When false, Sacrum only checks again after an assignment changed or the
    /// task was run again.
    pub automatic_retry: bool,
    /// When Sacrum first came to this diagnosis.
    pub recorded_at: DateTime<Utc>,
}

/// Keeps an explicit null apart from a field that was left out.
pub(super) fn reported<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer).map(Some)
}
