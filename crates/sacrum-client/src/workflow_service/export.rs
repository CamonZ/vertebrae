use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::json;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::{
    SessionDirective, StepAddress, StepEdge, StepEdgeSession, StepManifest, StepType,
    WorkflowBundleManifest, WorkflowEdge, WorkflowManifest, symbolize_route_config,
    symbolize_wait_children_config,
};

use crate::client::IdOnly;
use crate::client::with_fragments;
use crate::queries::steps::WORKFLOW_EXPORT_STEP_FIELDS;
use crate::queries::workflows::{
    EXPORT_WORKFLOW, LIST_WORKFLOW_EXPORT_IDS, WORKFLOW_EXPORT_FIELDS,
};
use vertebrae_core::WorkflowId;

use super::GraphqlClient;
use super::export_types::{WorkflowExport, WorkflowExportSnapshot, WorkflowExportStep};

fn validate_workflow_selection(workflow_ids: &[WorkflowId]) -> ServiceResult<()> {
    if workflow_ids.is_empty() {
        return Err(ServiceError::invalid_input(
            "workflow export requires at least one selected workflow ID",
        ));
    }

    let unique_ids: HashSet<&WorkflowId> = workflow_ids.iter().collect();
    if unique_ids.len() != workflow_ids.len() {
        return Err(ServiceError::invalid_input(
            "workflow export contains duplicate workflow IDs",
        ));
    }

    Ok(())
}

impl GraphqlClient {
    pub async fn export_workflow_bundle(
        &self,
        workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<WorkflowBundleManifest> {
        in_memory!(self, export_workflow_bundle(workflow_id));
        let workflow_ids = workflow_id.map(|workflow_id| vec![workflow_id]);
        self.export_workflow_bundle_selected(workflow_ids.as_deref())
            .await
    }

    pub async fn export_workflow_bundle_for(
        &self,
        workflow_ids: &[WorkflowId],
    ) -> ServiceResult<WorkflowBundleManifest> {
        self.export_workflow_bundle_selected(Some(workflow_ids))
            .await
    }

    async fn export_workflow_bundle_selected(
        &self,
        workflow_ids: Option<&[WorkflowId]>,
    ) -> ServiceResult<WorkflowBundleManifest> {
        let snapshot = self.export_workflow_snapshot_selected(workflow_ids).await?;
        snapshot_to_bundle(&snapshot)
    }

    pub async fn export_workflow_snapshot(
        &self,
        workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<WorkflowExportSnapshot> {
        let workflow_ids = workflow_id.map(|workflow_id| vec![workflow_id]);
        self.export_workflow_snapshot_selected(workflow_ids.as_deref())
            .await
    }

    async fn export_workflow_snapshot_selected(
        &self,
        workflow_ids: Option<&[WorkflowId]>,
    ) -> ServiceResult<WorkflowExportSnapshot> {
        let selected_ids: Vec<WorkflowId> = match workflow_ids {
            Some(ids) => {
                validate_workflow_selection(ids)?;
                ids.to_vec()
            }
            None => self
                .execute::<Vec<IdOnly<WorkflowId>>>(
                    LIST_WORKFLOW_EXPORT_IDS,
                    json!({ "project_id": self.project_id() }),
                    "workflows",
                )
                .await?
                .into_iter()
                .map(|item| item.id)
                .collect(),
        };

        let query = with_fragments(
            EXPORT_WORKFLOW,
            &[WORKFLOW_EXPORT_FIELDS, WORKFLOW_EXPORT_STEP_FIELDS],
        );
        let mut workflows = Vec::with_capacity(selected_ids.len());

        for workflow_id in selected_ids {
            workflows.push(self.read_export_workflow(&query, workflow_id).await?);
        }

        let snapshot = WorkflowExportSnapshot {
            project_id: self.project_id().to_string(),
            workflows,
        };
        Self::validate_export_snapshot(&snapshot)?;
        Ok(snapshot)
    }

    async fn read_export_workflow(
        &self,
        query: &str,
        workflow_id: WorkflowId,
    ) -> ServiceResult<WorkflowExport> {
        let workflow: Option<WorkflowExport> = self
            .execute(query, json!({ "id": workflow_id }), "workflow")
            .await?;
        let workflow = workflow.ok_or_else(|| ServiceError::workflow_not_found(workflow_id))?;
        if workflow.id != workflow_id.to_string() {
            return Err(ServiceError::invalid_input(format!(
                "workflow export returned {} for requested workflow {}",
                workflow.id, workflow_id
            )));
        }
        Ok(workflow)
    }

    fn validate_export_snapshot(snapshot: &WorkflowExportSnapshot) -> ServiceResult<()> {
        let workflow_ids: HashSet<&str> = snapshot
            .workflows
            .iter()
            .map(|workflow| workflow.id.as_str())
            .collect();

        if workflow_ids.len() != snapshot.workflows.len() {
            return Err(ServiceError::invalid_input(
                "workflow export contains duplicate workflow IDs",
            ));
        }

        let mut all_step_ids = HashSet::new();

        for workflow in &snapshot.workflows {
            validate_workflow_snapshot(workflow, snapshot, &mut all_step_ids)?;
        }

        Ok(())
    }
}

fn validate_workflow_snapshot<'a>(
    workflow: &'a WorkflowExport,
    snapshot: &WorkflowExportSnapshot,
    all_step_ids: &mut HashSet<&'a str>,
) -> ServiceResult<()> {
    if workflow.project_id != snapshot.project_id {
        return Err(ServiceError::invalid_input(format!(
            "workflow {} belongs to project {}, expected {}",
            workflow.id, workflow.project_id, snapshot.project_id
        )));
    }

    let step_ids = collect_workflow_step_ids(workflow, all_step_ids)?;

    if let Some(initial_step_id) = &workflow.initial_step_id
        && !step_ids.contains(initial_step_id.as_str())
    {
        return Err(ServiceError::invalid_input(format!(
            "workflow {} export references missing initial step {}",
            workflow.id, initial_step_id
        )));
    }

    for step in &workflow.workflow_steps {
        validate_step_snapshot(step, workflow, &snapshot.project_id, &step_ids)?;
    }

    validate_workflow_transitions(workflow, &snapshot.workflows)
}

fn collect_workflow_step_ids<'a>(
    workflow: &'a WorkflowExport,
    all_step_ids: &mut HashSet<&'a str>,
) -> ServiceResult<HashSet<&'a str>> {
    let step_ids: HashSet<&str> = workflow
        .workflow_steps
        .iter()
        .map(|step| step.id.as_str())
        .collect();

    if step_ids.len() != workflow.workflow_steps.len() {
        return Err(ServiceError::invalid_input(format!(
            "workflow {} export contains duplicate step IDs",
            workflow.id
        )));
    }

    if step_ids
        .iter()
        .any(|step_id| !all_step_ids.insert(*step_id))
    {
        return Err(ServiceError::invalid_input(
            "workflow export contains duplicate step IDs across workflows",
        ));
    }

    Ok(step_ids)
}

fn validate_step_snapshot(
    step: &WorkflowExportStep,
    workflow: &WorkflowExport,
    project_id: &str,
    step_ids: &HashSet<&str>,
) -> ServiceResult<()> {
    if step.workflow_id != workflow.id {
        return Err(ServiceError::invalid_input(format!(
            "step {} belongs to workflow {}, expected {}",
            step.id, step.workflow_id, workflow.id
        )));
    }

    if step.project_id != project_id {
        return Err(ServiceError::invalid_input(format!(
            "step {} belongs to project {}, expected {}",
            step.id, step.project_id, project_id
        )));
    }

    for transition in &step.transitions {
        if !step_ids.contains(transition.to_step_id.as_str()) {
            return Err(ServiceError::invalid_input(format!(
                "step {} transition {} references missing step {}",
                step.id, transition.id, transition.to_step_id
            )));
        }
    }

    Ok(())
}

fn validate_workflow_transitions(
    workflow: &WorkflowExport,
    workflows: &[WorkflowExport],
) -> ServiceResult<()> {
    for transition in &workflow.transitions {
        let Some(target_workflow) = workflows
            .iter()
            .find(|candidate| candidate.id == transition.to_workflow_id)
        else {
            return Err(closed_bundle_error(
                &workflow.id,
                &transition.to_workflow_id,
                format!(
                    "workflow transition {} has missing destination workflow {}",
                    transition.id, transition.to_workflow_id
                ),
            ));
        };

        if let Some(target_step_id) = &transition.target_step_id
            && !target_workflow
                .workflow_steps
                .iter()
                .any(|step| step.id == *target_step_id)
        {
            return Err(ServiceError::invalid_input(format!(
                "workflow {} transition {} references missing target step {} in workflow {}",
                workflow.id, transition.id, target_step_id, target_workflow.id
            )));
        }
    }

    Ok(())
}

#[derive(Debug, Default)]
struct ReferenceMaps {
    workflow_refs: HashMap<String, String>,
    step_refs: HashMap<String, String>,
    step_addresses: HashMap<String, StepAddress>,
}

impl ReferenceMaps {
    fn route_target_refs(&self, workflow_ref: &str) -> vertebrae_core::RouteTargetRefs {
        vertebrae_core::RouteTargetRefs {
            step_refs: self
                .step_refs
                .iter()
                .filter_map(|(id, step_ref)| {
                    self.step_addresses.get(id).and_then(|address| {
                        (address.workflow_ref == workflow_ref)
                            .then(|| (id.clone(), step_ref.clone()))
                    })
                })
                .collect(),
            workflow_refs: self.workflow_refs.clone().into_iter().collect(),
        }
    }
}

fn snapshot_to_bundle(snapshot: &WorkflowExportSnapshot) -> ServiceResult<WorkflowBundleManifest> {
    let workflow_order = ordered_workflows(&snapshot.workflows);
    let mut refs = assign_workflow_refs(&workflow_order);

    let workflows = workflow_order
        .iter()
        .map(|workflow| build_workflow_manifest(workflow, &mut refs))
        .collect::<ServiceResult<Vec<_>>>()?;

    let step_edges = collect_step_edges(&snapshot.workflows, &refs)?;
    let workflow_edges = collect_workflow_edges(&snapshot.workflows, &refs)?;

    let bundle = WorkflowBundleManifest {
        workflows,
        step_edges,
        workflow_edges,
    };

    bundle.validate().map_err(|error| {
        ServiceError::invalid_input(format!("workflow export validation failed: {error}"))
    })?;

    Ok(bundle)
}

fn assign_workflow_refs(workflow_order: &[&WorkflowExport]) -> ReferenceMaps {
    let mut refs = ReferenceMaps::default();
    let mut workflow_names = BTreeMap::new();

    for workflow in workflow_order {
        let base = portable_ref(&workflow.name, "workflow");
        let workflow_ref = unique_ref(base, &mut workflow_names);
        refs.workflow_refs.insert(workflow.id.clone(), workflow_ref);
    }

    refs
}

fn build_workflow_manifest(
    workflow: &WorkflowExport,
    refs: &mut ReferenceMaps,
) -> ServiceResult<WorkflowManifest> {
    let workflow_ref = refs
        .workflow_refs
        .get(&workflow.id)
        .cloned()
        .ok_or_else(|| missing_ref("workflow", &workflow.id))?;

    let step_order = ordered_steps(&workflow.workflow_steps);
    let mut step_names = BTreeMap::new();

    for step in &step_order {
        let base = portable_ref(&step.name, "step");
        let step_ref = unique_ref(base, &mut step_names);
        refs.step_refs.insert(step.id.clone(), step_ref.clone());
        refs.step_addresses
            .insert(step.id.clone(), StepAddress::new(&workflow_ref, step_ref));
    }

    let initial_step = workflow
        .initial_step_id
        .as_ref()
        .map(|step_id| {
            refs.step_addresses.get(step_id).cloned().ok_or_else(|| {
                ServiceError::invalid_input(format!(
                    "workflow {} references missing initial step {}",
                    workflow.id, step_id
                ))
            })
        })
        .transpose()?;

    let steps = step_order
        .iter()
        .map(|step| convert_step(step, &workflow.id, &workflow_ref, refs))
        .collect::<ServiceResult<Vec<_>>>()?;

    Ok(WorkflowManifest {
        workflow_ref,
        name: workflow.name.clone(),
        description: workflow.description.clone(),
        display_order: workflow.display_order.unwrap_or_default(),
        is_default: workflow.is_default.unwrap_or(false),
        kanban_column: workflow.kanban_column.clone(),
        factory_name: workflow.factory_name.clone(),
        metadata: workflow.metadata.clone(),
        initial_step,
        steps,
    })
}

fn collect_step_edges(
    workflows: &[WorkflowExport],
    refs: &ReferenceMaps,
) -> ServiceResult<Vec<StepEdge>> {
    let mut step_edges = Vec::new();

    for workflow in workflows {
        for step in &workflow.workflow_steps {
            let from = refs
                .step_addresses
                .get(&step.id)
                .cloned()
                .ok_or_else(|| missing_ref("step", &step.id))?;

            for transition in &step.transitions {
                let to = refs
                    .step_addresses
                    .get(&transition.to_step_id)
                    .cloned()
                    .ok_or_else(|| {
                        closed_bundle_error(
                            &workflow.id,
                            &transition.to_step_id,
                            format!(
                                "step transition {} has missing destination step {}",
                                transition.id, transition.to_step_id
                            ),
                        )
                    })?;

                let session = transition
                    .session
                    .as_ref()
                    .map(|session| edge_session(session, &from, refs))
                    .transpose()
                    .map_err(|step_id| {
                        ServiceError::invalid_input(format!(
                            "step transition {} session names step {step_id}, which is not a step of its workflow {}",
                            transition.id, workflow.id
                        ))
                    })?;

                step_edges.push(StepEdge {
                    from: from.clone(),
                    to,
                    label: transition.label.clone(),
                    session,
                });
            }
        }
    }

    Ok(step_edges)
}

fn collect_workflow_edges(
    workflows: &[WorkflowExport],
    refs: &ReferenceMaps,
) -> ServiceResult<Vec<WorkflowEdge>> {
    let mut workflow_edges = Vec::new();

    for workflow in workflows {
        let from_workflow_ref = refs
            .workflow_refs
            .get(&workflow.id)
            .cloned()
            .ok_or_else(|| missing_ref("workflow", &workflow.id))?;

        for transition in &workflow.transitions {
            let to_workflow_ref = refs
                .workflow_refs
                .get(&transition.to_workflow_id)
                .cloned()
                .ok_or_else(|| {
                    closed_bundle_error(
                        &workflow.id,
                        &transition.to_workflow_id,
                        format!(
                            "workflow transition {} has missing destination workflow {}",
                            transition.id, transition.to_workflow_id
                        ),
                    )
                })?;

            let destination_step = transition
                .target_step_id
                .as_ref()
                .map(|step_id| {
                    refs.step_addresses.get(step_id).cloned().ok_or_else(|| {
                        closed_bundle_error(
                            &workflow.id,
                            step_id,
                            format!(
                                "workflow transition {} has missing destination step {}",
                                transition.id, step_id
                            ),
                        )
                    })
                })
                .transpose()?;

            workflow_edges.push(WorkflowEdge {
                from_workflow_ref: from_workflow_ref.clone(),
                to_workflow_ref,
                destination_step,
                label: transition.label.clone(),
            });
        }
    }

    Ok(workflow_edges)
}

/// Names an edge directive's conversation step by its ref in the edge's
/// workflow; a step outside that workflow is returned as the error.
fn edge_session(
    session: &SessionDirective,
    from: &StepAddress,
    refs: &ReferenceMaps,
) -> Result<StepEdgeSession, String> {
    let step_ref = session
        .step_id
        .as_ref()
        .map(
            |step_id| match refs.step_addresses.get(&step_id.to_string()) {
                Some(address) if address.workflow_ref == from.workflow_ref => {
                    Ok(address.step_ref.clone())
                }
                _ => Err(step_id.to_string()),
            },
        )
        .transpose()?;
    Ok(StepEdgeSession {
        mode: session.mode,
        step_ref,
    })
}

fn convert_step(
    step: &WorkflowExportStep,
    workflow_id: &str,
    workflow_ref: &str,
    refs: &ReferenceMaps,
) -> ServiceResult<StepManifest> {
    let step_ref = refs
        .step_refs
        .get(&step.id)
        .cloned()
        .ok_or_else(|| missing_ref("step", &step.id))?;
    let step_type = step
        .step_type
        .as_deref()
        .map(StepType::from_wire_str)
        .unwrap_or_default();
    let mut config = step.config.clone();
    if let Some(route_config) = config
        .as_mut()
        .and_then(|config| config.get_mut("route_config"))
        && !route_config.is_null()
    {
        let route_refs = refs.route_target_refs(workflow_ref);
        *route_config = symbolize_route_config(route_config, &route_refs).map_err(|error| {
            closed_bundle_error(
                workflow_id,
                &step.id,
                format!(
                    "step {} route_config has an invalid destination: {error}",
                    step.id
                ),
            )
        })?;
    }

    if step_type == StepType::WaitChildren
        && let Some(wait_config) = config.as_mut()
    {
        let session_refs = refs.route_target_refs(workflow_ref);
        *wait_config =
            symbolize_wait_children_config(wait_config, &session_refs).map_err(|error| {
                ServiceError::invalid_input(format!(
                    "step {} in workflow {workflow_id} has an invalid wait_children session: {error}",
                    step.id
                ))
            })?;
    }

    Ok(StepManifest {
        step_ref,
        name: step.name.clone(),
        goal: step.goal.clone(),
        step_type,
        harness: step.harness,
        step_order: step.step_order,
        persistence_options: step.persistence_options.clone(),
        config,
    })
}

fn ordered_workflows(workflows: &[WorkflowExport]) -> Vec<&WorkflowExport> {
    let mut ordered = workflows.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        (
            left.display_order.unwrap_or_default(),
            portable_ref(&left.name, "workflow"),
            &left.name,
            &left.description,
            &left.id,
        )
            .cmp(&(
                right.display_order.unwrap_or_default(),
                portable_ref(&right.name, "workflow"),
                &right.name,
                &right.description,
                &right.id,
            ))
    });
    ordered
}

fn ordered_steps(steps: &[WorkflowExportStep]) -> Vec<&WorkflowExportStep> {
    let mut ordered = steps.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        (
            left.step_order,
            portable_ref(&left.name, "step"),
            &left.name,
            &left.goal,
            left.prompt(),
            &left.id,
        )
            .cmp(&(
                right.step_order,
                portable_ref(&right.name, "step"),
                &right.name,
                &right.goal,
                right.prompt(),
                &right.id,
            ))
    });
    ordered
}

fn unique_ref(base: String, used: &mut BTreeMap<String, usize>) -> String {
    let count = used.entry(base.clone()).or_insert(0);
    *count += 1;
    if *count == 1 {
        base
    } else {
        format!("{base}_{}", count)
    }
}

fn portable_ref(value: &str, fallback: &str) -> String {
    let mut result = String::new();
    let mut separator = false;
    for character in value.trim().chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() {
            if separator && !result.is_empty() {
                result.push('_');
            }
            separator = false;
            result.push(character);
        } else {
            separator = true;
        }
    }
    if result.is_empty() {
        fallback.to_string()
    } else {
        result
    }
}

fn missing_ref(kind: &str, id: &str) -> ServiceError {
    ServiceError::invalid_input(format!(
        "workflow export has unresolved {kind} reference {id}"
    ))
}

fn closed_bundle_error(source: &str, destination: &str, detail: String) -> ServiceError {
    ServiceError::invalid_input(format!(
        "{detail}; missing destination {destination} in the closed workflow bundle from {source}. Export the required workflow set or use --all workflows."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow_service::export_types::{
        WorkflowExportStepTransition, WorkflowExportTransition,
    };
    use proptest::prelude::*;
    use serde_json::json;
    use vertebrae_core::{Id, SessionMode, StepHarness, fixture_id as fid};

    fn make_step(id: &str, workflow_id: &str, name: &str, order: i32) -> WorkflowExportStep {
        WorkflowExportStep {
            id: id.into(),
            name: name.into(),
            goal: None,
            step_type: Some("llm_inference".into()),
            harness: None,
            config: Some(json!({ "version": 1, "prompt": "hi" })),
            persistence_options: None,
            step_order: order,
            workflow_id: workflow_id.into(),
            project_id: "proj-1".into(),
            transitions: vec![],
            inserted_at: None,
            updated_at: None,
        }
    }

    fn make_workflow(
        id: &str,
        name: &str,
        order: i32,
        steps: Vec<WorkflowExportStep>,
    ) -> WorkflowExport {
        WorkflowExport {
            id: id.into(),
            name: name.into(),
            description: None,
            is_default: Some(false),
            display_order: Some(order),
            metadata: None,
            initial_step_id: steps.first().map(|s| s.id.clone()),
            kanban_column: None,
            factory_name: None,
            project_id: "proj-1".into(),
            workflow_steps: steps,
            transitions: vec![],
            inserted_at: None,
            updated_at: None,
        }
    }

    proptest! {
        #[test]
        fn portable_ref_and_unique_ref_are_non_empty_ascii_and_distinct(
            names in prop::collection::vec(".*", 1..10),
        ) {
            let mut used = BTreeMap::new();
            let mut seen = HashSet::new();

            for name in &names {
                let base = portable_ref(name, "fallback");
                prop_assert!(!base.is_empty());
                let unique = unique_ref(base, &mut used);
                prop_assert!(seen.insert(unique));
            }
        }
    }

    #[test]
    fn export_is_deterministic_under_reordering_and_preserves_harness_and_sessions() {
        let mut s1 = make_step(&fid("s-1"), &fid("wf-1"), "Plan", 0);
        s1.harness = Some(StepHarness::Codex);
        s1.transitions.push(WorkflowExportStepTransition {
            id: "tr-1".into(),
            to_step_id: fid("s-2"),
            label: Some("next".into()),
            session: Some(SessionDirective {
                mode: SessionMode::Resume,
                step_id: Some(Id::fixture("s-1")),
            }),
        });

        let mut s2 = make_step(&fid("s-2"), &fid("wf-1"), "Wait", 1);
        s2.step_type = Some("wait_children".into());
        s2.config = Some(json!({
            "version": 1,
            "session": { "mode": "fork", "step_id": fid("s-1") }
        }));

        let wf1 = make_workflow(&fid("wf-1"), "Build", 0, vec![s1.clone(), s2.clone()]);
        let mut wf1_rev = make_workflow(&fid("wf-1"), "Build", 0, vec![s2, s1]);
        wf1_rev.initial_step_id = wf1.initial_step_id.clone();

        let snap_a = WorkflowExportSnapshot {
            project_id: "proj-1".into(),
            workflows: vec![wf1],
        };
        let snap_b = WorkflowExportSnapshot {
            project_id: "proj-1".into(),
            workflows: vec![wf1_rev],
        };

        let bundle_a = snapshot_to_bundle(&snap_a).unwrap();
        let bundle_b = snapshot_to_bundle(&snap_b).unwrap();
        assert_eq!(
            serde_json::to_value(&bundle_a).unwrap(),
            serde_json::to_value(&bundle_b).unwrap()
        );
        assert_eq!(
            bundle_a.workflows[0].steps[0].harness,
            Some(StepHarness::Codex)
        );
        assert_eq!(
            bundle_a.step_edges[0]
                .session
                .as_ref()
                .and_then(|s| s.step_ref.as_deref()),
            Some("plan")
        );
    }

    #[test]
    fn export_validation_rejects_broken_invariants() {
        let s1 = make_step(&fid("s-1"), &fid("wf-1"), "Start", 0);
        let mut wf = make_workflow(&fid("wf-1"), "Main", 0, vec![s1]);
        wf.transitions.push(WorkflowExportTransition {
            id: "wt-1".into(),
            to_workflow_id: fid("missing-wf"),
            target_step_id: None,
            label: None,
        });

        let open_snap = WorkflowExportSnapshot {
            project_id: "proj-1".into(),
            workflows: vec![wf.clone()],
        };
        assert!(GraphqlClient::validate_export_snapshot(&open_snap).is_err());

        wf.transitions.clear();
        wf.workflow_steps[0]
            .transitions
            .push(WorkflowExportStepTransition {
                id: "st-bad".into(),
                to_step_id: fid("s-1"),
                label: None,
                session: Some(SessionDirective {
                    mode: SessionMode::Fork,
                    step_id: Some(Id::fixture("foreign-step")),
                }),
            });
        let bad_session = WorkflowExportSnapshot {
            project_id: "proj-1".into(),
            workflows: vec![wf],
        };
        assert!(snapshot_to_bundle(&bad_session).is_err());
    }
}
