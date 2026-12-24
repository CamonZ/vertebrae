//! WebSocket connection to Sacrum's Phoenix channels
//!
//! Handles connection to ws://host:port/socket/websocket with Phoenix channel protocol
//! and subscribes to real-time task/workflow change events.

use futures::{SinkExt, StreamExt};
use std::sync::Arc;
use std::time::Duration;
use tauri::{async_runtime::JoinHandle as ActorJoinHandle, Emitter, Manager, Runtime};
use tokio::sync::oneshot;
use tokio::sync::Mutex;

use tungstenite::Message;

use uuid::Uuid;
use vertebrae_sacrum_client::client::connection_identity;

use crate::commands::catalog_adapter::{self, CatalogChange, ReviewThreadChange};
use crate::events::{
    ArtifactChangeType, ArtifactChangedEvent, DaemonChangeType, DaemonChangedEvent,
    DaemonMetricsEvent, NotificationChangeType, NotificationChangedEvent, PermissionRequestEvent,
    ProjectScope, SectionChangeType, SectionChangedEvent, SessionLogCreatedEvent,
    SessionLogUpdatedEvent, StepChangeType, StepChangedEvent, StepExecutionChangeType,
    StepExecutionChangedEvent, StepExecutionStatus, StepTransitionChangeType,
    StepTransitionChangedEvent, TaskChangeType, TaskChangedEvent, TaskPreviousBucketIdentity,
    TaskRunChangeType, TaskRunChangedEvent, TaskRunControlsPayload, TaskRunStepChangedEvent,
    TaskStepChangedEvent, WorkflowChangeType, WorkflowChangedEvent, WorkflowTransitionChangeType,
    WorkflowTransitionChangedEvent,
};
use serde::Deserialize;
use serde_json::{json, Value};

enum CatalogEvent {
    Chat(CatalogChange),
    ReviewThread {
        change: ReviewThreadChange,
        deleted: bool,
    },
}
/// The channel carries a draft as its raw `values` map (`{}` when unset) and
/// `draft_updated_at`, where GraphQL carries the draft view. Reshape it into
/// that view so the response decodes. `missing`, `invalid` and `complete` are
/// Sacrum's to decide and are not on the channel: the GUI reads the full
/// draft again whenever `updated_at` moves, so `complete` stays `false` here.
fn with_channel_draft(payload: &Value) -> Value {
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

/// Default heartbeat interval (30 seconds as per Phoenix protocol)
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time to wait for a Phoenix join acknowledgement
const JOIN_REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum time to wait for graceful actor shutdown before aborting
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);

/// Maximum reconnection delay (30 seconds)
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);
const ACCOUNTS_TOPIC: &str = "accounts:me";

/// WebSocket connection state
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}

enum ConnectionOutcome {
    OpenFailed(String),
    JoinFailed(String),
    Lost(String),
    Shutdown,
}

const INITIAL_DELAY: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
enum Attempt {
    Initial(Duration),
    Returning(Duration),
}

impl Attempt {
    fn state(self) -> ConnectionState {
        match self {
            Self::Initial(_) => ConnectionState::Connecting,
            Self::Returning(_) => ConnectionState::Reconnecting,
        }
    }

    fn retry(self, outcome: ConnectionOutcome) -> Option<(Duration, Self, String)> {
        let delay = match self {
            Self::Initial(delay) | Self::Returning(delay) => delay,
        };
        let next = (delay * 2).min(MAX_RECONNECT_DELAY);

        match outcome {
            ConnectionOutcome::Shutdown => None,
            ConnectionOutcome::Lost(reason) => {
                Some((INITIAL_DELAY, Self::Returning(INITIAL_DELAY * 2), reason))
            }
            ConnectionOutcome::JoinFailed(reason) => Some((delay, Self::Returning(next), reason)),
            ConnectionOutcome::OpenFailed(reason) => {
                let attempt = match self {
                    Self::Initial(_) => Self::Initial(next),
                    Self::Returning(_) => Self::Returning(next),
                };
                Some((delay, attempt, reason))
            }
        }
    }
}

#[derive(Deserialize, PartialEq)]
enum Topic {
    #[serde(rename = "accounts:me")]
    Account,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct PhoenixFrame(Option<String>, serde::de::IgnoredAny, Topic, String, Value);

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct AccountSession<'a> {
    socket: Socket,
    channel: Channel<'a>,
    connection: String,
}

enum Effect {
    Ignore,
    Joined,
    Heartbeat,
    Close,
    Catalog(CatalogEvent),
    Emit(&'static str, String),
}

fn emit<T: tauri_specta::Event + serde::Serialize>(event: T) -> Result<Effect, String> {
    serde_json::to_string(&event)
        .map(|body| Effect::Emit(T::NAME, body))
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

    fn project(&self, event: ProjectEvent, scope: ProjectScope) -> Result<Effect, String> {
        use ProjectEvent::*;
        let payload = self.0;
        match event {
            Task(change_type) => self.task(scope, change_type),
            Relation => self.relation(scope),
            Workflow(change_type) => emit(WorkflowChangedEvent {
                workflow_id: self.id_or("id", "workflow_id")?,
                workflow: self.entity(matches!(change_type, WorkflowChangeType::Deleted)),
                scope,
                change_type,
            }),
            Step(change_type) => emit(StepChangedEvent {
                step_id: self.required("id")?,
                workflow_id: self.text("workflow_id").unwrap_or_default(),
                step: self.entity(matches!(change_type, StepChangeType::Deleted)),
                includes_transitions: false,
                scope,
                change_type,
            }),
            Section(change_type) => emit(SectionChangedEvent {
                section_id: self.required("id")?,
                task_id: self.text("task_id").unwrap_or_default(),
                section: self.entity(matches!(change_type, SectionChangeType::Deleted)),
                scope,
                change_type,
            }),
            Notification(change_type) => emit(NotificationChangedEvent {
                scope,
                change_type,
                notification: decode(payload)?,
            }),
            Artifact(change) => self.artifact(scope, change),
            Execution(change) => self.execution(scope, change),
            Run(change) => self.run(scope, change),
            Transition(change) => self.transition(scope, change),
            WorkflowTransition(change) => self.workflow_transition(scope, change),
            TaskStep => self.task_step(scope),
            RunStep => self.run_step(scope),
            LogCreated => emit(SessionLogCreatedEvent {
                scope,
                log_id: self.required("id")?,
                step_execution_id: self.text("step_execution_id").unwrap_or_default(),
                session_log: decode(payload).ok(),
            }),
            LogUpdated => emit(SessionLogUpdatedEvent {
                scope,
                log_id: self.required("id")?,
                step_execution_id: self.text("step_execution_id").unwrap_or_default(),
                session_log: decode(payload).ok(),
            }),
            Permission => self.permission(scope),
        }
    }

    fn task(&self, scope: ProjectScope, change_type: TaskChangeType) -> Result<Effect, String> {
        let payload = self.0;
        emit(TaskChangedEvent {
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
        })
    }

    fn relation(&self, scope: ProjectScope) -> Result<Effect, String> {
        let task_id = self.required("task_id")?;
        if task_id.trim().is_empty() {
            return Err("Missing task_id in relation change".into());
        }
        emit(crate::events::TaskRelationsChangedEvent { scope, task_id })
    }

    fn entity<T: serde::de::DeserializeOwned>(&self, deleted: bool) -> Option<T> {
        if deleted {
            None
        } else {
            decode(self.0).ok()
        }
    }

    fn artifact(
        &self,
        scope: ProjectScope,
        kind: Option<ArtifactChangeType>,
    ) -> Result<Effect, String> {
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
                    "project" => None,
                    _ => return Ok(Effect::Ignore),
                };
                (id, task, ArtifactChangeType::Updated)
            }
        };
        let (filename, logical_name, presentation) = Self::artifact_changed_hints(self.0);
        emit(ArtifactChangedEvent {
            scope,
            artifact_id,
            task_id,
            change_type,
            artifact: None,
            filename,
            logical_name,
            presentation,
        })
    }

    fn execution(
        &self,
        scope: ProjectScope,
        change_type: StepExecutionChangeType,
    ) -> Result<Effect, String> {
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

        emit(StepExecutionChangedEvent {
            scope,
            execution_id: self.required("id")?,
            task_id: self.text("task_id").unwrap_or_default(),
            workflow_id: self.text("workflow_id").unwrap_or_default(),
            step_name: self.text("step_name").unwrap_or_default(),
            task_run_id,
            status,
            change_type,
            execution,
        })
    }

    fn run(&self, scope: ProjectScope, change_type: TaskRunChangeType) -> Result<Effect, String> {
        let task_run: vertebrae_core::TaskRun = decode(self.0)?;
        let run_controls = match self.0.get("run_controls") {
            Some(Value::Null) => TaskRunControlsPayload::Deleted,
            Some(value) => decode(value)
                .map(TaskRunControlsPayload::Present)
                .unwrap_or(TaskRunControlsPayload::Malformed),
            None => TaskRunControlsPayload::Malformed,
        };

        emit(TaskRunChangedEvent {
            scope,
            task_run_id: task_run.id.to_string(),
            task_id: task_run.task_id.to_string(),
            status: task_run.status,
            change_type,
            task_run: Some(task_run),
            run_controls,
        })
    }

    fn transition(
        &self,
        scope: ProjectScope,
        change_type: StepTransitionChangeType,
    ) -> Result<Effect, String> {
        emit(StepTransitionChangedEvent {
            scope,
            change_type,
            transition_id: self.required("id")?,
            from_step_id: self.text("from_step_id"),
            to_step_id: self.text("to_step_id"),
            label: self.text("label"),
            session: decode(&self.0["session"])?,
        })
    }

    fn workflow_transition(
        &self,
        scope: ProjectScope,
        change_type: WorkflowTransitionChangeType,
    ) -> Result<Effect, String> {
        emit(WorkflowTransitionChangedEvent {
            scope,
            change_type,
            transition_id: self.required("id")?,
            from_workflow_id: self.text("from_workflow_id"),
            to_workflow_id: self.text("to_workflow_id"),
            target_step_id: self.text("target_step_id"),
            label: self.text("label"),
        })
    }

    fn task_step(&self, scope: ProjectScope) -> Result<Effect, String> {
        emit(TaskStepChangedEvent {
            scope,
            task_id: self.required("task_id")?,
            workflow_id: self.required("workflow_id")?,
            from_step_id: self.text("from_step_id"),
            to_step_id: self.text("to_step_id"),
            level: decode(&self.0["level"])?,
        })
    }

    fn run_step(&self, scope: ProjectScope) -> Result<Effect, String> {
        emit(TaskRunStepChangedEvent {
            scope,
            task_id: self.required("task_id")?,
            task_run_id: self.required("task_run_id")?,
            from_step_id: self.text("from_step_id"),
            to_step_id: self.text("to_step_id"),
            level: decode(&self.0["level"])?,
            status: decode(&self.0["status"])?,
        })
    }

    fn permission(&self, scope: ProjectScope) -> Result<Effect, String> {
        emit(PermissionRequestEvent {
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
        })
    }

    fn daemon(
        &self,
        connection_id: String,
        change_type: DaemonChangeType,
    ) -> Result<Effect, String> {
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
        emit(DaemonChangedEvent {
            connection_id,
            daemon_id,
            change_type,
            daemon,
        })
    }

    fn metrics(&self, connection_id: String) -> Result<Effect, String> {
        if self.0["schema_version"]
            .as_i64()
            .ok_or("Missing daemon metrics schema_version")?
            != 1
        {
            return Ok(Effect::Ignore);
        }
        emit(DaemonMetricsEvent {
            connection_id,
            daemon_id: self.id_or("id", "daemon_id")?,
            schema_version: 1,
            metrics: decode(self.0)?,
        })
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
                archived: previous.get("archived").and_then(|value| value.as_bool()),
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

impl PhoenixFrame {
    fn effect(self, connection: &str) -> Result<Effect, String> {
        let Self(_, _, topic, name, payload) = self;
        if topic != Topic::Account {
            return Ok(Effect::Ignore);
        }
        let row = Row(&payload);
        match name.as_str() {
            "phx_close" | "phx_error" => Ok(Effect::Close),
            "daemon_metrics" => row.metrics(connection.into()),
            "daemon_created" => row.daemon(connection.into(), DaemonChangeType::Created),
            "daemon_updated" => row.daemon(connection.into(), DaemonChangeType::Updated),
            "daemon_deleted" => row.daemon(connection.into(), DaemonChangeType::Deleted),
            "chat_catalog_moved" => {
                row.scope(connection)?;
                let mut change: CatalogChange = decode(&payload)?;
                change.project_id = decode(&payload["destination_project_id"])?;
                Ok(Effect::Catalog(CatalogEvent::Chat(change)))
            }
            "chat_catalog_created" | "chat_catalog_updated" | "chat_catalog_deleted" => {
                row.scope(connection)?;
                Ok(Effect::Catalog(CatalogEvent::Chat(decode(&payload)?)))
            }
            "review_thread_created" | "review_thread_updated" | "review_thread_deleted" => {
                row.scope(connection)?;
                Ok(Effect::Catalog(CatalogEvent::ReviewThread {
                    change: decode(&payload)?,
                    deleted: name == "review_thread_deleted",
                }))
            }
            name => match ProjectEvent::parse(name) {
                Some(event) => row.project(event, row.scope(connection)?),
                None => Ok(Effect::Ignore),
            },
        }
    }
}

#[derive(Clone, Copy)]
enum Channel<'a> {
    Joining(&'a str),
    Live,
}

impl Channel<'_> {
    fn step(&mut self, frame: Option<PhoenixFrame>, connection: &str) -> Result<Effect, String> {
        match (*self, frame) {
            (Self::Live, None) => Ok(Effect::Heartbeat),
            (Self::Live, Some(frame)) => frame.effect(connection),
            (Self::Joining(_), None) => Ok(Effect::Close),
            (Self::Joining(expected), Some(PhoenixFrame(reference, _, topic, name, payload))) => {
                if reference.as_deref() != Some(expected) || topic != Topic::Account {
                    return Ok(Effect::Ignore);
                }
                Ok(match name.as_str() {
                    "phx_error" | "phx_close" => Effect::Close,
                    "phx_reply" => match payload["status"].as_str() {
                        Some("ok") => {
                            *self = Self::Live;
                            Effect::Joined
                        }
                        Some(_) => Effect::Close,
                        None => Effect::Ignore,
                    },
                    _ => Effect::Ignore,
                })
            }
        }
    }

    fn failure(&self, reason: String) -> ConnectionOutcome {
        match self {
            Self::Joining(_) => ConnectionOutcome::JoinFailed(reason),
            Self::Live => ConnectionOutcome::Lost(reason),
        }
    }
}

pub struct SacrumSocket {
    state: Arc<Mutex<ConnectionState>>,
    actor: Option<(oneshot::Sender<()>, ActorJoinHandle<()>)>,
    base_url: String,
    api_token: String,
}

impl SacrumSocket {
    /// Create a new Sacrum socket connection handler
    pub fn new(base_url: String, api_token: String) -> Self {
        SacrumSocket {
            state: Arc::new(Mutex::new(ConnectionState::Disconnected)),
            actor: None,
            base_url,
            api_token,
        }
    }

    /// Create a disconnected socket placeholder (for when no project is selected)
    pub fn disconnected() -> Self {
        Self::new(String::new(), String::new())
    }

    pub fn connect<R: Runtime>(&mut self, app_handle: &tauri::AppHandle<R>) {
        if self.is_running() {
            return;
        }
        let (stop, shutdown) = oneshot::channel();
        let task = Self::run_actor(
            self.base_url.clone(),
            self.api_token.clone(),
            app_handle.clone(),
            Arc::clone(&self.state),
            shutdown,
        );
        self.actor = Some((stop, tauri::async_runtime::spawn(task)));
    }

    /// Return whether this socket actor targets the same Sacrum backend credentials.
    pub fn has_backend(&self, base_url: &str, api_token: &str) -> bool {
        self.base_url == base_url && self.api_token == api_token
    }

    /// Return whether an actor task is currently registered for this socket.
    pub fn is_running(&self) -> bool {
        self.actor.is_some()
    }

    /// Stop the actor and wait for the connection sink to close.
    pub async fn shutdown(&mut self) {
        if let Some((stop, mut task)) = self.actor.take() {
            let _ = stop.send(());
            if tokio::time::timeout(SHUTDOWN_TIMEOUT, &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
        *self.state.lock().await = ConnectionState::Disconnected;
    }

    async fn run_actor<R: Runtime>(
        base_url: String,
        api_token: String,
        app_handle: tauri::AppHandle<R>,
        state: Arc<Mutex<ConnectionState>>,
        mut shutdown: oneshot::Receiver<()>,
    ) {
        let mut attempt = Attempt::Initial(INITIAL_DELAY);
        loop {
            Self::set_state(&state, attempt.state(), &app_handle).await;
            let outcome =
                Self::run_attempt(&base_url, &api_token, &app_handle, &state, &mut shutdown).await;
            let Some((delay, next, reason)) = attempt.retry(outcome) else {
                break;
            };

            log::warn!("[WebSocket] {reason}, retrying in {delay:?}");
            Self::set_state(&state, ConnectionState::Reconnecting, &app_handle).await;
            tokio::select! {
                _ = tokio::time::sleep(delay) => attempt = next,
                _ = &mut shutdown => break,
            }
        }

        Self::set_state(&state, ConnectionState::Disconnected, &app_handle).await;
    }

    async fn read_frame(socket: &mut Socket) -> Result<PhoenixFrame, String> {
        while let Some(message) = socket.next().await {
            match message.map_err(|error| error.to_string())? {
                Message::Text(text) => match serde_json::from_str(&text) {
                    Ok(frame) => return Ok(frame),
                    Err(error) => log::warn!("[WebSocket] Invalid frame: {error}"),
                },
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {}
            }
        }
        Err("connection closed".into())
    }

    async fn run_attempt(
        base_url: &str,
        token: &str,
        app: &tauri::AppHandle<impl Runtime>,
        state: &Mutex<ConnectionState>,
        shutdown: &mut oneshot::Receiver<()>,
    ) -> ConnectionOutcome {
        let url = Self::socket_url(base_url, token);
        let mut socket = tokio::select! {
            _ = &mut *shutdown => return ConnectionOutcome::Shutdown,
            result = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(url)) => match result {
                Ok(Ok((socket, _))) => socket,
                Ok(Err(_)) => return ConnectionOutcome::OpenFailed("WebSocket connection failed".into()),
                Err(_) => return ConnectionOutcome::OpenFailed("WebSocket connection timed out".into()),
            }
        };

        let connection = connection_identity(base_url, token);
        let reference = Uuid::new_v4().to_string();
        let join = json!([reference, "1", ACCOUNTS_TOPIC, "phx_join", {"token": token}]);
        if let Err(error) = socket.send(Message::Text(join.to_string())).await {
            return ConnectionOutcome::JoinFailed(error.to_string());
        }

        let mut session = AccountSession {
            socket,
            channel: Channel::Joining(&reference),
            connection,
        };
        let outcome = Self::serve(&mut session, app, state, shutdown).await;

        if matches!(session.channel, Channel::Live) {
            let leave = json!([reference, "2", ACCOUNTS_TOPIC, "phx_leave", {}]);
            let _ = session.socket.send(Message::Text(leave.to_string())).await;
        }
        let _ = session.socket.close(None).await;
        outcome
    }

    async fn serve(
        session: &mut AccountSession<'_>,
        app: &tauri::AppHandle<impl Runtime>,
        state: &Mutex<ConnectionState>,
        shutdown: &mut oneshot::Receiver<()>,
    ) -> ConnectionOutcome {
        let AccountSession {
            socket,
            channel,
            connection,
        } = session;
        let mut timer = tokio::time::interval_at(
            tokio::time::Instant::now() + JOIN_REPLY_TIMEOUT,
            HEARTBEAT_INTERVAL,
        );

        loop {
            let frame = tokio::select! {
                biased;
                _ = &mut *shutdown => break ConnectionOutcome::Shutdown,
                _ = timer.tick() => None,
                result = Self::read_frame(socket) => match result {
                    Ok(frame) => Some(frame),
                    Err(reason) => return channel.failure(reason),
                }
            };

            match channel.step(frame, connection) {
                Ok(Effect::Ignore) => {}
                Ok(Effect::Close) => break channel.failure("account channel closed".into()),
                Ok(Effect::Joined) => {
                    timer.reset();
                    Self::set_state(state, ConnectionState::Connected, app).await;
                }
                Ok(Effect::Heartbeat) => {
                    let heartbeat = json!([null, "phx_heartbeat", "phoenix", "heartbeat", {}]);
                    if let Err(error) = socket.send(Message::Text(heartbeat.to_string())).await {
                        break channel.failure(error.to_string());
                    }
                }
                Ok(Effect::Catalog(event)) => Self::handle_catalog_event(event, connection, app),
                Ok(Effect::Emit(name, body)) => {
                    if let Err(error) = app.emit_str(name, body) {
                        log::warn!("[WebSocket] {error}")
                    }
                }
                Err(error) => log::warn!("[WebSocket] Invalid event: {error}"),
            }
        }
    }

    async fn set_state(
        state: &Mutex<ConnectionState>,
        next: ConnectionState,
        app: &tauri::AppHandle<impl Runtime>,
    ) {
        let event = match next {
            ConnectionState::Connecting => "connecting",
            ConnectionState::Reconnecting => "reconnecting",
            ConnectionState::Connected => "connected",
            ConnectionState::Disconnected => "disconnected",
        };

        *state.lock().await = next;
        let _ = app.emit("websocket-state-changed", event);
    }

    fn socket_url(base_url: &str, api_token: &str) -> String {
        let base = base_url
            .replace("https://", "wss://")
            .replace("http://", "ws://");
        format!("{base}/socket/websocket?token={api_token}&vsn=2.0.0")
    }

    fn handle_catalog_event<R: Runtime>(
        event: CatalogEvent,
        connection_id: &str,
        app_handle: &tauri::AppHandle<R>,
    ) {
        let app_handle = app_handle.clone();
        let connection_id = connection_id.to_owned();
        tauri::async_runtime::spawn(async move {
            let Some(state) = app_handle.try_state::<crate::commands::AppState>() else {
                return;
            };

            match event {
                CatalogEvent::Chat(change) => {
                    match catalog_adapter::apply_change(&state, &app_handle, &connection_id, change)
                        .await
                    {
                        Ok(Some(update)) => {
                            let _ = app_handle.emit("chat-catalog-entry-changed", update);
                        }
                        Ok(None) => {}
                        Err(_) => {
                            let _ = app_handle.emit("chat-catalog-changed", ());
                        }
                    }
                }
                CatalogEvent::ReviewThread { change, deleted } => {
                    let project_id = change.project_id.clone();
                    if catalog_adapter::apply_review_thread_change(
                        &state,
                        &app_handle,
                        &connection_id,
                        change,
                        deleted,
                    )
                    .await
                    .is_err()
                    {
                        let _ = app_handle.emit(
                            "review-thread-catalog-recovery-needed",
                            catalog_adapter::ReviewThreadCatalogRecoveryNeeded { project_id },
                        );
                    }
                }
            }
        });
    }

    /// Get current connection state
    pub async fn get_state(&self) -> ConnectionState {
        *self.state.lock().await
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    use tauri::Listener;
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    use tokio::time::{timeout, Duration as TokioDuration};

    #[test]
    fn retry_traces_follow_the_join_and_backoff_model() {
        for mut trace in 0..3_u32.pow(7) {
            let mut attempt = Attempt::Initial(INITIAL_DELAY);
            let mut opened = false;
            let mut failures = 0;
            for _ in 0..12 {
                let action = trace % 3;
                trace /= 3;
                opened |= action != 0;
                if action == 2 {
                    failures = 0;
                }
                let outcome = match action {
                    0 => ConnectionOutcome::OpenFailed(String::new()),
                    1 => ConnectionOutcome::JoinFailed(String::new()),
                    _ => ConnectionOutcome::Lost(String::new()),
                };

                let (delay, next, _) = attempt.retry(outcome).unwrap();
                assert_eq!(delay.as_millis(), (100_u128 << failures).min(30_000));
                assert_eq!(
                    next.state(),
                    if opened {
                        ConnectionState::Reconnecting
                    } else {
                        ConnectionState::Connecting
                    }
                );
                assert!(next.retry(ConnectionOutcome::Shutdown).is_none());
                attempt = next;
                failures += 1;
            }
        }
    }
    #[test]
    fn joining_only_accepts_a_matching_account_reply() {
        let reply = || frame("accounts:me", "phx_reply", json!({"status":"ok"}));
        let mut state = Channel::Joining("ref");
        assert!(matches!(
            Channel::Joining("old").step(Some(reply()), "c"),
            Ok(Effect::Ignore)
        ));
        assert!(matches!(state.step(None, "c"), Ok(Effect::Close)));
        assert!(matches!(state.step(Some(reply()), "c"), Ok(Effect::Joined)));
        assert!(matches!(state.step(Some(reply()), "c"), Ok(Effect::Ignore)));
        assert!(matches!(state.step(None, "c"), Ok(Effect::Heartbeat)));
    }

    #[test]
    fn test_socket_backend_identity() {
        let socket = SacrumSocket::new("http://localhost:4000".to_string(), "sac_test".to_string());

        assert!(socket.has_backend("http://localhost:4000", "sac_test"));
        assert!(!socket.has_backend("http://localhost:4001", "sac_test"));
        assert!(!socket.has_backend("http://localhost:4000", "other_token"));
        assert!(!socket.is_running());
    }
    fn build_test_app() -> tauri::App<tauri::test::MockRuntime> {
        tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap()
    }
    fn frame(topic: &str, event: &str, payload: Value) -> PhoenixFrame {
        serde_json::from_value(json!(["ref", "1", topic, event, payload])).unwrap()
    }

    fn projected(name: &str, payload: Value) -> (&'static str, Value) {
        let Effect::Emit(channel, body) = frame("accounts:me", name, payload)
            .effect("backend")
            .unwrap()
        else {
            panic!("{name}")
        };
        (channel, serde_json::from_str(&body).unwrap())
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
                assert!(frame("accounts:me", &name, row.clone())
                    .effect("backend")
                    .is_err());
                for project in [
                    "76267e24-a4e4-4230-88f1-33bd69cfd5ff",
                    "0aec77c7-319d-449d-a3b3-d6d8cdb6ffad",
                ] {
                    row["project_id"] = json!(project);
                    let (topic, event) = projected(&name, row.clone());
                    assert_eq!(topic, channel);
                    assert_eq!(
                        event["scope"],
                        json!({"project_id":project,"connection_id":"backend"})
                    );
                    assert_eq!(event["change_type"], expected);
                    if entity == "notification" {
                        assert_eq!(event["notification"]["message"], "text")
                    }
                }
            }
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
                frame("project:p", name, payload.clone()).effect("backend"),
                Ok(Effect::Ignore)
            ));
        }
        let mut moved = payload.clone();
        moved["destination_project_id"] = json!("destination");
        assert!(matches!(
            frame("accounts:me", "chat_catalog_moved", moved).effect("backend"),
            Ok(Effect::Catalog(CatalogEvent::Chat(change))) if change.project_id == "destination"
        ));
        let update = frame("accounts:me", "chat_catalog_updated", payload.clone());
        assert!(matches!(
            update.effect("backend"),
            Ok(Effect::Catalog(CatalogEvent::Chat(change))) if change.revision == 3
        ));
        assert!(matches!(
            frame("accounts:me", "review_thread_deleted", payload).effect("backend"),
            Ok(Effect::Catalog(CatalogEvent::ReviewThread {
                deleted: true,
                ..
            }))
        ));
        for name in [
            "task_dependency_created",
            "code_ref_updated",
            "step_created",
            "notification_updated",
            "section_deleted",
            "step_execution_created",
            "session_log_created",
            "task_run_updated",
            "workflow_changed",
        ] {
            assert!(
                frame("accounts:me", name, json!({"project_id":"p"}))
                    .effect("backend")
                    .is_err(),
                "{name}"
            );
        }
        for text in [
            "{",
            "[]",
            r#"[null,"1","accounts:me",null,{}]"#,
            r#"[null,"1","accounts:me","task_updated"]"#,
        ] {
            assert!(serde_json::from_str::<PhoenixFrame>(text).is_err());
        }
    }

    #[test]
    fn session_logs_preserve_microsecond_timestamps() {
        let row = json!({
            "project_id": "bf24b192-022a-5c61-a12a-68ccdc65e941",
            "id": "9fb977a7-5007-5367-80d2-bbef1e7cf0c8",
            "step_execution_id": "a1655008-2bd0-5f07-b10d-781919365884",
            "content": "{}",
            "format": "harness",
            "logical_key": "harness:event-5",
            "item_started_at": "2026-12-13T10:00:01.000001Z",
            "inserted_at": "2026-12-13T10:00:05.123456Z"
        });

        let (topic, event) = projected("session_log_created", row.clone());
        assert_eq!(topic, "session-log-created-event");
        let log = &event["session_log"];
        assert_eq!(log["item_started_at"], row["item_started_at"]);
        assert_eq!(log["created_at"], row["inserted_at"]);
    }

    #[test]
    fn sparse_changes_preserve_absent_and_null_fields() {
        let row = json!({
            "project_id": "p",
            "task_id": "task",
            "previous": {"archived": false, "current_step_id": null, "level": null}
        });
        let (_, task) = projected("task_updated", row.clone());
        let mut nullable = row.clone();
        nullable["id"] = Value::Null;
        assert_eq!(projected("task_updated", nullable).1, task);
        assert_eq!(
            Row(&json!({"request_id": null, "id": "r"}))
                .id_or("request_id", "id")
                .unwrap(),
            "r"
        );
        assert_eq!(task["previous"], row["previous"]);
        assert_eq!(task["task_id"], "task");
        assert_eq!(
            projected("code_ref_created", row).0,
            "task-relations-changed-event"
        );
        for name in ["session_log_created", "session_log_updated"] {
            let (topic, log) = projected(
                name,
                json!({"id":"l","project_id":"p","step_execution_id":"e"}),
            );
            assert_eq!(topic, format!("{}-event", name.replace('_', "-")));
            assert_eq!(log["step_execution_id"], "e");
        }
        for subject in ["project", "task"] {
            let row = json!({
                "project_id": "p",
                "artifact_id": "a",
                "subject_type": subject,
                "subject_id": "t",
                "logical_name": " name ",
                "metadata": r#"{"presentation":"diagram"}"#
            });
            let (_, artifact) = projected("artifact_link_deleted", row);
            assert_eq!(artifact["logical_name"], "name");
            assert_eq!(artifact["presentation"], "diagram");
            assert_eq!(
                artifact["task_id"].as_str(),
                (subject == "task").then_some("t")
            );
            assert_eq!(artifact["change_type"], "Updated");
        }
    }

    #[test]
    fn run_controls_distinguish_missing_invalid_deleted_and_present() {
        use vertebrae_core::fixture_id as id;
        let mut row = json!({
            "id": id("run"),
            "task_id": id("task"),
            "project_id": id("project"),
            "status": "executing",
            "started_at": "2026-05-09T10:00:00Z",
            "inserted_at": "2026-05-09T10:00:00Z",
            "updated_at": "2026-05-09T10:01:00Z",
            "latest_step_execution_id": id("exec")
        });
        let controls = json!({
            "stoppable": true,
            "runnable": false,
            "disabled_reason_code": "active_run",
            "disabled_reason": "active",
            "active_run": row
        });
        for (value, kind) in [
            (None, "malformed"),
            (Some(json!({})), "present"),
            (Some(json!({"runnable": "not-a-boolean"})), "malformed"),
            (Some(Value::Null), "deleted"),
            (Some(controls), "present"),
        ] {
            if let Some(value) = value {
                row["run_controls"] = value
            }
            let (_, event) = projected("task_run_updated", row.clone());
            assert_eq!(event["run_controls"]["kind"], kind);
            assert_eq!(event["task_run_id"], id("run"));
            assert_eq!(event["task_run"]["latest_step_execution_id"], id("exec"));
        }
    }

    #[test]
    fn execution_updates_preserve_drafts_and_partial_status() {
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
        for (status, expected) in [
            ("started", "Running"),
            ("running", "Running"),
            ("completed", "Completed"),
            ("failed", "Failed"),
            ("unknown", "Pending"),
        ] {
            let (_, event) = projected(
                "step_execution_status_changed",
                json!({"id":"e","task_run_id":"r","status":status,"project_id":"p"}),
            );
            assert!(event["execution"].is_null());
            assert_eq!(event["status"], expected);
        }
    }

    #[test]
    fn daemon_events_are_connection_scoped() {
        let daemon = json!({
            "id": "daemon-1",
            "status": "active",
            "name": null,
            "display_name": "daemon-1",
            "max_concurrency": 2,
            "enrolled_at": null,
            "removed_at": null,
            "inserted_at": "2026-09-14T10:00:00Z",
            "updated_at": "2026-09-14T10:01:00Z"
        });
        for verb in ["created", "updated", "deleted"] {
            let (_, event) = projected(&format!("daemon_{verb}"), daemon.clone());
            assert_eq!(event["connection_id"], "backend");
            assert_eq!(event["daemon"].is_null(), verb == "deleted");
        }
        let metrics = json!({
            "schema_version": 1,
            "id": "daemon-1",
            "report_version": 1,
            "daemon_version": "0.1.0",
            "os": "linux",
            "architecture": "x86_64",
            "host": "worker",
            "started_at": "2026-09-18T09:00:00Z",
            "last_seen_at": "2026-09-18T10:00:00Z",
            "capabilities": {},
            "connection_status": "online",
            "health": "healthy"
        });
        assert_eq!(
            projected("daemon_metrics", metrics).1["metrics"]["host"],
            "worker"
        );
    }

    #[tokio::test]
    async fn account_rejoins_after_close_and_leaves_on_shutdown() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut socket = SacrumSocket::new(
            format!("http://{}", listener.local_addr().unwrap()),
            "token".into(),
        );
        let app = build_test_app();
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.listen_any("websocket-state-changed", move |e| {
            tx.send(e.payload().to_owned()).unwrap()
        });
        let (tasks, mut changes) = mpsc::unbounded_channel();
        app.listen_any("task-changed-event", move |event| {
            tasks
                .send(serde_json::from_str::<Value>(event.payload()).unwrap())
                .unwrap();
        });

        socket.connect(app.handle());
        socket.connect(app.handle());
        timeout(TokioDuration::from_secs(8), async {
            for attempt in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut peer = tokio_tungstenite::accept_async(stream).await.unwrap();
                let join: Value =
                    serde_json::from_str(&peer.next().await.unwrap().unwrap().into_text().unwrap())
                        .unwrap();
                assert_eq!(join[2], "accounts:me");
                assert_eq!(join[3], "phx_join");
                let reply = json!([join[0], join[1], join[2], "phx_reply", {"status": "ok"}]);
                assert_ne!(socket.get_state().await, ConnectionState::Connected);
                peer.send(Message::Text(reply.to_string())).await.unwrap();
                while rx.recv().await.unwrap() != r#""connected""# {}

                let row = json!({"project_id": "p", "task_id": "task"});
                let update = json!([join[0], null, join[2], "task_updated", row]);
                peer.send(Message::Text(update.to_string())).await.unwrap();
                assert_eq!(changes.recv().await.unwrap()["task_id"], "task");

                if attempt == 0 {
                    let close = json!([join[0], null, join[2], "phx_close", {}]);
                    peer.send(Message::Text(close.to_string())).await.unwrap();
                } else {
                    socket.shutdown().await;
                    let leave: Value = serde_json::from_str(
                        &peer.next().await.unwrap().unwrap().into_text().unwrap(),
                    )
                    .unwrap();
                    assert_eq!(leave[0], join[0]);
                    assert_eq!(leave[3], "phx_leave");
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(socket.get_state().await, ConnectionState::Disconnected);
    }
}
