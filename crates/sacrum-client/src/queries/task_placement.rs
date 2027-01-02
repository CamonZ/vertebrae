use super::executions::{ADMISSION_DIAGNOSIS, admission_diagnosis};

macro_rules! blocking_steps {
    () => {
        "blocking_steps { task_id workflow_id workflow_name step_id step_name \
         operation harness provider model problem }"
    };
}

/// What older Sacrums lack, each with the selection to leave out for them.
pub const OPTIONAL_FIELDS: [(&str, &str); 4] = [
    ("blocking_steps", blocking_steps!()),
    ("admission_diagnosis", ADMISSION_DIAGNOSIS),
    ("actual_daemon_id", "actual_daemon_id"),
    ("actual_location_id", "actual_location_id"),
];

/// What decides where one task runs.
///
/// Only these step types name a provider, and Sacrum requires it of the
/// location along with the task's own requirements.
pub const TASK_PLACEMENT_FIELDS: &str = concat!(
    r#"
    fragment TaskPlacementFields on Task {
        id
        key
        title
        pinned_location_id
        placement_requirements
        workspace {
            daemon_id
            worktree_path
        }
        run_controls {
            active_run {
                id
                task_id
                project_id
                status
                latest_step_execution_id
                actual_daemon_id
                actual_location_id
                "#,
    admission_diagnosis!(),
    r#"
            }
        }
        blockers {
            id
            key
            title
        }
        current_step {
            config {
                ... on LlmInferenceStepConfig {
                    agent_config
                }
                ... on StructuredInferenceStepConfig {
                    provider
                }
            }
        }
        project {
            require_locations
            require_capabilities
            availability {
                ...CheckoutFields
            }
        }
    }
"#
);

/// Sacrum's own answer about one location for a task.
pub const PLACEMENT_DECISION_FIELDS: &str = concat!(
    r#"
    fragment PlacementDecisionFields on PlacementDecision {
        daemon_id
        location_id
        reason
        unmet
        "#,
    blocking_steps!(),
    r#"
    }
"#
);

/// The root field that lists the locations tasks can be placed at.
pub const PLACEMENT_HOSTS: &str = r#"
    daemons {
        id
        display_name
        status
        location_id
        connection_status
        last_seen_at
        os
        health
        capabilities
    }
"#;

/// Omitted variables leave what they name unchanged. Clearing the workspace
/// forgets its daemon and worktree path; it deletes no files.
pub const PLACE_TASK: &str = r#"
    mutation PlaceTask(
        $id: Uuid4!,
        $pinned_location_id: Uuid4,
        $placement_requirements: [String!],
        $clear_workspace: Boolean
    ) {
        update_task(
            id: $id,
            pinned_location_id: $pinned_location_id,
            placement_requirements: $placement_requirements,
            clear_workspace: $clear_workspace
        ) {
            id
        }
    }
"#;
