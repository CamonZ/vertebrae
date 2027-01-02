//! What tickets need from the tickets they depend on.

use serde::Deserialize;
use serde_json::json;
use vertebrae_core::ProjectId;

use crate::GraphqlClient;
use crate::daemon_service::{DaemonServiceError, DaemonTransport, lacks_field, map_client_error};
use crate::queries::placement_policy::LIST_REQUIRED_REVISIONS;

/// The published commits that unfinished tickets need from one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequiredRevisions {
    pub project_id: ProjectId,
    /// Where they can be: the remotes of the project's own repository and of
    /// its declared ones, as `host[:port]/path`.
    pub origins: Vec<String>,
    /// Those of the ticket completed last come first.
    pub revisions: Vec<String>,
}

#[derive(Deserialize)]
struct ProjectRow {
    id: ProjectId,
    origin: Option<String>,
    repositories: Vec<RepositoryRow>,
    required_revisions: Vec<String>,
}

#[derive(Deserialize)]
struct RepositoryRow {
    origin: String,
}

impl From<ProjectRow> for RequiredRevisions {
    fn from(row: ProjectRow) -> Self {
        let declared = row.repositories.into_iter().map(|it| it.origin);

        Self {
            project_id: row.id,
            origins: row.origin.into_iter().chain(declared).collect(),
            revisions: row.required_revisions,
        }
    }
}

impl GraphqlClient {
    /// For each of the account's projects. `None` from a Sacrum that does not
    /// know what tickets need from each other.
    pub async fn list_required_revisions(
        &self,
    ) -> Result<Option<Vec<RequiredRevisions>>, DaemonServiceError> {
        let listed = self
            .execute::<Vec<ProjectRow>>(LIST_REQUIRED_REVISIONS, json!({}), "projects")
            .await;

        match listed {
            Ok(rows) => Ok(Some(rows.into_iter().map(Into::into).collect())),
            Err(error) if lacks_field(&error, "required_revisions") => Ok(None),
            Err(error) => Err(map_client_error(error, DaemonTransport::Read)),
        }
    }
}

#[cfg(test)]
mod tests;
