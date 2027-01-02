//! What this machine must still provide right before an assigned step starts.
//!
//! Sacrum admits work from the last report it received, so a tool, a provider
//! or a checkout can disappear between admission and launch.

use std::path::Path;

use vertebrae_sacrum_client::PlacementRequest;

use crate::actors::step_executor::StepConfig;
use crate::capabilities::DaemonCapabilities;
use crate::provider::resolve_provider_from_agent_config;
use crate::resources::{PATIENCE, Shortage};
use crate::telemetry::capability_report;

/// Shown to the user as the reason the step failed. Local checkout paths stay
/// out of the messages because they are stored on Sacrum.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum UnmetPrerequisite {
    #[error(
        "This location does not meet the task's placement requirements: {}. Install what is missing or run the task on another location.",
        .0.join(", ")
    )]
    Requirements(Vec<String>),
    #[error("Provider resolution failed: {0}")]
    Provider(String),
    #[error(
        "The project checkout configured on this location does not exist. Restore it or register another with `vtb checkout add`."
    )]
    ProjectCheckout,
    #[error("The worktree assigned to this task does not exist on this location.")]
    Worktree,
    #[error(
        "This location could not start the step for {minutes} minutes with no other step running: {0}. Free or allow more, or run the task on another location.",
        minutes = PATIENCE.as_secs() / 60
    )]
    Resources(Shortage),
}

pub(crate) async fn check(
    step: &StepConfig,
    project_root: &Path,
    worktree: Option<&Path>,
    request: &PlacementRequest,
    capabilities: &DaemonCapabilities,
) -> Result<(), UnmetPrerequisite> {
    check_requirements(request, capabilities)?;

    // Scripts pick their own directory per command, and may be the step that
    // creates or removes the worktree.
    if step.execution_kind.is_execute() {
        return Ok(());
    }

    let provider =
        resolve_provider_from_agent_config(step.harness, &step.agent_config, capabilities)
            .map_err(|error| UnmetPrerequisite::Provider(error.to_string()))?;
    capabilities
        .check_launch(step, &provider)
        .await
        .map_err(UnmetPrerequisite::Provider)?;

    if !provider.harness().uses_local_process() {
        return Ok(());
    }
    match worktree {
        Some(worktree) if !worktree.is_dir() => Err(UnmetPrerequisite::Worktree),
        None if !project_root.is_dir() => Err(UnmetPrerequisite::ProjectCheckout),
        Some(_) | None => Ok(()),
    }
}

fn check_requirements(
    request: &PlacementRequest,
    capabilities: &DaemonCapabilities,
) -> Result<(), UnmetPrerequisite> {
    let mut unmet = request.invalid.clone();
    if !request.capabilities.is_empty() {
        let report = capability_report(capabilities);
        let os = capabilities.platform.os();
        let missing = request
            .capabilities
            .iter()
            .filter(|requirement| !report.satisfies(requirement, os));
        unmet.extend(missing.cloned());
    }

    if unmet.is_empty() {
        Ok(())
    } else {
        Err(UnmetPrerequisite::Requirements(unmet))
    }
}
