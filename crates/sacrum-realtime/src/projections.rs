//! Typed Phoenix `accounts:me` frame decoder and domain projection layer.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::phoenix::PhoenixMessage;
use crate::types::{
    ArtifactChangeType, ArtifactChangedPayload, CatalogChange, CatalogEvent, DaemonChangeType,
    DaemonChangedPayload, DaemonMetricsPayload, NotificationChangeType, NotificationChangedPayload,
    PermissionRequestPayload, ProjectScope, ReviewThreadChange, SectionChangeType,
    SectionChangedPayload, SessionLogChangedPayload, StepChangeType, StepChangedPayload,
    StepExecutionChangeType, StepExecutionChangedPayload, StepExecutionStatus,
    StepTransitionChangeType, StepTransitionChangedPayload, TaskChangeType, TaskChangedPayload,
    TaskPreviousBucketIdentity, TaskRelationsChangedPayload, TaskRunChangeType,
    TaskRunChangedPayload, TaskRunControlsPayload, TaskRunStepChangedPayload,
    TaskStepChangedPayload, WorkflowChangeType, WorkflowChangedPayload,
    WorkflowTransitionChangeType, WorkflowTransitionChangedPayload,
};

/// Reshape a channel execution draft (`draft` + `draft_updated_at`) into the GraphQL draft view.
pub fn with_channel_draft(payload: &Value) -> Value {
    let mut payload = payload.clone();
    let Some(row) = payload.as_object_mut() else {
        return payload;
    };
    let values = row.remove("draft");
    let draft = row
        .remove("draft_updated_at")
        .filter(|updated_at| !updated_at.is_null())
        .map(|updated_at| {
            json!({
                "execution_id": row.get("id").cloned().unwrap_or_default(),
                "values": values
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({})),
                "complete": false,
                "updated_at": updated_at,
            })
        });
    row.insert("draft".into(), draft.unwrap_or_default());
    payload
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub enum AccountTopic {
    #[serde(rename = "accounts:me")]
    Account,
    #[serde(other)]
    Other,
}

/// Raw Phoenix V2 frame parsed for the `accounts:me` topic.
#[derive(Debug, Deserialize)]
pub struct AccountFrame(
    pub Option<String>,
    pub serde::de::IgnoredAny,
    pub AccountTopic,
    pub String,
    pub Value,
);

/// A typed, Tauri-free projected event with its canonical frontend/client event name.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProjectedEvent {
    pub event_name: std::borrow::Cow<'static, str>,
    pub body: String,
}

/// Pure effect produced when evaluating a Phoenix frame on `accounts:me`.
#[derive(Debug, Clone)]
pub enum ChannelEffect {
    Ignore,
    Joined,
    Heartbeat,
    Close,
    Catalog(CatalogEvent),
    Emit(ProjectedEvent),
}

fn emit<T: Serialize>(event_name: &'static str, event: &T) -> Result<ChannelEffect, String> {
    serde_json::to_string(event)
        .map(|body| {
            ChannelEffect::Emit(ProjectedEvent {
                event_name: std::borrow::Cow::Borrowed(event_name),
                body,
            })
        })
        .map_err(|e| e.to_string())
}

fn decode<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
    T::deserialize(value).map_err(|e| e.to_string())
}

struct Row<'a>(&'a Value);

impl Row<'_> {
    fn text(&self, key: &str) -> Option<String> {
        self.0[key].as_str().map(str::to_owned)
    }

    fn required(&self, key: &str) -> Result<String, String> {
        self.text(key)
            .ok_or_else(|| format!("Missing {key} in account event"))
    }

    fn id_or(&self, primary: &str, alias: &str) -> Result<String, String> {
        self.text(primary)
            .or_else(|| self.text(alias))
            .ok_or_else(|| format!("Missing {primary} in account event"))
    }

    fn scope(&self, connection_id: &str) -> Result<ProjectScope, String> {
        let project_id = self.required("project_id")?;
        if project_id.trim().is_empty() {
            return Err("Missing project_id in account event".into());
        }
        Ok(ProjectScope {
            project_id,
            connection_id: connection_id.to_owned(),
        })
    }

    fn project(&self, event: ProjectEvent, scope: ProjectScope) -> Result<ChannelEffect, String> {
        use ProjectEvent::*;
        match event {
            Task(change_type) => self.task(scope, change_type),
            Relation => self.relation(scope),
            Workflow(change_type) => emit(
                "workflow-changed-event",
                &WorkflowChangedPayload {
                    workflow_id: self.id_or("id", "workflow_id")?,
                    workflow: self.entity(matches!(change_type, WorkflowChangeType::Deleted)),
                    scope,
                    change_type,
                },
            ),
            Step(change_type) => emit(
                "step-changed-event",
                &StepChangedPayload {
                    step_id: self.required("id")?,
                    workflow_id: self.text("workflow_id").unwrap_or_default(),
                    step: self.entity(matches!(change_type, StepChangeType::Deleted)),
                    includes_transitions: false,
                    scope,
                    change_type,
                },
            ),
            Section(change_type) => emit(
                "section-changed-event",
                &SectionChangedPayload {
                    section_id: self.required("id")?,
                    task_id: self.text("task_id").unwrap_or_default(),
                    section: self.entity(matches!(change_type, SectionChangeType::Deleted)),
                    scope,
                    change_type,
                },
            ),
            Notification(change_type) => emit(
                "notification-changed-event",
                &NotificationChangedPayload {
                    scope,
                    change_type,
                    notification: decode(self.0)?,
                },
            ),
            Artifact(change) => self.artifact(scope, change),
            Execution(change) => self.execution(scope, change),
            Run(change) => self.run(scope, change),
            Transition(change) => self.transition(scope, change),
            WorkflowTransition(change) => self.workflow_transition(scope, change),
            TaskStep => self.task_step(scope),
            RunStep => self.run_step(scope),
            LogCreated => self.session_log("session-log-created-event", scope),
            LogUpdated => self.session_log("session-log-updated-event", scope),
            Permission => self.permission(scope),
        }
    }

    fn session_log(
        &self,
        event_name: &'static str,
        scope: ProjectScope,
    ) -> Result<ChannelEffect, String> {
        emit(
            event_name,
            &SessionLogChangedPayload {
                scope,
                log_id: self.required("id")?,
                step_execution_id: self.text("step_execution_id").unwrap_or_default(),
                session_log: decode(self.0).ok(),
            },
        )
    }

    fn task(
        &self,
        scope: ProjectScope,
        change_type: TaskChangeType,
    ) -> Result<ChannelEffect, String> {
        let payload = self.0;
        emit(
            "task-changed-event",
            &TaskChangedPayload {
                task_id: self.id_or("id", "task_id")?,
                task: match change_type {
                    TaskChangeType::Deleted => None,
                    TaskChangeType::Created
                    | TaskChangeType::Updated
                    | TaskChangeType::StatusChanged => decode(payload).ok(),
                },
                current_step_id: self.text("current_step_id"),
                workflow_id: self.text("workflow_id"),
                level: decode(&payload["level"]).ok(),
                archived: payload["archived"].as_bool(),
                previous: Self::previous_bucket(payload),
                scope,
                change_type,
            },
        )
    }

    fn relation(&self, scope: ProjectScope) -> Result<ChannelEffect, String> {
        let task_id = self.required("task_id")?;
        if task_id.trim().is_empty() {
            return Err("Missing task_id in relation change".into());
        }
        emit(
            "task-relations-changed-event",
            &TaskRelationsChangedPayload { scope, task_id },
        )
    }

    fn entity<T: serde::de::DeserializeOwned>(&self, deleted: bool) -> Option<T> {
        if deleted { None } else { decode(self.0).ok() }
    }

    fn artifact(
        &self,
        scope: ProjectScope,
        kind: Option<ArtifactChangeType>,
    ) -> Result<ChannelEffect, String> {
        let (artifact_id, task_id, change_type) = match kind {
            Some(change) => (
                self.id_or("id", "artifact_id")?,
                self.0
                    .get("task_id")
                    .or_else(|| self.0.get("subject_id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                change,
            ),
            None => {
                let id = self.required("artifact_id")?;
                let task = match self.required("subject_type")?.as_str() {
                    "task" => self.text("subject_id"),
                    // Run lists cover the run and its steps, so the event needs no owner.
                    "project" | "task_run" | "step_execution" => None,
                    _ => return Ok(ChannelEffect::Ignore),
                };
                (id, task, ArtifactChangeType::Updated)
            }
        };
        let (filename, logical_name, presentation) = Self::artifact_changed_hints(self.0);
        emit(
            "artifact-changed-event",
            &ArtifactChangedPayload {
                scope,
                artifact_id,
                task_id,
                change_type,
                artifact: None,
                filename,
                logical_name,
                presentation,
            },
        )
    }

    fn execution(
        &self,
        scope: ProjectScope,
        change_type: StepExecutionChangeType,
    ) -> Result<ChannelEffect, String> {
        let execution: Option<vertebrae_core::StepExecution> =
            decode(&with_channel_draft(self.0)).ok();
        let task_run_id = self
            .text("task_run_id")
            .or_else(|| execution.as_ref()?.task_run_id.map(|id| id.to_string()))
            .unwrap_or_default();
        let status = match self.0["status"].as_str() {
            Some("running" | "started") => StepExecutionStatus::Running,
            Some("completed") => StepExecutionStatus::Completed,
            Some("failed") => StepExecutionStatus::Failed,
            _ => StepExecutionStatus::Pending,
        };

        emit(
            "step-execution-changed-event",
            &StepExecutionChangedPayload {
                scope,
                execution_id: self.required("id")?,
                task_id: self.text("task_id").unwrap_or_default(),
                workflow_id: self.text("workflow_id").unwrap_or_default(),
                step_name: self.text("step_name").unwrap_or_default(),
                task_run_id,
                status,
                change_type,
                execution,
            },
        )
    }

    fn run(
        &self,
        scope: ProjectScope,
        change_type: TaskRunChangeType,
    ) -> Result<ChannelEffect, String> {
        let task_run: vertebrae_core::TaskRun = decode(self.0)?;
        let run_controls = match self.0.get("run_controls") {
            Some(Value::Null) => TaskRunControlsPayload::Deleted,
            Some(value) => decode(value)
                .map(TaskRunControlsPayload::Present)
                .unwrap_or(TaskRunControlsPayload::Malformed),
            None => TaskRunControlsPayload::Malformed,
        };

        emit(
            "task-run-changed-event",
            &TaskRunChangedPayload {
                scope,
                task_run_id: task_run.id.to_string(),
                task_id: task_run.task_id.to_string(),
                status: task_run.status,
                change_type,
                task_run: Some(task_run),
                run_controls,
            },
        )
    }

    fn transition(
        &self,
        scope: ProjectScope,
        change_type: StepTransitionChangeType,
    ) -> Result<ChannelEffect, String> {
        emit(
            "step-transition-changed-event",
            &StepTransitionChangedPayload {
                scope,
                change_type,
                transition_id: self.required("id")?,
                from_step_id: self.text("from_step_id"),
                to_step_id: self.text("to_step_id"),
                label: self.text("label"),
                session: decode(&self.0["session"])?,
            },
        )
    }

    fn workflow_transition(
        &self,
        scope: ProjectScope,
        change_type: WorkflowTransitionChangeType,
    ) -> Result<ChannelEffect, String> {
        emit(
            "workflow-transition-changed-event",
            &WorkflowTransitionChangedPayload {
                scope,
                change_type,
                transition_id: self.required("id")?,
                from_workflow_id: self.text("from_workflow_id"),
                to_workflow_id: self.text("to_workflow_id"),
                target_step_id: self.text("target_step_id"),
                label: self.text("label"),
            },
        )
    }

    fn task_step(&self, scope: ProjectScope) -> Result<ChannelEffect, String> {
        emit(
            "task-step-changed-event",
            &TaskStepChangedPayload {
                scope,
                task_id: self.required("task_id")?,
                workflow_id: self.required("workflow_id")?,
                from_step_id: self.text("from_step_id"),
                to_step_id: self.text("to_step_id"),
                level: decode(&self.0["level"])?,
            },
        )
    }

    fn run_step(&self, scope: ProjectScope) -> Result<ChannelEffect, String> {
        emit(
            "task-run-step-changed-event",
            &TaskRunStepChangedPayload {
                scope,
                task_id: self.required("task_id")?,
                task_run_id: self.required("task_run_id")?,
                from_step_id: self.text("from_step_id"),
                to_step_id: self.text("to_step_id"),
                level: decode(&self.0["level"])?,
                status: decode(&self.0["status"])?,
            },
        )
    }

    fn permission(&self, scope: ProjectScope) -> Result<ChannelEffect, String> {
        emit(
            "permission-request-event",
            &PermissionRequestPayload {
                scope: Some(scope),
                question_presentation: None,
                request_id: self.id_or("request_id", "id")?,
                session_id: self.text("session_id"),
                turn_id: None,
                thread_id: None,
                is_root: false,
                tool_name: self.text("tool_name").unwrap_or_else(|| "unknown".into()),
                tool_use_id: self.text("tool_use_id").unwrap_or_default(),
                input: self.0["input"].clone(),
                message: self.text("message"),
                questions: None,
                input_error: None,
            },
        )
    }

    fn daemon(
        &self,
        connection_id: String,
        change_type: DaemonChangeType,
    ) -> Result<ChannelEffect, String> {
        let row = self
            .0
            .get("daemon")
            .or_else(|| self.0.get("record"))
            .unwrap_or(self.0);
        let daemon_id = self
            .0
            .get("id")
            .or_else(|| self.0.get("daemon_id"))
            .or_else(|| row.get("id"))
            .and_then(Value::as_str)
            .ok_or("Missing daemon_id")?
            .to_owned();
        let daemon = match change_type {
            DaemonChangeType::Deleted => None,
            DaemonChangeType::Created | DaemonChangeType::Updated => Some(decode(row)?),
        };
        emit(
            "daemon-changed-event",
            &DaemonChangedPayload {
                connection_id,
                daemon_id,
                change_type,
                daemon,
            },
        )
    }

    fn metrics(&self, connection_id: String) -> Result<ChannelEffect, String> {
        if self.0["schema_version"]
            .as_i64()
            .ok_or("Missing daemon metrics schema_version")?
            != 1
        {
            return Ok(ChannelEffect::Ignore);
        }
        emit(
            "daemon-metrics-event",
            &DaemonMetricsPayload {
                connection_id,
                daemon_id: self.id_or("id", "daemon_id")?,
                schema_version: 1,
                metrics: decode(self.0)?,
            },
        )
    }

    fn non_empty_field(payload: &Value, key: &str) -> Option<String> {
        payload
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
    }

    fn artifact_changed_hints(payload: &Value) -> (Option<String>, Option<String>, Option<String>) {
        let presentation = payload.get("metadata").and_then(|value| match value {
            Value::Object(_) => Self::non_empty_field(value, "presentation"),
            Value::String(raw) => serde_json::from_str::<Value>(raw)
                .ok()
                .and_then(|parsed| Self::non_empty_field(&parsed, "presentation")),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => None,
        });

        (
            Self::non_empty_field(payload, "filename"),
            Self::non_empty_field(payload, "logical_name"),
            presentation,
        )
    }

    fn previous_bucket(payload: &Value) -> Option<TaskPreviousBucketIdentity> {
        payload
            .get("previous")
            .and_then(|value| value.as_object())
            .map(|previous| TaskPreviousBucketIdentity {
                archived: previous.get("archived").and_then(Value::as_bool),
                level: previous.get("level").map(|value| {
                    serde_json::from_value::<vertebrae_core::Level>(value.clone()).ok()
                }),
                current_step_id: previous
                    .get("current_step_id")
                    .map(|value| value.as_str().map(ToString::to_string)),
                workflow_id: previous
                    .get("workflow_id")
                    .map(|value| value.as_str().map(ToString::to_string)),
            })
    }
}

enum ProjectEvent {
    Task(TaskChangeType),
    Workflow(WorkflowChangeType),
    Step(StepChangeType),
    Section(SectionChangeType),
    Notification(NotificationChangeType),
    Artifact(Option<ArtifactChangeType>),
    Transition(StepTransitionChangeType),
    WorkflowTransition(WorkflowTransitionChangeType),
    Execution(StepExecutionChangeType),
    Run(TaskRunChangeType),
    Relation,
    TaskStep,
    RunStep,
    LogCreated,
    LogUpdated,
    Permission,
}

impl ProjectEvent {
    fn parse(name: &str) -> Option<Self> {
        use ProjectEvent::*;
        Some(match name {
            "task_created" => Task(TaskChangeType::Created),
            "task_updated" => Task(TaskChangeType::Updated),
            "task_deleted" => Task(TaskChangeType::Deleted),
            "workflow_created" => Workflow(WorkflowChangeType::Created),
            "workflow_updated" | "workflow_changed" => Workflow(WorkflowChangeType::Updated),
            "workflow_deleted" => Workflow(WorkflowChangeType::Deleted),
            "step_created" => Step(StepChangeType::Created),
            "step_updated" => Step(StepChangeType::Updated),
            "step_deleted" => Step(StepChangeType::Deleted),
            "section_created" => Section(SectionChangeType::Created),
            "section_updated" => Section(SectionChangeType::Updated),
            "section_deleted" => Section(SectionChangeType::Deleted),
            "notification_created" => Notification(NotificationChangeType::Created),
            "notification_updated" => Notification(NotificationChangeType::Updated),
            "notification_deleted" => Notification(NotificationChangeType::Deleted),
            "artifact_created" => Artifact(Some(ArtifactChangeType::Created)),
            "artifact_updated" => Artifact(Some(ArtifactChangeType::Updated)),
            "artifact_deleted" => Artifact(Some(ArtifactChangeType::Deleted)),
            "step_transition_created" => Transition(StepTransitionChangeType::Created),
            "step_transition_updated" => Transition(StepTransitionChangeType::Updated),
            "step_transition_deleted" => Transition(StepTransitionChangeType::Deleted),
            "workflow_transition_created" => {
                WorkflowTransition(WorkflowTransitionChangeType::Created)
            }
            "workflow_transition_deleted" => {
                WorkflowTransition(WorkflowTransitionChangeType::Deleted)
            }
            "step_execution_created" => Execution(StepExecutionChangeType::Created),
            "step_execution_status_changed" => Execution(StepExecutionChangeType::StatusChanged),
            "task_run_created" => Run(TaskRunChangeType::Created),
            "task_run_updated" => Run(TaskRunChangeType::Updated),
            "artifact_link_created" | "artifact_link_updated" | "artifact_link_deleted" => {
                Artifact(None)
            }
            "task_dependency_created"
            | "task_dependency_deleted"
            | "code_ref_created"
            | "code_ref_updated"
            | "code_ref_deleted" => Relation,
            "task_step_changed" => TaskStep,
            "task_run_step_changed" => RunStep,
            "session_log_created" => LogCreated,
            "session_log_updated" => LogUpdated,
            "permission_request" => Permission,
            _ => return None,
        })
    }
}

/// Project a parsed `PhoenixMessage` on `accounts:me` into a typed `ChannelEffect`.
pub fn project_phoenix_message(
    msg: PhoenixMessage,
    connection: &str,
) -> Result<ChannelEffect, String> {
    if msg.topic != "accounts:me" {
        return Ok(ChannelEffect::Ignore);
    }
    project_account_event(&msg.event, msg.payload, connection)
}

/// Project an incoming Phoenix `accounts:me` frame into a typed `ChannelEffect`.
pub fn project_account_frame(
    frame: AccountFrame,
    connection: &str,
) -> Result<ChannelEffect, String> {
    let AccountFrame(_, _, topic, name, payload) = frame;
    if topic != AccountTopic::Account {
        return Ok(ChannelEffect::Ignore);
    }
    project_account_event(&name, payload, connection)
}

fn project_account_event(
    name: &str,
    payload: Value,
    connection: &str,
) -> Result<ChannelEffect, String> {
    let row = Row(&payload);
    match name {
        "phx_close" | "phx_error" => Ok(ChannelEffect::Close),
        "daemon_metrics" => row.metrics(connection.into()),
        "daemon_created" => row.daemon(connection.into(), DaemonChangeType::Created),
        "daemon_updated" => row.daemon(connection.into(), DaemonChangeType::Updated),
        "daemon_deleted" => row.daemon(connection.into(), DaemonChangeType::Deleted),
        "chat_catalog_moved" => {
            row.scope(connection)?;
            let mut change: CatalogChange = decode(&payload)?;
            change.project_id = decode(&payload["destination_project_id"])?;
            Ok(ChannelEffect::Catalog(CatalogEvent::Chat(change)))
        }
        "chat_catalog_created" | "chat_catalog_updated" | "chat_catalog_deleted" => {
            row.scope(connection)?;
            Ok(ChannelEffect::Catalog(CatalogEvent::Chat(decode(
                &payload,
            )?)))
        }
        "review_thread_created" | "review_thread_updated" | "review_thread_deleted" => {
            row.scope(connection)?;
            let change: ReviewThreadChange = decode(&payload)?;
            Ok(ChannelEffect::Catalog(CatalogEvent::ReviewThread {
                change,
                deleted: name == "review_thread_deleted",
            }))
        }
        other => match ProjectEvent::parse(other) {
            Some(event) => row.project(event, row.scope(connection)?),
            None => Ok(ChannelEffect::Ignore),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn frame(topic: &str, event: &str, payload: Value) -> AccountFrame {
        serde_json::from_value(json!(["ref", "1", topic, event, payload])).unwrap()
    }

    fn projected(name: &str, payload: Value) -> (String, Value) {
        let ChannelEffect::Emit(ProjectedEvent { event_name, body }) =
            project_account_frame(frame("accounts:me", name, payload), "backend").unwrap()
        else {
            panic!("{name}");
        };
        (
            event_name.into_owned(),
            serde_json::from_str(&body).unwrap(),
        )
    }

    #[test]
    fn account_scope_and_change_kind_survive_every_route() {
        for entity in [
            "task",
            "workflow",
            "step",
            "step_transition",
            "workflow_transition",
            "section",
            "artifact",
            "notification",
        ] {
            for (verb, expected) in [
                ("created", "Created"),
                ("updated", "Updated"),
                ("deleted", "Deleted"),
            ] {
                if entity == "workflow_transition" && verb == "updated" {
                    continue;
                }
                let name = format!("{entity}_{verb}");
                let channel = format!("{}-changed-event", entity.replace('_', "-"));
                let mut row = json!({
                    "id": "0aec77c7-319d-449d-a3b3-d6d8cdb6ffad",
                    "message": "text",
                    "severity": "success",
                    "inserted_at": "2026-10-14T20:37:02.698001Z",
                    "read_at": null
                });
                assert!(
                    project_account_frame(frame("accounts:me", &name, row.clone()), "backend")
                        .is_err()
                );
                for project in [
                    "76267e24-a4e4-4230-88f1-33bd69cfd5ff",
                    "0aec77c7-319d-449d-a3b3-d6d8cdb6ffad",
                ] {
                    row["project_id"] = json!(project);
                    let (topic, event) = projected(&name, row.clone());
                    assert_eq!(topic, channel);
                    assert_eq!(
                        event["scope"],
                        json!({"project_id": project, "connection_id": "backend"})
                    );
                    assert_eq!(event["change_type"], expected);
                }
            }
        }
    }

    #[test]
    fn artifact_links_report_runs_and_steps_without_an_owner() {
        for verb in ["created", "updated", "deleted"] {
            let name = format!("artifact_link_{verb}");
            for (subject, task) in [
                ("task", json!("subject")),
                ("project", Value::Null),
                ("task_run", Value::Null),
                ("step_execution", Value::Null),
            ] {
                let row = json!({
                    "id": "link",
                    "project_id": "p",
                    "artifact_id": "artifact",
                    "subject_type": subject,
                    "subject_id": "subject"
                });

                let (channel, event) = projected(&name, row);

                assert_eq!(channel, "artifact-changed-event");
                assert_eq!(event["artifact_id"], "artifact");
                assert_eq!(event["task_id"], task, "{subject}");
                assert_eq!(
                    event["scope"],
                    json!({"project_id": "p", "connection_id": "backend"})
                );
            }

            let workflow = json!({
                "project_id": "p", "artifact_id": "artifact",
                "subject_type": "workflow", "subject_id": "subject"
            });
            assert!(matches!(
                project_account_frame(frame("accounts:me", &name, workflow), "backend"),
                Ok(ChannelEffect::Ignore)
            ));
        }
    }

    #[test]
    fn controls_and_catalog_changes_are_scoped() {
        let payload = json!({
            "project_id": "p",
            "installation_id": "machine",
            "chat_id": "chat",
            "thread_id": Uuid::new_v4(),
            "revision": 3,
            "payload": {"deleted": false}
        });
        for name in [
            "phx_error",
            "phx_close",
            "chat_catalog_updated",
            "review_thread_deleted",
        ] {
            assert!(matches!(
                project_account_frame(frame("project:p", name, payload.clone()), "backend"),
                Ok(ChannelEffect::Ignore)
            ));
        }
        let mut moved = payload.clone();
        moved["destination_project_id"] = json!("destination");
        assert!(matches!(
            project_account_frame(frame("accounts:me", "chat_catalog_moved", moved), "backend"),
            Ok(ChannelEffect::Catalog(CatalogEvent::Chat(change))) if change.project_id == "destination"
        ));
    }

    #[test]
    fn run_controls_and_execution_drafts_project_accurately() {
        use vertebrae_core::fixture_id as id;
        let row = json!({
            "id": id("exec"),
            "task_id": id("task"),
            "task_run_id": id("run"),
            "workflow_id": id("workflow"),
            "step_name": "approve",
            "step_type": "human_input",
            "project_id": "p",
            "status": "started",
            "config": null,
            "draft": {"approved": true},
            "draft_updated_at": "2026-10-19T12:00:03Z",
            "inserted_at": "2026-10-19T12:00:00Z",
            "updated_at": "2026-10-19T12:00:03Z"
        });
        let (_, event) = projected("step_execution_created", row);
        let draft = &event["execution"]["draft"];
        assert_eq!(draft["values"]["approved"], true);
        assert_eq!(draft["complete"], false);
    }

    #[test]
    fn task_created_and_updated_events_carry_nullable_number_and_key() {
        use vertebrae_core::fixture_id as id;
        let task_id = id("task-keyed");
        let project_id = id("proj-keyed");

        for (event_name, change_type, number, key) in [
            ("task_created", "Created", Some(12u32), Some("VTB-12")),
            ("task_updated", "Updated", Some(42u32), Some("VTB-42")),
            ("task_created", "Created", None, None),
            ("task_updated", "Updated", None, None),
        ] {
            let row = json!({
                "id": task_id,
                "project_id": project_id,
                "number": number,
                "key": key,
                "title": "Readable key task",
                "level": "ticket",
                "archived": false,
                "inserted_at": "2026-10-19T12:00:00Z",
                "updated_at": "2026-10-19T12:00:03Z"
            });
            let (channel, event) = projected(event_name, row);
            assert_eq!(channel, "task-changed-event");
            assert_eq!(event["change_type"], change_type);
            assert_eq!(event["task"]["id"], task_id);
            assert_eq!(
                event["task"].get("number").and_then(Value::as_u64),
                number.map(u64::from)
            );
            assert_eq!(event["task"].get("key").and_then(Value::as_str), key);
        }
    }
}
