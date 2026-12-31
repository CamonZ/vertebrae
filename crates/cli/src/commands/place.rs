//! Where tasks run, for one task or many.
//!
//! Implements the `vtb place` command.

use std::fmt::Write;

use clap::Args;
use serde_json::json;
use vertebrae_core::{ServiceError, TaskId};
use vertebrae_sacrum_client::{
    GraphqlClient, Obstacle, PlacementChange, PlacementOutcome, PlacementRefusal, PlacementResult,
    RequestedPlacement, TaskPlacement,
};

use super::CommandResult;
use super::location::{find_location, service_error};

/// Choose where tasks run, or show where they can
///
/// Without options, shows where each task was asked to run, where it is, and
/// what keeps it from starting at each location. Each task is changed on its
/// own: if some are refused, the others are still saved and the exit code is 1.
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
    placements: Vec<TaskPlacement>,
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
        let placements = match services.task_placements(&ids).await {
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

        for placement in &self.placements {
            describe_placement(&mut text, placement);
            if let Some(result) = self.result_of(placement.task_id) {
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

fn describe_placement(text: &mut String, placement: &TaskPlacement) {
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

    let eligible: Vec<&str> = placement
        .eligible()
        .map(|candidate| candidate.name.as_str())
        .collect();
    let eligible = if eligible.is_empty() {
        "nowhere".to_string()
    } else {
        eligible.join(", ")
    };
    let _ = writeln!(text, "  {:10} {eligible}", "eligible");

    for candidate in placement.candidates.iter().filter(|each| each.considered) {
        if candidate.obstacles.is_empty() {
            continue;
        }
        let obstacles: Vec<String> = candidate.obstacles.iter().map(explain_obstacle).collect();
        let _ = writeln!(
            text,
            "  {:10} {}: {}",
            "blocked",
            candidate.name,
            obstacles.join("; ")
        );
    }
}

fn explain_obstacle(obstacle: &Obstacle) -> String {
    match obstacle {
        Obstacle::Offline => "offline".into(),
        Obstacle::ProjectDisabled => {
            "the project is not enabled there; see `vtb location enable`".into()
        }
        Obstacle::CheckoutNotReady => "no usable checkout reported lately".into(),
        Obstacle::Draining => "takes no new work".into(),
        Obstacle::MissingCapability { requirement } => format!("does not have {requirement}"),
        Obstacle::Degraded => "reports that something it offers is not working".into(),
    }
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
