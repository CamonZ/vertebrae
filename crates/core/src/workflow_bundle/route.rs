use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::validation::ManifestValidationError;
use super::{StepAddress, StepRef, WorkflowRef};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteTargetRefs {
    pub step_refs: BTreeMap<String, StepRef>,
    pub workflow_refs: BTreeMap<String, WorkflowRef>,
}

/// Names a route's targets by their bundle refs. Only documented target
/// fields (transitions and `session.step_id`) are rewritten; predicates and
/// metadata stay opaque.
///
/// # Errors
///
/// Fails when a target is missing, is not a string, or names a step or
/// workflow absent from `refs`, i.e. outside the exported bundle.
pub fn symbolize_route_config(
    route_config: &Value,
    refs: &RouteTargetRefs,
) -> Result<Value, ManifestValidationError> {
    let mut result = route_config.clone();
    let object = result.as_object_mut().ok_or_else(|| {
        ManifestValidationError::new("route_config", "route_config must be a JSON object")
    })?;

    if let Some(rules) = object.get_mut("rules") {
        let rules = rules.as_array_mut().ok_or_else(|| {
            ManifestValidationError::new("route_config.rules", "rules must be an array")
        })?;
        for (index, rule) in rules.iter_mut().enumerate() {
            let rule = rule.as_object_mut().ok_or_else(|| {
                ManifestValidationError::new(
                    format!("route_config.rules[{index}]"),
                    "rule must be a JSON object",
                )
            })?;
            rewrite_route_transition(
                rule.get_mut("transition"),
                refs,
                format!("route_config.rules[{index}].transition"),
            )?;
            rewrite_route_session(
                rule.get_mut("session"),
                refs,
                format!("route_config.rules[{index}].session"),
            )?;
        }
    }
    match object.get_mut("default") {
        Some(default) if !default.is_null() => {
            let default = default.as_object_mut().ok_or_else(|| {
                ManifestValidationError::new(
                    "route_config.default",
                    "default must be a JSON object or null",
                )
            })?;
            rewrite_route_transition(
                default.get_mut("transition"),
                refs,
                "route_config.default.transition".to_string(),
            )?;
            rewrite_route_session(
                default.get_mut("session"),
                refs,
                "route_config.default.session".to_string(),
            )?;
        }
        _ => {}
    }
    Ok(result)
}

/// Names a `wait_children` session's fork source by its step ref. A null
/// session is dropped so steps without one export as before.
///
/// # Errors
///
/// Fails when the session is not a JSON object, has no string `step_id`, or
/// names a step absent from `refs`, i.e. outside the parent workflow.
pub fn symbolize_wait_children_config(
    config: &Value,
    refs: &RouteTargetRefs,
) -> Result<Value, ManifestValidationError> {
    let mut result = config.clone();
    let Some(object) = result.as_object_mut() else {
        return Ok(result);
    };
    match object.get_mut("session") {
        Some(Value::Null) => {
            object.remove("session");
        }
        Some(Value::Object(session)) => rewrite_target(
            session,
            "step_id",
            "step_ref",
            &refs.step_refs,
            "session.step_id".to_string(),
        )?,
        Some(_) => {
            return Err(ManifestValidationError::new(
                "session",
                "session must be a JSON object",
            ));
        }
        None => {}
    }
    Ok(result)
}

fn rewrite_route_transition(
    transition: Option<&mut Value>,
    refs: &RouteTargetRefs,
    path: String,
) -> Result<(), ManifestValidationError> {
    let transition = transition.ok_or_else(|| {
        ManifestValidationError::new(path.clone(), "route transition is required")
    })?;
    let transition = transition.as_object_mut().ok_or_else(|| {
        ManifestValidationError::new(path.clone(), "transition must be a JSON object")
    })?;
    let transition_type = transition
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ManifestValidationError::new(format!("{path}.type"), "type must be a string")
        })?;

    match transition_type {
        "intra_workflow" => rewrite_target(
            transition,
            "step_id",
            "step_ref",
            &refs.step_refs,
            format!("{path}.step_id"),
        ),
        "inter_workflow" => {
            if transition.contains_key("step_id") {
                return Err(ManifestValidationError::new(
                    format!("{path}.step_id"),
                    "inter_workflow targets do not support step_id",
                ));
            }
            rewrite_target(
                transition,
                "workflow_id",
                "workflow_ref",
                &refs.workflow_refs,
                format!("{path}.workflow_id"),
            )?;
            Ok(())
        }
        other => Err(ManifestValidationError::new(
            format!("{path}.type"),
            format!("unsupported route transition type {other:?}"),
        )),
    }
}

// A session directive without step_id targets the destination and stays as-is.
fn rewrite_route_session(
    session: Option<&mut Value>,
    refs: &RouteTargetRefs,
    path: String,
) -> Result<(), ManifestValidationError> {
    let Some(session) = session.and_then(Value::as_object_mut) else {
        return Ok(());
    };
    if !session.contains_key("step_id") {
        return Ok(());
    }
    rewrite_target(
        session,
        "step_id",
        "step_ref",
        &refs.step_refs,
        format!("{path}.step_id"),
    )
}

fn rewrite_target(
    transition: &mut Map<String, Value>,
    source_key: &str,
    destination_key: &str,
    refs: &BTreeMap<String, String>,
    path: String,
) -> Result<(), ManifestValidationError> {
    let source = transition.remove(source_key).ok_or_else(|| {
        ManifestValidationError::new(path.clone(), format!("{source_key} is required"))
    })?;
    let source = source.as_str().ok_or_else(|| {
        ManifestValidationError::new(path.clone(), format!("{source_key} must be a string"))
    })?;
    let reference = refs.get(source).ok_or_else(|| {
        ManifestValidationError::new(path, format!("unresolved persisted target ref {source:?}"))
    })?;
    transition.insert(
        destination_key.to_string(),
        Value::String(reference.clone()),
    );
    Ok(())
}

pub(super) struct RouteValidationContext<'a> {
    pub(super) workflow_ref: &'a str,
    pub(super) local_steps: &'a BTreeMap<String, usize>,
    pub(super) workflows: &'a BTreeMap<String, usize>,
    pub(super) outgoing_steps: Option<&'a BTreeSet<StepAddress>>,
    pub(super) outgoing_workflows: &'a BTreeSet<(String, String)>,
}

pub(super) fn validate_route_config(
    route_config: &Value,
    ctx: &RouteValidationContext<'_>,
    path: String,
) -> Result<(), ManifestValidationError> {
    let object = route_config.as_object().ok_or_else(|| {
        ManifestValidationError::new(path.clone(), "route_config must be a JSON object")
    })?;
    if object.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(ManifestValidationError::new(
            format!("{path}.version"),
            "route_config version 1 is required",
        ));
    }
    if object.get("match_policy").and_then(Value::as_str) != Some("exactly_one") {
        return Err(ManifestValidationError::new(
            format!("{path}.match_policy"),
            "match_policy exactly_one is required",
        ));
    }

    let rules = object
        .get("rules")
        .and_then(Value::as_array)
        .filter(|rules| !rules.is_empty())
        .ok_or_else(|| {
            ManifestValidationError::new(format!("{path}.rules"), "rules must be a non-empty array")
        })?;
    let mut rule_ids = BTreeSet::new();
    for (index, rule) in rules.iter().enumerate() {
        validate_route_rule(rule, ctx, &mut rule_ids, format!("{path}.rules[{index}]"))?;
    }

    if let Some(default) = object.get("default").filter(|default| !default.is_null()) {
        let default = default.as_object().ok_or_else(|| {
            ManifestValidationError::new(format!("{path}.default"), "default must be an object")
        })?;
        validate_route_transition(
            default.get("transition"),
            ctx,
            format!("{path}.default.transition"),
        )?;
        validate_route_session(
            default.get("session"),
            ctx,
            format!("{path}.default.session"),
        )?;
    }

    Ok(())
}

fn validate_route_rule<'a>(
    rule: &'a Value,
    ctx: &RouteValidationContext<'_>,
    rule_ids: &mut BTreeSet<&'a str>,
    rule_path: String,
) -> Result<(), ManifestValidationError> {
    let rule = rule
        .as_object()
        .ok_or_else(|| ManifestValidationError::new(rule_path.clone(), "rule must be an object"))?;
    let rule_id = rule.get("id").and_then(Value::as_str).ok_or_else(|| {
        ManifestValidationError::new(format!("{rule_path}.id"), "rule id must be a string")
    })?;
    if rule_id.is_empty() || !rule_ids.insert(rule_id) {
        return Err(ManifestValidationError::new(
            format!("{rule_path}.id"),
            "rule id must be non-empty and unique",
        ));
    }
    if !rule.contains_key("when") {
        return Err(ManifestValidationError::new(
            format!("{rule_path}.when"),
            "rule condition is required",
        ));
    }

    validate_route_transition(
        rule.get("transition"),
        ctx,
        format!("{rule_path}.transition"),
    )?;
    validate_route_session(rule.get("session"), ctx, format!("{rule_path}.session"))
}

// Sacrum validates mode and destination; the bundle only checks that the
// referenced step is portable and belongs to the route's workflow.
fn validate_route_session(
    session: Option<&Value>,
    ctx: &RouteValidationContext<'_>,
    path: String,
) -> Result<(), ManifestValidationError> {
    let Some(session) = session else {
        return Ok(());
    };
    let session = session.as_object().ok_or_else(|| {
        ManifestValidationError::new(path.clone(), "session must be a JSON object")
    })?;
    reject_persisted_ref(session, "step_id", "step_ref", &path)?;
    match session.get("step_ref") {
        None => Ok(()),
        Some(Value::String(step_ref)) if ctx.local_steps.contains_key(step_ref) => Ok(()),
        Some(Value::String(step_ref)) => Err(ManifestValidationError::new(
            format!("{path}.step_ref"),
            format!(
                "unresolved step ref {step_ref:?} in workflow {:?}",
                ctx.workflow_ref
            ),
        )),
        Some(_) => Err(ManifestValidationError::new(
            format!("{path}.step_ref"),
            "step_ref must be a string",
        )),
    }
}

fn validate_route_transition(
    transition: Option<&Value>,
    ctx: &RouteValidationContext<'_>,
    path: String,
) -> Result<(), ManifestValidationError> {
    let transition = transition.ok_or_else(|| {
        ManifestValidationError::new(path.clone(), "route transition is required")
    })?;
    let transition = transition.as_object().ok_or_else(|| {
        ManifestValidationError::new(path.clone(), "transition must be a JSON object")
    })?;

    match transition.get("type").and_then(Value::as_str) {
        Some("intra_workflow") => validate_intra_workflow_transition(transition, ctx, &path),
        Some("inter_workflow") => validate_inter_workflow_transition(transition, ctx, &path),
        Some(other) => Err(ManifestValidationError::new(
            format!("{path}.type"),
            format!("unsupported route transition type {other:?}"),
        )),
        None => Err(ManifestValidationError::new(
            format!("{path}.type"),
            "route transition type is required",
        )),
    }
}

fn validate_intra_workflow_transition(
    transition: &Map<String, Value>,
    ctx: &RouteValidationContext<'_>,
    path: &str,
) -> Result<(), ManifestValidationError> {
    reject_persisted_ref(transition, "workflow_id", "workflow_ref", path)?;
    reject_persisted_ref(transition, "step_id", "step_ref", path)?;

    let step_ref = transition
        .get("step_ref")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ManifestValidationError::new(
                format!("{path}.step_ref"),
                "symbolic step_ref is required",
            )
        })?;
    if !ctx.local_steps.contains_key(step_ref) {
        return Err(ManifestValidationError::new(
            format!("{path}.step_ref"),
            format!(
                "unresolved step ref {step_ref:?} in workflow {:?}",
                ctx.workflow_ref
            ),
        ));
    }
    if !ctx
        .outgoing_steps
        .is_some_and(|targets| targets.contains(&StepAddress::new(ctx.workflow_ref, step_ref)))
    {
        return Err(ManifestValidationError::new(
            format!("{path}.step_ref"),
            format!("route target {step_ref:?} is not an outgoing step edge"),
        ));
    }
    Ok(())
}

fn validate_inter_workflow_transition(
    transition: &Map<String, Value>,
    ctx: &RouteValidationContext<'_>,
    path: &str,
) -> Result<(), ManifestValidationError> {
    reject_persisted_ref(transition, "workflow_id", "workflow_ref", path)?;

    let destination_workflow = transition
        .get("workflow_ref")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ManifestValidationError::new(
                format!("{path}.workflow_ref"),
                "symbolic workflow_ref is required",
            )
        })?;
    if !ctx.workflows.contains_key(destination_workflow) {
        return Err(ManifestValidationError::new(
            format!("{path}.workflow_ref"),
            format!("unresolved workflow ref {destination_workflow:?}"),
        ));
    }
    if !ctx
        .outgoing_workflows
        .contains(&(ctx.workflow_ref.to_string(), destination_workflow.into()))
    {
        return Err(ManifestValidationError::new(
            format!("{path}.workflow_ref"),
            format!("route target {destination_workflow:?} is not an outgoing workflow edge"),
        ));
    }
    Ok(())
}

fn reject_persisted_ref(
    object: &Map<String, Value>,
    forbidden: &str,
    replacement: &str,
    path: &str,
) -> Result<(), ManifestValidationError> {
    if object.contains_key(forbidden) {
        return Err(ManifestValidationError::new(
            format!("{path}.{forbidden}"),
            format!("persisted {forbidden} is not portable; use {replacement}"),
        ));
    }
    Ok(())
}
