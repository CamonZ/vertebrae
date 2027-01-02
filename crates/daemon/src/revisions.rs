//! Which commits that tickets need can be read in the checkouts here.
//!
//! A ticket can depend on one whose work was done on another machine. Sacrum
//! starts it here only if the commits published there are proven to be here.
//! Looking for them fetches and changes nothing.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use tokio::time::Instant;
use vertebrae_core::ProjectId;
use vertebrae_sacrum_client::RequiredRevisions;

use crate::repositories::readable;

const REVISIONS_VERSION: u8 = 1;
/// The most entries Sacrum accepts.
const MAX_ENTRIES: usize = 128;
/// Outlasts two searches that fail, as one starts with each heartbeat.
const TTL: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Entry {
    project_id: ProjectId,
    revision: String,
}

/// What a search came to.
#[derive(Debug)]
pub struct ReadableRevisions {
    entries: Vec<Entry>,
    /// When the search started.
    since: Instant,
}

impl ReadableRevisions {
    /// Those of `required` that are in the checkouts of their projects.
    pub(crate) fn find(
        required: &[RequiredRevisions],
        checkouts: &HashMap<ProjectId, PathBuf>,
        since: Instant,
    ) -> Self {
        let mut ranked: Vec<(usize, Entry)> = Vec::new();
        for project in required {
            let Some(checkout) = checkouts.get(&project.project_id) else {
                continue;
            };
            if project.revisions.is_empty() {
                continue;
            }

            let found = readable(checkout, &project.origins, &project.revisions);
            let entries = found.into_iter().map(|revision| Entry {
                project_id: project.project_id,
                revision: revision.clone(),
            });
            ranked.extend(entries.enumerate());
        }

        if ranked.len() > MAX_ENTRIES {
            tracing::warn!(
                found = ranked.len(),
                "Too many commits are needed; reporting those of the latest tickets"
            );
            // The latest of every project, so that none is left out entirely.
            ranked.sort_by_key(|(rank, _)| *rank);
            ranked.truncate(MAX_ENTRIES);
        }
        let entries = ranked.into_iter().map(|(_, entry)| entry).collect();

        Self { entries, since }
    }

    /// A message of its own, because Sacrum refuses a whole message for one
    /// project it does not know. `None` once the search is too long ago.
    pub(crate) fn payload(&self) -> Option<serde_json::Value> {
        let ttl = TTL.checked_sub(self.since.elapsed())?.as_secs();

        (ttl > 0).then(|| {
            serde_json::json!({
                "revisions": {
                    "version": REVISIONS_VERSION,
                    "ttl_seconds": ttl,
                    "entries": self.entries,
                },
            })
        })
    }
}

#[cfg(test)]
mod tests;
