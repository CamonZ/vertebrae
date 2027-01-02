//! CLI commands for Vertebrae
//!
//! This module contains all subcommand implementations for the vtb CLI.

#![allow(deprecated)]

pub mod add;
pub mod archive;
pub mod artifact;
pub mod blockers;
pub mod check_item;
pub mod checkout;
pub mod criterion_ref;
pub mod delete;
pub mod depend;
pub mod flow;
pub mod gate;
pub mod init;
pub mod list;
pub mod location;
pub mod path;
pub mod place;
pub mod ready;
pub mod r#ref;
pub mod refs;
pub mod requirements;
mod run_wait;
pub mod run_workflow;
pub mod section;
pub mod sections;
pub mod show;
pub mod step;
pub mod stop;
pub mod transition_to;
pub mod uncheck_item;
pub mod undepend;
pub mod unref;
pub mod unsection;
pub mod update;
pub mod upgrade;
pub mod workflow;

pub use add::AddCommand;
pub use archive::{ArchiveCommand, UnarchiveCommand};
pub use artifact::ArtifactCommand;
pub use blockers::BlockersCommand;
pub use check_item::CheckItemCommand;
pub use checkout::CheckoutCommand;
pub use criterion_ref::CriterionRefCommand;
pub use delete::DeleteCommand;
pub use depend::DependCommand;
pub use flow::FlowCommand;
pub use gate::GateCommand;
pub use init::InitCommand;
pub use list::ListCommand;
pub use location::LocationCommand;
pub use path::PathCommand;
pub use place::PlaceCommand;
pub use ready::ReadyCommand;
pub use r#ref::RefCommand;
pub use refs::RefsCommand;
pub use requirements::RequirementsCommand;
pub use run_workflow::RunWorkflowCommand;
pub use section::SectionCommand;
pub use sections::SectionsCommand;
pub use show::ShowCommand;
pub use step::StepCommand;
pub use stop::StopCommand;
pub use transition_to::TransitionToCommand;
pub use uncheck_item::UncheckItemCommand;
pub use undepend::UndependCommand;
pub use unref::UnrefCommand;
pub use unsection::UnsectionCommand;
pub use update::UpdateCommand;
pub use upgrade::UpgradeCommand;
pub use workflow::WorkflowCommand;

use crate::output::{format_task_table, format_task_tree};
use clap::Subcommand;
use clap::builder::ValueParser;
use serde_json::{self, json};
use vertebrae_core::{SectionType, ServiceError};
use vertebrae_sacrum_client::GraphqlClient;

/// Check whether a string is a valid short ID prefix (8 hex characters).
pub fn is_short_id(s: &str) -> bool {
    s.len() == 8 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Build a task-reference validator for a named field.
///
/// Returns a [`ValueParser`] for clap that accepts:
/// - A full UUID (e.g., `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`)
/// - A short ID prefix (exactly 8 hex characters, the first segment of a UUID)
/// - A readable task key matching `^[A-Za-z][A-Za-z0-9]{0,9}-[1-9][0-9]{0,8}$` (case-insensitive)
///
/// Short IDs and task keys are resolved to canonical full UUIDs at execution time.
pub fn parse_task_id(field_name: &'static str) -> ValueParser {
    ValueParser::from(move |s: &str| -> Result<String, String> {
        if is_short_id(s) {
            return Ok(s.to_lowercase());
        }
        if uuid::Uuid::parse_str(s).is_ok() {
            return Ok(s.to_lowercase());
        }
        if let Ok(key) = s.parse::<vertebrae_core::TaskKey>() {
            return Ok(key.to_string());
        }
        Err(format!(
            "{field_name} '{s}' is not a valid task UUID, short ID, or task key \
             (expected: xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx, 8 hex characters, or PREFIX-N such as VTB-12)"
        ))
    })
}

/// Like [`parse_task_id`] but the returned validator also accepts an empty string.
///
/// Used for arguments where an empty string has a special meaning
/// (e.g., `--parent ""` clears the parent relationship).
pub fn parse_task_id_or_empty(field_name: &'static str) -> ValueParser {
    ValueParser::from(move |s: &str| -> Result<String, String> {
        if s.is_empty() {
            return Ok(s.to_string());
        }
        if is_short_id(s) {
            return Ok(s.to_lowercase());
        }
        if uuid::Uuid::parse_str(s).is_ok() {
            return Ok(s.to_lowercase());
        }
        if let Ok(key) = s.parse::<vertebrae_core::TaskKey>() {
            return Ok(key.to_string());
        }
        Err(format!(
            "{field_name} '{s}' is not a valid task UUID, short ID, or task key \
             (expected: xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx, 8 hex characters, or PREFIX-N such as VTB-12)"
        ))
    })
}

/// Build a UUID-or-short-ID validator for a named field.
///
/// Returns a [`ValueParser`] for clap that accepts either:
/// - A full UUID (e.g., `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`)
/// - A short ID prefix (exactly 8 hex characters, the first segment of a UUID)
///
/// Short IDs are resolved to full UUIDs at execution time via `resolve_short_id`.
pub fn parse_uuid(field_name: &'static str) -> ValueParser {
    ValueParser::from(move |s: &str| -> Result<String, String> {
        // Accept 8-char hex prefix (short ID)
        if is_short_id(s) {
            return Ok(s.to_lowercase());
        }
        // Accept full UUID
        uuid::Uuid::parse_str(s).map_err(|_| {
            format!(
                "{field_name} '{s}' is not a valid UUID or short ID \
                 (expected: 8 hex characters or xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx)"
            )
        })?;
        Ok(s.to_lowercase())
    })
}

pub(crate) fn id<K>(text: &str) -> Result<vertebrae_core::Id<K>, ServiceError> {
    Ok(text.parse()?)
}

pub(crate) fn ids<K>(texts: &[String]) -> Result<Vec<vertebrae_core::Id<K>>, ServiceError> {
    texts.iter().map(|text| id(text)).collect()
}

/// Build a UUID-only validator for a named field.
pub fn parse_full_uuid(field_name: &'static str) -> ValueParser {
    ValueParser::from(move |s: &str| -> Result<String, String> {
        uuid::Uuid::parse_str(s).map_err(|_| {
            format!(
                "{field_name} '{s}' is not a valid UUID \
                 (expected: xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx)"
            )
        })?;
        Ok(s.to_lowercase())
    })
}

/// Like [`parse_uuid`] but the returned validator also accepts an empty string.
///
/// Used for arguments where an empty string has a special meaning
/// (e.g., `--parent ""` clears the parent relationship).
pub fn parse_uuid_or_empty(field_name: &'static str) -> ValueParser {
    ValueParser::from(move |s: &str| -> Result<String, String> {
        if s.is_empty() {
            return Ok(s.to_string());
        }
        // Accept 8-char hex prefix (short ID)
        if is_short_id(s) {
            return Ok(s.to_lowercase());
        }
        // Accept full UUID
        uuid::Uuid::parse_str(s).map_err(|_| {
            format!(
                "{field_name} '{s}' is not a valid UUID or short ID \
                 (expected: 8 hex characters or xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx)"
            )
        })?;
        Ok(s.to_lowercase())
    })
}

/// Available CLI commands
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a new task
    Add(AddCommand),
    /// Archive a task (set archived=true)
    Archive(ArchiveCommand),
    /// Manage project artifacts
    #[command(subcommand)]
    Artifact(ArtifactCommand),
    /// Show all tasks blocking a given task (recursive)
    Blockers(BlockersCommand),
    /// Add a code reference to a testing criterion
    #[command(name = "criterion-ref")]
    CriterionRef(CriterionRefCommand),
    /// Delete a task (with optional cascade)
    Delete(DeleteCommand),
    /// Register which checkout on this machine belongs to which project
    #[command(subcommand)]
    Checkout(CheckoutCommand),
    /// Create a dependency relationship between tasks
    Depend(DependCommand),
    /// Machine-diagram flow spec tools (offline)
    #[command(subcommand)]
    Flow(FlowCommand),
    /// Answer a waiting human_input gate field by field through its draft
    #[command(subcommand)]
    Gate(GateCommand),
    /// Initialize vertebrae in the current project
    Init(InitCommand),
    /// List tasks with optional filters
    List(ListCommand),
    /// Choose which projects are available at which of your locations
    #[command(subcommand)]
    Location(LocationCommand),
    /// Find the dependency path between two tasks
    Path(PathCommand),
    /// Choose where tasks run, or show where they can
    Place(PlaceCommand),
    /// Show highest-level actionable items (entry points for work/triage)
    Ready(ReadyCommand),
    /// Add a code reference to a task
    Ref(RefCommand),
    /// List all code references for a task
    Refs(RefsCommand),
    /// Edit what a project's or a ticket's work needs from a machine
    #[command(subcommand)]
    Requirements(RequirementsCommand),
    /// Start a TaskRun for a task's assigned workflow
    #[command(name = "start-taskrun")]
    RunWorkflow(RunWorkflowCommand),
    /// Add a typed content section to a task
    Section(SectionCommand),
    /// List all sections for a task
    Sections(SectionsCommand),
    /// Show full details of a task
    Show(ShowCommand),
    /// Stop the active TaskRun for a task
    #[command(name = "stop-taskrun")]
    Stop(StopCommand),
    /// Mark a checklist item as done within a task
    #[command(name = "check-item")]
    CheckItem(CheckItemCommand),
    /// First-class workflow step management commands
    #[command(subcommand)]
    Step(StepCommand),
    /// Transition a task to a specific workflow step
    #[command(name = "transition-to")]
    TransitionTo(TransitionToCommand),
    /// Unarchive a task (set archived=false)
    Unarchive(UnarchiveCommand),
    /// Uncheck a previously checked checklist item
    #[command(name = "uncheck-item")]
    UncheckItem(UncheckItemCommand),
    /// Remove a dependency relationship between tasks
    Undepend(UndependCommand),
    /// Remove code references from a task
    Unref(UnrefCommand),
    /// Remove sections from a task
    Unsection(UnsectionCommand),
    /// Update an existing task
    Update(UpdateCommand),
    /// Check for and install new Vertebrae releases on this computer
    #[command(subcommand)]
    Upgrade(UpgradeCommand),
    /// Workflow management commands
    #[command(subcommand)]
    Workflow(WorkflowCommand),
}

/// Result of executing a command
pub enum CommandResult {
    /// A simple message to display
    Message(String),
    /// A formatted table to display
    Table(String),
    /// A JSON value to display (used when --json flag is set)
    Json(serde_json::Value),
    /// Bytes that are already the complete output contract, such as a JSON
    /// export. These are printed without a wrapper or an added newline.
    Raw(String),
    /// A successful command whose output was written to a file.
    NoOutput,
    /// Output of a command that did only part of what it was asked. It is
    /// printed like any other, and the exit code is not zero.
    Incomplete(Box<CommandResult>),
}

fn json_value<T: serde::Serialize>(value: T) -> Result<serde_json::Value, ServiceError> {
    serde_json::to_value(value).map_err(|e| ServiceError::validation_failed(e.to_string()))
}

fn operation_result(
    command: &'static str,
    status: &'static str,
    fields: serde_json::Value,
) -> serde_json::Value {
    let mut result = serde_json::Map::new();
    result.insert("command".to_string(), json!(command));
    result.insert("status".to_string(), json!(status));
    if let serde_json::Value::Object(fields) = fields {
        for (key, value) in fields {
            result.insert(key, value);
        }
    }
    serde_json::Value::Object(result)
}

impl std::fmt::Display for CommandResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommandResult::Message(msg) => write!(f, "{}", msg),
            CommandResult::Table(table) => write!(f, "{}", table),
            CommandResult::Json(value) => {
                write!(
                    f,
                    "{}",
                    serde_json::to_string_pretty(value).unwrap_or_default()
                )
            }
            CommandResult::Raw(value) => write!(f, "{value}"),
            CommandResult::NoOutput => Ok(()),
            CommandResult::Incomplete(result) => result.fmt(f),
        }
    }
}

/// Generic short-ID resolver helper.
///
/// If `id` is a short ID (8 hex chars), it is resolved through `resolve_fn`.
/// Otherwise the value is returned unchanged. Errors from the resolver are
/// rewrapped with an entity-scoped message to keep CLI output informative
/// (e.g. "workflow with prefix 'deadbeef' not found").
///
/// This helper centralises short-ID handling so that adding a new entity is
/// one new resolver wiring, not a copy-paste of the same shape three times.
async fn resolve_short_id_generic<F, Fut>(
    id: &str,
    entity: &str,
    resolve_fn: F,
) -> Result<String, ServiceError>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<String, ServiceError>>,
{
    if !is_short_id(id) {
        return Ok(id.to_string());
    }

    let prefix = id.to_lowercase();
    match resolve_fn(prefix.clone()).await {
        Ok(full_id) => Ok(full_id),
        Err(err) => Err(scope_short_id_error(err, entity, &prefix)),
    }
}

/// Rewrite a short-id resolution error to be entity-scoped.
///
/// Inspects the underlying error message for hints from the backend
/// (`:not_found`, `:invalid_prefix`, `ambiguous`) and produces a
/// human-readable, entity-scoped message. Falls through to the original
/// error otherwise so unexpected failures aren't masked.
fn scope_short_id_error(err: ServiceError, entity: &str, prefix: &str) -> ServiceError {
    let msg = err.to_string();
    let lower = msg.to_lowercase();

    if lower.contains("invalid_prefix") || lower.contains("invalid prefix") {
        return ServiceError::validation_failed(format!(
            "invalid short ID '{}' for {}: must be 1-8 hex characters",
            prefix, entity
        ));
    }

    if lower.contains("ambiguous") {
        // Preserve any candidate list the backend produced.
        return ServiceError::validation_failed(format!(
            "ambiguous {} prefix '{}': {}",
            entity, prefix, msg
        ));
    }

    if lower.contains("not_found") || lower.contains("not found") {
        return ServiceError::validation_failed(format!(
            "{} with prefix '{}' not found",
            entity, prefix
        ));
    }

    err
}

async fn resolve_id(input: &str, services: &GraphqlClient) -> Result<String, ServiceError> {
    if is_short_id(input) {
        let prefix = input.to_lowercase();
        return services
            .resolve_task_id(&prefix)
            .await
            .map(|id| id.to_string())
            .map_err(|err| scope_short_id_error(err, "task", &prefix));
    }
    if let Ok(id) = input.parse::<vertebrae_core::TaskId>() {
        return Ok(id.to_string());
    }
    if let Ok(key) = input.parse::<vertebrae_core::TaskKey>() {
        let canonical_key = key.to_string();
        return services
            .resolve_key(&canonical_key)
            .await
            .map(|id| id.to_string());
    }
    Err(ServiceError::invalid_task_key(
        input,
        format!(
            "invalid task reference '{input}': expected a full UUID, 8-character short ID, or task key (e.g. VTB-12)"
        ),
    ))
}

/// Resolve a workflow short ID via the workflow service.
async fn resolve_workflow_id(id: &str, services: &GraphqlClient) -> Result<String, ServiceError> {
    resolve_short_id_generic(id, "workflow", |p| async move {
        services
            .resolve_workflow_id(&p)
            .await
            .map(|id| id.to_string())
    })
    .await
}

/// Resolve a step short ID via the step service.
///
/// `workflow_id` should be the (already-resolved) full workflow UUID when the
/// command has one in scope. Passing `None` falls back to a project-wide scan.
pub(crate) async fn resolve_step_id(
    id: &str,
    workflow_id: Option<&str>,
    services: &GraphqlClient,
) -> Result<String, ServiceError> {
    let workflow_id = workflow_id.map(self::id).transpose()?;
    resolve_short_id_generic(id, "step", |p| async move {
        services
            .resolve_step_id(&p, workflow_id)
            .await
            .map(|id| id.to_string())
    })
    .await
}

/// Resolve the destination and session step of each `--transition-session`.
async fn resolve_transition_sessions(
    sessions: &mut [step::TransitionSessionArg],
    workflow_id: Option<&str>,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    for arg in sessions {
        arg.to = resolve_step_id(&arg.to, workflow_id, services).await?;
        if let Some(step_id) = arg.session.as_mut().and_then(|s| s.step_id.as_mut()) {
            *step_id = resolve_step_id(step_id, workflow_id, services).await?;
        }
    }
    Ok(())
}

/// Resolve an optional ID field in place using `resolver`.
///
/// `resolver` already short-circuits non-short-id input, so we just need to
/// skip `None` and empty strings here.
async fn resolve_optional<F, Fut>(id: &mut Option<String>, resolver: F) -> Result<(), ServiceError>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<String, ServiceError>>,
{
    if let Some(val) = id.as_ref()
        && !val.is_empty()
    {
        *id = Some(resolver(val.clone()).await?);
    }
    Ok(())
}

async fn resolve_optional_id(
    id: &mut Option<String>,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    resolve_optional(id, |v| async move { resolve_id(&v, services).await }).await
}

async fn resolve_optional_workflow_id(
    id: &mut Option<String>,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    resolve_optional(
        id,
        |v| async move { resolve_workflow_id(&v, services).await },
    )
    .await
}

async fn resolve_optional_step_id(
    id: &mut Option<String>,
    workflow_id: Option<&str>,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    resolve_optional(id, |v| async move {
        resolve_step_id(&v, workflow_id, services).await
    })
    .await
}

/// Resolved checklist item details.
pub(crate) struct ResolvedChecklistItem {
    pub id: String,
    pub content: String,
    pub section_order: u32,
    pub done: bool,
}

/// Resolve a checklist item from a task by its 1-based index.
///
/// Validates the index, fetches the task, filters to checklist item sections,
/// sorts by order, and returns the resolved item details.
pub(crate) async fn resolve_checklist_item(
    services: &GraphqlClient,
    id: &str,
    index: usize,
) -> Result<ResolvedChecklistItem, ServiceError> {
    let id = id.to_lowercase();

    if index == 0 {
        return Err(ServiceError::validation_failed(
            "Checklist item index must be 1 or greater",
        ));
    }

    let task = services.get_task(crate::commands::id(&id)?).await?;

    let mut items: Vec<&vertebrae_core::Section> = task
        .sections
        .iter()
        .filter(|s| s.section_type == SectionType::ChecklistItem)
        .collect();
    items.sort_by_key(|s| s.order.unwrap_or(u32::MAX));

    let item_idx = index - 1;
    if item_idx >= items.len() {
        return Err(ServiceError::validation_failed(format!(
            "Checklist item {} not found. Task has {} checklist item(s).",
            index,
            items.len()
        )));
    }

    let item = items[item_idx];

    Ok(ResolvedChecklistItem {
        id,
        content: item.content.clone(),
        section_order: item.order.unwrap_or(0),
        done: item.done.unwrap_or(false),
    })
}

impl Command {
    fn single_task_id_mut(&mut self) -> Option<&mut String> {
        match self {
            Command::Archive(c) => Some(&mut c.id),
            Command::Blockers(c) => Some(&mut c.id),
            Command::CheckItem(c) => Some(&mut c.id),
            Command::CriterionRef(c) => Some(&mut c.id),
            Command::Delete(c) => Some(&mut c.id),
            Command::Ref(c) => Some(&mut c.id),
            Command::Refs(c) => Some(&mut c.id),
            Command::RunWorkflow(c) => Some(&mut c.task_id),
            Command::Section(c) => Some(&mut c.id),
            Command::Sections(c) => Some(&mut c.id),
            Command::Show(c) => Some(&mut c.id),
            Command::Stop(c) => Some(&mut c.task_id),
            Command::TransitionTo(c) => Some(&mut c.id),
            Command::Unarchive(c) => Some(&mut c.id),
            Command::UncheckItem(c) => Some(&mut c.id),
            Command::Unref(c) => Some(&mut c.id),
            Command::Unsection(c) => Some(&mut c.id),
            Command::Add(_)
            | Command::Artifact(_)
            | Command::Depend(_)
            | Command::Checkout(_)
            | Command::Flow(_)
            | Command::Gate(_)
            | Command::Init(_)
            | Command::Upgrade(_)
            | Command::Location(_)
            | Command::List(_)
            | Command::Path(_)
            | Command::Place(_)
            | Command::Requirements(_)
            | Command::Ready(_)
            | Command::Step(_)
            | Command::Undepend(_)
            | Command::Update(_)
            | Command::Workflow(_) => None,
        }
    }

    pub async fn resolve_ids(&mut self, services: &GraphqlClient) -> Result<(), ServiceError> {
        if let Some(id_field) = self.single_task_id_mut() {
            *id_field = resolve_id(id_field, services).await?;
            return Ok(());
        }

        match self {
            Command::Add(cmd) => resolve_add_ids(cmd, services).await,
            Command::Artifact(cmd) => cmd.resolve_ids(services).await,
            Command::Depend(cmd) => {
                resolve_pair_ids(&mut cmd.id, &mut cmd.blocker_id, services).await
            }
            Command::List(cmd) => resolve_list_ids(cmd, services).await,
            Command::Path(cmd) => {
                resolve_pair_ids(&mut cmd.from_id, &mut cmd.to_id, services).await
            }
            Command::Undepend(cmd) => {
                resolve_pair_ids(&mut cmd.id, &mut cmd.blocker_id, services).await
            }
            Command::Place(cmd) => cmd.resolve_ids(services).await,
            Command::Requirements(cmd) => cmd.resolve_ids(services).await,
            Command::Update(cmd) => resolve_update_ids(cmd, services).await,
            Command::Step(cmd) => resolve_step_command_ids(cmd, services).await,
            Command::Workflow(cmd) => resolve_workflow_command_ids(cmd, services).await,
            Command::Checkout(_)
            | Command::Flow(_)
            | Command::Gate(_)
            | Command::Init(_)
            | Command::Upgrade(_)
            | Command::Location(_)
            | Command::Ready(_)
            | Command::Archive(_)
            | Command::Blockers(_)
            | Command::CheckItem(_)
            | Command::CriterionRef(_)
            | Command::Delete(_)
            | Command::Ref(_)
            | Command::Refs(_)
            | Command::RunWorkflow(_)
            | Command::Section(_)
            | Command::Sections(_)
            | Command::Show(_)
            | Command::Stop(_)
            | Command::TransitionTo(_)
            | Command::Unarchive(_)
            | Command::UncheckItem(_)
            | Command::Unref(_)
            | Command::Unsection(_) => Ok(()),
        }
    }

    pub async fn execute(&self, services: &GraphqlClient) -> Result<CommandResult, ServiceError> {
        match self {
            Command::List(cmd) => execute_list_text(cmd, services).await,
            Command::Place(cmd) => cmd.execute(services).await,
            Command::Requirements(cmd) => cmd.execute(services).await,
            Command::Upgrade(cmd) => cmd.execute().await,
            Command::Workflow(workflow::WorkflowCommand::Export(cmd)) => {
                match cmd.execute(services).await? {
                    Some(bytes) => Ok(CommandResult::Raw(bytes)),
                    None => Ok(CommandResult::NoOutput),
                }
            }
            Command::Add(_)
            | Command::Archive(_)
            | Command::Blockers(_)
            | Command::Delete(_)
            | Command::Depend(_)
            | Command::Path(_)
            | Command::Ready(_)
            | Command::Show(_)
            | Command::Unarchive(_)
            | Command::Undepend(_)
            | Command::Update(_) => execute_task_crud(self, services).await,
            Command::CheckItem(_)
            | Command::CriterionRef(_)
            | Command::Ref(_)
            | Command::Refs(_)
            | Command::Section(_)
            | Command::Sections(_)
            | Command::UncheckItem(_)
            | Command::Unref(_)
            | Command::Unsection(_) => execute_task_meta(self, services).await,
            Command::Artifact(_)
            | Command::Checkout(_)
            | Command::Flow(_)
            | Command::Gate(_)
            | Command::Init(_)
            | Command::Location(_)
            | Command::RunWorkflow(_)
            | Command::Step(_)
            | Command::Stop(_)
            | Command::TransitionTo(_)
            | Command::Workflow(_) => execute_orchestration_command(self, services).await,
        }
    }

    pub async fn execute_json(
        &self,
        services: &GraphqlClient,
    ) -> Result<CommandResult, ServiceError> {
        match self {
            Command::Workflow(workflow::WorkflowCommand::Export(cmd)) => {
                match cmd.execute(services).await? {
                    Some(bytes) => Ok(CommandResult::Raw(bytes)),
                    None => Ok(CommandResult::NoOutput),
                }
            }
            Command::Place(cmd) => cmd.execute_json(services).await,
            Command::Requirements(cmd) => cmd.execute_json(services).await,
            Command::Upgrade(cmd) => cmd.execute_json().await,
            Command::Step(cmd) => Ok(CommandResult::Json(execute_step_json(cmd, services).await?)),
            Command::Workflow(cmd) => Ok(CommandResult::Json(
                execute_workflow_json(cmd, services).await?,
            )),
            Command::Add(_)
            | Command::Archive(_)
            | Command::Blockers(_)
            | Command::Delete(_)
            | Command::Depend(_)
            | Command::List(_)
            | Command::Path(_)
            | Command::Ready(_)
            | Command::Show(_)
            | Command::Unarchive(_)
            | Command::Undepend(_)
            | Command::Update(_) => Ok(CommandResult::Json(
                execute_task_crud_json(self, services).await?,
            )),
            Command::CheckItem(_)
            | Command::CriterionRef(_)
            | Command::Ref(_)
            | Command::Refs(_)
            | Command::Section(_)
            | Command::Sections(_)
            | Command::UncheckItem(_)
            | Command::Unref(_)
            | Command::Unsection(_) => Ok(CommandResult::Json(
                execute_task_meta_json(self, services).await?,
            )),
            Command::Artifact(_)
            | Command::Checkout(_)
            | Command::Flow(_)
            | Command::Gate(_)
            | Command::Init(_)
            | Command::Location(_)
            | Command::RunWorkflow(_)
            | Command::Stop(_)
            | Command::TransitionTo(_) => Ok(CommandResult::Json(
                execute_orchestration_json(self, services).await?,
            )),
        }
    }
}

async fn resolve_add_ids(
    cmd: &mut add::AddCommand,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    resolve_optional_id(&mut cmd.parent, services).await?;
    for dep in &mut cmd.depends_on {
        *dep = resolve_id(dep, services).await?;
    }
    resolve_optional_workflow_id(&mut cmd.workflow, services).await
}

async fn resolve_pair_ids(
    first: &mut String,
    second: &mut String,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    *first = resolve_id(first, services).await?;
    *second = resolve_id(second, services).await?;
    Ok(())
}

async fn resolve_list_ids(
    cmd: &mut list::ListCommand,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    resolve_optional_id(&mut cmd.parent, services).await?;
    resolve_optional_workflow_id(&mut cmd.workflow, services).await?;
    let workflow = cmd.workflow.clone();
    resolve_optional_step_id(&mut cmd.step, workflow.as_deref(), services).await
}

async fn resolve_update_ids(
    cmd: &mut update::UpdateCommand,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    cmd.id = resolve_id(&cmd.id, services).await?;
    resolve_optional_id(&mut cmd.parent, services).await
}

async fn resolve_step_add_ids(
    c: &mut step::StepAddCommand,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    c.workflow = resolve_workflow_id(&c.workflow, services).await?;
    let wf = c.workflow.clone();
    resolve_optional_step_id(&mut c.id, Some(&wf), services).await?;
    for t in &mut c.transitions_to {
        *t = resolve_step_id(t, Some(&wf), services).await?;
    }
    resolve_transition_sessions(&mut c.transition_sessions, Some(&wf), services).await?;
    if matches!(c.step_type, step::CliStepType::WaitChildren)
        && let Some(session) = &mut c.children_session
    {
        resolve_optional_step_id(&mut session.step_id, Some(&wf), services).await?;
    }
    Ok(())
}

async fn resolve_step_update_ids(
    c: &mut step::StepUpdateCommand,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    c.id = resolve_step_id(&c.id, None, services).await?;
    for t in &mut c.transitions_to {
        *t = resolve_step_id(t, None, services).await?;
    }
    resolve_transition_sessions(&mut c.transition_sessions, None, services).await?;
    if let Some(session) = &mut c.children_session {
        resolve_optional_step_id(&mut session.step_id, None, services).await?;
    }
    Ok(())
}

async fn resolve_step_command_ids(
    cmd: &mut step::StepCommand,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    match cmd {
        step::StepCommand::Add(c) => resolve_step_add_ids(c, services).await,
        step::StepCommand::List(c) => {
            c.workflow = resolve_workflow_id(&c.workflow, services).await?;
            Ok(())
        }
        step::StepCommand::Show(c) => {
            c.id = resolve_step_id(&c.id, None, services).await?;
            Ok(())
        }
        step::StepCommand::Update(c) => resolve_step_update_ids(c, services).await,
        step::StepCommand::Delete(c) => {
            c.id = resolve_step_id(&c.id, None, services).await?;
            Ok(())
        }
    }
}

async fn resolve_workflow_transition_ids(
    cmd: &mut workflow::TransitionCommand,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    match cmd {
        workflow::TransitionCommand::Add(c) => {
            c.from_workflow_id = resolve_workflow_id(&c.from_workflow_id, services).await?;
            c.to_workflow_id = resolve_workflow_id(&c.to_workflow_id, services).await?;
            let to_wf = c.to_workflow_id.clone();
            resolve_optional_step_id(&mut c.target_step, Some(&to_wf), services).await
        }
        workflow::TransitionCommand::Delete(c) => {
            c.from_workflow_id = resolve_workflow_id(&c.from_workflow_id, services).await?;
            c.to_workflow_id = resolve_workflow_id(&c.to_workflow_id, services).await?;
            Ok(())
        }
        workflow::TransitionCommand::List(c) => {
            if let Some(wf_id) = c.workflow_id.as_deref() {
                c.workflow_id = Some(resolve_workflow_id(wf_id, services).await?);
            }
            Ok(())
        }
    }
}

async fn resolve_workflow_command_ids(
    cmd: &mut workflow::WorkflowCommand,
    services: &GraphqlClient,
) -> Result<(), ServiceError> {
    match cmd {
        workflow::WorkflowCommand::Add(_)
        | workflow::WorkflowCommand::List(_)
        | workflow::WorkflowCommand::Import(_) => Ok(()),
        workflow::WorkflowCommand::Export(c) => {
            for workflow_id in &mut c.workflow {
                *workflow_id = resolve_workflow_id(workflow_id, services).await?;
            }
            Ok(())
        }
        workflow::WorkflowCommand::Unassign(c) => {
            c.task_id = resolve_id(&c.task_id, services).await?;
            Ok(())
        }
        workflow::WorkflowCommand::Show(c) => {
            c.id = resolve_workflow_id(&c.id, services).await?;
            Ok(())
        }
        workflow::WorkflowCommand::Update(c) => {
            c.id = resolve_workflow_id(&c.id, services).await?;
            Ok(())
        }
        workflow::WorkflowCommand::Delete(c) => {
            c.id = resolve_workflow_id(&c.id, services).await?;
            Ok(())
        }
        workflow::WorkflowCommand::Assign(c) => {
            c.task_id = resolve_id(&c.task_id, services).await?;
            c.workflow_id = resolve_workflow_id(&c.workflow_id, services).await?;
            Ok(())
        }
        workflow::WorkflowCommand::Transition(t) => {
            resolve_workflow_transition_ids(t, services).await
        }
    }
}

async fn execute_list_text(
    cmd: &list::ListCommand,
    services: &GraphqlClient,
) -> Result<CommandResult, ServiceError> {
    let tasks = cmd.execute(services).await?;
    let output = if cmd.flat {
        format_task_table(&tasks)
    } else {
        let parent_map: std::collections::HashMap<String, String> = tasks
            .iter()
            .filter_map(|t| t.parent_id.as_ref().map(|pid| (t.id.clone(), pid.clone())))
            .collect();
        format_task_tree(&tasks, &parent_map)
    };
    Ok(CommandResult::Table(output))
}

async fn execute_task_crud(
    cmd: &Command,
    services: &GraphqlClient,
) -> Result<CommandResult, ServiceError> {
    let msg = match cmd {
        Command::Add(c) => format!("Created task: {}", c.execute(services).await?),
        Command::Archive(c) => c.execute(services).await?,
        Command::Blockers(c) => c.execute(services).await?.to_string(),
        Command::Delete(c) => c.execute(services).await?,
        Command::Depend(c) => c.execute(services).await?.to_string(),
        Command::Path(c) => c.execute(services).await?.to_string(),
        Command::Ready(c) => c.execute(services).await?.to_string(),
        Command::Show(c) => c.execute(services).await?.to_string(),
        Command::Unarchive(c) => c.execute(services).await?,
        Command::Undepend(c) => c.execute(services).await?.to_string(),
        Command::Update(c) => format!("Updated task: {}", c.execute(services).await?),
        Command::Artifact(_)
        | Command::Place(_)
        | Command::Requirements(_)
        | Command::CheckItem(_)
        | Command::CriterionRef(_)
        | Command::Checkout(_)
        | Command::Flow(_)
        | Command::Gate(_)
        | Command::Init(_)
        | Command::Upgrade(_)
        | Command::Location(_)
        | Command::List(_)
        | Command::Ref(_)
        | Command::Refs(_)
        | Command::RunWorkflow(_)
        | Command::Section(_)
        | Command::Sections(_)
        | Command::Step(_)
        | Command::Stop(_)
        | Command::TransitionTo(_)
        | Command::UncheckItem(_)
        | Command::Unref(_)
        | Command::Unsection(_)
        | Command::Workflow(_) => unreachable!("dispatched by execute"),
    };
    Ok(CommandResult::Message(msg))
}

async fn execute_task_meta(
    cmd: &Command,
    services: &GraphqlClient,
) -> Result<CommandResult, ServiceError> {
    let msg = match cmd {
        Command::CheckItem(c) => c.execute(services).await?.to_string(),
        Command::CriterionRef(c) => c.execute(services).await?.to_string(),
        Command::Ref(c) => c.execute(services).await?.to_string(),
        Command::Refs(c) => c.execute(services).await?.to_string(),
        Command::Section(c) => c.execute(services).await?.to_string(),
        Command::Sections(c) => c.execute(services).await?.to_string(),
        Command::UncheckItem(c) => c.execute(services).await?.to_string(),
        Command::Unref(c) => c.execute(services).await?.to_string(),
        Command::Unsection(c) => c.execute(services).await?.to_string(),
        Command::Add(_)
        | Command::Place(_)
        | Command::Requirements(_)
        | Command::Archive(_)
        | Command::Artifact(_)
        | Command::Blockers(_)
        | Command::Delete(_)
        | Command::Depend(_)
        | Command::Checkout(_)
        | Command::Flow(_)
        | Command::Gate(_)
        | Command::Init(_)
        | Command::Upgrade(_)
        | Command::Location(_)
        | Command::List(_)
        | Command::Path(_)
        | Command::Ready(_)
        | Command::RunWorkflow(_)
        | Command::Show(_)
        | Command::Step(_)
        | Command::Stop(_)
        | Command::TransitionTo(_)
        | Command::Unarchive(_)
        | Command::Undepend(_)
        | Command::Update(_)
        | Command::Workflow(_) => unreachable!("dispatched by execute"),
    };
    Ok(CommandResult::Message(msg))
}

async fn execute_orchestration_command(
    cmd: &Command,
    services: &GraphqlClient,
) -> Result<CommandResult, ServiceError> {
    let msg = match cmd {
        Command::Artifact(c) => c.execute(services).await?,
        Command::Checkout(c) => c.execute()?.to_string(),
        Command::Flow(c) => c.execute()?.into_result()?.to_string(),
        Command::Gate(c) => c.execute(services).await?,
        Command::Init(c) => c
            .execute()
            .await
            .map_err(|e| ServiceError::validation_failed(e.to_string()))?
            .to_string(),
        Command::Location(c) => c.execute(services).await?,
        Command::RunWorkflow(c) => c.execute(services).await?,
        Command::Step(c) => c.execute(services).await?,
        Command::Stop(c) => c.execute(services).await?,
        Command::TransitionTo(c) => c.execute(services).await?.to_string(),
        Command::Workflow(c) => c.execute(services).await?,
        Command::Add(_)
        | Command::Archive(_)
        | Command::Blockers(_)
        | Command::CheckItem(_)
        | Command::CriterionRef(_)
        | Command::Delete(_)
        | Command::Depend(_)
        | Command::List(_)
        | Command::Path(_)
        | Command::Ready(_)
        | Command::Ref(_)
        | Command::Refs(_)
        | Command::Section(_)
        | Command::Sections(_)
        | Command::Show(_)
        | Command::Unarchive(_)
        | Command::UncheckItem(_)
        | Command::Undepend(_)
        | Command::Unref(_)
        | Command::Unsection(_)
        | Command::Place(_)
        | Command::Requirements(_)
        | Command::Upgrade(_)
        | Command::Update(_) => unreachable!("dispatched by execute"),
    };
    Ok(CommandResult::Message(msg))
}

fn archived_result(command: &'static str, id: &str, archived: bool) -> serde_json::Value {
    operation_result(
        command,
        "updated",
        json!({ "task_id": id.to_lowercase(), "archived": archived }),
    )
}

async fn execute_task_crud_json(
    cmd: &Command,
    services: &GraphqlClient,
) -> Result<serde_json::Value, ServiceError> {
    match cmd {
        Command::Add(c) => Ok(operation_result(
            "add",
            "created",
            json!({ "task_id": c.execute(services).await? }),
        )),
        Command::Archive(c) => {
            c.execute(services).await?;
            Ok(archived_result("archive", &c.id, true))
        }
        Command::Blockers(c) => json_value(c.execute(services).await?),
        Command::Delete(c) => {
            let r = c.execute_result(services).await?;
            let status = if r.deleted { "deleted" } else { "cancelled" };
            Ok(operation_result("delete", status, json_value(r)?))
        }
        Command::Depend(c) => json_value(c.execute(services).await?),
        Command::List(c) => json_value(&c.execute(services).await?),
        Command::Path(c) => json_value(c.execute(services).await?),
        Command::Ready(c) => json_value(c.execute(services).await?),
        Command::Show(c) => json_value(&c.execute(services).await?),
        Command::Unarchive(c) => {
            c.execute(services).await?;
            Ok(archived_result("unarchive", &c.id, false))
        }
        Command::Undepend(c) => json_value(c.execute(services).await?),
        Command::Update(c) => Ok(operation_result(
            "update",
            "updated",
            json!({ "task_id": c.execute(services).await? }),
        )),
        Command::Artifact(_)
        | Command::Place(_)
        | Command::Requirements(_)
        | Command::CheckItem(_)
        | Command::CriterionRef(_)
        | Command::Checkout(_)
        | Command::Flow(_)
        | Command::Gate(_)
        | Command::Init(_)
        | Command::Upgrade(_)
        | Command::Location(_)
        | Command::Ref(_)
        | Command::Refs(_)
        | Command::RunWorkflow(_)
        | Command::Section(_)
        | Command::Sections(_)
        | Command::Step(_)
        | Command::Stop(_)
        | Command::TransitionTo(_)
        | Command::UncheckItem(_)
        | Command::Unref(_)
        | Command::Unsection(_)
        | Command::Workflow(_) => unreachable!("dispatched by execute_json"),
    }
}

async fn execute_task_meta_json(
    cmd: &Command,
    services: &GraphqlClient,
) -> Result<serde_json::Value, ServiceError> {
    match cmd {
        Command::CheckItem(c) => json_value(c.execute(services).await?),
        Command::CriterionRef(c) => {
            let r = c.execute(services).await?;
            Ok(operation_result(
                "criterion-ref",
                "created",
                json!({ "task_id": r.task_id, "criterion_index": r.criterion_index, "criterion_content": r.criterion_content, "path": r.path, "line_start": r.line_start, "line_end": r.line_end, "name": r.name, "warning": r.warning }),
            ))
        }
        Command::Ref(c) => {
            let r = c.execute(services).await?;
            Ok(operation_result(
                "ref",
                "created",
                json!({ "task_id": r.id, "path": r.path, "line_start": r.line_start, "line_end": r.line_end, "name": r.name, "warning": r.warning }),
            ))
        }
        Command::Refs(c) => json_value(c.execute(services).await?),
        Command::Section(c) => json_value(c.execute(services).await?),
        Command::Sections(c) => json_value(&c.execute(services).await?),
        Command::UncheckItem(c) => json_value(c.execute(services).await?),
        Command::Unref(c) => json_value(c.execute(services).await?),
        Command::Unsection(c) => json_value(c.execute(services).await?),
        Command::Add(_)
        | Command::Place(_)
        | Command::Requirements(_)
        | Command::Archive(_)
        | Command::Artifact(_)
        | Command::Blockers(_)
        | Command::Delete(_)
        | Command::Depend(_)
        | Command::Checkout(_)
        | Command::Flow(_)
        | Command::Gate(_)
        | Command::Init(_)
        | Command::Upgrade(_)
        | Command::Location(_)
        | Command::List(_)
        | Command::Path(_)
        | Command::Ready(_)
        | Command::RunWorkflow(_)
        | Command::Show(_)
        | Command::Step(_)
        | Command::Stop(_)
        | Command::TransitionTo(_)
        | Command::Unarchive(_)
        | Command::Undepend(_)
        | Command::Update(_)
        | Command::Workflow(_) => unreachable!("dispatched by execute_json"),
    }
}

async fn execute_orchestration_json(
    cmd: &Command,
    services: &GraphqlClient,
) -> Result<serde_json::Value, ServiceError> {
    match cmd {
        Command::Artifact(c) => c.execute_json(services).await,
        Command::Checkout(c) => json_value(c.execute()?),
        Command::Flow(c) => json_value(c.execute()?.into_result()?),
        Command::Gate(c) => json_value(c.execute_result(services).await?),
        Command::Init(c) => {
            let result = c
                .execute()
                .await
                .map_err(|e| ServiceError::validation_failed(e.to_string()))?;
            json_value(result)
        }
        Command::Location(c) => c.execute_json(services).await,
        Command::RunWorkflow(c) => json_value(c.execute_result(services).await?),
        Command::Stop(c) => json_value(c.execute_result(services).await?),
        Command::TransitionTo(c) => json_value(c.execute(services).await?),
        Command::Add(_)
        | Command::Place(_)
        | Command::Requirements(_)
        | Command::Upgrade(_)
        | Command::Archive(_)
        | Command::Blockers(_)
        | Command::CheckItem(_)
        | Command::CriterionRef(_)
        | Command::Delete(_)
        | Command::Depend(_)
        | Command::List(_)
        | Command::Path(_)
        | Command::Ready(_)
        | Command::Ref(_)
        | Command::Refs(_)
        | Command::Section(_)
        | Command::Sections(_)
        | Command::Show(_)
        | Command::Step(_)
        | Command::Unarchive(_)
        | Command::UncheckItem(_)
        | Command::Undepend(_)
        | Command::Unref(_)
        | Command::Unsection(_)
        | Command::Update(_)
        | Command::Workflow(_) => unreachable!("dispatched by execute_json"),
    }
}

async fn execute_step_json(
    cmd: &step::StepCommand,
    services: &GraphqlClient,
) -> Result<serde_json::Value, ServiceError> {
    match cmd {
        step::StepCommand::List(c) => json_value(&c.list_steps(services).await?),
        step::StepCommand::Show(c) => json_value(&c.get_step(services).await?),
        step::StepCommand::Add(c) => {
            let step_id = c.execute_result(services).await?;
            Ok(operation_result(
                "step add",
                "created",
                json!({ "step_id": step_id, "workflow_id": c.workflow.to_lowercase() }),
            ))
        }
        step::StepCommand::Update(c) => {
            c.execute(services).await?;
            Ok(operation_result(
                "step update",
                "updated",
                json!({ "step_id": c.id.to_lowercase() }),
            ))
        }
        step::StepCommand::Delete(c) => {
            c.execute(services).await?;
            Ok(operation_result(
                "step delete",
                "deleted",
                json!({ "step_id": c.id.to_lowercase() }),
            ))
        }
    }
}

async fn execute_workflow_json(
    cmd: &workflow::WorkflowCommand,
    services: &GraphqlClient,
) -> Result<serde_json::Value, ServiceError> {
    match cmd {
        workflow::WorkflowCommand::Import(c) => json_value(c.execute_json(services).await?),
        workflow::WorkflowCommand::List(_) => json_value(services.list_workflows().await?),
        workflow::WorkflowCommand::Show(c) => json_value(&c.execute_detail(services).await?),
        workflow::WorkflowCommand::Add(c) => Ok(operation_result(
            "workflow add",
            "created",
            json!({ "workflow_id": c.execute_result(services).await? }),
        )),
        workflow::WorkflowCommand::Update(c) => {
            c.execute(services).await?;
            Ok(operation_result(
                "workflow update",
                "updated",
                json!({ "workflow_id": c.id.to_lowercase() }),
            ))
        }
        workflow::WorkflowCommand::Delete(c) => {
            c.execute(services).await?;
            Ok(operation_result(
                "workflow delete",
                "deleted",
                json!({ "workflow_id": c.id.to_lowercase() }),
            ))
        }
        workflow::WorkflowCommand::Assign(c) => {
            c.execute(services).await?;
            Ok(operation_result(
                "workflow assign",
                "updated",
                json!({ "task_id": c.task_id.to_lowercase(), "workflow_id": c.workflow_id.to_lowercase() }),
            ))
        }
        workflow::WorkflowCommand::Unassign(c) => {
            c.execute(services).await?;
            Ok(operation_result(
                "workflow unassign",
                "updated",
                json!({ "task_id": c.task_id.to_lowercase(), "workflow_id": null }),
            ))
        }
        workflow::WorkflowCommand::Transition(c) => execute_transition_json(c, services).await,
        workflow::WorkflowCommand::Export(_) => unreachable!("dispatched by execute_json"),
    }
}

async fn execute_transition_json(
    cmd: &workflow::transition::TransitionCommand,
    services: &GraphqlClient,
) -> Result<serde_json::Value, ServiceError> {
    match cmd {
        workflow::transition::TransitionCommand::List(c) => json_value(
            services
                .list_workflow_transitions(c.workflow_id.as_deref().map(id).transpose()?)
                .await?,
        ),
        workflow::transition::TransitionCommand::Add(c) => json_value(
            services
                .create_workflow_transition(
                    id(&c.from_workflow_id)?,
                    id(&c.to_workflow_id)?,
                    &c.label,
                    c.target_step.as_deref().map(id).transpose()?,
                )
                .await?,
        ),
        workflow::transition::TransitionCommand::Delete(c) => {
            c.execute(services).await?;
            Ok(operation_result(
                "workflow transition delete",
                "deleted",
                json!({
                    "from_workflow_id": c.from_workflow_id.to_lowercase(),
                    "to_workflow_id": c.to_workflow_id.to_lowercase(),
                }),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: Command,
    }

    const U1: &str = "a1b2c3d4-0000-4000-8000-000000000001";
    const U2: &str = "a1b2c3d4-0000-4000-8000-000000000002";
    const WF: &str = "a1b2c3d4-0000-4000-8000-000000000006";

    #[test]
    fn retired_commands_and_aliases_are_rejected() {
        for argv in [
            &["test", "execution", "list"][..],
            &["test", "manifest", "show"],
            &["test", "run-workflow", U1],
            &["test", "stop", U1],
            &["test", "stop-workflow", U1],
        ] {
            assert!(TestCli::try_parse_from(argv).is_err(), "{argv:?}");
        }

        assert!(matches!(
            TestCli::try_parse_from(["test", "start-taskrun", U1])
                .unwrap()
                .command,
            Command::RunWorkflow(_)
        ));
        assert!(matches!(
            TestCli::try_parse_from(["test", "stop-taskrun", U1])
                .unwrap()
                .command,
            Command::Stop(_)
        ));
    }

    #[test]
    fn parses_valid_command_grammar_matrix() {
        let valid: &[&[&str]] = &[
            &[
                "test",
                "add",
                "T",
                "-l",
                "epic",
                "-p",
                "high",
                "-d",
                "D",
                "-t",
                "a",
                "-t",
                "b",
                "--parent",
                U1,
                "--depends-on",
                U2,
            ],
            &[
                "test",
                "list",
                "--level",
                "epic",
                "--level",
                "task",
                "--status",
                "todo",
                "--priority",
                "high",
                "--tag",
                "x",
                "--root",
                "--parent",
                U1,
                "--step",
                U2,
                "--include-archived",
            ],
            &["test", "list", "--step", "a1b2c3d4"],
            &["test", "show", U1],
            &[
                "test",
                "update",
                U1,
                "--title",
                "N",
                "--priority",
                "low",
                "--add-tag",
                "a",
                "--add-tag",
                "b",
                "--remove-tag",
                "c",
                "--parent",
                "",
            ],
            &["test", "delete", U1, "--cascade", "-f"],
            &["test", "sections", U1, "--type", "anti_pattern"],
            &["test", "transition-to", U1, "done", "--skip-validation"],
            &["test", "init", "--skills-target", ".skills"],
            &[
                "test",
                "workflow",
                "add",
                "WF",
                "-d",
                "Desc",
                "-s",
                "Step1:Prompt1",
            ],
            &[
                "test",
                "workflow",
                "transition",
                "add",
                WF,
                U2,
                "--label",
                "promote",
            ],
            &[
                "test",
                "workflow",
                "transition",
                "add",
                WF,
                U2,
                "-l",
                "promote",
            ],
            &["test", "depend", "a1b2c3d4", "--on", "12345678"],
            &["test", "undepend", "a1b2c3d4", "--on", "12345678"],
            &["test", "archive", U1],
            &["test", "archive", "a1b2c3d4"],
            &["test", "unarchive", U1],
            &["test", "unarchive", "a1b2c3d4"],
        ];

        for argv in valid {
            assert!(
                TestCli::try_parse_from(*argv).is_ok(),
                "failed to parse {argv:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_command_arguments() {
        let invalid: &[&[&str]] = &[
            &["test", "list", "--level", "bogus"],
            &["test", "list", "--priority", "bogus"],
            &["test", "list", "--step", "not-a-uuid"],
            &["test", "show"],
            &["test", "update"],
            &["test", "update", U1, "--priority", "bogus"],
            &["test", "delete"],
            &["test", "sections"],
            &["test", "sections", U1, "--type", "bogus"],
            &["test", "transition-to"],
            &["test", "transition-to", U1],
            &["test", "workflow", "add"],
            &["test", "workflow", "transition", "add", WF, U2],
            &["test", "archive"],
            &["test", "archive", "not-an-id"],
            &["test", "unarchive"],
        ];

        for argv in invalid {
            assert!(
                TestCli::try_parse_from(*argv).is_err(),
                "expected error for {argv:?}"
            );
        }
    }

    #[test]
    fn short_id_and_uuid_parser_invariants() {
        for short in ["a1b2c3d4", "00000000", "ABCDEF12"] {
            assert!(is_short_id(short), "{short}");
            assert!(TestCli::try_parse_from(["test", "show", short]).is_ok());
        }
        assert!(TestCli::try_parse_from(["test", "show", U1]).is_ok());
        for bad in ["", "a1b2c3d", "a1b2c3d45", "zzzzzzzz", "not-a-uuid"] {
            assert!(!is_short_id(bad), "{bad}");
            assert!(TestCli::try_parse_from(["test", "show", bad]).is_err());
        }
    }

    #[test]
    fn task_key_parser_accepts_valid_keys_and_rejects_malformed_or_non_task_targets() {
        let valid_commands: &[&[&str]] = &[
            &["test", "show", "VTB-12"],
            &["test", "show", "vtb-12"],
            &["test", "show", "A-1"],
            &["test", "show", "Ab12345678-999999999"],
            &[
                "test",
                "add",
                "Child",
                "--parent",
                "VTB-1",
                "--depends-on",
                "vtb-2",
                "--depends-on",
                "VTB-3",
            ],
            &["test", "list", "--parent", "vtb-12"],
            &["test", "update", "vtb-12", "--parent", "VTB-1"],
            &["test", "update", "VTB-12", "--parent", ""],
            &["test", "archive", "VTB-12"],
            &["test", "unarchive", "vtb-12"],
            &["test", "delete", "VTB-12", "--force"],
            &["test", "depend", "VTB-2", "--on", "vtb-1"],
            &["test", "undepend", "vtb-2", "--on", "VTB-1"],
            &["test", "blockers", "VTB-12"],
            &["test", "path", "VTB-1", "vtb-2"],
            &["test", "check-item", "VTB-12", "1"],
            &["test", "uncheck-item", "vtb-12", "1"],
            &["test", "section", "VTB-12", "goal", "Ship it"],
            &["test", "sections", "vtb-12"],
            &["test", "unsection", "VTB-12", "goal"],
            &["test", "ref", "VTB-12", "src/lib.rs:L1"],
            &["test", "refs", "vtb-12"],
            &["test", "unref", "VTB-12", "--all"],
            &["test", "criterion-ref", "VTB-12", "1", "tests/a.rs:L1"],
            &["test", "transition-to", "vtb-12", "done"],
            &["test", "start-taskrun", "VTB-12"],
            &["test", "stop-taskrun", "vtb-12"],
            &["test", "workflow", "assign", "VTB-12", WF],
            &["test", "workflow", "unassign", "vtb-12"],
            &["test", "artifact", "list", "--task-id", "VTB-12"],
            &[
                "test",
                "artifact",
                "lookup",
                "result",
                "--subject-type",
                "task",
                "--subject-id",
                "vtb-12",
            ],
        ];
        for argv in valid_commands {
            assert!(
                TestCli::try_parse_from(*argv).is_ok(),
                "expected task key to parse in {argv:?}"
            );
        }

        // Case-insensitive keys normalize to uppercase prefix in clap.
        let parsed = TestCli::try_parse_from(["test", "show", "vtb-12"]).unwrap();
        let Command::Show(show) = parsed.command else {
            panic!("expected show");
        };
        assert_eq!(show.id, "VTB-12");

        // Malformed keys are rejected with entity-scoped error messages.
        for bad_key in [
            "VTB",
            "VTB-0",
            "VTB-01",
            "1VTB-2",
            "ABCDEFGHIJK-1",
            "VTB-1000000000",
            "VTB-1x",
            "-1",
        ] {
            let err = TestCli::try_parse_from(["test", "show", "--", bad_key])
                .expect_err(&format!("expected error for malformed key {bad_key}"))
                .to_string();
            assert!(
                err.contains("task ID") && err.contains(bad_key),
                "expected entity-scoped error for {bad_key}, got: {err}"
            );
        }

        // Non-task IDs reject task keys.
        let non_task_rejections: &[&[&str]] = &[
            &["test", "workflow", "show", "VTB-12"],
            &["test", "workflow", "assign", "VTB-12", "VTB-99"],
            &["test", "step", "show", "VTB-12"],
            &["test", "list", "--workflow", "VTB-12"],
            &["test", "list", "--step", "VTB-12"],
            &["test", "artifact", "show", "VTB-12"],
            &["test", "gate", "show", "VTB-12"],
        ];
        for argv in non_task_rejections {
            assert!(
                TestCli::try_parse_from(*argv).is_err(),
                "non-task ID must reject task key in {argv:?}"
            );
        }
    }

    #[test]
    fn command_result_display_formats_each_variant() {
        assert_eq!(CommandResult::Message("ok".into()).to_string(), "ok");
        assert_eq!(CommandResult::Table("a | b".into()).to_string(), "a | b");
        assert_eq!(CommandResult::Raw("raw".into()).to_string(), "raw");
        assert_eq!(CommandResult::NoOutput.to_string(), "");
        let op = operation_result("add", "created", json!({ "task_id": U1 }));
        let rendered = CommandResult::Json(op).to_string();
        let parsed: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(parsed["command"], "add");
        assert_eq!(parsed["status"], "created");
        assert_eq!(parsed["task_id"], U1);
    }
}
