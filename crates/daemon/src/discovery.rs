//! The checkouts under the configured roots, and the inventory that tells
//! Sacrum which projects have one here.
//!
//! Looking only reads directories and Git settings. Paths never leave this
//! machine: the inventory names projects by ID, and repositories that their
//! owner declared by ID and origin.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_project_registry::{FoundCheckout, RepositoryOrigin, Scan};
use vertebrae_worktree_changes::integration::remote_url;

use crate::repositories::ObservedRepository;

pub(crate) const OPEN_EVENT: &str = "inventory_open";
pub(crate) const INVENTORY_EVENT: &str = "checkout_inventory";

/// The format of the answer to `OPEN_EVENT`, and of snapshots without
/// repositories.
const VERSION: u32 = 1;
const VERSION_WITH_REPOSITORIES: u32 = 2;
/// The most projects, and the most repositories, Sacrum takes in one snapshot.
const MAX_LISTED: usize = 500;
/// How long what is said about repositories counts. A new round starts within
/// 90 seconds, so this outlasts one that fails.
const REPOSITORY_TTL_SECONDS: u32 = 180;
/// A root that holds more than this is not looked through to its end.
pub(crate) const MAX_DIRECTORIES: usize = 20_000;

/// Look for main checkouts under `roots`, at `known` ones first, in at most
/// `limit` directories.
///
/// Hidden directories, symbolic links, and whatever is inside a repository are
/// left out. So are linked worktrees, which belong to a checkout of their own.
pub(crate) fn scan(roots: BTreeSet<PathBuf>, known: Vec<PathBuf>, limit: usize) -> Scan {
    let mut checkouts = Vec::new();
    let mut complete = true;
    let mut seen = HashSet::new();
    let mut waiting: VecDeque<PathBuf> = known
        .into_iter()
        .filter(|path| roots.iter().any(|root| path.starts_with(root)))
        .chain(roots.iter().cloned())
        .filter(|path| is_still_itself(path, &mut complete))
        .collect();

    while let Some(directory) = waiting.pop_front() {
        if !seen.insert(directory.clone()) {
            continue;
        }
        if seen.len() > limit {
            tracing::warn!(limit, "Too many directories under the checkout roots");
            complete = false;
            break;
        }

        match look_at(&directory) {
            Ok(Entry::Checkout) => checkouts.extend(identify(&directory)),
            Ok(Entry::PartOfAnother) => {}
            Ok(Entry::Directories(inside)) => waiting.extend(inside),
            Err(error) => complete &= is_gone(&error, &directory),
        }
    }

    Scan {
        roots,
        checkouts,
        complete,
    }
}

/// Whether `path` is where it says, and not behind a link to somewhere else.
fn is_still_itself(path: &Path, complete: &mut bool) -> bool {
    match path.canonicalize() {
        Ok(actual) => actual == path,
        Err(error) => {
            *complete &= is_gone(&error, path);
            false
        }
    }
}

/// What is gone holds no checkout. What cannot be read might.
pub(crate) fn is_gone(error: &std::io::Error, directory: &Path) -> bool {
    let gone = matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
    if !gone {
        tracing::warn!(directory = %directory.display(), %error, "Not looked through for checkouts");
    }
    gone
}

enum Entry {
    Checkout,
    /// A linked worktree or a submodule.
    PartOfAnother,
    Directories(Vec<PathBuf>),
}

fn look_at(directory: &Path) -> std::io::Result<Entry> {
    match directory.join(".git").symlink_metadata() {
        Ok(git) if git.is_dir() => return Ok(Entry::Checkout),
        Ok(_) => return Ok(Entry::PartOfAnother),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let mut inside = Vec::new();
    for entry in directory.read_dir()? {
        let entry = entry?;
        let is_hidden = entry.file_name().as_encoded_bytes().starts_with(b".");
        if !is_hidden && entry.file_type()?.is_dir() {
            inside.push(entry.path());
        }
    }
    inside.sort();
    Ok(Entry::Directories(inside))
}

/// `None` for a checkout that has no remote to recognize it by.
pub(crate) fn identify(checkout: &Path) -> Option<FoundCheckout> {
    let origin = RepositoryOrigin::from_remote(&remote_url(checkout).ok()?)?;
    let path = checkout.to_str()?.to_owned();

    Some(FoundCheckout { path, origin })
}

/// The projects with a checkout here, and their declared repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub(crate) project_ids: BTreeSet<String>,
    /// `None` for a Sacrum that takes only projects.
    pub(crate) repositories: Option<Vec<ObservedRepository>>,
    /// Whether all others are not here.
    pub(crate) complete: bool,
}

impl Inventory {
    /// The snapshots that say so, numbered from `sequence` on. One that has to
    /// be split only adds to what Sacrum knows.
    pub(crate) fn snapshots(&self, generation: &str, sequence: u32) -> Vec<Value> {
        let checkouts: Vec<Value> = self
            .project_ids
            .iter()
            .map(|id| json!({ "project_id": id }))
            .collect();
        let repositories: Option<Vec<Value>> = self
            .repositories
            .as_ref()
            .map(|observed| observed.iter().map(ObservedRepository::report).collect());

        let listed = repositories.as_ref().map_or(0, Vec::len);
        let parts = checkouts.len().max(listed).div_ceil(MAX_LISTED).max(1);
        let complete = self.complete && parts == 1;

        (sequence..)
            .zip(0..parts)
            .map(|(sequence, part)| {
                let mut snapshot = json!({
                    "version": VERSION,
                    "generation": generation,
                    "sequence": sequence,
                    "complete": complete,
                    "checkouts": nth_part(&checkouts, part),
                });
                if let Some(repositories) = &repositories {
                    snapshot["version"] = json!(VERSION_WITH_REPOSITORIES);
                    snapshot["ttl_seconds"] = json!(REPOSITORY_TTL_SECONDS);
                    snapshot["repositories"] = json!(nth_part(repositories, part));
                }
                snapshot
            })
            .collect()
    }
}

fn nth_part(listed: &[Value], part: usize) -> &[Value] {
    listed.chunks(MAX_LISTED).nth(part).unwrap_or_default()
}

/// The inventory Sacrum opened.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Opened {
    pub generation: String,
    /// The last sequence used in it.
    pub sequence: u32,
    pub takes_repositories: bool,
}

pub(crate) fn parse_opened(response: &Value) -> Result<Opened, serde_json::Error> {
    #[derive(Deserialize)]
    struct Response {
        version: u32,
        /// Missing from a Sacrum that only knows the first.
        #[serde(default)]
        versions: Vec<u32>,
        generation: String,
        sequence: u32,
    }

    let opened = Response::deserialize(response)?;
    if opened.version != VERSION {
        return Err(serde::de::Error::custom("unknown inventory version"));
    }
    Ok(Opened {
        generation: opened.generation,
        sequence: opened.sequence,
        takes_repositories: opened.versions.contains(&VERSION_WITH_REPOSITORIES),
    })
}

#[cfg(test)]
mod tests;
