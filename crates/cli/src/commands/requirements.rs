//! What a project's or a ticket's work needs from a machine.
//!
//! Implements the `vtb requirements` command group.

use std::fmt::Write;

use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use vertebrae_core::{ServiceError, TaskId};
use vertebrae_project_registry::RepositoryOrigin;
use vertebrae_sacrum_client::{
    Enforcement, GraphqlClient, LocatedProject, MachinePreview, Obstacle, PlacementExplanation,
    PlacementPolicy, PlacementRequirement, PreviewWarning, ProjectRepository, RepositoryChange,
    RequirementsDraft, RequirementsPreview, ResourceQuantity,
};

use super::CommandResult;
use super::location::{choose_project, list, service_error};
use super::place::describe_decisions;

#[derive(Debug, Subcommand)]
pub enum RequirementsCommand {
    /// Show what is required and which machines meet it; changes nothing
    Show(Target),
    /// Show what a change of requirements would mean, and save it with --save
    ///
    /// Each kind of option replaces everything of that kind and leaves the
    /// others as they are. Work that is running stays where it is.
    Set(SetArgs),
    /// Declare which repositories a project consists of
    #[command(subcommand)]
    Repository(RepositoryCommand),
}

#[derive(Debug, Args)]
pub struct Target {
    /// Project slug, name or ID (full UUID or 8-character short ID)
    #[arg(required_unless_present = "ticket", conflicts_with = "ticket")]
    pub project: Option<String>,

    /// What one ticket needs beyond its project (full UUID, 8-character short
    /// ID, or key like VTB-12)
    #[arg(long, value_name = "TICKET", value_parser = crate::commands::parse_task_id("ticket ID"))]
    pub ticket: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Debug, Args)]
pub struct SetArgs {
    #[command(flatten)]
    pub target: Target,

    /// Only use locations that you enabled and that have a usable checkout
    #[arg(long, value_name = "SWITCH", conflicts_with = "ticket")]
    pub enforce_locations: Option<Switch>,

    /// Only use machines that meet the requirements; includes what
    /// --enforce-locations does
    #[arg(long, value_name = "SWITCH", conflicts_with = "ticket")]
    pub enforce_capabilities: Option<Switch>,

    /// A declared repository that must be checked out (name; can be specified
    /// multiple times)
    #[arg(long = "repository", value_name = "NAME")]
    pub repositories: Vec<String>,

    /// Require none of the declared repositories
    #[arg(long, conflicts_with = "repositories")]
    pub no_repositories: bool,

    /// What a machine must have, such as "os:linux" or
    /// "tool:rust >=1.85 <2 or service:docker" (can be specified multiple
    /// times; all must be met, each by any one of its alternatives)
    #[arg(long = "require", value_name = "REQUIREMENT")]
    pub requirements: Vec<PlacementRequirement>,

    /// Remove all of these requirements
    #[arg(long, conflicts_with = "requirements")]
    pub no_requirements: bool,

    /// An amount to reserve, such as cpu_cores:4, memory_mib:8192,
    /// disk_mib:20480 or accelerator:cuda:1 (can be specified multiple times)
    #[arg(long = "resource", value_name = "RESOURCE")]
    pub resources: Vec<ResourceQuantity>,

    /// Reserve nothing
    #[arg(long, conflicts_with = "resources")]
    pub no_resources: bool,

    /// Save the change; without this it is only shown
    #[arg(long)]
    pub save: bool,
}

#[derive(Debug, Subcommand)]
pub enum RepositoryCommand {
    /// Declare a repository, so that it can be required
    Declare {
        /// Project slug, name or ID (full UUID or 8-character short ID)
        project: String,
        /// What to call the repository
        name: String,
        /// The URL of its Git remote; credentials in it are not sent
        remote: String,
    },
    /// Forget a repository; refused while something requires it
    Remove {
        /// Project slug, name or ID (full UUID or 8-character short ID)
        project: String,
        /// The repository's name
        name: String,
    },
}

/// The requirements of a project or a ticket, as they are saved.
struct Saved {
    title: String,
    repositories: Vec<ProjectRepository>,
    draft: RequirementsDraft,
}

impl RequirementsCommand {
    pub(super) async fn resolve_ids(
        &mut self,
        services: &GraphqlClient,
    ) -> Result<(), ServiceError> {
        let target = match self {
            Self::Show(target) => target,
            Self::Set(args) => &mut args.target,
            Self::Repository(_) => return Ok(()),
        };
        if let Some(ticket) = &mut target.ticket {
            *ticket = super::resolve_id(ticket, services).await?;
        }
        Ok(())
    }

    pub async fn execute(&self, services: &GraphqlClient) -> Result<CommandResult, ServiceError> {
        self.run(services, false).await
    }

    pub async fn execute_json(
        &self,
        services: &GraphqlClient,
    ) -> Result<CommandResult, ServiceError> {
        self.run(services, true).await
    }

    async fn run(
        &self,
        services: &GraphqlClient,
        as_json: bool,
    ) -> Result<CommandResult, ServiceError> {
        match self {
            Self::Show(target) => target.show(services, as_json).await,
            Self::Set(args) => args.apply(services, as_json).await,
            Self::Repository(command) => command.apply(services, as_json).await,
        }
    }
}

impl Target {
    async fn read(&self, services: &GraphqlClient) -> Result<Saved, ServiceError> {
        if let Some(ticket) = &self.ticket {
            return read_ticket(super::id(ticket)?, services).await;
        }

        let project = find_project(self.project.as_deref().unwrap_or_default(), services).await?;
        let placement = services
            .project_placement(project.id)
            .await
            .map_err(service_error)?;
        Ok(Saved {
            title: format!("{}  {}", project.name, project.id),
            repositories: placement.repositories,
            draft: RequirementsDraft::Project {
                project_id: project.id,
                enforcement: placement.enforcement,
                policy: placement.policy.unwrap_or_default(),
            },
        })
    }

    async fn show(
        &self,
        services: &GraphqlClient,
        as_json: bool,
    ) -> Result<CommandResult, ServiceError> {
        let saved = self.read(services).await?;
        let preview = services
            .preview_requirements(&saved.draft)
            .await
            .map_err(service_error)?;
        let decided = decisions(&saved.draft, services).await?;

        if as_json {
            return Ok(CommandResult::Json(json!({
                "saved": saved.draft,
                "repositories": saved.repositories,
                "preview": preview,
                "decisions": decided.map(|explanation| explanation.decisions),
            })));
        }

        let mut text = format!("{}\n", saved.title);
        describe_enforcement(&mut text, preview.enforcement);
        if matches!(saved.draft, RequirementsDraft::Project { .. }) {
            for repository in &saved.repositories {
                row(
                    &mut text,
                    "repository",
                    &format!("{}  {}", repository.name, repository.origin),
                );
            }
        }
        describe_needs(&mut text, &saved);
        for need in &preview.inherited {
            row(&mut text, "project", need);
        }
        describe_machines(&mut text, &preview);
        if let Some(explanation) = decided {
            text.push_str("\nSacrum's decision now\n");
            describe_decisions(&mut text, &explanation.decisions);
        }
        Ok(CommandResult::Message(text.trim_end().to_string()))
    }
}

async fn read_ticket(task_id: TaskId, services: &GraphqlClient) -> Result<Saved, ServiceError> {
    let task = services.get_task(task_id).await?;
    let project_id = task
        .project_id
        .ok_or_else(|| ServiceError::validation_failed("the ticket belongs to no project"))?;
    let (policy, placement) = tokio::try_join!(
        services.task_placement_policy(task_id),
        services.project_placement(project_id),
    )
    .map_err(service_error)?;

    let name = task.key.map_or(task_id.to_string(), |key| key.to_string());
    Ok(Saved {
        title: format!("{name}  {}", task.title),
        repositories: placement.repositories,
        draft: RequirementsDraft::Task {
            task_id,
            additions: policy.additions.unwrap_or_default(),
        },
    })
}

async fn find_project(
    query: &str,
    services: &GraphqlClient,
) -> Result<LocatedProject, ServiceError> {
    let known = list(services).await?;
    choose_project(query, &known.projects).cloned()
}

/// Only for tickets, as Sacrum decides about nothing else.
async fn decisions(
    draft: &RequirementsDraft,
    services: &GraphqlClient,
) -> Result<Option<PlacementExplanation>, ServiceError> {
    let RequirementsDraft::Task { task_id, .. } = draft else {
        return Ok(None);
    };
    let explained = services
        .explain_placements(&[*task_id])
        .await
        .map_err(service_error)?;
    Ok(explained.into_iter().next())
}

impl SetArgs {
    async fn apply(
        &self,
        services: &GraphqlClient,
        as_json: bool,
    ) -> Result<CommandResult, ServiceError> {
        let mut saved = self.target.read(services).await?;
        let edited = self.edit(&mut saved)?;
        if !edited {
            return Err(ServiceError::validation_failed(
                "nothing to set; see `vtb requirements set --help`",
            ));
        }

        let preview = services
            .preview_requirements(&saved.draft)
            .await
            .map_err(service_error)?;
        let save = self.save && preview.has_changes();
        let mut unenforced = None;
        if save {
            let result = services
                .save_requirements(&saved.draft)
                .await
                .map_err(service_error)?;
            unenforced = result.enforcement_error;
        }

        let output = if as_json {
            CommandResult::Json(json!({
                "saved": save,
                "enforcement_error": unenforced,
                "draft": saved.draft,
                "preview": preview,
            }))
        } else {
            let mut text = format!("{}\n", saved.title);
            describe_changes(&mut text, &preview);
            describe_machines(&mut text, &preview);
            text.push('\n');
            text.push_str(&match (&unenforced, save, preview.has_changes()) {
                (Some(error), ..) => format!(
                    "Saved the requirements, but not what is enforced: {error}\n\
                     Run the command again to finish."
                ),
                (None, true, _) => {
                    "Saved. Running work stays where it is; Sacrum applies this from its next \
                     check on."
                        .into()
                }
                (None, false, true) => "Nothing is saved yet. Add --save to save this.".into(),
                (None, false, false) => "Nothing to save.".into(),
            });
            CommandResult::Message(text)
        };
        Ok(match unenforced {
            Some(_) => CommandResult::Incomplete(Box::new(output)),
            None => output,
        })
    }

    /// Whether any option asked for something.
    fn edit(&self, saved: &mut Saved) -> Result<bool, ServiceError> {
        let mut edited = false;
        let policy = match &mut saved.draft {
            RequirementsDraft::Task { additions, .. } => additions,
            RequirementsDraft::Project {
                enforcement,
                policy,
                ..
            } => {
                for (switch, flag) in [
                    (self.enforce_locations, &mut enforcement.locations),
                    (self.enforce_capabilities, &mut enforcement.capabilities),
                ] {
                    if let Some(switch) = switch {
                        *flag = switch == Switch::On;
                        edited = true;
                    }
                }
                policy
            }
        };

        if self.no_repositories || !self.repositories.is_empty() {
            policy.repository_ids = self
                .repositories
                .iter()
                .map(|name| Ok(find_repository(name, &saved.repositories)?.id))
                .collect::<Result<_, ServiceError>>()?;
            edited = true;
        }
        if self.no_requirements || !self.requirements.is_empty() {
            policy.requirements.clone_from(&self.requirements);
            edited = true;
        }
        if self.no_resources || !self.resources.is_empty() {
            policy.resources.clone_from(&self.resources);
            edited = true;
        }
        Ok(edited)
    }
}

fn find_repository<'a>(
    name: &str,
    declared: &'a [ProjectRepository],
) -> Result<&'a ProjectRepository, ServiceError> {
    declared
        .iter()
        .find(|repository| repository.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            let names: Vec<&str> = declared.iter().map(|each| each.name.as_str()).collect();
            let hint = if names.is_empty() {
                "the project declares none; see `vtb requirements repository declare`".into()
            } else {
                format!("choose one of: {}", names.join(", "))
            };
            ServiceError::validation_failed(format!("no repository '{name}'; {hint}"))
        })
}

impl RepositoryCommand {
    async fn apply(
        &self,
        services: &GraphqlClient,
        as_json: bool,
    ) -> Result<CommandResult, ServiceError> {
        let (change, done) = match self {
            Self::Declare {
                project,
                name,
                remote,
            } => {
                // The value may hold credentials, so it is not repeated.
                let origin = RepositoryOrigin::from_remote(remote).ok_or_else(|| {
                    ServiceError::validation_failed(
                        "the remote must be an HTTP(S), SSH or Git URL, or user@host:path",
                    )
                })?;
                let project = find_project(project, services).await?;
                let done = format!(
                    "Declared {name} in {}. It is not required yet; see `vtb requirements set`.",
                    project.name
                );
                let change = RepositoryChange::Declare {
                    project_id: project.id,
                    name: name.clone(),
                    origin: origin.as_str().to_owned(),
                };
                (change, done)
            }
            Self::Remove { project, name } => {
                let project = find_project(project, services).await?;
                let placement = services
                    .project_placement(project.id)
                    .await
                    .map_err(service_error)?;
                let id = find_repository(name, &placement.repositories)?.id;
                let done = format!(
                    "Removed {name} from {}. Its checkouts are unchanged.",
                    project.name
                );
                (RepositoryChange::Remove { id }, done)
            }
        };

        let repository = services
            .change_project_repository(&change)
            .await
            .map_err(service_error)?;
        Ok(if as_json {
            CommandResult::Json(json!({ "repository": repository }))
        } else {
            CommandResult::Message(done)
        })
    }
}

fn row(text: &mut String, label: &str, value: &str) {
    let _ = writeln!(text, "  {label:12} {value}");
}

fn describe_enforcement(text: &mut String, enforcement: Enforcement) {
    row(text, "enforced", explain_enforcement(enforcement));
}

/// Capabilities include everything that locations ask for.
fn explain_enforcement(enforcement: Enforcement) -> &'static str {
    match (enforcement.locations, enforcement.capabilities) {
        (false, false) => {
            "nothing: any connected machine will do, even where the project is disabled"
        }
        (true, false) => {
            "locations: an enabled location with a usable checkout; requirements are ignored"
        }
        (false, true) => {
            "capabilities: an enabled location with a usable checkout that meets the requirements"
        }
        (true, true) => {
            "locations and capabilities: an enabled location with a usable checkout that meets \
             the requirements"
        }
    }
}

fn describe_needs(text: &mut String, saved: &Saved) {
    let policy: &PlacementPolicy = match &saved.draft {
        RequirementsDraft::Project { policy, .. } => policy,
        RequirementsDraft::Task { additions, .. } => additions,
    };
    if policy.is_empty() {
        row(text, "requires", "nothing");
    }

    for id in &policy.repository_ids {
        let declared = saved.repositories.iter().find(|each| each.id == *id);
        let name = declared.map_or_else(|| id.to_string(), |each| each.name.clone());
        row(text, "requires", &format!("repository:{name}"));
    }
    for requirement in &policy.requirements {
        row(text, "requires", &requirement.to_string());
    }
    for resource in &policy.resources {
        row(text, "reserves", &resource.to_string());
    }
}

fn describe_changes(text: &mut String, preview: &RequirementsPreview) {
    if preview.enforcement_before != preview.enforcement {
        row(
            text,
            "- enforced",
            explain_enforcement(preview.enforcement_before),
        );
        row(text, "+ enforced", explain_enforcement(preview.enforcement));
    }
    for (label, needs) in [
        ("- requires", &preview.removed),
        ("+ requires", &preview.added),
    ] {
        for need in needs {
            row(text, label, need);
        }
    }
    if !preview.has_changes() {
        row(text, "unchanged", "this is what is saved already");
    }
}

fn describe_machines(text: &mut String, preview: &RequirementsPreview) {
    text.push_str("\nMachines, by their last reports\n");
    for machine in &preview.machines {
        let verdict = explain_machine(machine, preview.enforcement);
        let _ = writeln!(text, "  {}: {verdict}", machine.name);
    }
    if preview.machines.is_empty() {
        text.push_str("  none enrolled\n");
    }

    for warning in &preview.warnings {
        let _ = writeln!(text, "warning: {}", explain_warning(warning));
    }
}

fn explain_machine(machine: &MachinePreview, enforcement: Enforcement) -> String {
    let mut reasons: Vec<String> = Vec::new();
    if !machine.considered {
        reasons.push("not where this work may go".into());
    }
    reasons.extend(machine.obstacles.iter().map(explain_obstacle));

    let mut lacking = Vec::new();
    if !machine.unmet.is_empty() {
        lacking.push(format!("does not meet {}", machine.unmet.join(", ")));
    }
    if !machine.unreported.is_empty() {
        lacking.push(format!(
            "has no current report of {}",
            machine.unreported.join(", ")
        ));
    }

    if enforcement.capabilities {
        reasons.extend(lacking);
        lacking = Vec::new();
    }
    let verdict = if machine.eligible {
        "eligible".to_string()
    } else {
        format!("not eligible: {}", reasons.join("; "))
    };
    if lacking.is_empty() {
        verdict
    } else {
        format!("{verdict} (not enforced: {})", lacking.join("; "))
    }
}

fn explain_obstacle(obstacle: &Obstacle) -> String {
    match obstacle {
        Obstacle::Offline => "offline".into(),
        Obstacle::ProjectDisabled => "you disabled the project there".into(),
        Obstacle::ProjectUndecided => {
            "the project is not enabled there; see `vtb location enable`".into()
        }
        Obstacle::CheckoutMissing => "no checkout of the project there".into(),
        Obstacle::CheckoutNotReady => "has not reported a usable checkout lately".into(),
        Obstacle::Draining => "takes no new work".into(),
        Obstacle::MissingCapability { requirement } => format!("does not have {requirement}"),
        Obstacle::CannotLaunch { steps } => super::place::explain_steps(steps),
        Obstacle::RequirementsUnmet { unmet } => format!("does not meet {}", unmet.join(", ")),
        Obstacle::Degraded => "reports that something it offers is not working".into(),
        Obstacle::Saturated => "runs as many steps as its limit allows".into(),
        Obstacle::ResourcesUnknown { resources } => {
            format!(
                "has not reported lately how much {} it has",
                resources.join(", ")
            )
        }
        Obstacle::InsufficientResources { resources } => {
            format!("does not have enough {} left", resources.join(", "))
        }
        Obstacle::InputsUnavailable => "cannot read what a dependency produced".into(),
        Obstacle::Other { reason } => reason.clone(),
    }
}

fn explain_warning(warning: &PreviewWarning) -> String {
    match warning {
        PreviewWarning::NotEnforced => "Sacrum ignores requirements until the project enforces \
             capabilities (--enforce-capabilities on)"
            .into(),
        PreviewWarning::NoEligibleMachine => {
            "no machine is eligible, so new work waits until one is".into()
        }
        PreviewWarning::PartialReports { machines } => format!(
            "{} reported only part of this; what is not reported counts as missing",
            machines.join(", ")
        ),
        PreviewWarning::ResourcesNotCompared { resources } => format!(
            "only Sacrum can compare {}, when it places a ticket",
            resources.join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Obstacle, explain_obstacle};

    #[test]
    fn requirements_distinguish_launch_failures_from_policy_failures() {
        let step = json!({
            "task_id": "cccccccc-0000-4000-8000-000000000001",
            "workflow_id": "cccccccc-0000-4000-8000-000000000002",
            "workflow_name": "Ticket",
            "step_id": "cccccccc-0000-4000-8000-000000000003",
            "step_name": "Review",
            "operation": "llm_inference",
            "harness": "acp",
            "provider": "antigravity_wf",
            "model": null,
            "problem": "missing",
        });

        for (obstacle, told) in [
            (
                json!({ "kind": "cannot_launch", "steps": [step] }),
                "cannot launch Ticket / Review: antigravity_wf through acp is not set up there",
            ),
            (
                json!({ "kind": "cannot_launch", "steps": [] }),
                "cannot launch every step of the workflow",
            ),
            (
                json!({ "kind": "requirements_unmet", "unmet": ["tool:rust"] }),
                "does not meet tool:rust",
            ),
        ] {
            let obstacle: Obstacle = serde_json::from_value(obstacle).unwrap();

            assert_eq!(explain_obstacle(&obstacle), told);
        }
    }
}
