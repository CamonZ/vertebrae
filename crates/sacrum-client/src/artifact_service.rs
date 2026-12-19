use serde::Deserialize;
use serde_json::{Map, Value, json};
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{
    Artifact, ArtifactLinkMetadata, CreateArtifactInput, GetArtifactByLogicalNameInput,
    UpdateArtifactInput,
};
use vertebrae_core::{ArtifactId, ProjectId, TaskId};

use crate::client::GraphqlClient;
use crate::queries::artifacts;

#[derive(Debug, Deserialize)]
struct ArtifactsEnvelope {
    artifacts: Vec<Artifact>,
}

impl GraphqlClient {
    fn artifact_project_id(&self) -> ServiceResult<ProjectId> {
        self.project_id()
            .parse()
            .map_err(|e| ServiceError::InvalidInput(format!("invalid active project id: {e}")))
    }

    fn map_artifact(mut artifact: Artifact, known_project_id: Option<ProjectId>) -> Artifact {
        if artifact.project_id.is_none() {
            artifact.project_id = known_project_id;
        }

        artifact
    }

    fn artifact_mutation(
        operation_name: &str,
        field_name: &str,
        required: Vec<(&str, &str, Value)>,
        optional: Vec<(&str, &str, Option<Value>)>,
    ) -> (String, Value) {
        let mut declarations = Vec::new();
        let mut arguments = Vec::new();
        let mut variables = Map::new();

        for (name, ty, value) in required {
            declarations.push(format!("${name}: {ty}"));
            arguments.push(format!("{name}: ${name}"));
            variables.insert(name.to_string(), value);
        }

        for (name, ty, value) in optional {
            if let Some(value) = value {
                declarations.push(format!("${name}: {ty}"));
                arguments.push(format!("{name}: ${name}"));
                variables.insert(name.to_string(), value);
            }
        }

        let query = format!(
            "mutation {operation_name}({}) {{ {field_name}({}) {{ ...ArtifactFields }} }}",
            declarations.join(", "),
            arguments.join(", ")
        );

        (query, Value::Object(variables))
    }

    fn metadata_variable(metadata: ArtifactLinkMetadata) -> ServiceResult<Value> {
        serde_json::to_string(&metadata)
            .map(Value::String)
            .map_err(|error| ServiceError::invalid_input(error.to_string()))
    }

    fn link_optional_args(
        subject_type: Option<String>,
        subject_id: Option<String>,
        logical_name: Option<String>,
        metadata: Option<ArtifactLinkMetadata>,
    ) -> ServiceResult<Vec<(&'static str, &'static str, Option<Value>)>> {
        let subject_id = subject_id
            .as_deref()
            .map(|id| Self::validated_id(id, "artifact subject id"))
            .transpose()?;

        Ok(vec![
            ("subject_type", "String", subject_type.map(Value::String)),
            ("subject_id", "Uuid4", subject_id.map(Value::String)),
            ("logical_name", "String", logical_name.map(Value::String)),
            (
                "metadata",
                "Json",
                metadata.map(Self::metadata_variable).transpose()?,
            ),
        ])
    }

    pub async fn create_artifact(&self, input: CreateArtifactInput) -> ServiceResult<Artifact> {
        in_memory!(self, create_artifact(input));
        input
            .validate()
            .map_err(|e| ServiceError::InvalidInput(e.into()))?;

        let project_id = self.artifact_project_id()?;
        let optional = Self::link_optional_args(
            input.subject_type,
            input.subject_id,
            input.logical_name,
            input.metadata,
        )?;
        let (operation, variables) = Self::artifact_mutation(
            "CreateArtifact",
            "createArtifact",
            vec![
                ("project_id", "Uuid4!", json!(project_id)),
                ("filename", "String!", json!(input.filename)),
                ("body", "String!", json!(input.body)),
            ],
            optional,
        );

        let response: Artifact = self
            .execute_with_fragments(
                &operation,
                &[artifacts::ARTIFACT_FIELDS],
                variables,
                "createArtifact",
            )
            .await?;

        Ok(Self::map_artifact(response, Some(project_id)))
    }

    pub async fn artifact_presentations(&self) -> crate::error::SacrumClientResult<Vec<Artifact>> {
        #[derive(Deserialize)]
        struct Subject {
            artifacts: Vec<Artifact>,
        }

        #[derive(Deserialize)]
        struct TaskSubject {
            id: String,
            artifacts: Vec<Artifact>,
        }

        #[derive(Deserialize)]
        struct Presentations {
            project: Subject,
            tasks: Vec<TaskSubject>,
        }

        let query = format!(
            r#"
        query ArtifactPresentations($project_id: Uuid4!) {{
            project(id: $project_id) {{ artifacts {{ ...ArtifactFields }} }}
            tasks(project_id: $project_id, include_archived: true) {{
                id artifacts {{ ...ArtifactFields }}
            }}
        }}
        {}"#,
            artifacts::ARTIFACT_FIELDS
        );

        let mut data: Presentations = self
            .execute_compound(&query, json!({ "project_id": self.project_id() }))
            .await?;

        data.tasks.sort_by(|a, b| a.id.cmp(&b.id));
        let task_artifacts = data.tasks.into_iter().flat_map(|task| task.artifacts);

        Ok(data
            .project
            .artifacts
            .into_iter()
            .chain(task_artifacts)
            .collect())
    }

    pub async fn list_artifacts(&self) -> ServiceResult<Vec<Artifact>> {
        in_memory!(self, list_artifacts());

        let project_id = self.artifact_project_id()?;
        let envelope: ArtifactsEnvelope = self
            .execute_with_fragments(
                artifacts::LIST_ARTIFACTS,
                &[artifacts::ARTIFACT_FIELDS],
                json!({ "project_id": project_id }),
                "project",
            )
            .await?;

        Ok(envelope
            .artifacts
            .into_iter()
            .map(|artifact| Self::map_artifact(artifact, Some(project_id)))
            .collect())
    }

    pub async fn list_task_artifacts(&self, task_id: TaskId) -> ServiceResult<Vec<Artifact>> {
        in_memory!(self, list_task_artifacts(task_id));

        let envelope: ArtifactsEnvelope = self
            .execute_with_fragments(
                artifacts::LIST_TASK_ARTIFACTS,
                &[artifacts::ARTIFACT_FIELDS],
                json!({ "task_id": task_id }),
                "task",
            )
            .await?;

        let project_id = self.artifact_project_id()?;

        Ok(envelope
            .artifacts
            .into_iter()
            .map(|artifact| Self::map_artifact(artifact, Some(project_id)))
            .collect())
    }

    pub async fn get_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        in_memory!(self, get_artifact(id));

        let response: Artifact = self
            .execute_with_fragments(
                artifacts::GET_ARTIFACT,
                &[artifacts::ARTIFACT_FIELDS],
                json!({ "id": id }),
                "artifact",
            )
            .await?;

        Ok(Self::map_artifact(response, None))
    }

    pub async fn get_artifact_by_logical_name(
        &self,
        input: GetArtifactByLogicalNameInput,
    ) -> ServiceResult<Artifact> {
        in_memory!(self, get_artifact_by_logical_name(input));
        input
            .validate()
            .map_err(|e| ServiceError::InvalidInput(e.into()))?;

        let project_id = self.artifact_project_id()?;
        let subject_id = Self::validated_id(&input.subject_id, "artifact subject id")?;

        let response: Artifact = self
            .execute_with_fragments(
                artifacts::GET_ARTIFACT_BY_LOGICAL_NAME,
                &[artifacts::ARTIFACT_FIELDS],
                json!({
                    "project_id": project_id,
                    "subject_type": input.subject_type,
                    "subject_id": subject_id,
                    "logical_name": input.logical_name,
                }),
                "artifactByLogicalName",
            )
            .await?;

        Ok(Self::map_artifact(response, Some(project_id)))
    }

    pub async fn update_artifact(
        &self,
        id: ArtifactId,
        input: UpdateArtifactInput,
    ) -> ServiceResult<Artifact> {
        in_memory!(self, update_artifact(id, input));
        input
            .validate()
            .map_err(|e| ServiceError::InvalidInput(e.into()))?;

        if !input.has_updates() {
            return Err(ServiceError::InvalidInput(
                "at least one artifact field must be updated".into(),
            ));
        }

        let mut optional = vec![
            ("filename", "String", input.filename.map(Value::String)),
            ("body", "String", input.body.map(Value::String)),
        ];
        optional.extend(Self::link_optional_args(
            input.subject_type,
            input.subject_id,
            input.logical_name,
            input.metadata,
        )?);

        let (operation, variables) = Self::artifact_mutation(
            "UpdateArtifact",
            "updateArtifact",
            vec![("id", "Uuid4!", json!(id))],
            optional,
        );

        let response: Artifact = self
            .execute_with_fragments(
                &operation,
                &[artifacts::ARTIFACT_FIELDS],
                variables,
                "updateArtifact",
            )
            .await?;

        Ok(Self::map_artifact(response, None))
    }

    pub async fn delete_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        in_memory!(self, delete_artifact(id));

        let response: Artifact = self
            .execute_with_fragments(
                artifacts::DELETE_ARTIFACT,
                &[artifacts::ARTIFACT_FIELDS],
                json!({ "id": id }),
                "deleteArtifact",
            )
            .await?;

        Ok(Self::map_artifact(response, None))
    }

    pub async fn find_artifact_by_logical_name(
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

    pub async fn put_artifact_by_logical_name(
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

#[async_trait::async_trait]
impl vertebrae_core::ArtifactStore for GraphqlClient {
    async fn create_artifact(&self, input: CreateArtifactInput) -> ServiceResult<Artifact> {
        self.create_artifact(input).await
    }

    async fn find_artifact_by_logical_name(
        &self,
        input: GetArtifactByLogicalNameInput,
    ) -> ServiceResult<Option<Artifact>> {
        self.find_artifact_by_logical_name(input).await
    }

    async fn update_artifact(
        &self,
        id: ArtifactId,
        input: UpdateArtifactInput,
    ) -> ServiceResult<Artifact> {
        self.update_artifact(id, input).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_harness::MockGql;
    use vertebrae_core::{Id, fixture_id as fid};

    fn test_meta() -> ArtifactLinkMetadata {
        ArtifactLinkMetadata::new("markdown", "markdown", "agent", "document")
    }

    fn artifact_json(id: &str, with_project: bool) -> Value {
        json!({
            "id": fid(id),
            "project_id": if with_project { json!(fid("test-project")) } else { Value::Null },
            "filename": "report.md",
            "body": "hello",
            "subject_type": "task",
            "subject_id": fid("task-1"),
            "logical_name": "review",
            "metadata": {
                "version": 1,
                "content_kind": "markdown",
                "format": "markdown",
                "origin": "agent",
                "presentation": "document",
                "extensions": {},
            },
            "inserted_at": "2026-12-13T10:00:00Z",
            "updated_at": "2026-12-13T10:00:00Z",
        })
    }

    #[tokio::test]
    async fn create_and_update_encode_metadata_as_json_scalar_string() {
        let gql = MockGql::start().await;
        let meta = test_meta();

        gql.mock_ok(
            "CreateArtifact",
            "createArtifact",
            artifact_json("art-1", false),
        )
        .await;
        let created = gql
            .client()
            .create_artifact(
                CreateArtifactInput::new("report.md", "hello").with_metadata(meta.clone()),
            )
            .await
            .unwrap();
        assert_eq!(created.project_id, Some(Id::fixture("test-project")));

        gql.mock_ok(
            "UpdateArtifact",
            "updateArtifact",
            artifact_json("art-1", false),
        )
        .await;
        gql.client()
            .update_artifact(
                Id::fixture("art-1"),
                UpdateArtifactInput::new().with_metadata(meta),
            )
            .await
            .unwrap();

        let reqs = gql.requests().await;
        assert!(reqs[0]["variables"]["metadata"].is_string());
        assert!(reqs[1]["variables"]["metadata"].is_string());
    }

    #[tokio::test]
    async fn list_get_and_delete_preserve_project_scope() {
        let gql = MockGql::start().await;
        gql.mock_ok_table(&[
            (
                "ListArtifacts",
                "project",
                json!({ "artifacts": [artifact_json("art-1", false)] }),
            ),
            (
                "ListTaskArtifacts",
                "task",
                json!({ "artifacts": [artifact_json("art-2", false)] }),
            ),
            ("GetArtifact", "artifact", artifact_json("art-1", false)),
            (
                "DeleteArtifact",
                "deleteArtifact",
                artifact_json("art-1", false),
            ),
        ])
        .await;

        assert_eq!(
            gql.client().list_artifacts().await.unwrap()[0].project_id,
            Some(Id::fixture("test-project"))
        );
        assert_eq!(
            gql.client()
                .list_task_artifacts(Id::fixture("task-1"))
                .await
                .unwrap()[0]
                .project_id,
            Some(Id::fixture("test-project"))
        );
        assert_eq!(
            gql.client()
                .get_artifact(Id::fixture("art-1"))
                .await
                .unwrap()
                .project_id,
            None
        );
        assert_eq!(
            gql.client()
                .delete_artifact(Id::fixture("art-1"))
                .await
                .unwrap()
                .id,
            Id::fixture("art-1")
        );
    }

    #[tokio::test]
    async fn presentations_sort_tasks_deterministically() {
        let gql = MockGql::start().await;
        gql.mock_raw(
            "ArtifactPresentations",
            json!({
                "data": {
                    "project": { "artifacts": [artifact_json("p-art", true)] },
                    "tasks": [
                        { "id": "b", "artifacts": [artifact_json("b-art", true)] },
                        { "id": "a", "artifacts": [artifact_json("a-art", true)] },
                    ],
                }
            }),
        )
        .await;

        let ids: Vec<ArtifactId> = gql
            .client()
            .artifact_presentations()
            .await
            .unwrap()
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(
            ids,
            vec![
                Id::fixture("p-art"),
                Id::fixture("a-art"),
                Id::fixture("b-art")
            ]
        );
    }

    #[tokio::test]
    async fn logical_name_find_put_and_empty_update_validation() {
        let gql = MockGql::start().await;
        let address = GetArtifactByLogicalNameInput {
            subject_type: "task".into(),
            subject_id: fid("task-1"),
            logical_name: "review".into(),
        };

        assert!(
            gql.client()
                .update_artifact(Id::fixture("art-1"), UpdateArtifactInput::new())
                .await
                .is_err()
        );
        assert!(gql.requests().await.is_empty());

        gql.mock_error("GetArtifactByLogicalName", "not_found")
            .await;
        assert!(
            gql.client()
                .find_artifact_by_logical_name(address.clone())
                .await
                .unwrap()
                .is_none()
        );

        gql.mock_ok(
            "CreateArtifact",
            "createArtifact",
            artifact_json("art-new", true),
        )
        .await;
        let created = gql
            .client()
            .put_artifact_by_logical_name(address, "report.md".into(), "body".into(), test_meta())
            .await
            .unwrap();
        assert_eq!(created.id, Id::fixture("art-new"));
    }
}
