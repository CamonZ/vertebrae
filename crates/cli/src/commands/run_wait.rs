//! What a task's active run waits for, for `vtb place` and `vtb show`.

use std::fmt::Write;

use vertebrae_core::AdmissionCategory;
use vertebrae_sacrum_client::{
    ActiveRun, RequestedPlacement, ResolvedPlacement, RunWait, StartBlocker, TaskPlacement,
};

const UNENROLLED: &str = "a daemon that is no longer enrolled";

fn line(text: &mut String, label: &str, value: &str) {
    let _ = writeln!(text, "  {label:10} {value}");
}

/// The task's key, or its ID when it has none.
pub(super) fn name_of(placement: &TaskPlacement) -> String {
    match &placement.key {
        Some(key) => key.to_string(),
        None => placement.task_id.to_string(),
    }
}

/// Where the owner asked for the task to run, and where its workspace is.
pub(super) fn describe_assignment(text: &mut String, placement: &TaskPlacement) {
    let requested = match placement.requested {
        RequestedPlacement::Automatic => "automatic".to_string(),
        RequestedPlacement::Pinned { location_id } => {
            pin_name(placement).unwrap_or_else(|| format!("{location_id} (no longer enrolled)"))
        }
    };
    line(text, "requested", &requested);

    let resolved = placement.resolved.as_ref().map_or("not yet", location_name);
    line(text, "resolved", resolved);
}

/// Where the active run executes, and what keeps it from starting.
pub(super) fn describe_run(text: &mut String, placement: &TaskPlacement, run: &ActiveRun) {
    line(text, "run", run.status.as_str());

    let runs_at = match &run.runs_at {
        Some(location) => location_name(location),
        None if run.wait == RunWait::None => "not reported",
        None => "nowhere yet",
    };
    line(text, "runs at", runs_at);

    match &run.wait {
        RunWait::None => {}
        RunWait::Queued => line(
            text,
            "waiting",
            "Sacrum reports nothing in its way; it has not started yet",
        ),
        RunWait::Unexplained => line(
            text,
            "waiting",
            "not started; this Sacrum does not record why",
        ),
        RunWait::Blocked { blocker } => describe_blocker(text, placement, blocker),
    }
}

fn describe_blocker(text: &mut String, placement: &TaskPlacement, blocker: &StartBlocker) {
    line(text, "waiting", &explain_blocker(placement, blocker));

    if let Some(expected) = &blocker.expected {
        line(text, "expected", location_name(expected));
    }
    for task in &blocker.tasks {
        let key = task
            .key
            .as_ref()
            .map_or_else(String::new, |key| format!("{key}  "));
        let title = task.title.as_deref().unwrap_or("no longer a dependency");
        line(text, "waits for", &format!("{key}{title}  ({})", task.id));
    }
    line(text, "next", &blocker.next_action);

    let since = blocker.since.format("%Y-%m-%d %H:%M UTC");
    let recheck = if blocker.automatic_retry {
        "Sacrum checks again by itself"
    } else {
        "Sacrum checks again only after an assignment changed or the task was run again"
    };
    line(text, "since", &format!("{since}; {recheck}"));
}

fn explain_blocker(placement: &TaskPlacement, blocker: &StartBlocker) -> String {
    match blocker.category {
        AdmissionCategory::Dependency => "other tasks have to complete first".into(),
        AdmissionCategory::OwnerConflict => explain_conflict(placement, blocker),
        AdmissionCategory::MissingEvidence => {
            "no location has shown that it meets what the task needs".into()
        }
        AdmissionCategory::Health => "no suitable location is connected and working".into(),
        AdmissionCategory::Capacity => "the suitable locations have no room left".into(),
        AdmissionCategory::Internal => "Sacrum failed to start it".into(),
        AdmissionCategory::Unrecognized => format!("Sacrum cannot start it ({})", blocker.code),
    }
}

fn explain_conflict(placement: &TaskPlacement, blocker: &StartBlocker) -> String {
    let Some(expected) = &blocker.expected else {
        return format!("its location cannot be used ({})", blocker.code);
    };
    let must_start = location_name(expected);

    if let Some(workspace) = &placement.resolved
        && workspace.daemon_id != expected.daemon_id
    {
        let workspace = location_name(workspace);
        return format!(
            "its workspace is at {workspace}, but the run has to start at {must_start}"
        );
    }
    if let RequestedPlacement::Pinned { location_id } = placement.requested
        && expected.location_id != Some(location_id)
    {
        let pin = pin_name(placement).unwrap_or_else(|| UNENROLLED.into());
        return format!("it is pinned to {pin}, but the run has to start at {must_start}");
    }
    format!("it cannot use {must_start} ({})", blocker.code)
}

fn location_name(location: &ResolvedPlacement) -> &str {
    location.name.as_deref().unwrap_or(UNENROLLED)
}

fn pin_name(placement: &TaskPlacement) -> Option<String> {
    let RequestedPlacement::Pinned { location_id } = placement.requested else {
        return None;
    };
    placement
        .candidates
        .iter()
        .find(|candidate| candidate.location_id == Some(location_id))
        .map(|candidate| candidate.name.clone())
}
