//! Which of the checkouts found on this machine belongs to which project.
//!
//! A checkout is associated only when its origin is that of exactly one project
//! of the account and no other checkout has it. What the user registered or
//! removed is never decided again here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use vertebrae_sacrum_client::{ProjectOrigin, ProjectSection, Projects};

use crate::{Checkouts, RepositoryOrigin};

/// What a look through the configured roots found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    /// The roots that were configured when it started.
    pub roots: BTreeSet<PathBuf>,
    pub checkouts: Vec<FoundCheckout>,
    /// Whether everything under the roots was seen.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundCheckout {
    pub path: String,
    pub origin: RepositoryOrigin,
}

/// Why checkouts of an authorized origin were not associated. The user can
/// still register one of them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unmatched {
    #[error("one origin has projects {projects:?} and checkouts {paths:?}")]
    Ambiguous {
        projects: Vec<String>,
        paths: Vec<String>,
    },
    #[error("another project has the slug {slug:?} too, so {path:?} is not used")]
    SlugTaken { slug: String, path: String },
}

/// What came of a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    /// The roots changed meanwhile, so nothing was decided.
    RootsChanged,
    Decided {
        /// Whether other checkouts are discovered than before.
        changed: bool,
        unmatched: Vec<Unmatched>,
    },
}

pub(crate) fn is_under(path: &str, roots: &BTreeSet<PathBuf>) -> bool {
    roots.iter().any(|root| Path::new(path).starts_with(root))
}

/// The checkouts to keep as discovered, in place of `known.discovered`.
pub(crate) fn associate(
    authorized: &[ProjectOrigin],
    scan: &Scan,
    known: &Checkouts,
    removed: &BTreeSet<String>,
) -> (Projects, Vec<Unmatched>) {
    let mut projects = BTreeMap::<&str, Vec<&ProjectOrigin>>::new();
    for project in authorized {
        if let Some(origin) = &project.origin {
            projects.entry(origin).or_default().push(project);
        }
    }
    let mut checkouts = BTreeMap::<&str, Vec<&str>>::new();
    for found in &scan.checkouts {
        checkouts
            .entry(found.origin.as_str())
            .or_default()
            .push(&found.path);
    }

    let registered = || known.registered.values();
    let is_settled = |project: &ProjectOrigin| {
        removed.contains(&project.id) || registered().any(|checkout| checkout.id == project.id)
    };

    let mut discovered = Projects::new();
    let mut unmatched = Vec::new();
    for (origin, projects) in projects {
        let Some(paths) = checkouts.get(origin) else {
            continue;
        };
        if projects.iter().all(|project| is_settled(project)) {
            continue;
        }
        let ([project], [path]) = (projects.as_slice(), paths.as_slice()) else {
            unmatched.push(Unmatched::Ambiguous {
                projects: projects
                    .iter()
                    .map(|project| project.slug.clone())
                    .collect(),
                paths: paths.iter().map(ToString::to_string).collect(),
            });
            continue;
        };
        if registered().any(|checkout| checkout.path == *path) {
            continue;
        }

        let slug = &project.slug;
        let namesakes = authorized.iter().filter(|other| other.slug == *slug);
        if known.registered.contains_key(slug) || namesakes.count() > 1 {
            unmatched.push(Unmatched::SlugTaken {
                slug: slug.clone(),
                path: (*path).to_owned(),
            });
            continue;
        }
        let checkout = ProjectSection {
            id: project.id.clone(),
            path: (*path).to_owned(),
        };
        discovered.insert(slug.clone(), checkout);
    }

    // What was not seen could be another checkout of the same origin.
    if !scan.complete {
        discovered.retain(|_, checkout| known.discovered.values().any(|kept| kept == checkout));
    }
    (discovered, unmatched)
}
