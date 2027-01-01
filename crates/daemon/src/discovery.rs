//! The checkouts under the configured roots, and the inventory that tells
//! Sacrum which projects have one here.
//!
//! Looking only reads directories and Git settings. Paths and remotes never
//! leave this machine: the inventory names projects by ID.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_project_registry::{FoundCheckout, RepositoryOrigin, Scan};
use vertebrae_worktree_changes::integration::remote_url;

pub(crate) const OPEN_EVENT: &str = "inventory_open";
pub(crate) const INVENTORY_EVENT: &str = "checkout_inventory";

const VERSION: u32 = 1;
/// The most checkouts Sacrum takes in one snapshot.
const MAX_CHECKOUTS: usize = 500;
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
fn is_gone(error: &std::io::Error, directory: &Path) -> bool {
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
fn identify(checkout: &Path) -> Option<FoundCheckout> {
    let origin = RepositoryOrigin::from_remote(&remote_url(checkout).ok()?)?;
    let path = checkout.to_str()?.to_owned();

    Some(FoundCheckout { path, origin })
}

/// The projects with a checkout here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub(crate) project_ids: BTreeSet<String>,
    /// Whether the other projects have none.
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
        let parts: Vec<&[Value]> = match checkouts.as_slice() {
            [] => vec![&[]],
            some => some.chunks(MAX_CHECKOUTS).collect(),
        };
        let complete = self.complete && parts.len() == 1;

        (sequence..)
            .zip(parts)
            .map(|(sequence, checkouts)| {
                json!({
                    "version": VERSION,
                    "generation": generation,
                    "sequence": sequence,
                    "complete": complete,
                    "checkouts": checkouts,
                })
            })
            .collect()
    }
}

/// The generation Sacrum opened, and the last sequence used in it.
pub(crate) fn parse_opened(response: &Value) -> Result<(String, u32), serde_json::Error> {
    #[derive(Deserialize)]
    struct Opened {
        version: u32,
        generation: String,
        sequence: u32,
    }

    let opened = Opened::deserialize(response)?;
    if opened.version != VERSION {
        return Err(serde::de::Error::custom("unknown inventory version"));
    }
    Ok((opened.generation, opened.sequence))
}

#[cfg(test)]
mod tests;
