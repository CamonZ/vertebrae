//! Sacrum project records used by project registration and setup.

use crate::{
    GraphqlClient,
    error::{SacrumClientError, SacrumClientResult},
    queries::projects,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use vertebrae_core::error::{ServiceError, ServiceResult};

/// Project response from Sacrum API
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectResponse {
    pub id: String,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, alias = "keyPrefix")]
    pub key_prefix: Option<String>,
    #[serde(alias = "keyPrefixLocked")]
    pub key_prefix_locked: bool,
}

/// The Git remote that the owner authorized for a project.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProjectOrigin {
    pub id: String,
    pub slug: String,
    /// `host[:port]/path`, as Sacrum normalizes it.
    pub origin: Option<String>,
}

/// Request to create a new project
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectRequest {
    pub name: String,
    pub slug: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<String>,
    pub codex_installed: bool,
    pub claude_installed: bool,
}

/// Request to update a project's metadata or key prefix.
///
/// `key_prefix` distinguishes omitting the field (`None`, leaving the current
/// prefix unchanged on the backend) from explicitly clearing an unused prefix
/// (`Some(None)`, serializing `"keyPrefix": null`) or setting one
/// (`Some(Some(prefix))`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProjectRequest {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<Option<String>>,
}

/// Project list response from Sacrum API
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectListResponse {
    pub projects: Vec<ProjectResponse>,
}

impl GraphqlClient {
    pub async fn list_projects(&self) -> SacrumClientResult<Vec<ProjectResponse>> {
        self.execute(projects::LIST_PROJECTS, json!({}), "projects")
            .await
    }

    /// The authorized origins of all projects of the account.
    pub async fn list_project_origins(&self) -> SacrumClientResult<Vec<ProjectOrigin>> {
        self.execute(projects::LIST_PROJECT_ORIGINS, json!({}), "projects")
            .await
    }

    /// Authorize `origin` for a project, or none.
    pub async fn set_project_origin(
        &self,
        id: &str,
        origin: Option<&str>,
    ) -> ServiceResult<ProjectOrigin> {
        self.execute(
            projects::SET_PROJECT_ORIGIN,
            json!({ "id": id, "origin": origin }),
            "updateProject",
        )
        .await
        .map_err(ServiceError::from)
    }

    pub async fn project_by_slug(&self, slug: &str) -> SacrumClientResult<Option<ProjectResponse>> {
        let projects = self.list_projects().await?;

        Ok(projects.into_iter().find(|project| project.slug == slug))
    }

    pub async fn create_project(
        &self,
        request: CreateProjectRequest,
    ) -> SacrumClientResult<ProjectResponse> {
        self.execute(
            projects::CREATE_PROJECT,
            serde_json::to_value(request)?,
            "createProject",
        )
        .await
    }

    pub async fn count_project_tasks(&self, id: &str) -> SacrumClientResult<usize> {
        let tasks: Vec<serde::de::IgnoredAny> = self
            .execute(
                projects::LIST_PROJECT_TASK_IDS,
                json!({ "projectId": id }),
                "tasks",
            )
            .await?;

        Ok(tasks.len())
    }

    /// Set or explicitly clear a project's key prefix.
    ///
    /// Pass `Some(prefix)` to set or replace an unused prefix, or `None` to
    /// send `"keyPrefix": null` and clear an unused prefix.
    pub async fn set_project_key_prefix(
        &self,
        id: &str,
        key_prefix: Option<&str>,
    ) -> ServiceResult<ProjectResponse> {
        self.execute(
            projects::SET_PROJECT_KEY_PREFIX,
            json!({ "id": id, "keyPrefix": key_prefix }),
            "updateProject",
        )
        .await
        .map_err(ServiceError::from)
    }

    /// Update a project while preserving omitted fields (including `key_prefix`).
    pub async fn update_project(
        &self,
        request: UpdateProjectRequest,
    ) -> ServiceResult<ProjectResponse> {
        let variables = serde_json::to_value(request).map_err(SacrumClientError::from)?;
        self.execute(projects::UPDATE_PROJECT, variables, "updateProject")
            .await
            .map_err(ServiceError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_project_response_complete() {
        let json = r#"{
            "id": "6277c097-0137-5bfe-b28e-3f6d11c2d7f6",
            "name": "My Project",
            "slug": "my-project",
            "description": "A test project",
            "keyPrefix": "MP",
            "keyPrefixLocked": true
        }"#;

        let project: ProjectResponse = serde_json::from_str(json).unwrap();
        assert_eq!(project.id, vertebrae_core::fixture_id("proj-123"));
        assert_eq!(project.name, "My Project");
        assert_eq!(project.slug, "my-project");
        assert_eq!(project.description.as_deref(), Some("A test project"));
        assert_eq!(project.key_prefix.as_deref(), Some("MP"));
        assert!(project.key_prefix_locked);
    }

    #[test]
    fn test_create_project_request() {
        let request = CreateProjectRequest {
            name: "New Project".to_string(),
            slug: "new-project".to_string(),
            key_prefix: Some("NP".to_string()),
            codex_installed: true,
            claude_installed: false,
        };

        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "name": "New Project",
                "slug": "new-project",
                "keyPrefix": "NP",
                "codexInstalled": true,
                "claudeInstalled": false,
            })
        );
    }

    #[test]
    fn test_project_response_with_null_and_omitted_key_prefix() {
        let with_null = r#"{
            "id": "6277c097-0137-5bfe-b28e-3f6d11c2d7f6",
            "name": "Unprefixed",
            "slug": "unprefixed",
            "description": null,
            "keyPrefix": null,
            "keyPrefixLocked": false
        }"#;
        let project: ProjectResponse = serde_json::from_str(with_null).unwrap();
        assert_eq!(project.key_prefix, None);
        assert!(!project.key_prefix_locked);

        let omitted = r#"{
            "id": "6277c097-0137-5bfe-b28e-3f6d11c2d7f6",
            "name": "Legacy",
            "slug": "legacy",
            "keyPrefixLocked": false
        }"#;
        let project: ProjectResponse = serde_json::from_str(omitted).unwrap();
        assert_eq!(project.key_prefix, None);
        assert!(!project.key_prefix_locked);
    }

    #[test]
    fn test_project_response_requires_non_null_key_prefix_locked() {
        let missing = r#"{
            "id": "6277c097-0137-5bfe-b28e-3f6d11c2d7f6",
            "name": "Legacy",
            "slug": "legacy",
            "keyPrefix": "VTB"
        }"#;
        assert!(serde_json::from_str::<ProjectResponse>(missing).is_err());

        let with_null = r#"{
            "id": "6277c097-0137-5bfe-b28e-3f6d11c2d7f6",
            "name": "Legacy",
            "slug": "legacy",
            "keyPrefix": "VTB",
            "keyPrefixLocked": null
        }"#;
        assert!(serde_json::from_str::<ProjectResponse>(with_null).is_err());
    }

    #[test]
    fn test_create_project_request_omits_none_key_prefix() {
        let request = CreateProjectRequest {
            name: "Unprefixed".to_string(),
            slug: "unprefixed".to_string(),
            key_prefix: None,
            codex_installed: false,
            claude_installed: true,
        };

        let json = serde_json::to_value(&request).unwrap();
        assert!(!json.as_object().unwrap().contains_key("keyPrefix"));
    }

    #[test]
    fn test_update_project_request_distinguishes_clear_from_omit() {
        let omitted = UpdateProjectRequest {
            id: "proj-1".to_string(),
            name: Some("Renamed".to_string()),
            ..Default::default()
        };
        let omitted_json = serde_json::to_value(&omitted).unwrap();
        assert_eq!(
            omitted_json,
            serde_json::json!({
                "id": "proj-1",
                "name": "Renamed",
            })
        );
        assert!(!omitted_json.as_object().unwrap().contains_key("keyPrefix"));

        let cleared = UpdateProjectRequest {
            id: "proj-1".to_string(),
            key_prefix: Some(None),
            ..Default::default()
        };
        let cleared_json = serde_json::to_value(&cleared).unwrap();
        assert_eq!(
            cleared_json,
            serde_json::json!({
                "id": "proj-1",
                "keyPrefix": null,
            })
        );
        assert!(cleared_json.as_object().unwrap().contains_key("keyPrefix"));

        let updated = UpdateProjectRequest {
            id: "proj-1".to_string(),
            key_prefix: Some(Some("VTB".to_string())),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&updated).unwrap(),
            serde_json::json!({
                "id": "proj-1",
                "keyPrefix": "VTB",
            })
        );
    }

    #[tokio::test]
    async fn set_project_key_prefix_supports_set_clear_and_distinct_errors() {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let client = GraphqlClient::new(crate::SacrumConfig::new(
            server.uri(),
            "token".to_string(),
            vertebrae_core::fixture_id("proj-1"),
        ));
        let proj_id = vertebrae_core::fixture_id("proj-1");

        // 1. Set prefix
        {
            let _guard = Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(body_string_contains("SetProjectKeyPrefix"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "updateProject": {
                            "id": proj_id,
                            "name": "Vertebrae",
                            "slug": "vertebrae",
                            "description": null,
                            "keyPrefix": "VTB",
                            "keyPrefixLocked": true
                        }
                    }
                })))
                .mount_as_scoped(&server)
                .await;

            let updated = client
                .set_project_key_prefix(&proj_id, Some("VTB"))
                .await
                .unwrap();
            assert_eq!(updated.key_prefix.as_deref(), Some("VTB"));
            assert!(updated.key_prefix_locked);
        }

        // 2. Explicitly clear unused prefix (sends "keyPrefix": null)
        {
            let _guard = Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(body_string_contains("\"keyPrefix\":null"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "updateProject": {
                            "id": proj_id,
                            "name": "Vertebrae",
                            "slug": "vertebrae",
                            "description": null,
                            "keyPrefix": null,
                            "keyPrefixLocked": false
                        }
                    }
                })))
                .mount_as_scoped(&server)
                .await;

            let cleared = client.set_project_key_prefix(&proj_id, None).await.unwrap();
            assert_eq!(cleared.key_prefix, None);
            assert!(!cleared.key_prefix_locked);
        }

        // 3. Invalid prefix format
        {
            let _guard = Mock::given(method("POST"))
                .and(path("/graphql"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "updateProject": null },
                    "errors": [{
                        "message": "key_prefix: must be 1-10 uppercase letters or digits, starting with a letter",
                        "field": "key_prefix",
                        "path": ["updateProject"]
                    }]
                })))
                .mount_as_scoped(&server)
                .await;

            let err = client
                .set_project_key_prefix(&proj_id, Some("1bad"))
                .await
                .expect_err("invalid prefix should fail");
            assert!(
                matches!(err, ServiceError::InvalidKeyPrefix { ref message } if message.contains("1-10 uppercase letters")),
                "expected InvalidKeyPrefix, got {err:?}"
            );
        }

        // 4. Immutable prefix
        {
            let _guard = Mock::given(method("POST"))
                .and(path("/graphql"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "updateProject": null },
                    "errors": [{
                        "message": "key_prefix: cannot be changed after task identifiers have been issued",
                        "field": "key_prefix",
                        "path": ["updateProject"]
                    }]
                })))
                .mount_as_scoped(&server)
                .await;

            let err = client
                .set_project_key_prefix(&proj_id, Some("NEW"))
                .await
                .expect_err("immutable prefix should fail");
            assert!(
                matches!(err, ServiceError::KeyPrefixImmutable { ref message } if message.contains("cannot be changed")),
                "expected KeyPrefixImmutable, got {err:?}"
            );
        }

        // 5. Update project omitting keyPrefix preserves it (omits keyPrefix from variables)
        {
            let _guard = Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(body_string_contains("UpdateProject"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "updateProject": {
                            "id": proj_id,
                            "name": "Renamed",
                            "slug": "vertebrae",
                            "description": null,
                            "keyPrefix": "VTB",
                            "keyPrefixLocked": true
                        }
                    }
                })))
                .mount_as_scoped(&server)
                .await;

            let updated = client
                .update_project(UpdateProjectRequest {
                    id: proj_id.clone(),
                    name: Some("Renamed".to_string()),
                    ..Default::default()
                })
                .await
                .unwrap();
            assert_eq!(updated.key_prefix.as_deref(), Some("VTB"));
            assert!(updated.key_prefix_locked);
        }

        let requests = server.received_requests().await.unwrap();
        let last_body: serde_json::Value =
            serde_json::from_slice(&requests.last().unwrap().body).unwrap();
        assert!(
            !last_body["variables"]
                .as_object()
                .unwrap()
                .contains_key("keyPrefix"),
            "omitted key_prefix should not appear in variables"
        );
    }
}
