use crate::client::{GraphqlClient, with_fragments};
use crate::queries::artifacts;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{
    Artifact, ArtifactLinkMetadata, CreateArtifactInput, GetArtifactByLogicalNameInput,
    UpdateArtifactInput,
};
use vertebrae_core::{ArtifactId, ProjectId, TaskId};

#[derive(Debug, Deserialize)]
struct ProjectArtifactsResponse {
    artifacts: Vec<Artifact>,
}

#[derive(Debug, Deserialize)]
struct TaskArtifactsResponse {
    artifacts: Vec<Artifact>,
}

impl GraphqlClient {
    fn artifact_project_id(&self) -> ServiceResult<ProjectId> {
        self.project_id()
            .parse()
            .map_err(|e| ServiceError::InvalidInput(format!("invalid active project id: {e}")))
    }

    fn map(mut artifact: Artifact, known_project_id: Option<ProjectId>) -> Artifact {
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

        (
            format!(
                "mutation {operation_name}({}) {{ {field_name}({}) {{ ...ArtifactFields }} }}",
                declarations.join(", "),
                arguments.join(", ")
            ),
            Value::Object(variables),
        )
    }

    /// Sacrum's `Json` GraphQL scalar accepts a JSON-encoded string as its
    /// input value, then decodes it server-side. Sending the object directly
    /// causes Absinthe to treat each metadata key as an unknown GraphQL input
    /// field.
    fn metadata_variable(metadata: vertebrae_core::ArtifactLinkMetadata) -> ServiceResult<Value> {
        serde_json::to_string(&metadata)
            .map(Value::String)
            .map_err(|error| ServiceError::invalid_input(error.to_string()))
    }

    pub async fn create_artifact(&self, input: CreateArtifactInput) -> ServiceResult<Artifact> {
        in_memory!(self, create_artifact(input));
        input
            .validate()
            .map_err(|e| ServiceError::InvalidInput(e.into()))?;
        let project_id = self.artifact_project_id()?;
        let subject_id = input
            .subject_id
            .as_deref()
            .map(|id| Self::validated_id(id, "artifact subject id"))
            .transpose()?;
        let (operation, variables) = Self::artifact_mutation(
            "CreateArtifact",
            "createArtifact",
            vec![
                ("project_id", "Uuid4!", json!(project_id)),
                ("filename", "String!", json!(input.filename)),
                ("body", "String!", json!(input.body)),
            ],
            vec![
                (
                    "subject_type",
                    "String",
                    input.subject_type.map(Value::String),
                ),
                ("subject_id", "Uuid4", subject_id.map(Value::String)),
                (
                    "logical_name",
                    "String",
                    input.logical_name.map(Value::String),
                ),
                (
                    "metadata",
                    "Json",
                    input.metadata.map(Self::metadata_variable).transpose()?,
                ),
            ],
        );
        let query = with_fragments(&operation, &[artifacts::ARTIFACT_FIELDS]);
        let response: Artifact = self
            .execute(&query, variables, "createArtifact")
            .await
            .map_err(ServiceError::from)?;
        Ok(Self::map(response, Some(self.artifact_project_id()?)))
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

        let variables = json!({ "project_id": self.project_id() });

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

        let mut data: Presentations = self.execute_compound(&query, variables).await?;

        // Presentation belongs to an attachment. Prefer the explicit project
        // projection, then task UUID order, independent of backend list ordering.
        data.tasks.sort_by(|a, b| a.id.cmp(&b.id));
        let task_artifacts = data.tasks.into_iter().flat_map(|task| task.artifacts);
        let artifacts = data.project.artifacts.into_iter().chain(task_artifacts);
        Ok(artifacts.collect())
    }

    pub async fn list_artifacts(&self) -> ServiceResult<Vec<Artifact>> {
        in_memory!(self, list_artifacts());
        let query = with_fragments(artifacts::LIST_ARTIFACTS, &[artifacts::ARTIFACT_FIELDS]);
        let project_id = self.artifact_project_id()?;
        let variables = json!({
            "project_id": project_id,
        });
        let project: ProjectArtifactsResponse = self
            .execute(&query, variables, "project")
            .await
            .map_err(ServiceError::from)?;
        Ok(project
            .artifacts
            .into_iter()
            .map(|response| Self::map(response, Some(project_id)))
            .collect())
    }

    pub async fn list_task_artifacts(&self, task_id: TaskId) -> ServiceResult<Vec<Artifact>> {
        in_memory!(self, list_task_artifacts(task_id));
        let query = with_fragments(
            artifacts::LIST_TASK_ARTIFACTS,
            &[artifacts::ARTIFACT_FIELDS],
        );
        let task: TaskArtifactsResponse = self
            .execute(
                &query,
                json!({
                    "task_id": task_id,
                }),
                "task",
            )
            .await
            .map_err(ServiceError::from)?;

        let project_id = self.artifact_project_id()?;
        Ok(task
            .artifacts
            .into_iter()
            .map(|response| Self::map(response, Some(project_id)))
            .collect())
    }

    pub async fn get_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        in_memory!(self, get_artifact(id));
        let response: Artifact = self
            .execute(
                &with_fragments(artifacts::GET_ARTIFACT, &[artifacts::ARTIFACT_FIELDS]),
                json!({"id": id}),
                "artifact",
            )
            .await
            .map_err(ServiceError::from)?;
        Ok(Self::map(response, None))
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
            .execute(
                &with_fragments(
                    artifacts::GET_ARTIFACT_BY_LOGICAL_NAME,
                    &[artifacts::ARTIFACT_FIELDS],
                ),
                json!({
                    "project_id": project_id,
                    "subject_type": input.subject_type,
                    "subject_id": subject_id,
                    "logical_name": input.logical_name,
                }),
                "artifactByLogicalName",
            )
            .await
            .map_err(ServiceError::from)?;
        Ok(Self::map(response, Some(self.artifact_project_id()?)))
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
        let subject_id = input
            .subject_id
            .as_deref()
            .map(|subject_id| Self::validated_id(subject_id, "artifact subject id"))
            .transpose()?;
        let (operation, variables) = Self::artifact_mutation(
            "UpdateArtifact",
            "updateArtifact",
            vec![("id", "Uuid4!", json!(id))],
            vec![
                ("filename", "String", input.filename.map(Value::String)),
                ("body", "String", input.body.map(Value::String)),
                (
                    "subject_type",
                    "String",
                    input.subject_type.map(Value::String),
                ),
                ("subject_id", "Uuid4", subject_id.map(Value::String)),
                (
                    "logical_name",
                    "String",
                    input.logical_name.map(Value::String),
                ),
                (
                    "metadata",
                    "Json",
                    input.metadata.map(Self::metadata_variable).transpose()?,
                ),
            ],
        );
        let response: Artifact = self
            .execute(
                &with_fragments(&operation, &[artifacts::ARTIFACT_FIELDS]),
                variables,
                "updateArtifact",
            )
            .await
            .map_err(ServiceError::from)?;
        Ok(Self::map(response, None))
    }

    pub async fn delete_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        in_memory!(self, delete_artifact(id));
        let response: Artifact = self
            .execute(
                &with_fragments(artifacts::DELETE_ARTIFACT, &[artifacts::ARTIFACT_FIELDS]),
                json!({"id": id}),
                "deleteArtifact",
            )
            .await
            .map_err(ServiceError::from)?;
        Ok(Self::map(response, None))
    }
    /// The attachment a subject keeps under a logical name, or `None` when
    /// the subject or the name is absent.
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

    /// Write the one artifact a subject keeps under a logical name: replace
    /// its filename, body and metadata, or attach a new one.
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
    use crate::config::SacrumConfig;
    use serde_json::json;
    use vertebrae_core::error::ServiceError;
    use vertebrae_core::models::ArtifactLinkMetadata;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

    const ARTIFACT_ID: &str = "11111111-1111-1111-1111-111111111111";
    const PROJECT_ID: &str = "22222222-2222-2222-2222-222222222222";

    #[derive(Debug)]
    struct VariablesExactly(serde_json::Value);

    impl Match for VariablesExactly {
        fn matches(&self, request: &Request) -> bool {
            request
                .body_json::<serde_json::Value>()
                .ok()
                .and_then(|body| body.get("variables").cloned())
                .as_ref()
                == Some(&self.0)
        }
    }

    fn service(server: &MockServer) -> GraphqlClient {
        GraphqlClient::new(SacrumConfig::new(
            server.uri(),
            "test-token".into(),
            PROJECT_ID.into(),
        ))
    }

    fn artifact_json() -> serde_json::Value {
        json!({
            "id": ARTIFACT_ID,
            "filename": "notes.md",
            "body": "hello",
            "logical_name": "conversation",
            "metadata": {
                "version": 1,
                "content_kind": "conversation",
                "format": "jsonl",
                "origin": "harness",
                "presentation": "raw",
                "extensions": { "provider": "codex" }
            },
            "inserted_at": "2026-07-29T10:00:00Z",
            "updated_at": "2026-07-29T11:00:00Z"
        })
    }

    fn root_artifact_json() -> serde_json::Value {
        json!({
            "id": ARTIFACT_ID,
            "filename": "notes.md",
            "body": "hello",
            "logical_name": null,
            "metadata": null,
            "inserted_at": "2026-07-29T10:00:00Z",
            "updated_at": "2026-07-29T11:00:00Z"
        })
    }

    #[tokio::test]
    async fn create_encodes_metadata_as_a_json_scalar_string() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateArtifact"))
            .and(body_string_contains(PROJECT_ID))
            .and(body_string_contains("subject_type"))
            .and(body_string_contains("logical_name"))
            .and(body_string_contains("metadata"))
            .and(VariablesExactly(json!({
                "project_id": PROJECT_ID,
                "filename": "notes.md",
                "body": "hello",
                "subject_type": "task",
                "subject_id": ARTIFACT_ID,
                "logical_name": "conversation",
                "metadata": "{\"version\":1,\"content_kind\":\"conversation\",\"format\":\"jsonl\",\"origin\":\"harness\",\"presentation\":\"raw\",\"extensions\":{\"provider\":\"codex\"}}"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "createArtifact": artifact_json() }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let artifact = service(&server)
            .create_artifact(
                CreateArtifactInput::new("notes.md", "hello")
                    .with_subject("task", ARTIFACT_ID)
                    .with_logical_name("conversation")
                    .with_metadata(
                        ArtifactLinkMetadata::new("conversation", "jsonl", "harness", "raw")
                            .with_extension("provider", json!("codex")),
                    ),
            )
            .await
            .unwrap();
        assert_eq!(artifact.id.to_string(), ARTIFACT_ID);
        assert_eq!(artifact.logical_name.as_deref(), Some("conversation"));
        assert_eq!(artifact.project_id, Some(PROJECT_ID.parse().unwrap()));
        server.verify().await;
    }

    #[tokio::test]
    async fn create_surfaces_human_input_gate_rejections() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateArtifact"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "createArtifact": null },
                "errors": [
                    {
                        "message": "response does not satisfy the output_schema: #/approved: Type mismatch. Expected Boolean but got String.",
                        "code": "invalid_human_input",
                        "locations": [{"line": 2, "column": 3}],
                        "path": ["createArtifact"]
                    },
                    {
                        "message": "response does not satisfy the output_schema: #: Required property reason was not present.",
                        "code": "invalid_human_input",
                        "path": ["createArtifact"]
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let error = service(&server)
            .create_artifact(
                CreateArtifactInput::new("resolution.json", r#"{"approved": "yes"}"#)
                    .with_subject("step_execution", ARTIFACT_ID)
                    .with_logical_name("resolution"),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Human input rejected: the response does not satisfy the gate's output_schema:\n  \
             - #/approved: Type mismatch. Expected Boolean but got String.\n  \
             - #: Required property reason was not present."
        );
        assert!(error.hint().is_some());
    }

    #[tokio::test]
    async fn list_maps_complete_response() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListArtifacts"))
            .and(body_string_contains(PROJECT_ID))
            .and(VariablesExactly(json!({"project_id": PROJECT_ID})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "project": { "artifacts": [artifact_json()] } }
            })))
            .mount(&server)
            .await;

        let artifacts = service(&server).list_artifacts().await.unwrap();
        assert_eq!(artifacts.len(), 1);
        assert_eq!(artifacts[0].filename, "notes.md");
        assert_eq!(artifacts[0].project_id, Some(PROJECT_ID.parse().unwrap()));
    }

    #[tokio::test]
    async fn lists_preserve_all_rows_in_a_single_unpaginated_request() {
        for task_scope in [false, true] {
            let server = MockServer::start().await;
            let rows: Vec<_> = (0..1_001)
                .map(|index| {
                    let mut row = artifact_json();
                    row["filename"] = json!(format!("artifact-{index}.md"));
                    row
                })
                .collect();
            let (operation, field, variables) = if task_scope {
                ("ListTaskArtifacts", "task", json!({"task_id": ARTIFACT_ID}))
            } else {
                (
                    "ListArtifacts",
                    "project",
                    json!({"project_id": PROJECT_ID}),
                )
            };
            Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(body_string_contains(operation))
                .and(VariablesExactly(variables))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": {field: {"artifacts": rows}}
                })))
                .expect(1)
                .mount(&server)
                .await;
            let service = service(&server);
            let artifacts = if task_scope {
                service
                    .list_task_artifacts(ARTIFACT_ID.parse().unwrap())
                    .await
            } else {
                service.list_artifacts().await
            }
            .unwrap();
            assert_eq!(artifacts.len(), 1_001);
            assert_eq!(artifacts[0].filename, "artifact-0.md");
            assert_eq!(artifacts[1_000].filename, "artifact-1000.md");
            assert_eq!(
                artifacts[1_000].logical_name.as_deref(),
                Some("conversation")
            );
            assert_eq!(
                artifacts[1_000].project_id,
                Some(PROJECT_ID.parse().unwrap())
            );
            server.verify().await;
        }
    }

    #[tokio::test]
    async fn list_task_artifacts_maps_the_task_projection() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListTaskArtifacts"))
            .and(body_string_contains("task(id: $task_id)"))
            .and(body_string_contains(ARTIFACT_ID))
            .and(VariablesExactly(json!({
                "task_id": ARTIFACT_ID,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": { "artifacts": [artifact_json()] } }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let artifacts = service(&server)
            .list_task_artifacts(ARTIFACT_ID.parse().unwrap())
            .await
            .unwrap();

        assert_eq!(artifacts.len(), 1);
        assert_eq!(artifacts[0].filename, "notes.md");
        assert_eq!(artifacts[0].logical_name.as_deref(), Some("conversation"));
        assert_eq!(artifacts[0].project_id, Some(PROJECT_ID.parse().unwrap()));
        server.verify().await;
    }

    #[tokio::test]
    async fn root_get_keeps_project_scope_unknown() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetArtifact"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "artifact": root_artifact_json() }
            })))
            .mount(&server)
            .await;

        let artifact = service(&server)
            .get_artifact(ARTIFACT_ID.parse().unwrap())
            .await
            .unwrap();
        assert!(artifact.project_id.is_none());
        assert!(artifact.logical_name.is_none());
        assert!(artifact.metadata.is_none());
    }

    #[tokio::test]
    async fn subject_logical_name_lookup_sends_scope_and_preserves_link_fields() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetArtifactByLogicalName"))
            .and(body_string_contains("artifactByLogicalName"))
            .and(body_string_contains(PROJECT_ID))
            .and(body_string_contains("conversation"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "artifactByLogicalName": artifact_json() }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let artifact = service(&server)
            .get_artifact_by_logical_name(GetArtifactByLogicalNameInput::new(
                "task",
                ARTIFACT_ID,
                "conversation",
            ))
            .await
            .unwrap();
        assert_eq!(artifact.project_id, Some(PROJECT_ID.parse().unwrap()));
        assert_eq!(
            artifact.metadata.unwrap().extensions["provider"],
            serde_json::json!("codex")
        );
        server.verify().await;
    }

    #[tokio::test]
    async fn link_only_update_encodes_metadata_as_a_json_scalar_string() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateArtifact"))
            .and(body_string_contains("logical_name"))
            .and(body_string_contains("metadata"))
            .and(VariablesExactly(json!({
                "id": ARTIFACT_ID,
                "logical_name": "conversation",
                "metadata": "{\"version\":1,\"content_kind\":\"conversation\",\"format\":\"jsonl\",\"origin\":\"harness\",\"presentation\":\"raw\",\"extensions\":{\"trace\":{\"turn\":7}}}"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "updateArtifact": artifact_json() }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let artifact = service(&server)
            .update_artifact(
                ARTIFACT_ID.parse().unwrap(),
                UpdateArtifactInput::new()
                    .with_logical_name("conversation")
                    .with_metadata(
                        ArtifactLinkMetadata::new("conversation", "jsonl", "harness", "raw")
                            .with_extension("trace", json!({ "turn": 7 })),
                    ),
            )
            .await
            .unwrap();
        assert!(artifact.project_id.is_none());
        server.verify().await;
    }

    #[tokio::test]
    async fn filename_only_update_omits_attachment_variables() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateArtifact"))
            .and(VariablesExactly(json!({
                "id": ARTIFACT_ID,
                "filename": "renamed.md"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "updateArtifact": artifact_json() }
            })))
            .expect(1)
            .mount(&server)
            .await;

        service(&server)
            .update_artifact(
                ARTIFACT_ID.parse().unwrap(),
                UpdateArtifactInput::new().with_filename("renamed.md"),
            )
            .await
            .unwrap();
        server.verify().await;
    }

    #[tokio::test]
    async fn translates_graphql_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "errors": [{ "message": "artifact validation failed" }]
            })))
            .mount(&server)
            .await;

        let result = service(&server)
            .get_artifact(ARTIFACT_ID.parse().unwrap())
            .await;
        assert!(
            matches!(result, Err(ServiceError::InvalidInput(message)) if message.contains("validation failed"))
        );
    }
}
