use crate::{
    Artifact, ArtifactId, CreateArtifactInput, GetArtifactByLogicalNameInput, ServiceResult,
    UpdateArtifactInput,
};

#[async_trait::async_trait]
pub trait ArtifactStore: Send + Sync {
    async fn create_artifact(&self, input: CreateArtifactInput) -> ServiceResult<Artifact>;

    async fn find_artifact_by_logical_name(
        &self,
        input: GetArtifactByLogicalNameInput,
    ) -> ServiceResult<Option<Artifact>>;

    async fn update_artifact(
        &self,
        id: ArtifactId,
        input: UpdateArtifactInput,
    ) -> ServiceResult<Artifact>;
}
