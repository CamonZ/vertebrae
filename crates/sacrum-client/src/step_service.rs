use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{SessionDirective, Step, StepConfig, StepType, StepUpdate};
use vertebrae_core::{StepHarness, StepId, WorkflowId, validate_step_config};

use crate::client::{GraphqlClient, IdOnly, Vars};
use crate::error::SacrumClientError;
use crate::queries::steps::{
    CREATE_EXECUTE_STEP, CREATE_STEP, DELETE_STEP, GET_STEP, LIST_STEPS, RESOLVE_STEP_SHORT_ID,
    STEP_FIELDS, SYNC_STEP_TRANSITIONS, update_step_query,
};
use crate::queries::workflows::{LIST_WORKFLOWS, WORKFLOW_FIELDS};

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

#[derive(Debug, Deserialize)]
struct StepWorkflowId {
    workflow_id: WorkflowId,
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

    fn transition_inputs(
        destinations: &[StepId],
        existing: &[StepTransitionRow],
        sessions: &BTreeMap<StepId, Option<SessionDirective>>,
    ) -> ServiceResult<Vec<Value>> {
        destinations
            .iter()
            .map(|to_id| {
                let current = existing.iter().find(|t| &t.to_step_id == to_id);
                let session = match sessions.get(to_id) {
                    Some(session) => session.as_ref(),
                    None => current.and_then(|t| t.session.as_ref()),
                };

                let encoded_session = session
                    .map(|s| Self::json_variable(s, "session"))
                    .transpose()?;

                Ok(Vars::new()
                    .set("to_step_id", to_id)
                    .opt("label", current.and_then(|t| t.label.as_ref()))
                    .opt("session", encoded_session)
                    .into_value())
            })
            .collect()
    }

    fn create_step_variables(step: &Step, execute: bool) -> ServiceResult<Value> {
        let mut vars = Vars::new()
            .set("workflow_id", step.workflow_id)
            .set("name", &step.name)
            .set("goal", &step.goal)
            .set("step_type", step.step_type().as_str())
            .set("step_order", step.order);

        if !execute {
            let harness = step.harness.unwrap_or(StepHarness::Claude);
            vars = vars.set("harness", harness.as_str());
        }

        if let Some(config) = step.config() {
            let encoded = match config {
                StepConfig::Execute(config) => {
                    Self::json_variable(&config.definition_value(), "config")?
                }
                StepConfig::LlmInference(_)
                | StepConfig::StructuredInference(_)
                | StepConfig::Route(_)
                | StepConfig::WaitChildren(_)
                | StepConfig::HumanInput(_) => Self::json_variable(config, "config")?,
            };
            vars = vars.set("config", encoded);
        }

        if let Some(options) = &step.persistence_options {
            vars = vars.set(
                "persistence_options",
                Self::json_variable(options, "persistence options")?,
            );
        }

        Ok(vars.into_value())
    }

    pub async fn create_step(&self, step: &Step) -> ServiceResult<Step> {
        in_memory!(self, create_step(step));
        Self::validate_stop_transitions(&step.step_type(), &step.transitions_to)?;
        Self::validate_transition_sessions(&step.transitions_to, step.transition_sessions.keys())?;
        validate_step_config(step)?;

        let execute = matches!(step.step_type(), StepType::Execute);
        let mutation = if execute {
            CREATE_EXECUTE_STEP
        } else {
            CREATE_STEP
        };
        let variables = Self::create_step_variables(step, execute)?;

        let mut created: Step = self
            .execute_with_fragments(mutation, &[STEP_FIELDS], variables, "create_workflow_step")
            .await?;

        if !step.transitions_to.is_empty()
            && let Some(step_id) = &created.id
        {
            let sessions = step
                .transition_sessions
                .iter()
                .map(|(to_id, session)| (*to_id, Some(session.clone())))
                .collect();
            let transitions = Self::transition_inputs(&step.transitions_to, &[], &sessions)?;

            created = self
                .execute_with_fragments(
                    SYNC_STEP_TRANSITIONS,
                    &[STEP_FIELDS],
                    json!({ "id": step_id, "transitions": transitions }),
                    "sync_step_transitions",
                )
                .await?;
        }

        Ok(created)
    }

    pub async fn create_step_with_id(&self, _id: StepId, step: &Step) -> ServiceResult<Step> {
        in_memory!(self, create_step_with_id(_id, step));
        self.create_step(step).await
    }

    pub async fn get_step(&self, id: StepId) -> ServiceResult<Option<Step>> {
        in_memory!(self, get_step(id));

        match self
            .execute_with_fragments::<Step>(
                GET_STEP,
                &[STEP_FIELDS],
                json!({ "id": id }),
                "workflow_step",
            )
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

        if let Some(wf_id) = workflow_id {
            let variables = json!({
                "project_id": self.project_id(),
                "workflow_id": wf_id,
                "prefix": prefix,
            });

            return Ok(self
                .execute_id(RESOLVE_STEP_SHORT_ID, variables, "resolve_step_short_id")
                .await?);
        }

        let prefix_lower = prefix.to_lowercase();
        let steps = self.list_all_steps().await?;
        let matches: Vec<StepId> = steps
            .into_iter()
            .filter_map(|s| s.id)
            .filter(|id| id.to_string().starts_with(&prefix_lower))
            .collect();

        match matches.as_slice() {
            [] => Err(ServiceError::validation_failed(format!(
                "step with prefix '{prefix}' not found"
            ))),
            [id] => Ok(*id),
            _ => Err(ServiceError::validation_failed(format!(
                "ambiguous prefix '{prefix}': multiple steps match: {}",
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

        Ok(self
            .execute_with_fragments(
                LIST_STEPS,
                &[STEP_FIELDS],
                json!({ "workflow_id": workflow_id }),
                "workflow_steps",
            )
            .await?)
    }

    fn update_step_variables(id: StepId, updates: &StepUpdate) -> ServiceResult<Value> {
        let mut vars = Vars::new()
            .set("id", id)
            .opt("name", updates.name.as_ref())
            .opt("goal", updates.goal.as_ref())
            .opt("harness", updates.harness.map(StepHarness::as_str))
            .opt("step_order", updates.order);

        if let Some(config) = &updates.config {
            let mut config = config.clone();
            config.remove("context");
            vars = vars.set("config", Self::json_variable(&config, "config")?);
        }

        match &updates.persistence_options {
            Some(Some(options)) => {
                vars = vars.set(
                    "persistence_options",
                    Self::json_variable(options, "persistence options")?,
                );
            }
            Some(None) => {
                vars = vars.set("persistence_options", Value::Null);
            }
            None => {}
        }

        Ok(vars.into_value())
    }

    pub async fn update_step(&self, id: StepId, updates: &StepUpdate) -> ServiceResult<WorkflowId> {
        in_memory!(self, update_step(id, updates));

        let transitions = if updates.changes_transitions() {
            let current: StepTransitionRows = self
                .execute_with_fragments(
                    GET_STEP,
                    &[STEP_FIELDS],
                    json!({ "id": id }),
                    "workflow_step",
                )
                .await?;

            let existing = current.transitions.unwrap_or_default();
            let destinations = updates
                .transitions_to
                .clone()
                .unwrap_or_else(|| existing.iter().map(|t| t.to_step_id).collect());

            Self::validate_transition_sessions(&destinations, updates.transition_sessions.keys())?;
            Some(Self::transition_inputs(
                &destinations,
                &existing,
                &updates.transition_sessions,
            )?)
        } else {
            None
        };

        let query = update_step_query(updates);
        let variables = Self::update_step_variables(id, updates)?;

        let response: StepWorkflowId = self
            .execute_with_fragments(&query, &[STEP_FIELDS], variables, "update_workflow_step")
            .await?;

        if let Some(transitions) = transitions {
            let _synced: IdOnly = self
                .execute_with_fragments(
                    SYNC_STEP_TRANSITIONS,
                    &[STEP_FIELDS],
                    json!({ "id": id, "transitions": transitions }),
                    "sync_step_transitions",
                )
                .await?;
        }

        Ok(response.workflow_id)
    }

    pub async fn delete_step(&self, id: StepId) -> ServiceResult<()> {
        in_memory!(self, delete_step(id));
        self.void_op(DELETE_STEP, json!({ "id": id })).await
    }

    pub async fn list_all_steps(&self) -> ServiceResult<Vec<Step>> {
        in_memory!(self, list_all_steps());

        let workflows: Vec<IdOnly<WorkflowId>> = self
            .execute_with_fragments(
                LIST_WORKFLOWS,
                &[WORKFLOW_FIELDS],
                json!({ "project_id": self.project_id }),
                "workflows",
            )
            .await?;

        let mut all_steps = Vec::new();

        for workflow in &workflows {
            all_steps.extend(self.list_steps_for_workflow(workflow.id).await?);
        }

        Ok(all_steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_harness::{MockGql, step_json};
    use vertebrae_core::models::{SessionMode, StepKind};
    use vertebrae_core::{Id, fixture_id as fid};

    #[test]
    fn step_decoding_and_validation_contracts() {
        for harness in [
            StepHarness::Claude,
            StepHarness::Codex,
            StepHarness::Typesafe,
            StepHarness::Acp,
        ] {
            let mut payload = step_json("step-1", "Review", "wf-1", 0);
            payload["harness"] = json!(harness);
            let step: Step = serde_json::from_value(payload).unwrap();
            assert_eq!(step.harness, Some(harness));
        }

        let mut wait = step_json("step-w", "Wait", "wf-1", 1);
        wait["step_type"] = json!("wait_children");
        wait["config"] = json!({
            "version": 1,
            "output_schema": null,
            "session": { "mode": "fork", "step_id": fid("parent-step") },
        });
        let step: Step = serde_json::from_value(wait).unwrap();
        assert!(matches!(step.config(), Some(StepConfig::WaitChildren(_))));

        assert!(GraphqlClient::validate_stop_transitions(&StepType::Stop, &[]).is_err());
        assert!(
            GraphqlClient::validate_stop_transitions(&StepType::Stop, &[Id::fixture("a")]).is_ok()
        );
        assert!(
            GraphqlClient::validate_stop_transitions(
                &StepType::Stop,
                &[Id::fixture("a"), Id::fixture("b")]
            )
            .is_err()
        );

        let extra = Id::fixture("missing");
        assert!(
            GraphqlClient::validate_transition_sessions(&[Id::fixture("a")], [&extra]).is_err()
        );
    }

    #[tokio::test]
    async fn create_step_handles_execute_harness_omission_and_transition_sync() {
        let gql = MockGql::start().await;
        let wf_id: WorkflowId = Id::fixture("wf-1");
        let dest_id: StepId = Id::fixture("step-2");

        gql.mock_ok(
            "CreateStep",
            "create_workflow_step",
            step_json("step-1", "Build", "wf-1", 0),
        )
        .await;
        gql.mock_ok(
            "SyncStepTransitions",
            "sync_step_transitions",
            step_json("step-1", "Build", "wf-1", 0),
        )
        .await;

        let mut step = Step::new("Build", wf_id);
        step.transitions_to = vec![dest_id];
        step.transition_sessions.insert(
            dest_id,
            SessionDirective {
                mode: SessionMode::Resume,
                step_id: None,
            },
        );
        gql.client().create_step(&step).await.unwrap();

        gql.mock_ok(
            "CreateExecuteStep",
            "create_workflow_step",
            step_json("step-exec", "Exec", "wf-1", 1),
        )
        .await;
        let mut exec_step = Step::new("Exec", wf_id);
        exec_step.order = 1;
        exec_step.kind = StepKind::from_wire(
            &StepType::Execute,
            Some(json!({ "version": 1, "script": "1 + 1", "output_schema": { "type": "object" } })),
        )
        .unwrap();
        gql.client().create_step(&exec_step).await.unwrap();

        let reqs = gql.requests().await;
        assert_eq!(reqs[0]["variables"]["harness"], json!("claude"));
        assert!(reqs[1]["variables"]["transitions"][0]["session"].is_string());
        assert!(reqs[2]["variables"].get("harness").is_none());
    }

    #[tokio::test]
    async fn get_resolve_and_delete_step_contracts() {
        let gql_missing = MockGql::start().await;
        let (step_id, wf_id) = (Id::fixture("step-1"), Id::fixture("wf-1"));
        gql_missing.mock_error("GetStep", "not_found").await;
        assert!(
            gql_missing
                .client()
                .get_step(step_id)
                .await
                .unwrap()
                .is_none()
        );

        let gql = MockGql::start().await;
        gql.mock_ok_table(&[
            (
                "ResolveStepShortId",
                "resolve_step_short_id",
                json!({ "id": fid("step-1") }),
            ),
            (
                "DeleteStep",
                "delete_workflow_step",
                json!({ "id": fid("step-1") }),
            ),
        ])
        .await;

        assert_eq!(
            gql.client()
                .resolve_step_id("abc", Some(wf_id))
                .await
                .unwrap(),
            step_id
        );
        gql.client().delete_step(step_id).await.unwrap();
    }

    #[tokio::test]
    async fn update_step_strips_context_clears_persistence_and_preserves_labels() {
        let gql = MockGql::start().await;
        let (step_id, wf_id) = (Id::fixture("step-1"), Id::fixture("wf-1"));
        let mut existing = step_json("step-1", "Old", "wf-1", 0);
        existing["transitions"] = json!([{
            "id": fid("t-1"),
            "to_step_id": fid("step-2"),
            "label": "keep-label",
            "session": null,
        }]);
        gql.mock_ok_table(&[
            ("GetStep", "workflow_step", existing),
            (
                "UpdateStep",
                "update_workflow_step",
                json!({ "workflow_id": fid("wf-1") }),
            ),
            (
                "SyncStepTransitions",
                "sync_step_transitions",
                json!({ "id": fid("step-1") }),
            ),
        ])
        .await;

        let mut config_patch = serde_json::Map::new();
        config_patch.insert("context".into(), json!("read-only"));
        config_patch.insert("prompt".into(), json!("Updated"));
        let updates = StepUpdate {
            config: Some(config_patch),
            transitions_to: Some(vec![Id::fixture("step-2")]),
            persistence_options: Some(None),
            ..Default::default()
        };

        assert_eq!(
            gql.client().update_step(step_id, &updates).await.unwrap(),
            wf_id
        );
        let reqs = gql.requests().await;
        assert!(
            !reqs[1]["variables"]["config"]
                .as_str()
                .unwrap()
                .contains("context")
        );
        assert_eq!(reqs[1]["variables"]["persistence_options"], Value::Null);
        assert_eq!(
            reqs[2]["variables"]["transitions"][0]["label"],
            json!("keep-label")
        );
    }
}
