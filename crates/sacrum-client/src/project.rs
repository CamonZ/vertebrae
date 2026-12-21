//! Sacrum project records used by project registration and setup.

use crate::{GraphqlClient, error::SacrumClientResult, queries::projects};
use serde::{Deserialize, Serialize};
use serde_json::json;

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

    pub async fn set_project_key_prefix(
        &self,
        id: &str,
        key_prefix: &str,
    ) -> SacrumClientResult<ProjectResponse> {
        self.execute(
            projects::SET_PROJECT_KEY_PREFIX,
            json!({ "id": id, "keyPrefix": key_prefix }),
            "updateProject",
        )
        .await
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
            "keyPrefix": "MP"
        }"#;

        let project: ProjectResponse = serde_json::from_str(json).unwrap();
        assert_eq!(project.id, vertebrae_core::fixture_id("proj-123"));
        assert_eq!(project.name, "My Project");
        assert_eq!(project.slug, "my-project");
        assert_eq!(project.description.as_deref(), Some("A test project"));
        assert_eq!(project.key_prefix.as_deref(), Some("MP"));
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
}
