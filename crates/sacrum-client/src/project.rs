use crate::{GraphqlClient, error::SacrumClientResult, queries::projects};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectResponse {
    pub id: String,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectRequest {
    pub name: String,
    pub slug: String,
    pub codex_installed: bool,
    pub claude_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectListResponse {
    pub projects: Vec<ProjectResponse>,
}

impl GraphqlClient {
    pub async fn project_by_slug(&self, slug: &str) -> SacrumClientResult<Option<ProjectResponse>> {
        let projects: Vec<ProjectResponse> = self
            .execute(projects::LIST_PROJECTS, json!({}), "projects")
            .await?;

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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_request_and_response_wire_format() {
        let project: ProjectResponse = serde_json::from_value(json!({
            "id": vertebrae_core::fixture_id("proj-123"),
            "name": "My Project",
            "slug": "my-project",
            "description": "A test project",
        }))
        .unwrap();
        assert_eq!(project.slug, "my-project");
        assert_eq!(project.description.as_deref(), Some("A test project"));

        let request = CreateProjectRequest {
            name: "New Project".into(),
            slug: "new-project".into(),
            codex_installed: true,
            claude_installed: false,
        };
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({
                "name": "New Project",
                "slug": "new-project",
                "codexInstalled": true,
                "claudeInstalled": false,
            })
        );
    }
}
