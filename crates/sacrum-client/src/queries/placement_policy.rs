//! What projects and tickets need from a machine, and what machines reported
//! about it. Every query fails on a Sacrum without placement policies.

pub const PLACEMENT_POLICY_FIELDS: &str = r#"
    fragment PlacementPolicyFields on PlacementPolicy {
        version
        repository_ids
        requirements { any_of { kind name minimum_version below_version } }
        resources { name amount }
    }
"#;

pub const PROJECT_REPOSITORY_FIELDS: &str = r#"
    fragment ProjectRepositoryFields on ProjectRepository {
        id
        project_id
        name
        origin
        locations { location_id discovery readiness revision reported_at expires_at }
    }
"#;

/// NOTE: Prepend PLACEMENT_POLICY_FIELDS and PROJECT_REPOSITORY_FIELDS when sending.
pub const PROJECT_PLACEMENT: &str = r#"
    query ProjectPlacement($id: Uuid4!) {
        project(id: $id) {
            id
            require_locations
            require_capabilities
            repositories { ...ProjectRepositoryFields }
            placement_policy { ...PlacementPolicyFields }
        }
    }
"#;

/// What tells a location which of its repositories are whose
pub const LIST_DECLARED_REPOSITORIES: &str = r#"
    query ListDeclaredRepositories {
        projects {
            repositories { id project_id name origin }
        }
    }
"#;

pub const LIST_REQUIRED_REVISIONS: &str = r#"
    query ListRequiredRevisions {
        projects {
            id
            origin
            repositories { origin }
            required_revisions
        }
    }
"#;

/// A null policy clears it.
/// NOTE: Prepend PLACEMENT_POLICY_FIELDS when sending.
pub const SET_PROJECT_PLACEMENT_POLICY: &str = r#"
    mutation SetProjectPlacementPolicy($id: Uuid4!, $policy: PlacementPolicyInput) {
        set_project_placement_policy(project_id: $id, policy: $policy) {
            placement_policy { ...PlacementPolicyFields }
        }
    }
"#;

pub const SET_PROJECT_ENFORCEMENT: &str = r#"
    mutation SetProjectEnforcement($id: Uuid4!, $locations: Boolean!, $capabilities: Boolean!) {
        update_project(
            id: $id,
            require_locations: $locations,
            require_capabilities: $capabilities
        ) {
            require_locations
            require_capabilities
        }
    }
"#;

/// NOTE: Prepend PLACEMENT_POLICY_FIELDS when sending.
pub const TASK_PLACEMENT_POLICY: &str = r#"
    query TaskPlacementPolicy($id: Uuid4!) {
        task(id: $id) {
            placement_additions { ...PlacementPolicyFields }
            effective_placement_policy { ...PlacementPolicyFields }
        }
    }
"#;

/// Null additions clear them.
/// NOTE: Prepend PLACEMENT_POLICY_FIELDS when sending.
pub const SET_TASK_PLACEMENT_ADDITIONS: &str = r#"
    mutation SetTaskPlacementAdditions($id: Uuid4!, $additions: PlacementPolicyInput) {
        set_task_placement_additions(task_id: $id, additions: $additions) {
            placement_additions { ...PlacementPolicyFields }
            effective_placement_policy { ...PlacementPolicyFields }
        }
    }
"#;

/// NOTE: Prepend PROJECT_REPOSITORY_FIELDS when sending.
pub const CREATE_PROJECT_REPOSITORY: &str = r#"
    mutation CreateProjectRepository($project_id: Uuid4!, $name: String!, $origin: String!) {
        create_project_repository(project_id: $project_id, name: $name, origin: $origin) {
            ...ProjectRepositoryFields
        }
    }
"#;

/// Omitted variables leave what they name unchanged.
/// NOTE: Prepend PROJECT_REPOSITORY_FIELDS when sending.
pub const UPDATE_PROJECT_REPOSITORY: &str = r#"
    mutation UpdateProjectRepository($id: Uuid4!, $name: String, $origin: String) {
        update_project_repository(id: $id, name: $name, origin: $origin) {
            ...ProjectRepositoryFields
        }
    }
"#;

pub const DELETE_PROJECT_REPOSITORY: &str = r#"
    mutation DeleteProjectRepository($id: Uuid4!) {
        delete_project_repository(id: $id) { id }
    }
"#;

/// What a policy is compared with, next to PLACEMENT_HOSTS, and the policy that
/// a project has now.
///
/// NOTE: Prepend PLACEMENT_POLICY_FIELDS and PROJECT_REPOSITORY_FIELDS when sending.
pub const REQUIREMENTS_FIELDS: &str = r#"
    fragment RequirementsFields on Project {
        id
        require_locations
        require_capabilities
        repositories { ...ProjectRepositoryFields }
        placement_policy { ...PlacementPolicyFields }
    }
"#;

pub const HOST_EVIDENCE: &str = r#"
    daemons {
        capability_evidence {
            reported_at
            expires_at
            entries { kind name status version project_id }
        }
    }
"#;

pub const CAPABILITY_EVIDENCE: &str = r#"
    query CapabilityEvidence {
        daemons {
            id
            location_id
            capability_evidence {
                reported_at
                expires_at
                entries { kind name status version project_id }
            }
        }
    }
"#;
