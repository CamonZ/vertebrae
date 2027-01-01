/// List all projects
pub const LIST_PROJECTS: &str = r#"
    query ListProjects {
        projects {
            id
            name
            slug
            description
            keyPrefix
            keyPrefixLocked
        }
    }
"#;

/// What tells a location which checkouts are whose
pub const LIST_PROJECT_ORIGINS: &str = r#"
    query ListProjectOrigins {
        projects {
            id
            slug
            origin
        }
    }
"#;

/// A null origin clears it
pub const SET_PROJECT_ORIGIN: &str = r#"
    mutation SetProjectOrigin($id: Uuid4!, $origin: String) {
        updateProject(id: $id, origin: $origin) {
            id
            slug
            origin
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
            keyPrefixLocked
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
    mutation SetProjectKeyPrefix($id: Uuid4!, $keyPrefix: String) {
        updateProject(id: $id, keyPrefix: $keyPrefix) {
            id
            name
            slug
            description
            keyPrefix
            keyPrefixLocked
        }
    }
"#;

pub const UPDATE_PROJECT: &str = r#"
    mutation UpdateProject(
        $id: Uuid4!,
        $name: String,
        $slug: String,
        $description: String,
        $keyPrefix: String
    ) {
        updateProject(
            id: $id,
            name: $name,
            slug: $slug,
            description: $description,
            keyPrefix: $keyPrefix
        ) {
            id
            name
            slug
            description
            keyPrefix
            keyPrefixLocked
        }
    }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn compact_graphql(query: &str) -> String {
        query.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn set_project_key_prefix_allows_nullable_prefix_for_clearing() {
        let query = compact_graphql(SET_PROJECT_KEY_PREFIX);

        assert!(query.contains("SetProjectKeyPrefix($id: Uuid4!, $keyPrefix: String)"));
        assert!(!query.contains("$keyPrefix: String!"));
        assert!(query.contains("updateProject(id: $id, keyPrefix: $keyPrefix)"));
        assert!(query.contains("keyPrefix keyPrefixLocked }"));
    }

    #[test]
    fn all_project_queries_select_key_prefix_locked() {
        for query in [
            LIST_PROJECTS,
            CREATE_PROJECT,
            SET_PROJECT_KEY_PREFIX,
            UPDATE_PROJECT,
        ] {
            assert!(
                compact_graphql(query).contains("keyPrefixLocked"),
                "expected query to select keyPrefixLocked: {query}"
            );
        }
    }

    #[test]
    fn update_project_allows_nullable_or_omitted_prefix() {
        let query = compact_graphql(UPDATE_PROJECT);

        assert!(query.contains("$keyPrefix: String"));
        assert!(!query.contains("$keyPrefix: String!"));
        assert!(query.contains("keyPrefix: $keyPrefix"));
    }
}
