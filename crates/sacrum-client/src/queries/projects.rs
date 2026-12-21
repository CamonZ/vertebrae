/// List all projects
pub const LIST_PROJECTS: &str = r#"
    query ListProjects {
        projects {
            id
            name
            slug
            description
            keyPrefix
        }
    }
"#;

/// Create a new project
pub const CREATE_PROJECT: &str = r#"
    mutation CreateProject(
        $name: String!,
        $slug: String!,
        $keyPrefix: String,
        $codexInstalled: Boolean!,
        $claudeInstalled: Boolean!
    ) {
        createProject(
            name: $name,
            slug: $slug,
            keyPrefix: $keyPrefix,
            codexInstalled: $codexInstalled,
            claudeInstalled: $claudeInstalled
        ) {
            id
            name
            slug
            description
            keyPrefix
        }
    }
"#;

pub const LIST_PROJECT_TASK_IDS: &str = r#"
    query ListProjectTaskIds($projectId: Uuid4!) {
        tasks(projectId: $projectId, includeArchived: true) {
            id
        }
    }
"#;

pub const SET_PROJECT_KEY_PREFIX: &str = r#"
    mutation SetProjectKeyPrefix($id: Uuid4!, $keyPrefix: String!) {
        updateProject(id: $id, keyPrefix: $keyPrefix) {
            id
            name
            slug
            description
            keyPrefix
        }
    }
"#;
