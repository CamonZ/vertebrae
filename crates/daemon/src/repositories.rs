//! Which of the repositories a project declares are in its checkout here.
//!
//! The checkout is a repository, a directory committed in one, or a folder with
//! repositories directly in it. They are recognized by their remote, whatever
//! their directories are called. Nothing else is looked through, and only IDs,
//! origins and commits are reported.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use vertebrae_project_registry::{Container, ContainerError, FoundCheckout};
use vertebrae_sacrum_client::DeclaredRepository;
use vertebrae_worktree_changes::git;

use crate::checkouts::{NotReady, Observation, head_of};
use crate::discovery::{identify, is_gone};

/// The repositories of one project's checkout that have a remote.
pub(crate) struct Repositories {
    found: Vec<FoundCheckout>,
    /// Whether there are certainly no others.
    complete: bool,
}

impl Repositories {
    pub(crate) fn of(checkout: &Path) -> Self {
        if let Ok(repository) = git::repository_at(checkout) {
            return Self {
                found: repository
                    .workdir()
                    .and_then(identify)
                    .into_iter()
                    .collect(),
                complete: true,
            };
        }
        if checkout.join(".git").symlink_metadata().is_ok() {
            tracing::warn!(checkout = %checkout.display(), "Repository cannot be read");
            return Self {
                found: Vec::new(),
                complete: false,
            };
        }

        match Container::read(checkout) {
            Ok(container) => Self {
                found: container
                    .repositories
                    .iter()
                    .filter_map(|repository| identify(repository))
                    .collect(),
                complete: container.complete,
            },
            Err(error) => {
                let complete = match &error {
                    ContainerError::Io(error) => is_gone(error, checkout),
                    ContainerError::TooManyEntries => {
                        tracing::warn!(checkout = %checkout.display(), %error, "Not looked through for repositories");
                        false
                    }
                };
                Self {
                    found: Vec::new(),
                    complete,
                }
            }
        }
    }

    /// The commit of the repository with `origin`, or `None` without one.
    pub(crate) fn observe(&self, origin: &str) -> Option<Observation> {
        match self.clones(origin).as_slice() {
            [] => None,
            [only] => Some(head_of(Path::new(only))),
            several => Some(Err(NotReady::Ambiguous(
                several.iter().map(ToString::to_string).collect(),
            ))),
        }
    }

    fn clones(&self, origin: &str) -> Vec<&str> {
        self.found
            .iter()
            .filter(|found| found.origin.as_str() == origin)
            .map(|found| found.path.as_str())
            .collect()
    }
}

/// Whether the repositories of a project, if any, are inside `checkout`.
pub(crate) fn is_folder(checkout: &Path) -> bool {
    checkout.is_dir() && git::repository_at(checkout).is_err()
}

/// Those of `revisions` that work in `checkout` can read. They are looked for
/// in the repository it is in or, for a folder, in those with one of `origins`,
/// unless it is unclear which is meant.
pub(crate) fn readable<'a>(
    checkout: &Path,
    origins: &[String],
    revisions: &'a [String],
) -> Vec<&'a String> {
    let repositories: Vec<_> = if let Ok(repository) = git::repository_at(checkout) {
        vec![repository]
    } else {
        let here = Repositories::of(checkout);
        origins
            .iter()
            .filter_map(|origin| match here.clones(origin).as_slice() {
                [only] => git::repository(Path::new(only)).ok(),
                _ => None,
            })
            .collect()
    };

    revisions
        .iter()
        .filter(|revision| repositories.iter().any(|it| git::has_commit(it, revision)))
        .collect()
}

/// A declared repository that is here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObservedRepository {
    pub declared: DeclaredRepository,
    pub observation: Observation,
}

impl ObservedRepository {
    pub(crate) fn report(&self) -> Value {
        let ready = match &self.observation {
            Ok(_) => Some(true),
            Err(NotReady::NotConfigured | NotReady::Missing | NotReady::NoCommit) => Some(false),
            Err(NotReady::Ambiguous(_) | NotReady::Unreadable(_)) => None,
        };

        json!({
            "repository_id": self.declared.id,
            "origin": self.declared.origin,
            "ready": ready,
            "revision": self.observation.as_ref().ok(),
        })
    }
}

/// Those of `declared` that are in the checkouts of their projects, and whether
/// the others certainly are not.
pub(crate) fn observe_declared(
    declared: Vec<DeclaredRepository>,
    checkouts: &BTreeMap<String, PathBuf>,
) -> (Vec<ObservedRepository>, bool) {
    let mut by_project = BTreeMap::<String, Vec<DeclaredRepository>>::new();
    for repository in declared {
        by_project
            .entry(repository.project_id.to_string())
            .or_default()
            .push(repository);
    }

    let mut observed = Vec::new();
    let mut complete = true;
    for (project_id, declared) in by_project {
        let Some(checkout) = checkouts.get(&project_id) else {
            continue;
        };
        let repositories = Repositories::of(checkout);
        complete &= repositories.complete;
        observed.extend(declared.into_iter().filter_map(|declared| {
            Some(ObservedRepository {
                observation: repositories.observe(&declared.origin)?,
                declared,
            })
        }));
    }
    (observed, complete)
}

#[cfg(test)]
mod tests;
