//! Artifact service trait for artifact files and their attachment context.
//!
//! This module defines the transport-independent contract used by the CLI,
//! GUI, and backend clients. Root reads are user-scoped in Sacrum, while
//! attachment-context operations establish a project and subject scope.

use crate::error::{ServiceError, ServiceResult};
use crate::id::{ArtifactId, TaskId};
use crate::models::{
    Artifact, ArtifactLinkMetadata, CreateArtifactInput, GetArtifactByLogicalNameInput,
    UpdateArtifactInput,
};
use async_trait::async_trait;

/// Service trait for artifact CRUD operations.
///
/// Implementations apply active-project scope only to operations that accept
/// it. [`Self::get_artifact`] is user-scoped and must not fabricate ownership.
#[async_trait]
pub trait ArtifactService: Send + Sync {
    /// Create an artifact in the active project.
    async fn create_artifact(&self, input: CreateArtifactInput) -> ServiceResult<Artifact>;

    /// List artifacts in the active project without truncation.
    async fn list_artifacts(&self) -> ServiceResult<Vec<Artifact>>;

    /// List artifacts attached to a task in the active project without truncation.
    ///
    /// The returned artifact projections include the attachment's logical name
    /// and metadata when Sacrum loads them through `Task.artifacts`.
    async fn list_task_artifacts(&self, task_id: TaskId) -> ServiceResult<Vec<Artifact>>;

    /// Get an artifact by ID within the caller's user scope.
    async fn get_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact>;

    /// Get an attachment by its subject-local logical name in the active project.
    async fn get_artifact_by_logical_name(
        &self,
        input: GetArtifactByLogicalNameInput,
    ) -> ServiceResult<Artifact>;

    /// Update an artifact by ID within the caller's user scope.
    async fn update_artifact(
        &self,
        id: ArtifactId,
        input: UpdateArtifactInput,
    ) -> ServiceResult<Artifact>;

    /// Delete an artifact by ID within the active project.
    async fn delete_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact>;

    /// The attachment a subject keeps under a logical name, or `None` when
    /// the subject or the name is absent.
    async fn find_artifact_by_logical_name(
        &self,
        input: GetArtifactByLogicalNameInput,
    ) -> ServiceResult<Option<Artifact>> {
        match self.get_artifact_by_logical_name(input).await {
            Ok(artifact) => Ok(Some(artifact)),
            Err(ServiceError::TaskNotFound { .. } | ServiceError::ArtifactNotFound { .. }) => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Write the one artifact a subject keeps under a logical name: replace
    /// its filename, body and metadata, or attach a new one.
    async fn put_artifact_by_logical_name(
        &self,
        address: GetArtifactByLogicalNameInput,
        filename: String,
        body: String,
        metadata: ArtifactLinkMetadata,
    ) -> ServiceResult<Artifact> {
        match self.find_artifact_by_logical_name(address.clone()).await? {
            Some(existing) => {
                self.update_artifact(
                    existing.id,
                    UpdateArtifactInput::new()
                        .with_filename(filename)
                        .with_body(body)
                        .with_metadata(metadata),
                )
                .await
            }
            None => {
                self.create_artifact(
                    CreateArtifactInput::new(filename, body)
                        .with_subject(address.subject_type, address.subject_id)
                        .with_logical_name(address.logical_name)
                        .with_metadata(metadata),
                )
                .await
            }
        }
    }
}
