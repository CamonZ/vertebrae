/// Fragment for workflow fields, decoded into the core `Workflow` plus step summaries.
/// Absinthe uses snake_case for all field names.
pub const WORKFLOW_FIELDS: &str = r#"
    fragment WorkflowFields on Workflow {
        id
        name
        description
        is_default
        display_order
        metadata
        initial_step_id
        kanban_column
        factory_name
        project_id
        inserted_at
        updated_at
        workflow_steps {
            id
            name
            step_type
            step_order
        }
        transitions {
            id
            to_workflow_id
            target_step_id
            label
        }
    }
"#;

/// List all workflows for a project.
/// NOTE: Prepend WORKFLOW_FIELDS when sending.
pub const LIST_WORKFLOWS: &str = r#"
    query ListWorkflows($project_id: Uuid4!) {
        workflows(project_id: $project_id) {
            ...WorkflowFields
        }
    }
"#;

/// Get a single workflow by ID with nested steps and their transitions.
/// NOTE: Prepend WORKFLOW_FIELDS when sending.
pub const GET_WORKFLOW: &str = r#"
    query GetWorkflow($id: Uuid4!) {
        workflow(id: $id) {
            ...WorkflowFields
            workflow_steps {
                id name goal step_type
                step_order workflow_id
                transitions { id to_step_id label }
            }
        }
    }
"#;

/// Full workflow graph fields for export. Unlike `WORKFLOW_FIELDS`, this
/// fragment does not select presentation-only step summaries.
pub const WORKFLOW_EXPORT_FIELDS: &str = r#"
    fragment WorkflowExportFields on Workflow {
        id
        name
        description
        is_default
        display_order
        metadata
        initial_step_id
        kanban_column
        factory_name
        project_id
        inserted_at
        updated_at
    }
"#;

/// Fetch one complete workflow graph for export.
pub const EXPORT_WORKFLOW: &str = r#"
    query ExportWorkflow($id: Uuid4!) {
        workflow(id: $id) {
            ...WorkflowExportFields
            workflow_steps {
                ...WorkflowExportStepFields
            }
            transitions {
                id
                to_workflow_id
                target_step_id
                label
            }
        }
    }
"#;

/// List workflow identities before reading each complete graph for export.
/// Keeping identity discovery separate makes a failed later graph read fail
/// the whole snapshot instead of producing a successful partial export.
pub const LIST_WORKFLOW_EXPORT_IDS: &str = r#"
    query ListWorkflowExportIds($project_id: Uuid4!) {
        workflows(project_id: $project_id) {
            id
        }
    }
"#;

/// Fetch one workflow plus tasks assigned to it.
/// NOTE: Prepend WORKFLOW_FIELDS and TASK_FIELDS.
pub const GET_WORKFLOW_WITH_TASKS: &str = r#"
    query GetWorkflowWithTasks($project_id: Uuid4!, $workflow_id: Uuid4!) {
        workflow(id: $workflow_id) {
            ...WorkflowFields
        }
        tasks(project_id: $project_id, workflow_id: $workflow_id) {
            ...TaskFields
        }
        workflows(project_id: $project_id) {
            ...WorkflowFields
        }
    }
"#;

/// Resolve a short ID prefix to a full workflow.
/// Mirrors tasks::RESOLVE_SHORT_ID — selects only `id` to keep the
/// round-trip minimal (sacrum has known perf concerns on prefix lookups).
pub const RESOLVE_WORKFLOW_SHORT_ID: &str = r#"
    query ResolveWorkflowShortId($project_id: Uuid4!, $prefix: String!) {
        resolve_workflow_short_id(project_id: $project_id, prefix: $prefix) {
            id
        }
    }
"#;

pub const CREATE_WORKFLOW: &str = r#"
    mutation CreateWorkflow(
        $project_id: Uuid4!,
        $name: String!,
        $description: String,
        $display_order: Int,
        $is_default: Boolean,
        $kanban_column: String,
        $factory_name: String
    ) {
        create_workflow(
            project_id: $project_id,
            name: $name,
            description: $description,
            display_order: $display_order,
            is_default: $is_default,
            kanban_column: $kanban_column,
            factory_name: $factory_name
        ) {
            id
        }
    }
"#;

pub const UPDATE_WORKFLOW: &str = r#"
    mutation UpdateWorkflow(
        $id: Uuid4!,
        $name: String,
        $description: String,
        $display_order: Int,
        $is_default: Boolean,
        $initial_step_id: Uuid4,
        $kanban_column: String,
        $factory_name: String
    ) {
        update_workflow(
            id: $id,
            name: $name,
            description: $description,
            display_order: $display_order,
            is_default: $is_default,
            initial_step_id: $initial_step_id,
            kanban_column: $kanban_column,
            factory_name: $factory_name
        ) {
            id
        }
    }
"#;

pub const DELETE_WORKFLOW: &str = r#"
    mutation DeleteWorkflow($id: Uuid4!) {
        delete_workflow(id: $id) {
            id
        }
    }
"#;

pub const IMPORT_WORKFLOW_BUNDLE: &str = r#"
    mutation ImportWorkflowBundle($project_id: Uuid4!, $bundle: Json!) {
        importWorkflowBundle(projectId: $project_id, bundle: $bundle) {
            workflowMappings
            stepMappings
            idMappings
            workflowCount
            stepCount
            stepEdgeCount
            workflowEdgeCount
        }
    }
"#;

pub const CREATE_WORKFLOW_TRANSITION: &str = r#"
    mutation CreateWorkflowTransition(
        $from_workflow_id: Uuid4!,
        $to_workflow_id: Uuid4!,
        $label: String,
        $target_step_id: Uuid4
    ) {
        create_workflow_transition(
            from_workflow_id: $from_workflow_id,
            to_workflow_id: $to_workflow_id,
            label: $label,
            target_step_id: $target_step_id
        ) {
            id from_workflow_id to_workflow_id target_step_id label
        }
    }
"#;

pub const DELETE_WORKFLOW_TRANSITION: &str = r#"
    mutation DeleteWorkflowTransition($id: Uuid4!) {
        delete_workflow_transition(id: $id) {
            id
        }
    }
"#;

pub const SYNC_WORKFLOW_TRANSITIONS: &str = r#"
    mutation SyncWorkflowTransitions(
        $id: Uuid4!,
        $transitions: [WorkflowTransitionInput!]!
    ) {
        sync_workflow_transitions(id: $id, transitions: $transitions) {
            id
            transitions {
                id to_workflow_id target_step_id label
            }
        }
    }
"#;
