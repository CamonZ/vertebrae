//! Where tasks run, for one task or many.
//!
//! Implements the `vtb place` command.

use std::fmt::Write;

use clap::Args;
use serde_json::json;
use vertebrae_core::{ServiceError, TaskId};
use vertebrae_sacrum_client::{
    BlockingStep, GraphqlClient, LaunchProblem, PlacementChange, PlacementDecision,
    PlacementExplanation, PlacementOutcome, PlacementReason, PlacementRefusal, PlacementResult,
    RequestedPlacement,
};

use super::CommandResult;
use super::location::{explain_checkout, find_location, service_error};

/// Choose where tasks run, or show where they can
///
/// Without options, changes nothing and shows where each task was asked to run,
/// where it is, and what Sacrum says keeps it from starting at each location.
/// Each task is changed on its own: if some are refused, the others are still
/// saved and the exit code is 1.
#[derive(Debug, Args)]
pub struct PlaceCommand {
    /// Tasks (full UUID, 8-character short ID, or task key like VTB-12)
    #[arg(required = true, value_parser = crate::commands::parse_task_id("task ID"))]
    pub tasks: Vec<String>,

    /// Run only at this location: its name or ID, or its daemon's ID
    #[arg(long, value_name = "LOCATION", conflicts_with = "auto")]
    pub at: Option<String>,

    /// Let Sacrum pick an eligible location when a run starts
    #[arg(long)]
    pub auto: bool,

    /// What a location must have, such as os:macos, tool:xcode,
    /// provider:openai or harness:codex; replaces the current requirements
    /// (can be specified multiple times)
    #[arg(long = "require", value_name = "REQUIREMENT")]
    pub requirements: Vec<String>,

    /// Remove all requirements
    #[arg(long, conflicts_with = "requirements")]
    pub no_requirements: bool,

    /// Forget a task's current location and worktree path so that it can
    /// move; the files stay where they are, and a task that is already at
    /// the --at location keeps both
    #[arg(long)]
    pub release_worktree: bool,
}

/// What the command changed, and where the tasks stand after it.
struct Report {
    results: Vec<PlacementResult>,
    placements: Vec<PlacementExplanation>,
}

impl PlaceCommand {
    pub(super) async fn resolve_ids(
        &mut self,
        services: &GraphqlClient,
    ) -> Result<(), ServiceError> {
        for task in &mut self.tasks {
            *task = super::resolve_id(task, services).await?;
        }
        Ok(())
    }

    pub async fn execute(&self, services: &GraphqlClient) -> Result<CommandResult, ServiceError> {
        let report = self.report(services).await?;
        Ok(report.finish(CommandResult::Message(report.to_text())))
    }

    pub async fn execute_json(
        &self,
        services: &GraphqlClient,
    ) -> Result<CommandResult, ServiceError> {
        let report = self.report(services).await?;
        let json = json!({ "results": report.results, "placements": report.placements });
        Ok(report.finish(CommandResult::Json(json)))
    }

    async fn report(&self, services: &GraphqlClient) -> Result<Report, ServiceError> {
        let mut ids: Vec<TaskId> = Vec::with_capacity(self.tasks.len());
        for id in super::ids(&self.tasks)? {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }

        let change = self.change(services).await?;
        let results = if change == PlacementChange::default() {
            Vec::new()
        } else {
            services
                .place_tasks(&ids, &change)
                .await
                .map_err(service_error)?
        };

        // The results must reach the user even if the tasks cannot be read back.
        let placements = match services.explain_placements(&ids).await {
            Err(_) if !results.is_empty() => Vec::new(),
            read => read.map_err(service_error)?,
        };
        Ok(Report {
            results,
            placements,
        })
    }

    async fn change(&self, services: &GraphqlClient) -> Result<PlacementChange, ServiceError> {
        let requested = match &self.at {
            Some(location) => Some(RequestedPlacement::Pinned {
                location_id: find_location(location, services).await?.id,
            }),
            None => self.auto.then_some(RequestedPlacement::Automatic),
        };
        let replaces_requirements = self.no_requirements || !self.requirements.is_empty();

        Ok(PlacementChange {
            requested,
            requirements: replaces_requirements.then(|| self.requirements.clone()),
            release_workspace: self.release_worktree,
        })
    }
}

impl Report {
    fn finish(&self, output: CommandResult) -> CommandResult {
        let all_saved = self
            .results
            .iter()
            .all(|result| result.outcome == PlacementOutcome::Saved);
        if all_saved {
            output
        } else {
            CommandResult::Incomplete(Box::new(output))
        }
    }

    fn to_text(&self) -> String {
        let mut text = String::new();

        for explanation in &self.placements {
            describe_placement(&mut text, explanation);
            if let Some(result) = self.result_of(explanation.placement.task_id) {
                let _ = writeln!(
                    text,
                    "  {:10} {}",
                    "change",
                    explain_outcome(&result.outcome)
                );
            }
            text.push('\n');
        }

        if self.placements.is_empty() {
            for result in &self.results {
                let _ = writeln!(
                    text,
                    "{}  {}",
                    result.task_id,
                    explain_outcome(&result.outcome)
                );
            }
            text.push_str(
                "\nThe tasks could not be read back; run `vtb place` on them to see them.",
            );
        } else if !self.results.is_empty() {
            let saved = self
                .results
                .iter()
                .filter(|result| result.outcome == PlacementOutcome::Saved)
                .count();
            let _ = write!(text, "Saved {saved} of {}.", self.results.len());
        }
        text.trim_end().to_string()
    }

    fn result_of(&self, task_id: TaskId) -> Option<&PlacementResult> {
        self.results.iter().find(|result| result.task_id == task_id)
    }
}

fn describe_placement(text: &mut String, explanation: &PlacementExplanation) {
    let placement = &explanation.placement;
    let name = match &placement.key {
        Some(key) => key.to_string(),
        None => placement.task_id.to_string(),
    };
    let _ = writeln!(text, "{name}  {}", placement.title);

    let requested = match placement.requested {
        RequestedPlacement::Automatic => "automatic".to_string(),
        RequestedPlacement::Pinned { location_id } => placement
            .candidates
            .iter()
            .find(|candidate| candidate.location_id == Some(location_id))
            .map_or_else(
                || format!("{location_id} (no longer enrolled)"),
                |candidate| candidate.name.clone(),
            ),
    };
    let _ = writeln!(text, "  {:10} {requested}", "requested");

    let resolved = match &placement.resolved {
        None => "not yet",
        Some(resolved) => resolved
            .name
            .as_deref()
            .unwrap_or("a daemon that is no longer enrolled"),
    };
    let _ = writeln!(text, "  {:10} {resolved}", "resolved");

    if let Some(path) = &placement.worktree_path {
        let _ = writeln!(text, "  {:10} {path}", "worktree");
    }
    if !placement.requirements.is_empty() {
        let note = if placement.requirements_enforced {
            ""
        } else {
            " (this project does not enforce requirements)"
        };
        let requirements = placement.requirements.join(", ");
        let _ = writeln!(text, "  {:10} {requirements}{note}", "requires");
    }

    if placement.has_active_run {
        let _ = writeln!(
            text,
            "  {:10} active; what it uses counts as taken below",
            "run"
        );
    }

    describe_decisions(text, &explanation.decisions);
    for location in &explanation.excluded {
        let reason = explain_checkout(location.checkout.as_ref());
        let _ = writeln!(text, "  {:10} {}: {reason}", "excluded", location.name);
    }
}

pub(super) fn describe_decisions(text: &mut String, decisions: &[PlacementDecision]) {
    let name_of = |decision: &PlacementDecision| {
        decision
            .name
            .clone()
            .unwrap_or_else(|| decision.daemon_id.to_string())
    };

    let eligible: Vec<String> = decisions
        .iter()
        .filter(|decision| decision.reason.is_none())
        .map(|decision| {
            let note = if decision.online {
                ""
            } else {
                " (not connected now)"
            };
            format!("{}{note}", name_of(decision))
        })
        .collect();
    let eligible = if eligible.is_empty() {
        "nowhere".to_string()
    } else {
        eligible.join(", then ")
    };
    let _ = writeln!(text, "  {:10} {eligible}", "eligible");

    for decision in decisions {
        if let Some(reason) = &decision.reason {
            let reason = explain_reason(reason, decision);
            let _ = writeln!(text, "  {:10} {}: {reason}", "blocked", name_of(decision));
        }
    }
}

fn explain_reason(reason: &PlacementReason, decision: &PlacementDecision) -> String {
    let unmet = decision.unmet.join(", ");
    match reason {
        PlacementReason::DaemonUnavailable => "offline".into(),
        PlacementReason::CheckoutNotReady => explain_checkout(decision.checkout.as_ref()).into(),
        PlacementReason::LocationOffline => "its last report is too old".into(),
        PlacementReason::LocationDraining => "takes no new work".into(),
        PlacementReason::MissingCapability if unmet.is_empty() => {
            "has not reported what it offers".into()
        }
        PlacementReason::MissingCapability => format!("does not have {unmet}"),
        PlacementReason::MissingExecutionProfile if decision.blocking_steps.is_empty() => {
            format!("cannot launch every step of the workflow ({unmet})")
        }
        PlacementReason::MissingExecutionProfile => explain_steps(&decision.blocking_steps),
        PlacementReason::PlacementPolicyUnmet => format!("does not meet {unmet}"),
        PlacementReason::LocationDegraded => {
            "reports that something it offers is not working".into()
        }
        PlacementReason::LocationSaturated => "runs as many steps as its limit allows".into(),
        PlacementReason::ResourcesUnknown => {
            format!("has not reported lately how much {unmet} it has")
        }
        PlacementReason::InsufficientResources => format!("does not have enough {unmet} left"),
        PlacementReason::Other(code) if unmet.is_empty() => code.clone(),
        PlacementReason::Other(code) => format!("{code} ({unmet})"),
    }
}

/// Steps that fail for the same reason are named together.
pub(super) fn explain_steps(steps: &[BlockingStep]) -> String {
    if steps.is_empty() {
        return "cannot launch every step of the workflow".into();
    }
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for step in steps {
        let problem = explain_problem(step);
        let name = [&step.workflow_name, &step.step_name]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" / ");

        match groups.iter_mut().find(|(known, _)| *known == problem) {
            Some((_, names)) if names.contains(&name) => {}
            Some((_, names)) => names.push(name),
            None => groups.push((problem, vec![name])),
        }
    }

    let explained: Vec<String> = groups
        .into_iter()
        .map(|(problem, names)| format!("cannot launch {}: {problem}", names.join(", ")))
        .collect();
    explained.join("; ")
}

fn explain_problem(step: &BlockingStep) -> String {
    let combination = [&step.provider, &step.harness]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" through ");

    let problem = match step.problem {
        LaunchProblem::Missing => "is not set up there".into(),
        LaunchProblem::Unavailable => "is not installed, configured or signed in there".into(),
        LaunchProblem::Unknown => "has not confirmed there that it is signed in".into(),
        LaunchProblem::Stale => "was last reported too long ago".into(),
        LaunchProblem::OperationUnsupported => {
            format!("does not run {} steps", step.operation.replace('_', " "))
        }
        LaunchProblem::ModelUnsupported => match &step.model {
            Some(model) => format!("does not offer the model {model}"),
            None => "does not offer the model".into(),
        },
        LaunchProblem::Unrecognized => "cannot be used there".into(),
    };
    format!("{combination} {problem}")
}

fn explain_outcome(outcome: &PlacementOutcome) -> String {
    match outcome {
        PlacementOutcome::Saved => "saved".into(),
        PlacementOutcome::NotSent => "not saved: Sacrum could not be reached".into(),
        PlacementOutcome::Unconfirmed => {
            "no answer from Sacrum, so it may or may not be saved".into()
        }
        PlacementOutcome::Refused { reason } => match reason {
            PlacementRefusal::ActiveRun => "refused: the task is running".into(),
            PlacementRefusal::WorkspaceElsewhere => "refused: the task has a worktree elsewhere; \
                 add --release-worktree to leave it behind"
                .into(),
            PlacementRefusal::LocationUnavailable => {
                "refused: the location is no longer enrolled".into()
            }
            PlacementRefusal::Other { message } => format!("refused: {message}"),
        },
    }
}
