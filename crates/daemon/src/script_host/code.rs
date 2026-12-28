//! `vtb::code`: split a ticket worktree's changes into scoring units and
//! score them through `vertebrae-worktree-changes`, exactly as the GUI's
//! Changes view does, so units, `Job::key`s and the ticket's `code-scores`
//! artifact are shared between the two.
//!
//! `split_changes` reads git, plus the ticket's `code-scores` artifact when
//! it returns hunk patches with their classifier hints; its hunk units carry
//! the walk fingerprint `fnv1a64` computes, the GUI's content hash. `score` sends
//! the units the artifact does not already hold to the GUI-installed
//! `vtb-scorer` at background priority, through the data directory's socket
//! every client shares, and returns the signals that fire as Probe Catalog
//! findings framed as heuristics.

mod options;
mod values;

use std::fmt;
use std::path::{Path, PathBuf};
use vertebrae_sacrum_client::GraphqlClient;

use rhai::{Dynamic, Module};
use vertebrae_code_scoring::scorer::{Client, Incompatible};
use vertebrae_code_scoring::{pinned, wire::Priority};
use vertebrae_core::ServiceError;
use vertebrae_core::models::Task;
use vertebrae_worktree_changes::comparison::{self, WorktreeChanges};
use vertebrae_worktree_changes::scores::{self, Document, Run, RunError, Scored, Store, UnitScore};
use vertebrae_worktree_changes::{findings, fingerprint, units};

use self::options::{ScoreOptions, SplitOptions, TicketRef, Worktree};
use self::values::{FileUnits, Patches, Report, Split};
use super::tasks::scoped_task;
use super::{set_host_fn, string_argument};
use crate::script_worker::{HostContext, HostError, HostErrorKind};

pub(super) const NAMESPACE: &str = "vtb::code";
const SCORER: &str = "vtb-scorer";

/// Where the GUI installs the scorer and the model `score` uses.
#[derive(Clone)]
pub(crate) enum Installation {
    At(PathBuf),
    Unknown(String),
}

impl Installation {
    pub(crate) fn current() -> Self {
        vertebrae_installer::data_dir()
            .map_or_else(|error| Self::Unknown(error.to_string()), Self::At)
    }

    /// A client of the installed scorer, or why scoring cannot start.
    fn scorer(&self) -> Result<Client, UnavailableReason> {
        let data_dir = match self {
            Self::At(data_dir) => data_dir,
            Self::Unknown(error) => return Err(UnavailableReason::DataDirUnknown(error.clone())),
        };

        let program = vertebrae_installer::bin_dir_in(data_dir).join(SCORER);
        if !program.is_file() {
            return Err(UnavailableReason::ScorerMissing(program));
        }

        if pinned::installed_directory(&pinned::models_root(data_dir)).is_none() {
            return Err(UnavailableReason::ModelMissing);
        }

        Ok(Client::new(data_dir.clone(), program, Priority::Background))
    }
}

/// Why `score` cannot score at all.
#[derive(Debug)]
enum UnavailableReason {
    DataDirUnknown(String),
    ScorerMissing(PathBuf),
    ModelMissing,
    Incompatible(Incompatible),
}

impl fmt::Display for UnavailableReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DataDirUnknown(error) => {
                write!(f, "The Vertebrae data directory is unknown: {error}")
            }
            Self::ScorerMissing(program) => write!(
                f,
                "The local scorer is not installed at {}; enable the local scorer component in the Vertebrae app's install flow",
                program.display()
            ),
            Self::ModelMissing => f.write_str(
                "No code-scoring model is installed; download it from the Vertebrae app",
            ),
            Self::Incompatible(error) => {
                write!(f, "The local scorer cannot score for this daemon: {error}")
            }
        }
    }
}

impl From<UnavailableReason> for HostError {
    fn from(reason: UnavailableReason) -> Self {
        Self::new(HostErrorKind::Unavailable, reason.to_string())
    }
}

pub(super) fn module(host: &HostContext, installation: Installation) -> Module {
    let mut module = Module::new();

    set_host_fn(&mut module, host, NAMESPACE, "split_changes", split_changes);
    set_host_fn(&mut module, host, NAMESPACE, "fnv1a64", fnv1a64);
    set_host_fn(
        &mut module,
        host,
        NAMESPACE,
        "score",
        move |host, options| score(host, &installation, options),
    );

    module
}

fn split_changes(host: &HostContext, options: Dynamic) -> Result<Dynamic, HostError> {
    let options = SplitOptions::parse(host.working_dir(), options)?;
    let worktree = &options.worktree;

    let (title, scores) =
        host.race(|services, project| split_context(services, project, &options))?;
    let patches = options.patches.map(|budget| Patches {
        max_bytes: budget.get(),
        scores: scores.as_ref(),
    });

    let changes = load(worktree)?;

    let mut files = Vec::new();
    for change in changes
        .files
        .iter()
        .filter(|change| worktree.keeps(&change.path))
    {
        if host.is_cancelled() {
            return Err(HostError::cancelled());
        }

        let cut = units::units(&worktree.root, &changes.comparison, change, &title);
        files.push(FileUnits::new(change, cut, patches.as_ref()));
    }

    values::to_dynamic(Split::new(&changes.comparison, files))
}

fn fnv1a64(_: &HostContext, text: Dynamic) -> Result<Dynamic, HostError> {
    let text = string_argument(text, "text")?;

    Ok(fingerprint::fnv1a64(&text).into())
}

fn score(
    host: &HostContext,
    installation: &Installation,
    options: Dynamic,
) -> Result<Dynamic, HostError> {
    let options = ScoreOptions::parse(host.working_dir(), options)?;
    let worktree = &options.worktree;
    let scorer = installation.scorer()?;

    let ticket = host
        .race(|services, project| ticket(services, project, worktree))?
        .ok_or_else(|| {
            HostError::invalid(
                "Scoring needs a ticket: pass `ticket`, or score a vertebrae-<short id> worktree",
            )
        })?;

    let changes = load(worktree)?;
    let run = Run {
        root: worktree.root.clone(),
        scored: Scored::new(
            &changes.comparison,
            None,
            worktree.root.display().to_string(),
        ),
        comparison: changes.comparison,
        files: changes.files,
        title: ticket.title,
    };

    let scoring = host.race(|services, _| scoring(services, ticket.id, run, &scorer))?;

    let found = findings::findings(&scoring.units, options.min_confidence.get(), |path| {
        worktree.keeps(path)
    });

    values::to_dynamic(Report::new(
        ticket.id,
        scoring.complete,
        &found,
        options.limit.get(),
        |path| std::fs::metadata(worktree.root.join(path)).is_ok_and(|file| file.len() > 0),
    ))
}

async fn split_context(
    services: &GraphqlClient,
    project: &str,
    options: &SplitOptions,
) -> Result<(String, Option<Document>), HostError> {
    let Some(ticket) = ticket(services, project, &options.worktree).await? else {
        return Ok((String::new(), None));
    };

    let scores = match options.patches {
        Some(_) => {
            let task = ticket.id.to_string();
            let store = Store {
                artifacts: services,
                task: &task,
            };

            store.load().await.map_err(transport)?
        }
        None => None,
    };

    Ok((ticket.title, scores))
}

/// The ticket whose title hunk prompts carry: the one named, else the one
/// the worktree directory names; `None` when neither names one.
async fn ticket(
    services: &GraphqlClient,
    project: &str,
    worktree: &Worktree,
) -> Result<Option<Task>, HostError> {
    let Some(reference) = worktree
        .ticket
        .clone()
        .or_else(|| worktree_ticket(&worktree.root))
    else {
        return Ok(None);
    };

    let id = match &reference {
        TicketRef::Id(id) => *id,
        TicketRef::Short(prefix) => match services.resolve_task_id(prefix).await {
            Ok(id) => id,
            Err(ServiceError::TaskNotFound { .. }) => return Err(missing(&reference)),
            Err(error) => return Err(transport(error)),
        },
    };

    scoped_task(services, project, id)
        .await
        .map_err(transport)?
        .map(Some)
        .ok_or_else(|| missing(&reference))
}

/// `vertebrae-<short id>`, the directory a ticket's worktree is made in.
fn worktree_ticket(root: &Path) -> Option<TicketRef> {
    let name = root.file_name()?.to_str()?;

    options::short_id(name.strip_prefix("vertebrae-")?).map(TicketRef::Short)
}

fn load(worktree: &Worktree) -> Result<WorktreeChanges, HostError> {
    comparison::load_comparison(&worktree.root, worktree.comparison()).map_err(|error| {
        HostError::invalid(format!("Could not read the worktree's changes: {error}"))
    })
}

struct Scoring {
    complete: bool,
    units: Vec<UnitScore>,
}

async fn scoring(
    artifacts: &GraphqlClient,
    ticket: vertebrae_core::TaskId,
    run: Run,
    scorer: &Client,
) -> Result<Scoring, HostError> {
    let task = ticket.to_string();
    let store = Store {
        artifacts,
        task: &task,
    };

    let summary = scores::score(run, Some(&store), |job| scorer.try_score(job), |_| Ok(()))
        .await
        .map_err(|error| match error {
            RunError::Scorer(incompatible) => {
                HostError::from(UnavailableReason::Incompatible(incompatible))
            }
            RunError::Store(error) => transport(error),
            RunError::Stopped(error) => transport(format!("Scoring stopped: {error}")),
        })?;

    Ok(Scoring {
        complete: summary.complete,
        units: summary.units,
    })
}

fn transport(error: impl fmt::Display) -> HostError {
    HostError::new(HostErrorKind::Transport, error.to_string())
}

fn missing(reference: &TicketRef) -> HostError {
    HostError::new(
        HostErrorKind::NotFound,
        format!("Ticket {reference} is not in this project"),
    )
}

#[cfg(test)]
mod tests;
