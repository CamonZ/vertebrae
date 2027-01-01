//! Where commits that locations reported stand against the integration branch.
//!
//! The daemon of the machine that asks fetches the branch and compares. What
//! went wrong there is told as a code only: causes can name local paths.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::id::ProjectId;

/// The commits of one project to compare.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectRevisions {
    pub project_id: ProjectId,
    pub revisions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectFreshness {
    pub project_id: ProjectId,
    pub target: TargetObservation,
}

/// What is known of a project's integration branch. The remote had `revision`
/// at `fetched_at` or later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum TargetObservation {
    Fetched {
        branch: String,
        revision: String,
        fetched_at: DateTime<Utc>,
        compared: Vec<ComparedRevision>,
    },
    Unknown {
        reason: TargetUnknown,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum TargetUnknown {
    /// The asking machine has no checkout of the project to compare in.
    NoCheckout,
    /// That checkout does not tell which branch is the target.
    NoTarget,
    FetchFailed,
    /// The fetch is still running.
    Pending,
    /// For clients: the daemon gave no answer.
    DaemonUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ComparedRevision {
    pub revision: String,
    pub relation: RevisionRelation,
}

/// How a commit relates to the fetched target, in numbers of commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum RevisionRelation {
    Equal,
    Ahead {
        ahead: u32,
    },
    Behind {
        behind: u32,
    },
    Diverged {
        ahead: u32,
        behind: u32,
    },
    /// The asking machine's checkout does not have the commit.
    NotFound,
    /// The two could not be compared.
    Unknown,
}
