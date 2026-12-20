use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::models::{SessionMode, StepType};

use super::route::{RouteValidationContext, validate_route_config};
use super::{
    StepAddress, StepEdge, StepEdgeSession, WorkflowBundleManifest, WorkflowEdge, WorkflowManifest,
};

struct ValidatedNamespaces {
    workflows: BTreeMap<String, usize>,
    step_maps: Vec<BTreeMap<String, usize>>,
    step_addresses: BTreeSet<StepAddress>,
}

pub(super) fn validate_bundle(
    bundle: &WorkflowBundleManifest,
) -> Result<(), ManifestValidationError> {
    let namespaces = validate_workflows(&bundle.workflows)?;
    let outgoing_step_edges = validate_step_edges(&bundle.step_edges, &namespaces.step_addresses)?;
    let outgoing_workflow_edges = validate_workflow_edges(
        &bundle.workflow_edges,
        &namespaces.workflows,
        &namespaces.step_addresses,
    )?;

    validate_post_graph_step_configs(
        &bundle.workflows,
        &namespaces,
        &outgoing_step_edges,
        &outgoing_workflow_edges,
    )
}

fn validate_workflows(
    manifest_workflows: &[WorkflowManifest],
) -> Result<ValidatedNamespaces, ManifestValidationError> {
    let mut workflows = BTreeMap::new();
    let mut step_maps = Vec::with_capacity(manifest_workflows.len());
    let mut step_addresses = BTreeSet::new();

    for (index, workflow) in manifest_workflows.iter().enumerate() {
        let path = format!("workflows[{index}]");
        require_ref(&workflow.workflow_ref, format!("{path}.workflow_ref"))?;
        require_text(&workflow.name, format!("{path}.name"))?;
        if workflows
            .insert(workflow.workflow_ref.clone(), index)
            .is_some()
        {
            return Err(ManifestValidationError::new(
                format!("{path}.workflow_ref"),
                format!("duplicate workflow ref {:?}", workflow.workflow_ref),
            ));
        }
        if workflow
            .metadata
            .as_ref()
            .is_some_and(|metadata| !metadata.is_object())
        {
            return Err(ManifestValidationError::new(
                format!("{path}.metadata"),
                "workflow metadata must be a JSON object",
            ));
        }

        let steps = validate_workflow_steps(workflow, &path, &mut step_addresses)?;
        if let Some(initial) = &workflow.initial_step {
            validate_step_address(
                initial,
                &workflow.workflow_ref,
                &steps,
                format!("{path}.initial_step"),
                "initial step",
            )?;
        }
        step_maps.push(steps);
    }

    Ok(ValidatedNamespaces {
        workflows,
        step_maps,
        step_addresses,
    })
}

fn validate_workflow_steps(
    workflow: &WorkflowManifest,
    workflow_path: &str,
    step_addresses: &mut BTreeSet<StepAddress>,
) -> Result<BTreeMap<String, usize>, ManifestValidationError> {
    let mut steps = BTreeMap::new();
    for (step_index, step) in workflow.steps.iter().enumerate() {
        let step_path = format!("{workflow_path}.steps[{step_index}]");
        require_ref(&step.step_ref, format!("{step_path}.step_ref"))?;
        require_text(&step.name, format!("{step_path}.name"))?;
        if steps.insert(step.step_ref.clone(), step_index).is_some() {
            return Err(ManifestValidationError::new(
                format!("{step_path}.step_ref"),
                format!(
                    "duplicate step ref {:?} in workflow {:?}",
                    step.step_ref, workflow.workflow_ref
                ),
            ));
        }
        if matches!(step.step_type, StepType::Unsupported(_)) {
            return Err(ManifestValidationError::new(
                format!("{step_path}.step_type"),
                format!("unsupported step type {:?}", step.step_type.as_str()),
            ));
        }
        validate_step_config(step, &step_path)?;
        validate_json_object_or_null(
            step.persistence_options.as_ref(),
            format!("{step_path}.persistence_options"),
        )?;
        step_addresses.insert(StepAddress::new(&workflow.workflow_ref, &step.step_ref));
    }
    Ok(steps)
}

fn validate_step_edges(
    edges: &[StepEdge],
    step_addresses: &BTreeSet<StepAddress>,
) -> Result<BTreeMap<StepAddress, BTreeSet<StepAddress>>, ManifestValidationError> {
    let mut step_edges = BTreeSet::new();
    let mut outgoing_step_edges: BTreeMap<StepAddress, BTreeSet<StepAddress>> = BTreeMap::new();

    for (index, edge) in edges.iter().enumerate() {
        let path = format!("step_edges[{index}]");
        if edge.from.workflow_ref != edge.to.workflow_ref {
            return Err(ManifestValidationError::new(
                path,
                format!(
                    "step edge crosses workflows: {:?} -> {:?}",
                    edge.from, edge.to
                ),
            ));
        }
        if !step_addresses.contains(&edge.from) {
            return Err(ManifestValidationError::new(
                format!("step_edges[{index}].from"),
                format!("unresolved step ref {:?}", edge.from),
            ));
        }
        if !step_addresses.contains(&edge.to) {
            return Err(ManifestValidationError::new(
                format!("step_edges[{index}].to"),
                format!("unresolved step ref {:?}", edge.to),
            ));
        }
        if let Some(session) = &edge.session {
            validate_edge_session(session, &edge.from, step_addresses, &path)?;
        }
        if !step_edges.insert((edge.from.clone(), edge.to.clone())) {
            return Err(ManifestValidationError::new(
                path,
                "duplicate step edge (same endpoints)",
            ));
        }
        outgoing_step_edges
            .entry(edge.from.clone())
            .or_default()
            .insert(edge.to.clone());
    }

    Ok(outgoing_step_edges)
}

fn validate_workflow_edges(
    edges: &[WorkflowEdge],
    workflows: &BTreeMap<String, usize>,
    step_addresses: &BTreeSet<StepAddress>,
) -> Result<BTreeSet<(String, String)>, ManifestValidationError> {
    let mut outgoing_workflow_edges = BTreeSet::new();

    for (index, edge) in edges.iter().enumerate() {
        let path = format!("workflow_edges[{index}]");
        if !workflows.contains_key(&edge.from_workflow_ref) {
            return Err(ManifestValidationError::new(
                format!("{path}.from_workflow_ref"),
                format!("unresolved workflow ref {:?}", edge.from_workflow_ref),
            ));
        }
        if !workflows.contains_key(&edge.to_workflow_ref) {
            return Err(ManifestValidationError::new(
                format!("{path}.to_workflow_ref"),
                format!("unresolved workflow ref {:?}", edge.to_workflow_ref),
            ));
        }
        if let Some(destination) = &edge.destination_step {
            if destination.workflow_ref != edge.to_workflow_ref {
                return Err(ManifestValidationError::new(
                    format!("{path}.destination_step.workflow_ref"),
                    "destination step must belong to to_workflow_ref",
                ));
            }
            if !step_addresses.contains(destination) {
                return Err(ManifestValidationError::new(
                    format!("{path}.destination_step"),
                    format!("unresolved step ref {:?}", destination),
                ));
            }
        }
        if !outgoing_workflow_edges
            .insert((edge.from_workflow_ref.clone(), edge.to_workflow_ref.clone()))
        {
            return Err(ManifestValidationError::new(
                path,
                "duplicate workflow edge (same endpoints)",
            ));
        }
    }

    Ok(outgoing_workflow_edges)
}

fn validate_post_graph_step_configs(
    manifest_workflows: &[WorkflowManifest],
    namespaces: &ValidatedNamespaces,
    outgoing_step_edges: &BTreeMap<StepAddress, BTreeSet<StepAddress>>,
    outgoing_workflow_edges: &BTreeSet<(String, String)>,
) -> Result<(), ManifestValidationError> {
    for (workflow_index, (workflow, steps)) in manifest_workflows
        .iter()
        .zip(&namespaces.step_maps)
        .enumerate()
    {
        for (step_index, step) in workflow.steps.iter().enumerate() {
            if step.step_type == StepType::WaitChildren
                && let Some(session) = step
                    .config
                    .as_ref()
                    .and_then(|config| config.get("session"))
                    .filter(|session| !session.is_null())
            {
                validate_wait_children_session(
                    session,
                    &workflow.workflow_ref,
                    steps,
                    format!("workflows[{workflow_index}].steps[{step_index}].config.session"),
                )?;
            }
            if let Some(route_config) = step
                .config
                .as_ref()
                .and_then(|config| config.get("route_config"))
            {
                let ctx = RouteValidationContext {
                    workflow_ref: &workflow.workflow_ref,
                    local_steps: steps,
                    workflows: &namespaces.workflows,
                    outgoing_steps: outgoing_step_edges
                        .get(&StepAddress::new(&workflow.workflow_ref, &step.step_ref)),
                    outgoing_workflows: outgoing_workflow_edges,
                };
                validate_route_config(
                    route_config,
                    &ctx,
                    format!("workflows[{workflow_index}].steps[{step_index}].config.route_config"),
                )?;
            }
        }
    }

    Ok(())
}

fn validate_step_config(
    step: &super::StepManifest,
    step_path: &str,
) -> Result<(), ManifestValidationError> {
    let path = format!("{step_path}.config");
    let (config, allowed) = match (&step.config, step.step_type.config_fields()) {
        (None, None) => return Ok(()),
        (None, Some(_)) => {
            return Err(ManifestValidationError::new(
                path,
                "config must be an object",
            ));
        }
        (Some(_), None) => {
            return Err(ManifestValidationError::new(
                path,
                "config must be null for this step type",
            ));
        }
        (Some(config), Some(allowed)) => (config, allowed),
    };

    let object = config.as_object().ok_or_else(|| {
        ManifestValidationError::new(&path, "config must be a JSON object or null")
    })?;
    for key in object.keys() {
        if key != "version" && !allowed.contains(&key.as_str()) {
            return Err(ManifestValidationError::new(
                format!("{path}.{key}"),
                format!("{key} is not supported for {} steps", step.step_type),
            ));
        }
    }
    if let Some(output_schema) = object.get("output_schema")
        && !output_schema.is_null()
        && !output_schema.is_object()
    {
        return Err(ManifestValidationError::new(
            format!("{path}.output_schema"),
            "output_schema must be a JSON object or null",
        ));
    }
    if let Some(version) = object.get("version")
        && version.as_i64() != Some(step.step_type.config_version() as i64)
    {
        return Err(ManifestValidationError::new(
            format!("{path}.version"),
            "unsupported step config version",
        ));
    }

    validate_typed_step_config(&step.step_type, config, path)
}

fn validate_typed_step_config(
    step_type: &StepType,
    config: &Value,
    path: String,
) -> Result<(), ManifestValidationError> {
    let decode_error = match step_type {
        StepType::LlmInference => decode_config::<crate::models::LlmInferenceConfig>(config),
        StepType::StructuredInference => {
            decode_config::<crate::models::StructuredInferenceConfig>(config)
        }
        StepType::Route => decode_config::<crate::models::RouteConfig>(config),
        StepType::WaitChildren => decode_config::<crate::models::WaitChildrenConfig>(config),
        StepType::Execute
        | StepType::HumanInput
        | StepType::Stop
        | StepType::Finish
        | StepType::Unsupported(_) => None,
    };

    if let Some((field_path, message)) = decode_error {
        let field_path = if field_path.is_empty() {
            message
                .split("missing field `")
                .nth(1)
                .and_then(|part| part.split('`').next())
                .unwrap_or("")
                .to_string()
        } else {
            field_path
        };
        return Err(ManifestValidationError::new(
            if field_path.is_empty() {
                path
            } else {
                format!("{path}.{field_path}")
            },
            message,
        ));
    }
    Ok(())
}

fn decode_config<T: DeserializeOwned>(config: &Value) -> Option<(String, String)> {
    serde_path_to_error::deserialize::<_, T>(config.clone())
        .err()
        .map(|error| (error.path().to_string(), error.inner().to_string()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestValidationError {
    pub path: String,
    pub message: String,
}

impl ManifestValidationError {
    pub(crate) fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ManifestValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for ManifestValidationError {}

// Sacrum validates the step's type and harness; the bundle only checks that
// the referenced step belongs to the edge's workflow.
fn validate_edge_session(
    session: &StepEdgeSession,
    from: &StepAddress,
    step_addresses: &BTreeSet<StepAddress>,
    path: &str,
) -> Result<(), ManifestValidationError> {
    let Some(step_ref) = &session.step_ref else {
        return Ok(());
    };
    if session.mode == SessionMode::New {
        return Err(ManifestValidationError::new(
            format!("{path}.session.step_ref"),
            "step_ref is not allowed with mode new",
        ));
    }
    if !step_addresses.contains(&StepAddress::new(&from.workflow_ref, step_ref)) {
        return Err(ManifestValidationError::new(
            format!("{path}.session.step_ref"),
            format!(
                "unresolved step ref {step_ref:?} in workflow {:?}",
                from.workflow_ref
            ),
        ));
    }
    Ok(())
}

// Sacrum validates the mode and the step's type; the bundle only checks that
// the fork source is portable and belongs to the parent's workflow.
fn validate_wait_children_session(
    session: &Value,
    workflow_ref: &str,
    local_steps: &BTreeMap<String, usize>,
    path: String,
) -> Result<(), ManifestValidationError> {
    let session = session.as_object().ok_or_else(|| {
        ManifestValidationError::new(path.clone(), "session must be a JSON object")
    })?;
    if session.contains_key("step_id") {
        return Err(ManifestValidationError::new(
            format!("{path}.step_id"),
            "persisted step_id is not portable; use step_ref",
        ));
    }
    match session.get("step_ref") {
        Some(Value::String(step_ref)) if local_steps.contains_key(step_ref) => Ok(()),
        Some(Value::String(step_ref)) => Err(ManifestValidationError::new(
            format!("{path}.step_ref"),
            format!("unresolved step ref {step_ref:?} in workflow {workflow_ref:?}"),
        )),
        Some(_) => Err(ManifestValidationError::new(
            format!("{path}.step_ref"),
            "step_ref must be a string",
        )),
        None => Err(ManifestValidationError::new(
            format!("{path}.step_ref"),
            "symbolic step_ref is required",
        )),
    }
}

fn validate_step_address(
    address: &StepAddress,
    expected_workflow: &str,
    local_steps: &BTreeMap<String, usize>,
    path: String,
    kind: &str,
) -> Result<(), ManifestValidationError> {
    if address.workflow_ref != expected_workflow {
        return Err(ManifestValidationError::new(
            format!("{path}.workflow_ref"),
            format!("{kind} must belong to workflow {expected_workflow:?}"),
        ));
    }
    if !local_steps.contains_key(&address.step_ref) {
        return Err(ManifestValidationError::new(
            format!("{path}.step_ref"),
            format!("unresolved step ref {:?}", address.step_ref),
        ));
    }
    Ok(())
}

fn validate_json_object_or_null(
    value: Option<&Value>,
    path: String,
) -> Result<(), ManifestValidationError> {
    if value.is_some_and(|value| !value.is_object()) {
        return Err(ManifestValidationError::new(
            path,
            "value must be a JSON object",
        ));
    }
    Ok(())
}

fn require_ref(value: &str, path: String) -> Result<(), ManifestValidationError> {
    if value.trim().is_empty() {
        Err(ManifestValidationError::new(
            path,
            "reference must not be empty",
        ))
    } else {
        Ok(())
    }
}

fn require_text(value: &str, path: String) -> Result<(), ManifestValidationError> {
    if value.is_empty() {
        Err(ManifestValidationError::new(
            path,
            "value must not be empty",
        ))
    } else {
        Ok(())
    }
}
