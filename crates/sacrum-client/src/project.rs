//! Sacrum project records used by project registration and setup.

use serde::{Deserialize, Serialize};

/// Project response from Sacrum API
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectResponse {
    pub id: String,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// Request to create a new project
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectRequest {
    pub name: String,
    pub slug: String,
    pub codex_installed: bool,
    pub claude_installed: bool,
}

/// Project list response from Sacrum API
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectListResponse {
    pub projects: Vec<ProjectResponse>,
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
            "description": "A test project"
        }"#;

        let project: ProjectResponse = serde_json::from_str(json).unwrap();
        assert_eq!(project.id, vertebrae_core::fixture_id("proj-123"));
        assert_eq!(project.name, "My Project");
        assert_eq!(project.slug, "my-project");
        assert_eq!(project.description.as_deref(), Some("A test project"));
    }

    #[test]
    fn test_create_project_request() {
        let request = CreateProjectRequest {
            name: "New Project".to_string(),
            slug: "new-project".to_string(),
            codex_installed: true,
            claude_installed: false,
        };

        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "name": "New Project",
                "slug": "new-project",
                "codexInstalled": true,
                "claudeInstalled": false,
            })
        );
    }
}
