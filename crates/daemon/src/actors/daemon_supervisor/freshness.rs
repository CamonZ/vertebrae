//! Where the projects' checkouts stand against their integration branches.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ractor::ActorRef;
use tokio::task::JoinSet;

use super::{DaemonMessage, DaemonState};
use crate::integration::{FETCH_INTERVAL, Freshness, IntegrationBranches};

/// The observations under way, of all projects.
pub(super) struct FreshnessObservations {
    branches: Arc<IntegrationBranches>,
    /// Dropped with the supervisor, which also stops git.
    tasks: JoinSet<()>,
}

impl FreshnessObservations {
    pub(super) fn new(branches: Arc<IntegrationBranches>) -> Self {
        Self {
            branches,
            tasks: JoinSet::new(),
        }
    }
}

/// What is known of one project's checkout. Only one observation of it runs
/// at a time, so that they arrive in order and a hanging one holds up no other
/// project.
#[derive(Debug, Default)]
pub(super) struct CheckoutFreshness {
    /// The last observation; `None` before the first.
    last: Option<Freshness>,
    running: Running,
}

impl CheckoutFreshness {
    /// The project is at another checkout now.
    pub(super) fn forget(&mut self) {
        self.last = None;
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Running {
    #[default]
    No,
    Yes,
    /// New work arrived meanwhile, so the remote is asked again after it.
    ThenFetch,
}

/// Look at every checkout again, and fetch where that is due.
pub(super) fn observe_all(myself: &ActorRef<DaemonMessage>, state: &mut DaemonState) {
    let idle: Vec<_> = state
        .projects
        .iter()
        .filter(|(_, project)| project.freshness.running == Running::No)
        .map(|(project_id, _)| project_id.clone())
        .collect();

    for project_id in idle {
        observe(&project_id, FETCH_INTERVAL, myself, state);
    }
}

/// Fetch for a step that starts new work, which is one without a worktree. The
/// step is not held up: it is told nothing about the tip.
pub(super) fn observe_for_step(
    step: &serde_json::Value,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) {
    if !step["worktree"].is_null() {
        return;
    }
    let Some(project_id) = step["project_id"].as_str() else {
        return;
    };
    let Some(project) = state.projects.get_mut(project_id) else {
        return;
    };

    match project.freshness.running {
        Running::No => observe(project_id, Duration::ZERO, myself, state),
        Running::Yes | Running::ThenFetch => project.freshness.running = Running::ThenFetch,
    }
}

fn observe(
    project_id: &str,
    max_age: Duration,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) {
    let Some(project) = state.projects.get_mut(project_id) else {
        return;
    };
    let Some(root) = project.root.clone() else {
        return;
    };
    project.freshness.running = Running::Yes;

    let branches = Arc::clone(&state.freshness.branches);
    let (supervisor, project_id) = (myself.clone(), project_id.to_owned());
    while state.freshness.tasks.try_join_next().is_some() {}
    state.freshness.tasks.spawn(async move {
        let freshness = branches.freshness(&root, max_age).await;
        let _ = supervisor.cast(DaemonMessage::FreshnessObserved {
            project_id,
            root,
            freshness: Box::new(freshness),
        });
    });
}

pub(super) fn keep(
    project_id: &str,
    root: PathBuf,
    freshness: Freshness,
    myself: &ActorRef<DaemonMessage>,
    state: &mut DaemonState,
) {
    let Some(project) = state.projects.get_mut(project_id) else {
        return;
    };
    let ran = std::mem::take(&mut project.freshness.running);

    // The project may have moved to another checkout meanwhile.
    if project.root == Some(root) {
        if !project
            .freshness
            .last
            .as_ref()
            .is_some_and(|last| says_the_same(last, &freshness))
        {
            log(project_id, &freshness);
        }
        project.freshness.last = Some(freshness);
    }

    if ran == Running::ThenFetch {
        observe(project_id, Duration::ZERO, myself, state);
    }
}

/// Whether only the time of the fetch differs, if anything.
fn says_the_same(last: &Freshness, now: &Freshness) -> bool {
    match (last, now) {
        (Ok(last), Ok(now)) => {
            (&last.head, &last.tip.branch, &last.tip.revision)
                == (&now.head, &now.tip.branch, &now.tip.revision)
        }
        (Err(last), Err(now)) => last == now,
        (Ok(_), Err(_)) | (Err(_), Ok(_)) => false,
    }
}

fn log(project_id: &str, freshness: &Freshness) {
    match freshness {
        Ok(position) => tracing::info!(
            project_id,
            relation = ?position.relation,
            head = position.head,
            branch = position.tip.branch,
            tip = position.tip.revision,
            "Checkout compared with its integration branch"
        ),
        Err(reason) => {
            tracing::info!(project_id, %reason, "Checkout freshness is unknown");
        }
    }
}
