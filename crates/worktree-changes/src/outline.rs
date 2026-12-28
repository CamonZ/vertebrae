//! What a captured branch holds, told without a model: its commits, and how
//! much it changes in each area of the code.

use std::collections::BTreeMap;
use std::path::Path;

use crate::capture::Capture;
use crate::comparison::WorktreeChange;
use crate::git::{self, GitError};
use crate::walk;

/// Commits listed at most, the last ones.
const COMMIT_LIMIT: usize = 100;
/// Areas a change is split into at most, unless the repository's own
/// directories are more.
const AREA_LIMIT: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct Outline {
    /// The branch's own, oldest first, merges left out.
    pub commits: Vec<OutlineCommit>,
    /// Older ones that `commits` does not list.
    pub commits_left_out: u32,
    pub size: ChangeSize,
    /// The size by directory, the most changed first. Each file is in one.
    pub areas: Vec<ChangeArea>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct OutlineCommit {
    pub id: String,
    pub subject: String,
    /// The message under the subject; empty when there is none.
    pub body: String,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
pub struct ChangeSize {
    pub files: u32,
    pub chunks: u32,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct ChangeArea {
    /// A directory; empty for files at the top of the repository.
    pub path: String,
    pub size: ChangeSize,
}

impl ChangeSize {
    fn of(file: &WorktreeChange) -> Self {
        Self {
            files: 1,
            chunks: u32::try_from(walk::steps(file).len()).unwrap_or(u32::MAX),
            additions: file.totals.additions,
            deletions: file.totals.deletions,
        }
    }

    fn lines(&self) -> u32 {
        self.additions.saturating_add(self.deletions)
    }
}

impl std::iter::Sum for ChangeSize {
    fn sum<I: Iterator<Item = Self>>(sizes: I) -> Self {
        sizes.fold(Self::default(), |all, one| Self {
            files: all.files.saturating_add(one.files),
            chunks: all.chunks.saturating_add(one.chunks),
            additions: all.additions.saturating_add(one.additions),
            deletions: all.deletions.saturating_add(one.deletions),
        })
    }
}

/// The outline of a capture whose changes are `files`.
pub fn outline(
    root: &Path,
    capture: &Capture,
    files: &[WorktreeChange],
) -> Result<Outline, GitError> {
    let (commits, commits_left_out) = commits(root, capture)?;
    let sized: Vec<(&str, ChangeSize)> = files
        .iter()
        .map(|file| (file.path.as_str(), ChangeSize::of(file)))
        .collect();

    Ok(Outline {
        commits,
        commits_left_out,
        size: sized.iter().map(|(_, size)| *size).sum(),
        areas: areas(&sized),
    })
}

fn commits(root: &Path, capture: &Capture) -> Result<(Vec<OutlineCommit>, u32), GitError> {
    let repo = git::repository(root)?;
    let mut walk = repo.revwalk()?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL)?;
    walk.push(git2::Oid::from_str(&capture.head)?)?;
    walk.hide(git2::Oid::from_str(&capture.merge_base)?)?;

    let mut commits = Vec::new();
    let mut left_out = 0_u32;
    for id in walk {
        let commit = repo.find_commit(id?)?;
        if commit.parent_count() > 1 {
            continue;
        }
        if commits.len() == COMMIT_LIMIT {
            left_out = left_out.saturating_add(1);
            continue;
        }
        let message = String::from_utf8_lossy(commit.message_bytes());
        let (subject, body) = split(&message);
        commits.push(OutlineCommit {
            id: commit.id().to_string(),
            subject,
            body,
        });
    }
    commits.reverse();

    Ok((commits, left_out))
}

/// Git's subject is every line up to the first blank one.
fn split(message: &str) -> (String, String) {
    let mut lines = message.trim().lines();
    let subject: Vec<&str> = lines
        .by_ref()
        .take_while(|line| !line.trim().is_empty())
        .map(str::trim)
        .collect();
    let body: Vec<&str> = lines.collect();

    (subject.join(" "), body.join("\n").trim().to_owned())
}

/// The changed files by directory. The most changed directory is split into
/// the ones in it for as long as few enough remain. One with changed files of
/// its own stays whole, so that no area holds another.
fn areas(files: &[(&str, ChangeSize)]) -> Vec<ChangeArea> {
    let mut whole: Vec<Group<'_>> = Vec::new();
    let mut open: Vec<Group<'_>> = Vec::new();
    // The top is always split: it is not an area of the code.
    for (path, files) in below("", files) {
        if path.is_empty() {
            whole.push((path, files));
        } else {
            open.push((path, files));
        }
    }

    while let Some(at) = most_changed(&open) {
        let (path, files) = open.swap_remove(at);
        let parts = below(&path, &files);
        let is_split = !parts.contains_key(&path)
            && whole.len() + open.len() + parts.len()
                <= AREA_LIMIT.max(whole.len() + open.len() + 1);
        if is_split {
            open.extend(parts);
        } else {
            whole.push((path, files));
        }
    }

    let mut areas: Vec<ChangeArea> = whole
        .into_iter()
        .map(|(path, files)| ChangeArea {
            path,
            size: files.iter().map(|(_, size)| *size).sum(),
        })
        .collect();
    areas.sort_by(|a, b| (b.size.lines(), &a.path).cmp(&(a.size.lines(), &b.path)));
    areas
}

/// A directory and the changed files under it.
type Group<'a> = (String, Vec<(&'a str, ChangeSize)>);

fn most_changed(groups: &[Group<'_>]) -> Option<usize> {
    let lines = |(_, files): &Group<'_>| -> u32 {
        files
            .iter()
            .map(|(_, size)| *size)
            .sum::<ChangeSize>()
            .lines()
    };

    (0..groups.len()).max_by_key(|&at| lines(&groups[at]))
}

/// The files under `directory` by the directory in it that holds them; those
/// directly in it are under its own name.
fn below<'a>(
    directory: &str,
    files: &[(&'a str, ChangeSize)],
) -> BTreeMap<String, Vec<(&'a str, ChangeSize)>> {
    let start = match directory {
        "" => 0,
        _ => directory.len() + 1,
    };
    let mut parts: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for &(path, size) in files {
        let part = match path[start..].find('/') {
            Some(end) => &path[..start + end],
            None => directory,
        };
        parts.entry(part.to_owned()).or_default().push((path, size));
    }

    parts
}

#[cfg(test)]
mod tests;
