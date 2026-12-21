use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::json;
use vertebrae_core::StepHarness;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{
    RouteConfig, SessionDirective, Step, StepConfig, StepKind, StepType, StepUpdate,
};

use vertebrae_core::validate_step_config;

use crate::client::{GraphqlClient, IdOnly, with_fragments};
use crate::error::SacrumClientError;
use crate::queries::steps::{
    CREATE_EXECUTE_STEP, CREATE_STEP, DELETE_STEP, GET_STEP, LIST_STEPS, RESOLVE_STEP_SHORT_ID,
    STEP_FIELDS, SYNC_STEP_TRANSITIONS, update_step_query,
};
use crate::queries::workflows::{LIST_WORKFLOWS, WORKFLOW_FIELDS};
use vertebrae_core::{StepId, WorkflowId};

/// The outgoing transition rows of a step, including the labels the core
/// [`Step`] does not carry. Sacrum replaces the whole outgoing set on sync,
/// so updates must resend each kept row's label and session directive.
#[derive(Debug, Deserialize)]
struct StepTransitionRows {
    #[serde(default)]
    transitions: Option<Vec<StepTransitionRow>>,
}

#[derive(Debug, Deserialize)]
struct StepTransitionRow {
    to_step_id: StepId,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    session: Option<SessionDirective>,
}

/// The owning workflow of an updated step.
#[derive(Debug, Deserialize)]
struct StepWorkflowId {
    workflow_id: WorkflowId,
}

#[derive(Default)]
struct TransitionWrites {
    before_config: Option<Vec<serde_json::Value>>,
    after_config: Option<Vec<serde_json::Value>>,
    rollback: Option<Vec<serde_json::Value>>,
}

impl GraphqlClient {
    fn validate_stop_transitions(
        step_type: &StepType,
        transitions_to: &[StepId],
    ) -> ServiceResult<()> {
        if matches!(step_type, StepType::Stop) && transitions_to.len() != 1 {
            return Err(ServiceError::validation_failed(
                "stop steps must have exactly one outgoing transition",
            ));
        }

        Ok(())
    }

    fn validate_transition_sessions<'a>(
        destinations: &[StepId],
        sessions: impl IntoIterator<Item = &'a StepId>,
    ) -> ServiceResult<()> {
        match sessions
            .into_iter()
            .find(|to_id| !destinations.contains(to_id))
        {
            Some(to_id) => Err(ServiceError::validation_failed(format!(
                "transition session names step {to_id}, which is not an outgoing transition"
            ))),
            None => Ok(()),
        }
    }

    /// One `StepTransitionInput` per destination. Sacrum replaces the whole
    /// outgoing set, so a kept transition carries its current label and
    /// session directive unless `sessions` sets or clears the directive.
    fn transition_inputs(
        destinations: &[StepId],
        existing: &[StepTransitionRow],
        sessions: &BTreeMap<StepId, Option<SessionDirective>>,
    ) -> ServiceResult<Vec<serde_json::Value>> {
        destinations
            .iter()
            .map(|to_id| {
                let current = existing.iter().find(|t| &t.to_step_id == to_id);
                let session = match sessions.get(to_id) {
                    Some(session) => session.as_ref(),
                    None => current.and_then(|t| t.session.as_ref()),
                };
                let mut input = json!({ "to_step_id": to_id });
                if let Some(label) = current.and_then(|t| t.label.as_ref()) {
                    input["label"] = json!(label);
                }
                if let Some(session) = session {
                    input["session"] = json!(Self::json_variable(session, "session")?);
                }
                Ok(input)
            })
            .collect()
    }

    fn json_variable(value: &impl serde::Serialize, label: &str) -> ServiceResult<String> {
        serde_json::to_string(value)
            .map_err(|e| ServiceError::validation_failed(format!("Invalid {label}: {e}")))
    }

    fn create_step_variables(step: &Step, execute: bool) -> ServiceResult<serde_json::Value> {
        let mut variables = json!({
            "workflow_id": step.workflow_id,
            "name": step.name,
            "goal": step.goal,
            "step_type": step.step_type().as_str(),
            "step_order": step.order,
        });
        if !execute {
            // Preserve the legacy default for existing inference callers.
            let harness = step.harness.unwrap_or(StepHarness::Claude);
            variables["harness"] = json!(harness.as_str());
        }
        if let Some(config) = step.config() {
            variables["config"] = json!(Self::json_variable(config, "config")?);
        }
        if let Some(options) = &step.persistence_options {
            variables["persistence_options"] =
                json!(Self::json_variable(options, "persistence options")?);
        }

        Ok(variables)
    }

    pub async fn create_step(&self, step: &Step) -> ServiceResult<Step> {
        in_memory!(self, create_step(step));
        Self::validate_stop_transitions(&step.step_type(), &step.transitions_to)?;
        Self::validate_transition_sessions(&step.transitions_to, step.transition_sessions.keys())?;
        validate_step_config(step)?;

        let route_config = step
            .route_config()
            .filter(|_| !step.transitions_to.is_empty())
            .cloned();
        let draft = match &route_config {
            Some(_) => step
                .clone()
                .with_kind(StepKind::Configured(StepConfig::Route(
                    RouteConfig::default(),
                ))),
            None => step.clone(),
        };

        let execute = matches!(step.step_type(), StepType::Execute);
        let mutation = if execute {
            CREATE_EXECUTE_STEP
        } else {
            CREATE_STEP
        };
        let query = with_fragments(mutation, &[STEP_FIELDS]);
        let variables = Self::create_step_variables(&draft, execute)?;

        let created: Step = self
            .execute(&query, variables, "create_workflow_step")
            .await?;
        let Some(step_id) = created.id.filter(|_| !step.transitions_to.is_empty()) else {
            return Ok(created);
        };

        match self.connect_created_step(step_id, step, route_config).await {
            Ok(connected) => Ok(connected),
            Err(error) => {
                let _ = self.delete_step(step_id).await;
                Err(error)
            }
        }
    }

    async fn connect_created_step(
        &self,
        id: StepId,
        step: &Step,
        route_config: Option<serde_json::Value>,
    ) -> ServiceResult<Step> {
        let sessions = step
            .transition_sessions
            .iter()
            .map(|(to_id, session)| (*to_id, Some(session.clone())))
            .collect();
        let transitions = Self::transition_inputs(&step.transitions_to, &[], &sessions)?;
        let connected = self.sync_transitions(id, &transitions).await?;

        let Some(route_config) = route_config else {
            return Ok(connected);
        };

        let updates = StepUpdate::new().with_route_config(Some(route_config));
        self.write_step(id, &updates).await
    }

    async fn sync_transitions(
        &self,
        id: StepId,
        transitions: &[serde_json::Value],
    ) -> ServiceResult<Step> {
        let query = with_fragments(SYNC_STEP_TRANSITIONS, &[STEP_FIELDS]);
        let variables = json!({ "id": id, "transitions": transitions });

        Ok(self
            .execute(&query, variables, "sync_step_transitions")
            .await?)
    }

    async fn write_step<T: serde::de::DeserializeOwned>(
        &self,
        id: StepId,
        updates: &StepUpdate,
    ) -> ServiceResult<T> {
        let query = with_fragments(&update_step_query(updates), &[STEP_FIELDS]);
        let variables = Self::update_step_variables(id, updates)?;

        Ok(self
            .execute(&query, variables, "update_workflow_step")
            .await?)
    }

    pub async fn create_step_with_id(&self, _id: StepId, step: &Step) -> ServiceResult<Step> {
        in_memory!(self, create_step_with_id(_id, step));
        // Backend generates IDs; ignore caller-provided ID
        self.create_step(step).await
    }

    pub async fn get_step(&self, id: StepId) -> ServiceResult<Option<Step>> {
        in_memory!(self, get_step(id));
        let query = with_fragments(GET_STEP, &[STEP_FIELDS]);
        let variables = json!({ "id": id });

        match self
            .execute::<Step>(&query, variables, "workflow_step")
            .await
        {
            Ok(step) => Ok(Some(step)),
            Err(SacrumClientError::GraphqlError { ref messages, .. })
                if messages
                    .iter()
                    .any(|m| m.contains("not_found") || m.contains("Not Found")) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub async fn resolve_step_id(
        &self,
        prefix: &str,
        workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<StepId> {
        in_memory!(self, resolve_step_id(prefix, workflow_id));
        // Backend's resolve_step_short_id is scoped to a workflow. If the caller
        // didn't supply one, iterate workflows and aggregate matches client-side.
        if let Some(wf_id) = workflow_id {
            let variables = json!({
                "project_id": self.project_id(),
                "workflow_id": wf_id,
                "prefix": prefix,
            });

            let response: IdOnly<StepId> = self
                .execute(RESOLVE_STEP_SHORT_ID, variables, "resolve_step_short_id")
                .await?;

            return Ok(response.id);
        }

        // No workflow context: scan all steps in the project. We tolerate the
        // GraphQL error we'd otherwise hit on a per-workflow miss because we
        // want to surface a single project-scoped result.
        let prefix_lower = prefix.to_lowercase();
        let steps = self.list_all_steps().await?;
        let matches: Vec<StepId> = steps
            .into_iter()
            .filter_map(|s| s.id)
            .filter(|id| id.to_string().starts_with(&prefix_lower))
            .collect();

        match matches.as_slice() {
            [] => Err(ServiceError::validation_failed(format!(
                "step with prefix '{}' not found",
                prefix
            ))),
            [id] => Ok(*id),
            _ => Err(ServiceError::validation_failed(format!(
                "ambiguous prefix '{}': multiple steps match: {}",
                prefix,
                matches
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    pub async fn list_steps_for_workflow(
        &self,
        workflow_id: WorkflowId,
    ) -> ServiceResult<Vec<Step>> {
        in_memory!(self, list_steps_for_workflow(workflow_id));
        let query = with_fragments(LIST_STEPS, &[STEP_FIELDS]);
        let variables = json!({ "workflow_id": workflow_id });

        Ok(self.execute(&query, variables, "workflow_steps").await?)
    }

    fn update_step_variables(id: StepId, updates: &StepUpdate) -> ServiceResult<serde_json::Value> {
        let mut variables = json!({ "id": id });

        if let Some(name) = &updates.name {
            variables["name"] = json!(name);
        }
        if let Some(goal) = &updates.goal {
            variables["goal"] = json!(goal);
        }
        if let Some(harness) = updates.harness {
            variables["harness"] = json!(harness.as_str());
        }
        if let Some(config) = &updates.config {
            variables["config"] = json!(Self::json_variable(config, "config")?);
        }
        if let Some(order) = updates.order {
            variables["step_order"] = json!(order);
        }
        match &updates.persistence_options {
            Some(Some(options)) => {
                variables["persistence_options"] =
                    json!(Self::json_variable(options, "persistence options")?);
            }
            Some(None) => {
                variables["persistence_options"] = serde_json::Value::Null;
            }
            None => {}
        }

        Ok(variables)
    }

    pub async fn update_step(&self, id: StepId, updates: &StepUpdate) -> ServiceResult<WorkflowId> {
        in_memory!(self, update_step(id, updates));
        let transitions = if updates.changes_transitions() {
            Self::plan_transition_writes(&self.outgoing_transitions(id).await?, updates)?
        } else {
            TransitionWrites::default()
        };

        if let Some(widened) = &transitions.before_config {
            self.sync_transitions(id, widened).await?;
        }

        let written = self.write_step::<StepWorkflowId>(id, updates).await;
        if let (Err(_), Some(previous)) = (&written, &transitions.rollback) {
            let _ = self.sync_transitions(id, previous).await;
        }
        let response = written?;

        if let Some(final_set) = &transitions.after_config {
            self.sync_transitions(id, final_set).await?;
        }

        Ok(response.workflow_id)
    }

    async fn outgoing_transitions(&self, id: StepId) -> ServiceResult<Vec<StepTransitionRow>> {
        let query = with_fragments(GET_STEP, &[STEP_FIELDS]);
        let row: StepTransitionRows = self
            .execute(&query, json!({ "id": id }), "workflow_step")
            .await?;

        Ok(row.transitions.unwrap_or_default())
    }

    fn plan_transition_writes(
        existing: &[StepTransitionRow],
        updates: &StepUpdate,
    ) -> ServiceResult<TransitionWrites> {
        let current: Vec<StepId> = existing.iter().map(|t| t.to_step_id).collect();
        let destinations = updates.transitions_to.as_ref().unwrap_or(&current);
        Self::validate_transition_sessions(destinations, updates.transition_sessions.keys())?;

        let inputs = |targets: &[StepId]| {
            Self::transition_inputs(targets, existing, &updates.transition_sessions)
        };
        let after_config = Some(inputs(destinations)?);
        let adds_edge = destinations.iter().any(|to_id| !current.contains(to_id));

        if !updates.sets_route_config() || !adds_edge {
            return Ok(TransitionWrites {
                after_config,
                ..TransitionWrites::default()
            });
        }

        let dropped = current.iter().filter(|to_id| !destinations.contains(to_id));
        let widened: Vec<StepId> = destinations.iter().chain(dropped).copied().collect();
        let before_config = Some(inputs(&widened)?);

        Ok(TransitionWrites {
            after_config: after_config.filter(|_| widened.len() > destinations.len()),
            before_config,
            rollback: Some(Self::transition_inputs(
                &current,
                existing,
                &BTreeMap::new(),
            )?),
        })
    }

    pub async fn delete_step(&self, id: StepId) -> ServiceResult<()> {
        in_memory!(self, delete_step(id));
        let variables = json!({ "id": id });
        self.execute_void(DELETE_STEP, variables).await?;
        Ok(())
    }

    pub async fn list_all_steps(&self) -> ServiceResult<Vec<Step>> {
        in_memory!(self, list_all_steps());
        // List all workflows for this project, then list steps for each
        let wf_query = with_fragments(LIST_WORKFLOWS, &[WORKFLOW_FIELDS]);
        let wf_variables = json!({ "project_id": self.project_id });
        let workflows: Vec<IdOnly<WorkflowId>> =
            self.execute(&wf_query, wf_variables, "workflows").await?;

        let mut all_steps = Vec::new();
        for workflow in &workflows {
            let steps = self.list_steps_for_workflow(workflow.id).await?;
            all_steps.extend(steps);
        }

        Ok(all_steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SacrumConfig;
    use vertebrae_core::StepHarness;
    use vertebrae_core::models::StepConfig;
    use vertebrae_core::{Id, fixture_id as fid};

    fn step_response(step_type: Option<&str>, config: serde_json::Value) -> serde_json::Value {
        json!({
            "id": fid("step-1"),
            "name": "Review",
            "goal": null,
            "step_type": step_type,
            "harness": null,
            "config": config,
            "persistence_options": null,
            "step_order": 0,
            "workflow_id": fid("wf-1"),
            "transitions": null,
            "inserted_at": null,
            "updated_at": null,
        })
    }

    /// Decode a Sacrum `WorkflowStep` payload into the core step.
    fn decode_step(value: serde_json::Value) -> Result<Step, serde_json::Error> {
        serde_json::from_value(value)
    }

    #[test]
    fn test_decode_step_conversion() {
        let mut response = step_response(
            Some("llm_inference"),
            json!({
                "version": 1,
                "prompt": "Review the PR for issues",
                "output_schema": {"type": "object"},
                "agents": ["claude"],
                "skills": ["code-review"],
                "agent_config": {"model": "claude-opus"}
            }),
        );
        response["goal"] = json!("Review the code");
        response["persistence_options"] = json!({
            "artifact": {"logical_name": "step_result"}
        });
        response["transitions"] = json!([{
            "id": fid("t-1"),
            "to_step_id": fid("step-2"),
            "label": "next",
            "session": null,
        }]);
        response["inserted_at"] = json!("2024-01-01T00:00:00Z");

        let step = decode_step(response).unwrap();

        assert_eq!(step.id, Some(Id::fixture("step-1")));
        assert_eq!(step.name, "Review");
        assert_eq!(step.goal.as_deref(), Some("Review the code"));
        assert_eq!(step.step_type(), StepType::LlmInference);
        assert_eq!(step.prompt(), Some("Review the PR for issues"));
        assert_eq!(step.agents(), ["claude"]);
        assert_eq!(step.skills(), ["code-review"]);
        assert_eq!(step.output_schema(), Some(&json!({"type": "object"})));
        assert_eq!(
            step.agent_config().unwrap().model.as_deref(),
            Some("claude-opus")
        );
        assert_eq!(
            step.persistence_options,
            Some(json!({"artifact": {"logical_name": "step_result"}}))
        );
        assert_eq!(step.order, 0);
        assert_eq!(step.workflow_id, Id::fixture("wf-1"));
        assert_eq!(step.transitions_to, vec![Id::fixture("step-2")]);
        assert!(step.created_at.is_some());
    }

    #[test]
    fn decode_step_preserves_explicit_harness_and_legacy_omission() {
        let legacy = make_step_response("step-legacy", "Legacy", "wf-1", 0);
        assert_eq!(decode_step(legacy).unwrap().harness, None);

        for harness in [
            StepHarness::Claude,
            StepHarness::Codex,
            StepHarness::Typesafe,
            StepHarness::Acp,
        ] {
            let mut response = step_response(Some("llm_inference"), json!({"version": 1}));
            response["harness"] = json!(harness);
            let step = decode_step(response).unwrap();
            assert_eq!(step.harness, Some(harness));
        }
    }

    #[test]
    fn test_decode_step_decodes_route_config_opaquely() {
        let route_config = json!({
            "version": 1,
            "future": {"unknown": ["nested", true, null]}
        });
        let step = decode_step(step_response(
            Some("route"),
            json!({"version": 1, "route_config": route_config}),
        ))
        .unwrap();

        assert_eq!(step.step_type(), StepType::Route);
        assert_eq!(step.route_config(), Some(&route_config));
        assert_eq!(step.prompt(), None);
    }

    #[test]
    fn test_decode_step_decodes_wait_children_config() {
        let step = decode_step(step_response(
            Some("wait_children"),
            json!({"version": 1, "output_schema": {"type": "object"}}),
        ))
        .unwrap();

        assert_eq!(
            step.config(),
            Some(&StepConfig::WaitChildren(
                vertebrae_core::WaitChildrenConfig {
                    version: 1,
                    output_schema: Some(json!({"type": "object"})),
                    session: None,
                }
            ))
        );

        let step = decode_step(step_response(
            Some("wait_children"),
            json!({
                "version": 1,
                "output_schema": null,
                "session": {"mode": "fork", "step_id": fid("parent-step")}
            }),
        ))
        .unwrap();
        let Some(StepConfig::WaitChildren(config)) = step.config() else {
            panic!("expected a wait_children config");
        };
        assert_eq!(
            config.session,
            Some(SessionDirective {
                mode: vertebrae_core::SessionMode::Fork,
                step_id: Some(Id::fixture("parent-step")),
            })
        );

        let step = decode_step(step_response(
            Some("wait_children"),
            json!({"version": 1, "output_schema": null, "session": null}),
        ))
        .unwrap();
        let Some(StepConfig::WaitChildren(config)) = step.config() else {
            panic!("expected a wait_children config");
        };
        assert_eq!(config.session, None);

        assert!(
            decode_step(step_response(
                Some("wait_children"),
                json!({"version": 1, "session": "fork:parent-step"}),
            ))
            .is_err()
        );
    }

    #[test]
    fn test_decode_step_decodes_human_input_config() {
        let step = decode_step(step_response(
            Some("human_input"),
            json!({
                "version": 2,
                "role": "Review as a release manager",
                "question": "Approve {{ task.title }}?",
                "artifact": "approval",
                "output_schema": {"type": "object", "required": ["approved"]}
            }),
        ))
        .unwrap();
        assert_eq!(
            step.config(),
            Some(&StepConfig::HumanInput(vertebrae_core::HumanInputConfig {
                version: 2,
                role: Some("Review as a release manager".to_string()),
                question: Some("Approve {{ task.title }}?".to_string()),
                artifact: Some("approval".to_string()),
                output_schema: Some(json!({"type": "object", "required": ["approved"]})),
                draftable: false,
            }))
        );

        let step = decode_step(step_response(
            Some("human_input"),
            json!({"version": 2, "role": null, "question": null, "artifact": null, "output_schema": null}),
        ))
        .unwrap();
        assert_eq!(
            step.config(),
            Some(&StepConfig::HumanInput(
                vertebrae_core::HumanInputConfig::default()
            ))
        );
    }

    #[test]
    fn test_decode_step_null_config_for_config_less_types() {
        for step_type in ["stop", "finish"] {
            let step =
                decode_step(step_response(Some(step_type), serde_json::Value::Null)).unwrap();
            assert_eq!(step.config(), None, "{step_type}");
        }
        let step =
            decode_step(step_response(Some("human_input"), serde_json::Value::Null)).unwrap();
        assert_eq!(
            step.config(),
            Some(&StepConfig::HumanInput(
                vertebrae_core::HumanInputConfig::default()
            ))
        );
    }

    #[test]
    fn test_decode_step_rejects_malformed_config() {
        let error = decode_step(step_response(
            Some("llm_inference"),
            json!({"version": 1, "agents": "not-a-list"}),
        ))
        .unwrap_err();
        assert!(error.to_string().contains("Invalid llm_inference config"));
    }

    #[test]
    fn test_decode_step_unknown_step_type_is_preserved() {
        let step = decode_step(step_response(Some("future_type"), json!({"version": 1}))).unwrap();
        assert_eq!(
            step.step_type(),
            StepType::Unsupported("future_type".to_string())
        );
        assert_eq!(step.config(), None);
    }

    #[test]
    fn test_decode_step_maps_all_step_type_variants() {
        for (input, expected) in [
            ("llm_inference", StepType::LlmInference),
            ("structured_inference", StepType::StructuredInference),
            ("route", StepType::Route),
            ("wait_children", StepType::WaitChildren),
            ("human_input", StepType::HumanInput),
            ("stop", StepType::Stop),
            ("finish", StepType::Finish),
        ] {
            let step = decode_step(step_response(Some(input), serde_json::Value::Null)).unwrap();
            assert_eq!(
                step.step_type(),
                expected,
                "step_type '{}' should map to {:?}",
                input,
                expected
            );
        }
    }

    // =========================================================================
    // Wiremock integration tests for GraphQL step operations
    // =========================================================================

    use hegel::{TestCase, generators as gs};
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn create_wiremock_service(server_url: &str) -> GraphqlClient {
        let client = GraphqlClient::new(SacrumConfig::new(
            server_url.to_string(),
            "test-token".to_string(),
            fid("test-project"),
        ));
        client
    }

    fn graphql_response(field: &str, data: serde_json::Value) -> serde_json::Value {
        json!({
            "data": {
                field: data
            }
        })
    }

    fn make_step_response(
        id: &str,
        name: &str,
        workflow_id: &str,
        step_order: i32,
    ) -> serde_json::Value {
        let id = &fid(id);
        let workflow_id = &fid(workflow_id);
        json!({
            "id": id,
            "name": name,
            "goal": null,
            "step_type": "llm_inference",
            "config": {
                "version": 1,
                "prompt": null,
                "output_schema": null,
                "agents": [],
                "skills": [],
                "agent_config": null
            },
            "persistence_options": null,
            "step_order": step_order,
            "workflow_id": workflow_id,
            "project_id": fid("test-project"),
            "inserted_at": null,
            "updated_at": null,
            "transitions": []
        })
    }

    #[tokio::test]
    async fn execute_step_create_read_update_round_trips_authored_context_without_harness() {
        use wiremock::matchers::body_partial_json;

        let server = MockServer::start().await;
        let config = json!({
            "version": 1,
            "script": "#{ name: execution.previous_output.name, total: execution.previous_output.quantity * execution.previous_output.unit_price }",
            "context": {"unit_price": 12},
            "output_schema": {"type": "object", "properties": {"total": {"type": "number"}}}
        });
        let mut response = make_step_response("step-execute", "Transform", "wf-1", 0);
        response["step_type"] = json!("execute");
        response["config"] = config.clone();
        let mut patch = StepUpdate::new().with_name("Updated");
        patch.config = Some(config.as_object().unwrap().clone());
        for field in [
            "create_workflow_step",
            "workflow_step",
            "update_workflow_step",
        ] {
            let variables = if field == "create_workflow_step" {
                json!({"name": "Transform"})
            } else if field == "workflow_step" {
                json!({"id": fid("step-execute")})
            } else {
                json!({"id": fid("step-execute"), "name": "Updated"})
            };
            let mutation = match field {
                "create_workflow_step" => CREATE_EXECUTE_STEP.to_string(),
                "workflow_step" => GET_STEP.to_string(),
                _ => update_step_query(&patch),
            };
            Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(body_partial_json(json!({"variables": variables, "query": with_fragments(&mutation, &[STEP_FIELDS])})))
                .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(field, response.clone())))
                .mount(&server)
                .await;
        }
        let service = create_wiremock_service(&server.uri());
        let step = Step::new("Transform", Id::fixture("wf-1"))
            .with_harness(StepHarness::Codex)
            .with_config(
                StepConfig::from_value(&StepType::Execute, config.clone())
                    .unwrap()
                    .unwrap(),
            );
        let created = service.create_step(&step).await.unwrap();
        assert_eq!(created.step_type(), StepType::Execute);
        assert_eq!(created.harness, None);
        assert_eq!(
            serde_json::to_value(created.config().as_ref().unwrap()).unwrap(),
            config
        );
        assert_eq!(
            created.execute().unwrap().script,
            config["script"].as_str().unwrap()
        );
        assert_eq!(created.prompt(), None);
        assert_eq!(created.agent_config(), None);
        let read = service
            .get_step(Id::fixture("step-execute"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.config(), created.config());
        assert_eq!(
            service
                .update_step(Id::fixture("step-execute"), &patch)
                .await
                .unwrap(),
            Id::fixture("wf-1")
        );
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 3);
        for request in &requests {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            let query = body["query"].as_str().unwrap();
            assert!(
                query.contains("... on ExecuteStepConfig { version script context output_schema }")
            );
            assert!(!query.contains("$harness"));
            for field in ["harness", "provider", "model", "agent_config"] {
                assert!(
                    body["variables"].get(field).is_none(),
                    "unexpected {field}: {body}"
                );
            }
        }
        let create: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(create["variables"]["step_type"], "execute");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(
                create["variables"]["config"].as_str().unwrap()
            )
            .unwrap(),
            config
        );
        let update: serde_json::Value = serde_json::from_slice(&requests[2].body).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(
                update["variables"]["config"].as_str().unwrap()
            )
            .unwrap(),
            config
        );
    }

    #[tokio::test]
    async fn execute_creation_rejects_invalid_config_before_http() {
        let server = MockServer::start().await;
        let service = create_wiremock_service(&server.uri());
        let step = Step::new("Transform", Id::fixture("wf-1")).with_config(StepConfig::Execute(
            vertebrae_core::ExecuteConfig {
                version: 2,
                script: "task.id".into(),
                context: None,
                output_schema: json!({}),
            },
        ));
        let error = service.create_step(&step).await.unwrap_err();
        assert!(error.to_string().contains("execute requires version 1"));
        assert_eq!(server.received_requests().await.unwrap().len(), 0);
    }

    #[test]
    fn execute_response_decodes_absent_null_context_and_rejects_obsolete_input() {
        for context in [
            None,
            Some(serde_json::Value::Null),
            Some(
                json!({"task":{"id":fid("task1")}, "execution":{}, "inputs":{}, "steps":{}, "workflow":{}, "artifacts":{}}),
            ),
        ] {
            let mut config =
                json!({"version":1,"script":"task.id","output_schema":{"type":"string"}});
            if let Some(context) = &context {
                config["context"] = context.clone();
            }
            let step = decode_step(step_response(Some("execute"), config)).unwrap();
            assert_eq!(step.step_type(), StepType::Execute);
            assert_eq!(
                step.execute().unwrap().context.as_ref(),
                context.as_ref().filter(|value| !value.is_null())
            );
            assert_eq!(step.output_schema(), Some(&json!({"type":"string"})));
        }
        for field in ["input", "unknown", "provider"] {
            let error = decode_step(step_response(
                Some("execute"),
                json!({"version":1,"script":"task.id","output_schema":{},field:null}),
            ))
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("unknown field `{field}`")),
                "{error}"
            );
        }
        let error = decode_step(step_response(Some("execute"), json!(null))).unwrap_err();
        assert!(error.to_string().contains("Invalid execute config"));
    }

    #[tokio::test]
    async fn test_create_step_via_graphql() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "create_workflow_step",
                make_step_response("step-new", "Review", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = Step::new("Review", Id::fixture("wf-1"));
        let result = service.create_step(&step).await.unwrap();

        assert_eq!(result.id, Some(Id::fixture("step-new")));
        assert_eq!(result.name, "Review");
        assert_eq!(result.workflow_id, Id::fixture("wf-1"));
        assert_eq!(result.harness, None);
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["variables"]["harness"], "claude");
        let operation = body["query"].as_str().unwrap();
        assert!(operation.contains("$harness: String!"));
        assert!(operation.contains("harness: $harness"));
    }

    #[tokio::test]
    async fn test_create_step_sends_type_and_config() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "create_workflow_step",
                make_step_response("step-new", "Review", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = Step::new("Review", Id::fixture("wf-1"))
            .with_prompt("Review it")
            .with_skills(vec!["review".to_string()]);
        service.create_step(&step).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["variables"]["step_type"], "llm_inference");
        let config: serde_json::Value =
            serde_json::from_str(body["variables"]["config"].as_str().unwrap()).unwrap();
        assert_eq!(
            config,
            json!({
                "version": 1,
                "prompt": "Review it",
                "output_schema": null,
                "agents": [],
                "skills": ["review"],
                "agent_config": {}
            })
        );
    }

    #[tokio::test]
    async fn create_step_round_trips_each_explicit_harness_without_using_provider_config() {
        for harness in [
            StepHarness::Claude,
            StepHarness::Codex,
            StepHarness::Typesafe,
            StepHarness::Acp,
        ] {
            let server = MockServer::start().await;
            let mut response = make_step_response("step-new", "Review", "wf-1", 0);
            response["harness"] = json!(harness.as_str());
            Mock::given(method("POST"))
                .and(path("/graphql"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(graphql_response("create_workflow_step", response)),
                )
                .mount(&server)
                .await;

            let service = create_wiremock_service(&server.uri());
            let step = Step::new("Review", Id::fixture("wf-1")).with_harness(harness);
            let created = service.create_step(&step).await.unwrap();
            assert_eq!(created.harness, Some(harness));

            let requests = server.received_requests().await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
            assert_eq!(body["variables"]["harness"], harness.as_str());
            assert!(
                body["query"]
                    .as_str()
                    .unwrap()
                    .contains("harness: $harness")
            );
            assert!(body["variables"].get("provider").is_none());
        }
    }

    #[tokio::test]
    async fn update_step_sets_harness_without_touching_omitted_updates() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "update_workflow_step",
                make_step_response("step-1", "Updated", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        service
            .update_step(
                Id::fixture("step-1"),
                &StepUpdate::new().with_name("Changed"),
            )
            .await
            .unwrap();
        for harness in [
            StepHarness::Claude,
            StepHarness::Codex,
            StepHarness::Typesafe,
            StepHarness::Acp,
        ] {
            service
                .update_step(
                    Id::fixture("step-1"),
                    &StepUpdate::new().with_harness(harness),
                )
                .await
                .unwrap();
        }

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 5);
        let omitted: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert!(omitted["variables"].get("harness").is_none());
        assert!(
            !omitted["query"]
                .as_str()
                .unwrap()
                .contains("harness: $harness")
        );

        for (request, harness) in requests[1..5].iter().zip([
            StepHarness::Claude,
            StepHarness::Codex,
            StepHarness::Typesafe,
            StepHarness::Acp,
        ]) {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["variables"]["harness"], harness.as_str());
            assert!(
                body["query"]
                    .as_str()
                    .unwrap()
                    .contains("harness: $harness")
            );
        }
    }

    #[tokio::test]
    async fn test_create_structured_inference_step_round_trips_config() {
        let config = json!({
            "version": 1,
            "provider": "typesafe",
            "model": "jev",
            "state": {"title": "{{ task.title }}"},
            "questions": {"ok": {"type": "noul", "instructions": "ok?", "criteria": {"true": "yes", "false": "no"}}}
        });
        let server = MockServer::start().await;
        let mut response = make_step_response("step-si", "Classify", "wf-1", 0);
        response["step_type"] = json!("structured_inference");
        response["config"] = config.clone();
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(graphql_response("create_workflow_step", response)),
            )
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = Step::new("Classify", Id::fixture("wf-1")).with_config(
            StepConfig::from_value(&StepType::StructuredInference, config.clone())
                .unwrap()
                .unwrap(),
        );
        let created = service.create_step(&step).await.unwrap();

        assert_eq!(created.step_type(), StepType::StructuredInference);
        assert_eq!(created.config(), step.config());
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["variables"]["step_type"], "structured_inference");
        let sent: serde_json::Value =
            serde_json::from_str(body["variables"]["config"].as_str().unwrap()).unwrap();
        assert_eq!(sent, config);
    }

    #[tokio::test]
    async fn test_create_config_less_step_omits_config() {
        let server = MockServer::start().await;
        let mut response = make_step_response("step-done", "Done", "wf-1", 0);
        response["step_type"] = json!("finish");
        response["config"] = serde_json::Value::Null;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(graphql_response("create_workflow_step", response)),
            )
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step =
            Step::new("Done", Id::fixture("wf-1")).with_kind(vertebrae_core::StepKind::Finish);
        let created = service.create_step(&step).await.unwrap();

        assert_eq!(created.config(), None);
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["variables"]["step_type"], "finish");
        assert!(body["variables"].get("config").is_none());
    }

    #[tokio::test]
    async fn test_create_step_serializes_persistence_options_and_maps_response() {
        let server = MockServer::start().await;

        let mut response = make_step_response("step-new", "Review", "wf-1", 0);
        response["persistence_options"] = json!({
            "artifact": {"logical_name": "step_result"}
        });
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(graphql_response("create_workflow_step", response)),
            )
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let options = json!({"artifact": {"logical_name": "step_result"}});
        let step =
            Step::new("Review", Id::fixture("wf-1")).with_persistence_options(options.clone());
        let result = service.create_step(&step).await.unwrap();

        assert_eq!(result.persistence_options, Some(options));
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(
            body["variables"]["persistence_options"],
            r#"{"artifact":{"logical_name":"step_result"}}"#
        );
    }

    #[tokio::test]
    async fn test_create_step_serializes_route_config_without_reinterpretation() {
        let server = MockServer::start().await;
        let route_config = json!({
            "version": 1,
            "rules": [{
                "id": fid("future-rule"),
                "when": {"ref": "task.level", "op": "eq", "value": "task"},
                "future": ["keep", 3, false, null]
            }]
        });

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "create_workflow_step",
                make_step_response("step-route", "Route", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = Step::new("Route", Id::fixture("wf-1"))
            .with_kind(vertebrae_core::StepKind::default_for(&StepType::Route).unwrap())
            .with_route_config(route_config.clone());
        service.create_step(&step).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        let config: serde_json::Value =
            serde_json::from_str(body["variables"]["config"].as_str().unwrap()).unwrap();
        assert_eq!(config, json!({"version": 1, "route_config": route_config}));
    }

    #[tokio::test]
    async fn test_get_step_found() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "workflow_step",
                json!({
                    "id": fid("step-1"),
                    "name": "Implement",
                    "goal": "Write the code",
                    "step_type": "llm_inference",
                    "config": {"version": 1, "agents": ["claude"]},
                    "step_order": 1,
                    "workflow_id": fid("wf-1"),
                    "project_id": fid("test-project"),
                    "inserted_at": "2024-01-01T00:00:00Z",
                    "updated_at": null,
                    "transitions": [{"id": fid("t-1"), "to_step_id": fid("step-2"), "label": "next"}]
                }),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.get_step(Id::fixture("step-1")).await.unwrap();

        assert!(result.is_some());
        let step = result.unwrap();
        assert_eq!(step.id, Some(Id::fixture("step-1")));
        assert_eq!(step.name, "Implement");
        assert_eq!(step.goal.as_deref(), Some("Write the code"));
        assert_eq!(step.agents(), ["claude"]);
        assert_eq!(step.transitions_to, vec![Id::fixture("step-2")]);
    }

    #[tokio::test]
    async fn test_get_step_maps_human_input_step_type() {
        let server = MockServer::start().await;

        let mut response = make_step_response("step-1", "Approval", "wf-1", 0);
        response["step_type"] = json!("human_input");

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(graphql_response("workflow_step", response)),
            )
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = service
            .get_step(Id::fixture("step-1"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(step.step_type(), StepType::HumanInput);
    }

    #[tokio::test]
    async fn test_get_step_maps_finish_step_type() {
        let server = MockServer::start().await;

        let mut response = make_step_response("step-1", "Finish", "wf-1", 0);
        response["step_type"] = json!("finish");

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(graphql_response("workflow_step", response)),
            )
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = service
            .get_step(Id::fixture("step-1"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(step.step_type(), StepType::Finish);
    }

    #[tokio::test]
    async fn test_get_step_maps_stop_step_type() {
        let server = MockServer::start().await;

        let mut response = make_step_response("step-1", "Stop", "wf-1", 0);
        response["step_type"] = json!("stop");
        response["transitions"] = json!([{
            "id": fid("t-1"),
            "to_step_id": fid("step-next"),
            "label": "continue"
        }]);

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(graphql_response("workflow_step", response)),
            )
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = service
            .get_step(Id::fixture("step-1"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(step.step_type(), StepType::Stop);
        assert_eq!(step.transitions_to, vec![Id::fixture("step-next")]);
    }

    #[tokio::test]
    async fn test_create_stop_step_requires_exactly_one_transition() {
        let service = create_wiremock_service("http://localhost:4000");
        let step = Step::new("Stop", Id::fixture("wf-1")).with_kind(vertebrae_core::StepKind::Stop);

        let error = service.create_step(&step).await.unwrap_err();

        assert!(
            error
                .to_string()
                .contains("exactly one outgoing transition")
        );
    }

    #[tokio::test]
    async fn test_get_step_preserves_unsupported_step_type() {
        let server = MockServer::start().await;

        let mut response = make_step_response("step-1", "Manual Gate", "wf-1", 0);
        response["step_type"] = json!("manual_gate");

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(graphql_response("workflow_step", response)),
            )
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = service
            .get_step(Id::fixture("step-1"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(
            step.step_type(),
            StepType::Unsupported("manual_gate".to_string())
        );
        assert_eq!(step.config(), None);
    }

    #[tokio::test]
    async fn test_get_step_not_found() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{"message": "not_found", "path": ["workflow_step"]}]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.get_step(Id::fixture("nonexistent")).await.unwrap();

        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_get_step_graphql_error_propagates() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{
                    "message": "route_config validation failed",
                    "path": ["workflowStep", "routeConfig"],
                    "extensions": {
                        "rule": "unknown destination",
                        "field_path": "$.rules[0].transition.step_id"
                    }
                }]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.get_step(Id::fixture("step-1")).await;

        let error = result.unwrap_err();
        let message = error.to_string();
        assert!(message.contains("route_config validation failed"));
        assert!(message.contains("workflowStep.routeConfig"));
        assert!(message.contains("unknown destination"));
        assert!(message.contains("$.rules[0].transition.step_id"));
    }

    #[tokio::test]
    async fn test_list_steps_for_workflow() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "workflow_steps",
                json!([
                    make_step_response("step-1", "Backlog", "wf-1", 0),
                    make_step_response("step-2", "In Progress", "wf-1", 1),
                    make_step_response("step-3", "Done", "wf-1", 2)
                ]),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let steps = service
            .list_steps_for_workflow(Id::fixture("wf-1"))
            .await
            .unwrap();

        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].name, "Backlog");
        assert_eq!(steps[1].name, "In Progress");
        assert_eq!(steps[2].name, "Done");
    }

    #[tokio::test]
    async fn test_update_step_via_graphql() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "update_workflow_step",
                make_step_response("step-1", "Updated", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let updates = StepUpdate::new().with_name("Updated");
        let result = service.update_step(Id::fixture("step-1"), &updates).await;

        assert_eq!(result.unwrap(), Id::fixture("wf-1"));
    }

    #[tokio::test]
    async fn test_update_step_omits_unmodified_nullable_arguments() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "update_workflow_step",
                make_step_response("step-1", "Updated", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        service
            .update_step(
                Id::fixture("step-1"),
                &StepUpdate::new().with_name("Updated"),
            )
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        let query = body["query"].as_str().unwrap();
        let operation = query.split("fragment StepFields").next().unwrap();
        assert!(!operation.contains("config: $config"));
        assert!(!operation.contains("step_type"));
        assert_eq!(body["variables"]["name"], "Updated");
    }

    #[tokio::test]
    async fn test_update_step_surfaces_immutable_step_type_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"update_workflow_step": null},
                "errors": [{
                    "message": "config: $.prompt: is not supported for route steps",
                    "path": ["update_workflow_step"]
                }]
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let error = service
            .update_step(
                Id::fixture("step-1"),
                &StepUpdate::new().with_prompt("new prompt"),
            )
            .await
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("config: $.prompt: is not supported for route steps"),
            "{error}"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_update_step_serializes_and_clears_persistence_options() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "update_workflow_step",
                make_step_response("step-1", "Updated", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let options = json!({"artifact": {"logical_name": "step_result"}});
        service
            .update_step(
                Id::fixture("step-1"),
                &StepUpdate::new().with_persistence_options(Some(options)),
            )
            .await
            .unwrap();
        service
            .update_step(
                Id::fixture("step-1"),
                &StepUpdate::new().with_persistence_options(None),
            )
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        let set_body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(
            set_body["variables"]["persistence_options"],
            r#"{"artifact":{"logical_name":"step_result"}}"#
        );
        let clear_body: serde_json::Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert!(clear_body["variables"]["persistence_options"].is_null());
    }

    #[tokio::test]
    async fn test_update_step_sends_config_as_a_partial_patch() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "update_workflow_step",
                make_step_response("step-1", "Updated", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let route_config = json!({
            "version": 1,
            "unknown": {"nested": ["value", 7, true, null]}
        });
        let service = create_wiremock_service(&server.uri());
        service
            .update_step(
                Id::fixture("step-1"),
                &StepUpdate::new().with_route_config(Some(route_config.clone())),
            )
            .await
            .unwrap();
        service
            .update_step(
                Id::fixture("step-1"),
                &StepUpdate::new().clear_prompt().with_output_schema(None),
            )
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        let config = |index: usize| -> serde_json::Value {
            let body: serde_json::Value = serde_json::from_slice(&requests[index].body).unwrap();
            assert!(body["variables"].get("step_type").is_none());
            serde_json::from_str(body["variables"]["config"].as_str().unwrap()).unwrap()
        };
        assert_eq!(config(0), json!({"route_config": route_config}));
        assert_eq!(config(1), json!({"prompt": null, "output_schema": null}));
    }

    #[tokio::test]
    async fn test_update_step_syncs_transitions() {
        let server = MockServer::start().await;

        let response = json!({
            "data": {
                "workflow_step": make_step_response("step-1", "Pause", "wf-1", 0),
                "update_workflow_step": make_step_response("step-1", "Pause", "wf-1", 0),
                "sync_step_transitions": make_step_response("step-1", "Pause", "wf-1", 0)
            }
        });
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(response))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let updates = StepUpdate::new().with_transitions_to(vec![Id::fixture("step-next")]);
        service
            .update_step(Id::fixture("step-1"), &updates)
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(
            requests.len(),
            3,
            "current transitions, update and transition sync requests"
        );
        let sync_body: serde_json::Value = serde_json::from_slice(&requests[2].body).unwrap();
        assert_eq!(
            sync_body["variables"]["transitions"],
            json!([{ "to_step_id": fid("step-next") }])
        );
    }

    fn step_with_transitions(transitions: serde_json::Value) -> serde_json::Value {
        let mut step = make_step_response("step-1", "Draft", "wf-1", 0);
        step["transitions"] = transitions;
        step
    }

    #[tokio::test]
    async fn test_update_step_keeps_kept_transition_labels_and_sessions() {
        let server = MockServer::start().await;
        let current = step_with_transitions(json!([
            {"id": fid("t-1"), "to_step_id": fid("step-a"), "label": "draft",
             "session": {"mode": "resume"}},
            {"id": fid("t-2"), "to_step_id": fid("step-b"), "label": null,
             "session": {"mode": "fork", "step_id": fid("step-1")}}
        ]));
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflow_step": current,
                    "update_workflow_step": make_step_response("step-1", "Draft", "wf-1", 0),
                    "sync_step_transitions": make_step_response("step-1", "Draft", "wf-1", 0)
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let updates = StepUpdate::new()
            .with_transitions_to(vec![
                Id::fixture("step-a"),
                Id::fixture("step-b"),
                Id::fixture("step-c"),
            ])
            .with_transition_session(Id::fixture("step-b"), None)
            .with_transition_session(
                Id::fixture("step-c"),
                Some(SessionDirective {
                    mode: vertebrae_core::SessionMode::Resume,
                    step_id: Some(Id::fixture("step-1")),
                }),
            );
        service
            .update_step(Id::fixture("step-1"), &updates)
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let sync_body: serde_json::Value = serde_json::from_slice(&requests[2].body).unwrap();
        assert_eq!(
            sync_body["variables"]["transitions"],
            json!([
                {"to_step_id": fid("step-a"), "label": "draft", "session": r#"{"mode":"resume"}"#},
                {"to_step_id": fid("step-b")},
                {"to_step_id": fid("step-c"), "session": r#"{"mode":"resume","step_id":"bb43d354-33ac-52df-ba85-5c041db5603b"}"#}
            ])
        );
    }

    fn route_config_to(targets: &[StepId]) -> serde_json::Value {
        let rules: Vec<_> = targets
            .iter()
            .map(|to_id| json!({"transition": {"type": "intra_workflow", "step_id": to_id}}))
            .collect();
        json!({ "version": 1, "rules": rules })
    }

    fn draw_steps(tc: &TestCase) -> Vec<StepId> {
        (0..5)
            .filter(|_| tc.draw(gs::booleans()))
            .map(|index| Id::fixture(&format!("step-{index}")))
            .collect()
    }

    fn targets_of(inputs: &[serde_json::Value]) -> Vec<StepId> {
        inputs
            .iter()
            .map(|input| serde_json::from_value(input["to_step_id"].clone()).unwrap())
            .collect()
    }

    #[hegel::test(test_cases = 300)]
    fn route_edits_never_leave_a_configuration_without_its_edges(tc: TestCase) {
        let current = draw_steps(&tc);
        let destinations = draw_steps(&tc);
        let existing: Vec<StepTransitionRow> = current
            .iter()
            .map(|to_id| serde_json::from_value(json!({ "to_step_id": to_id })).unwrap())
            .collect();
        let updates = StepUpdate::new()
            .with_route_config(Some(route_config_to(&destinations)))
            .with_transitions_to(destinations.clone());

        let writes = GraphqlClient::plan_transition_writes(&existing, &updates).unwrap();
        let mut edges = current.clone();
        let covers =
            |edges: &[StepId], config: &[StepId]| config.iter().all(|to| edges.contains(to));

        if let Some(before) = &writes.before_config {
            edges = targets_of(before);
            assert!(
                covers(&edges, &current),
                "the stored configuration still holds"
            );
            assert_eq!(targets_of(writes.rollback.as_ref().unwrap()), current);
        }
        assert!(
            covers(&edges, &destinations),
            "the new configuration can be written"
        );

        if let Some(after) = &writes.after_config {
            edges = targets_of(after);
        }
        assert_eq!(edges.len(), destinations.len());
        assert!(
            covers(&edges, &destinations),
            "the step ends on the requested edges"
        );
    }

    async fn mount_operation(server: &MockServer, operation: &str, response: serde_json::Value) {
        Mock::given(method("POST"))
            .and(body_string_contains(operation))
            .respond_with(ResponseTemplate::new(200).set_body_json(response))
            .mount(server)
            .await;
    }

    async fn sent_operations(server: &MockServer) -> Vec<&'static str> {
        let operations = [
            "create_workflow_step",
            "sync_step_transitions",
            "update_workflow_step",
            "delete_workflow_step",
        ];
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter_map(|request| {
                let body = String::from_utf8_lossy(&request.body).into_owned();
                operations.into_iter().find(|name| body.contains(name))
            })
            .collect()
    }

    fn connected_route() -> Step {
        let target = Id::fixture("step-next");
        Step::new("Route", Id::fixture("wf-1"))
            .with_kind(StepKind::default_for(&StepType::Route).unwrap())
            .with_route_config(route_config_to(&[target]))
            .with_transitions_to(vec![target])
    }

    #[tokio::test]
    async fn creating_a_connected_route_configures_it_after_its_edges_exist() {
        let server = MockServer::start().await;
        let route = || make_step_response("step-1", "Route", "wf-1", 0);
        for operation in [
            "create_workflow_step",
            "sync_step_transitions",
            "update_workflow_step",
        ] {
            mount_operation(&server, operation, graphql_response(operation, route())).await;
        }

        let service = create_wiremock_service(&server.uri());
        service.create_step(&connected_route()).await.unwrap();

        assert_eq!(
            sent_operations(&server).await,
            [
                "create_workflow_step",
                "sync_step_transitions",
                "update_workflow_step"
            ]
        );
    }

    #[tokio::test]
    async fn a_route_that_cannot_be_configured_is_not_left_behind() {
        let server = MockServer::start().await;
        let route = || make_step_response("step-1", "Route", "wf-1", 0);
        for operation in ["create_workflow_step", "sync_step_transitions"] {
            mount_operation(&server, operation, graphql_response(operation, route())).await;
        }
        mount_operation(
            &server,
            "update_workflow_step",
            json!({"errors": [{"message": "config.route_config: $.rules: is invalid"}]}),
        )
        .await;

        let service = create_wiremock_service(&server.uri());
        let error = service.create_step(&connected_route()).await.unwrap_err();

        assert!(error.to_string().contains("$.rules"), "{error}");
        assert_eq!(
            sent_operations(&server).await.last(),
            Some(&"delete_workflow_step")
        );
    }

    #[tokio::test]
    async fn test_update_step_session_for_missing_transition_fails_before_writing() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "workflow_step",
                step_with_transitions(json!([
                    {"id": fid("t-1"), "to_step_id": fid("step-a"), "label": null}
                ])),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let updates = StepUpdate::new().with_transition_session(
            Id::fixture("step-z"),
            Some(SessionDirective {
                mode: vertebrae_core::SessionMode::Resume,
                step_id: None,
            }),
        );
        let error = service
            .update_step(Id::fixture("step-1"), &updates)
            .await
            .unwrap_err();

        assert!(error.to_string().contains(&fid("step-z")), "{error}");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1, "only the current transitions are read");
    }

    #[tokio::test]
    async fn test_create_step_sends_transition_sessions_and_reads_them_back() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_workflow_step": make_step_response("step-1", "Draft", "wf-1", 0),
                    "sync_step_transitions": step_with_transitions(json!([
                        {"id": fid("t-1"), "to_step_id": fid("step-a"), "label": null,
                         "session": {"mode": "resume"}},
                        {"id": fid("t-2"), "to_step_id": fid("step-b"), "label": null, "session": null}
                    ]))
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = Step::new("Draft", Id::fixture("wf-1"))
            .with_harness(StepHarness::Claude)
            .with_transitions_to(vec![Id::fixture("step-a"), Id::fixture("step-b")])
            .with_transition_session(
                Id::fixture("step-a"),
                SessionDirective {
                    mode: vertebrae_core::SessionMode::Resume,
                    step_id: None,
                },
            );
        let created = service.create_step(&step).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        let sync_body: serde_json::Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert_eq!(
            sync_body["variables"]["transitions"],
            json!([
                {"to_step_id": fid("step-a"), "session": r#"{"mode":"resume"}"#},
                {"to_step_id": fid("step-b")}
            ])
        );
        assert_eq!(created.transition_sessions.len(), 1);
        assert_eq!(
            created.transition_sessions[&Id::fixture("step-a")].mode,
            vertebrae_core::SessionMode::Resume
        );
    }

    #[tokio::test]
    async fn test_create_step_rejects_session_without_transition() {
        let service = create_wiremock_service("http://localhost:4000");
        let step = Step::new("Draft", Id::fixture("wf-1")).with_transition_session(
            Id::fixture("step-a"),
            SessionDirective {
                mode: vertebrae_core::SessionMode::Resume,
                step_id: None,
            },
        );

        let error = service.create_step(&step).await.unwrap_err();

        assert!(error.to_string().contains(&fid("step-a")), "{error}");
    }

    #[tokio::test]
    async fn test_delete_step_via_graphql() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "delete_workflow_step": {"id": fid("step-1")}
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.delete_step(Id::fixture("step-1")).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_list_all_steps() {
        let server = MockServer::start().await;

        // First call: list workflows
        // Second call: list steps for workflow wf-1
        // We use a sequence of responses - wiremock matches all POST /graphql
        // so we need to handle both calls returning appropriate data.
        // Since wiremock matches in order of mounting, we'll use a counter approach.
        // For simplicity, we mount two mocks that both match POST /graphql.
        // The first mock will be consumed first (list_workflows), then the second (list_steps).

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "workflows",
                json!([
                    {
                        "id": fid("wf-1"), "name": "Dev",
                        "description": null,
                        "is_default": false, "display_order": 0,
                        "metadata": null, "initial_step_id": null,
                        "project_id": fid("test-project"),
                        "inserted_at": null, "updated_at": null,
                        "transitions": []
                    }
                ]),
            )))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "workflow_steps",
                json!([
                    make_step_response("step-1", "Backlog", "wf-1", 0),
                    make_step_response("step-2", "Done", "wf-1", 1)
                ]),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let all_steps = service.list_all_steps().await.unwrap();

        assert_eq!(all_steps.len(), 2);
        assert_eq!(all_steps[0].name, "Backlog");
        assert_eq!(all_steps[1].name, "Done");
    }

    #[tokio::test]
    async fn test_create_step_with_id_delegates() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(graphql_response(
                "create_workflow_step",
                make_step_response("step-backend-id", "Review", "wf-1", 0),
            )))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let step = Step::new("Review", Id::fixture("wf-1"));
        // The caller-provided ID "my-custom-id" is ignored; backend generates its own
        let result = service
            .create_step_with_id(Id::fixture("my-custom-id"), &step)
            .await
            .unwrap();

        assert_eq!(result.id, Some(Id::fixture("step-backend-id")));
    }
}
