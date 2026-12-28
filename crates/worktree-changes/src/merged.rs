//! Whether a branch was merged into its base, and what it changed when it
//! was. Worked out from the commits here; no remote is asked.
//!
//! Once a merge puts a branch into its base, the two have nothing between
//! them. What the branch changed is then read from the merge base there was
//! just before.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use git2::{Commit, ErrorCode, Oid, Repository, Sort};

use crate::capture::{self, Capture};
use crate::git::{self, GitError};

/// Commits of the base looked at for a squashed or rebased branch.
const BASE_LIMIT: usize = 2_000;

/// A branch as it was merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// The branch's last commit that was merged.
    pub head: String,
    /// What `head` is compared with to show what was merged.
    pub merge_base: String,
    /// The base's commit that brought it in, where Git alone tells.
    pub commit: Option<String>,
    /// In seconds since the epoch, if known.
    pub at: Option<i64>,
}

impl Merge {
    /// Everything that was merged, and nothing since.
    pub fn capture(&self) -> Capture {
        Capture {
            merge_base: self.merge_base.clone(),
            head: self.head.clone(),
            snapshot: None,
            omitted: Vec::new(),
        }
    }
}

/// What is known of a branch from before it is read again.
#[derive(Debug, Clone, Copy, Default)]
pub struct Before<'a> {
    pub merge: Option<&'a Merge>,
    /// The last capture shown.
    pub shown: Option<&'a Capture>,
    /// The last capture with commits of the branch's own.
    pub own: Option<&'a Capture>,
}

/// A branch, and the last merge of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// `None` when what was shown before still holds.
    pub capture: Option<Capture>,
    pub merge: Option<Merge>,
}

/// A merge a pull request tells of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    pub head: String,
    /// The commit its base had.
    pub base: String,
    pub at: Option<i64>,
}

/// Where a commit is, seen from the base.
#[derive(Debug, PartialEq, Eq)]
enum Landing {
    Merged(Merge),
    /// One of the base's own line of commits: a branch without any commit,
    /// or one the base was moved forward to.
    Within,
    Apart,
}

/// Capture `branch` against `base` as [`capture::capture`] does, but a merged
/// branch as it was merged. Commits made since the merge are compared with
/// what was merged. A branch that is gone is read from what is known of it.
pub fn read(
    root: &Path,
    worktree: Option<&Path>,
    branch: &str,
    base: &str,
    before: Before<'_>,
) -> Result<Reading, GitError> {
    let repo = git::repository(root)?;
    let base_tip = repo.find_reference(base)?.peel_to_commit()?.id();
    let known = match before.merge {
        Some(merge) if still_merged(&repo, merge, base_tip)? => Some(merge),
        _ => None,
    };
    let base = Base {
        repo: &repo,
        name: base,
        tip: base_tip,
    };

    if branch_tip(&repo, branch)?.is_none() {
        return base.without_branch(known, before);
    }

    let mut now = capture::capture(root, worktree, branch, base.name)?;
    if let Some(known) = known.filter(|known| known.head == now.head) {
        now.merge_base.clone_from(&known.merge_base);
        return Ok(Reading {
            capture: Some(now),
            merge: Some(known.clone()),
        });
    }

    let merge = match base.landing(oid(&now.head)?)? {
        Landing::Merged(merge) => {
            now.merge_base = since(&repo, known, &now.head, merge.merge_base)?;
            Some(Merge {
                merge_base: now.merge_base.clone(),
                ..merge
            })
        }
        Landing::Apart => {
            now.merge_base = since(&repo, known, &now.head, now.merge_base)?;
            known.cloned()
        }
        Landing::Within => {
            let merge = base.earlier(known, before)?;
            let has_uncommitted = now.snapshot.is_some() || !now.omitted.is_empty();
            match &merge {
                Some(merge) if merge.head == now.head => {
                    now.merge_base.clone_from(&merge.merge_base);
                }
                Some(merge) if !has_uncommitted && repo.find_commit(oid(&merge.head)?).is_ok() => {
                    now = merge.capture();
                }
                _ => {}
            }
            merge
        }
    };

    Ok(Reading {
        capture: Some(now),
        merge,
    })
}

/// The merge `told` tells of, as it concerns `branch`. `None` when it does not,
/// when a later one is `known`, or when its commits are not all here.
pub fn heard(
    root: &Path,
    branch: &str,
    base: &str,
    told: &Told,
    known: Option<&Merge>,
) -> Result<Option<Merge>, GitError> {
    let repo = git::repository(root)?;
    let head = oid(&told.head)?;
    if repo.find_commit(head).is_err() {
        return Ok(None);
    }
    if let Some(known) = known.filter(|known| known.head != told.head) {
        if reaches(&repo, oid(&known.head)?, head)? {
            return Ok(None);
        }
    }
    let base = Base {
        repo: &repo,
        name: base,
        tip: repo.find_reference(base)?.peel_to_commit()?.id(),
    };
    let whole = || base.told(head, told);
    let Some(own) = branch_tip(&repo, branch)? else {
        return whole();
    };
    if reaches(&repo, own, head)? {
        return whole();
    }

    match base.landing(own)? {
        // The branch has nothing of its own here; the pull request had.
        Landing::Within => whole(),
        // It was pushed to from elsewhere before the merge.
        Landing::Merged(_) | Landing::Apart if reaches(&repo, head, own)? => base.told(own, told),
        Landing::Merged(_) | Landing::Apart => Ok(None),
    }
}

/// The merge of a commit no branch is at, if Git alone tells of one.
pub fn landed(root: &Path, commit: &str, base: &str) -> Result<Option<Merge>, GitError> {
    let repo = git::repository(root)?;
    let base = Base {
        repo: &repo,
        name: base,
        tip: repo.find_reference(base)?.peel_to_commit()?.id(),
    };

    Ok(match base.landing(oid(commit)?)? {
        Landing::Merged(merge) => Some(merge),
        Landing::Within | Landing::Apart => None,
    })
}

/// Whether `commit` is in the repository, with a full ID.
pub fn has_commit(root: &Path, commit: &str) -> Result<bool, GitError> {
    Ok(git::repository(root)?.find_commit(oid(commit)?).is_ok())
}

struct Base<'a> {
    repo: &'a Repository,
    name: &'a str,
    tip: Oid,
}

impl Base<'_> {
    /// What is left of a branch that is gone.
    fn without_branch(
        &self,
        known: Option<&Merge>,
        before: Before<'_>,
    ) -> Result<Reading, GitError> {
        let Some(merge) = self.earlier(known, before)? else {
            return Ok(Reading {
                capture: None,
                merge: None,
            });
        };
        let merged = oid(&merge.head)?;
        // It may show more than was merged, such as uncommitted work.
        let kept = match before.shown {
            Some(shown) if shown.tip() != shown.merge_base => {
                reaches(self.repo, oid(&shown.head)?, merged)?
            }
            _ => false,
        };
        let can_show = !kept && self.repo.find_commit(merged).is_ok();

        Ok(Reading {
            capture: can_show.then(|| merge.capture()),
            merge: Some(merge),
        })
    }

    /// The merge of what a branch held before, when now it holds nothing.
    fn earlier(
        &self,
        known: Option<&Merge>,
        before: Before<'_>,
    ) -> Result<Option<Merge>, GitError> {
        if known.is_some() {
            return Ok(known.cloned());
        }

        for held in [before.own, before.shown].into_iter().flatten() {
            let head = oid(&held.head)?;
            if self.repo.find_commit(head).is_err() {
                continue;
            }
            match self.landing(head)? {
                Landing::Merged(merge) => return Ok(Some(merge)),
                // It had commits the base did not: the base moved onto them.
                Landing::Within if held.merge_base != held.head => {
                    return Ok(Some(Merge {
                        head: held.head.clone(),
                        merge_base: held.merge_base.clone(),
                        commit: Some(held.head.clone()),
                        at: self.moved_onto(head)?,
                    }));
                }
                Landing::Within | Landing::Apart => {}
            }
        }

        Ok(None)
    }

    /// The merge of `head` a pull request tells of.
    fn told(&self, head: Oid, told: &Told) -> Result<Option<Merge>, GitError> {
        let (merge_base, commit, at) = match self.landing(head)? {
            Landing::Merged(merge) => (Some(merge.merge_base), merge.commit, merge.at),
            Landing::Apart => (self.fork(self.tip, head)?.map(text), None, None),
            Landing::Within => {
                let was = oid(&told.base)?;
                let fork = match self.repo.find_commit(was) {
                    Ok(_) => self.fork(was, head)?,
                    Err(_) => None,
                };
                (fork.filter(|fork| *fork != head).map(text), None, None)
            }
        };

        Ok(merge_base.map(|merge_base| Merge {
            head: text(head),
            merge_base,
            commit,
            at: told.at.or(at),
        }))
    }

    fn landing(&self, head: Oid) -> Result<Landing, GitError> {
        if reaches(self.repo, self.tip, head)? {
            return self.merge_commit(head);
        }

        Ok(match self.rewritten(head)? {
            Some(merge) => Landing::Merged(merge),
            None => Landing::Apart,
        })
    }

    /// The first commit on the base's own line that has `head`, which the base
    /// does.
    fn merge_commit(&self, head: Oid) -> Result<Landing, GitError> {
        // Newest first: those with `head`, then those without it.
        let line = self.line_since(head, usize::MAX)?;
        let (mut has, mut lacks) = (0, line.len());
        while has < lacks {
            let middle = has + (lacks - has) / 2;
            match reaches(self.repo, line[middle], head)? {
                true => has = middle + 1,
                false => lacks = middle,
            }
        }
        let Some(first) = has.checked_sub(1) else {
            return Ok(Landing::Within);
        };
        let merge = self.repo.find_commit(line[first])?;
        let before = merge.parent_id(0)?;
        if before == head {
            return Ok(Landing::Within);
        }

        Ok(match self.fork(before, head)? {
            Some(fork) => Landing::Merged(landed_in(&merge, head, fork)),
            None => Landing::Within,
        })
    }

    /// The commit that brought `head` in squashed or rebased: the base is
    /// then as merging `head` into the commit before would have made it.
    fn rewritten(&self, head: Oid) -> Result<Option<Merge>, GitError> {
        let Some(fork) = self.fork(self.tip, head)? else {
            return Ok(None);
        };
        let (branch, old) = (self.repo.find_commit(head)?, self.repo.find_commit(fork)?);
        let paths = self.changed(&old, &branch)?;
        if paths.is_empty() {
            return Ok(None);
        }

        let line = self.line_since(head, BASE_LIMIT)?;
        // One commit when squashed, one for each of the branch's when rebased.
        let made: BTreeSet<usize> = [1, self.own_commits(head)?].into();
        for (index, id) in line.iter().enumerate() {
            let landed = self.repo.find_commit(*id)?;
            // The base had this before the branch was finished.
            if landed.time().seconds() < branch.time().seconds() {
                break;
            }
            for count in &made {
                let Some(before) = self.before(&line, index, *count)? else {
                    continue;
                };
                let changed = self.changed(&before, &landed)?;
                if changed.is_empty() || !changed.is_subset(&paths) {
                    continue;
                }
                if self.makes(&old, &before, &branch, &landed)? {
                    return Ok(Some(landed_in(&landed, head, fork)));
                }
            }
        }

        Ok(None)
    }

    /// The commit `count` before the one at `index` of `line`.
    fn before(
        &self,
        line: &[Oid],
        index: usize,
        count: usize,
    ) -> Result<Option<Commit<'_>>, GitError> {
        let Some(last) = (index + count).checked_sub(1).and_then(|at| line.get(at)) else {
            return Ok(None);
        };

        optional(self.repo.find_commit(*last)?.parent(0))
    }

    /// Whether merging `branch` into `before` gives what `landed` holds.
    fn makes(
        &self,
        fork: &Commit<'_>,
        before: &Commit<'_>,
        branch: &Commit<'_>,
        landed: &Commit<'_>,
    ) -> Result<bool, GitError> {
        let merged =
            self.repo
                .merge_trees(&fork.tree()?, &before.tree()?, &branch.tree()?, None)?;
        if merged.has_conflicts() {
            return Ok(false);
        }
        let differs = self
            .repo
            .diff_tree_to_index(Some(&landed.tree()?), Some(&merged), None)?;

        Ok(differs.deltas().len() == 0)
    }

    /// The base's own line of commits that `head` does not have, newest first.
    fn line_since(&self, head: Oid, limit: usize) -> Result<Vec<Oid>, GitError> {
        let mut walk = self.repo.revwalk()?;
        walk.set_sorting(Sort::TOPOLOGICAL)?;
        walk.simplify_first_parent()?;
        walk.push(self.tip)?;
        walk.hide(head)?;

        Ok(walk.take(limit).collect::<Result<_, _>>()?)
    }

    /// How many of `head`'s commits, merges aside, the base does not have.
    fn own_commits(&self, head: Oid) -> Result<usize, GitError> {
        let mut walk = self.repo.revwalk()?;
        walk.push(head)?;
        walk.hide(self.tip)?;

        let mut own = 0;
        for id in walk {
            own += usize::from(self.repo.find_commit(id?)?.parent_count() < 2);
        }

        Ok(own)
    }

    fn changed(&self, from: &Commit<'_>, to: &Commit<'_>) -> Result<HashSet<Vec<u8>>, GitError> {
        let diff = self
            .repo
            .diff_tree_to_tree(Some(&from.tree()?), Some(&to.tree()?), None)?;

        Ok(diff
            .deltas()
            .filter_map(|delta| Some(delta.new_file().path_bytes()?.to_vec()))
            .collect())
    }

    fn fork(&self, one: Oid, other: Oid) -> Result<Option<Oid>, GitError> {
        optional(self.repo.merge_base(one, other))
    }

    /// When the base last moved onto a commit that has `head`, as far as
    /// this repository noted.
    fn moved_onto(&self, head: Oid) -> Result<Option<i64>, GitError> {
        let Ok(log) = self.repo.reflog(self.name) else {
            return Ok(None);
        };

        for entry in log.iter() {
            let (old, new) = (entry.id_old(), entry.id_new());
            // Entries outlive the commits they name.
            if self.repo.find_commit(new).is_err() || !reaches(self.repo, new, head)? {
                return Ok(None);
            }
            if self.repo.find_commit(old).is_ok() && !reaches(self.repo, old, head)? {
                return Ok(Some(entry.committer().when().seconds()));
            }
        }

        Ok(None)
    }
}

fn landed_in(commit: &Commit<'_>, head: Oid, fork: Oid) -> Merge {
    Merge {
        head: text(head),
        merge_base: text(fork),
        commit: Some(text(commit.id())),
        at: Some(commit.time().seconds()),
    }
}

/// Where to compare `head` from: the last merge of the branch, if `head` was
/// made on top of it and the base alone would go back further.
fn since(
    repo: &Repository,
    known: Option<&Merge>,
    head: &str,
    merge_base: String,
) -> Result<String, GitError> {
    let Some(known) = known else {
        return Ok(merge_base);
    };
    let merged = oid(&known.head)?;
    let is_newer = repo.find_commit(merged).is_ok()
        && reaches(repo, oid(head)?, merged)?
        && reaches(repo, merged, oid(&merge_base)?)?;

    Ok(if is_newer {
        known.head.clone()
    } else {
        merge_base
    })
}

/// A local merge can be taken back.
fn still_merged(repo: &Repository, merge: &Merge, base: Oid) -> Result<bool, GitError> {
    let Some(commit) = &merge.commit else {
        return Ok(true);
    };
    let commit = oid(commit)?;

    Ok(repo.find_commit(commit).is_ok() && reaches(repo, base, commit)?)
}

/// Whether `commit` is `ancestor` or has it. One that is not here has none.
fn reaches(repo: &Repository, commit: Oid, ancestor: Oid) -> Result<bool, GitError> {
    if commit == ancestor {
        return Ok(true);
    }

    Ok(optional(repo.graph_descendant_of(commit, ancestor))?.unwrap_or(false))
}

fn branch_tip(repo: &Repository, branch: &str) -> Result<Option<Oid>, GitError> {
    match optional(repo.find_reference(&format!("refs/heads/{branch}")))? {
        Some(reference) => Ok(Some(reference.peel_to_commit()?.id())),
        None => Ok(None),
    }
}

fn optional<T>(found: Result<T, git2::Error>) -> Result<Option<T>, GitError> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn oid(id: &str) -> Result<Oid, GitError> {
    if id.len() != 40 {
        return Err(GitError::Malformed(format!("{id:?} is not a commit ID")));
    }

    Ok(Oid::from_str(id)?)
}

fn text(id: Oid) -> String {
    id.to_string()
}

#[cfg(test)]
mod tests;
