//! Where a repository's branches are checked out, and what their names
//! resolve to. Reads only.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::comparison::default_base_ref;
use crate::git::{self, GitError};

/// Where a branch is checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub path: PathBuf,
    /// The repository's main checkout, which is not a worktree to remove.
    pub main: bool,
    /// A rebase of the branch is under way: its files are not its own yet.
    pub rebasing: bool,
}

/// Every branch checked out in a repository.
#[derive(Debug, Default)]
pub struct Checkouts {
    by_branch: HashMap<String, Checkout>,
    missing: HashSet<String>,
}

impl Checkouts {
    /// Read them from the main checkout at `main`. A worktree that cannot be
    /// read is left out.
    pub fn read(main: &Path) -> Result<Self, GitError> {
        let repo = git::repository(main)?;
        let mut checkouts = Self::default();

        for (index, root) in git::worktree_roots(&repo)?.into_iter().enumerate() {
            let Ok(worktree) = git::repository(&root) else {
                continue;
            };
            let Ok(on) = git::branch_in(&worktree) else {
                continue;
            };
            let rebasing = on.is_none();
            if let Some(branch) = on.or_else(|| rebased_branch(worktree.path())) {
                checkouts
                    .by_branch
                    .entry(branch)
                    .or_insert_with(|| Checkout {
                        path: root.canonicalize().unwrap_or(root),
                        main: index == 0,
                        rebasing,
                    });
            }
        }
        checkouts.missing = missing_branches(&repo)?;

        Ok(checkouts)
    }

    pub fn of(&self, branch: &str) -> Option<&Checkout> {
        self.by_branch.get(branch)
    }

    /// The branch checked out at `root`, a canonical path.
    pub fn at(&self, root: &Path) -> Option<&str> {
        self.by_branch
            .iter()
            .find(|(_, checkout)| checkout.path == root)
            .map(|(branch, _)| branch.as_str())
    }

    /// Whether a registered worktree of `branch` has lost its directory.
    pub fn is_missing(&self, branch: &str) -> bool {
        self.missing.contains(branch)
    }
}

/// The branch a rebase in `git_dir` will move when it is done.
fn rebased_branch(git_dir: &Path) -> Option<String> {
    ["rebase-merge/head-name", "rebase-apply/head-name"]
        .iter()
        .find_map(|file| std::fs::read_to_string(git_dir.join(file)).ok())
        .and_then(|name| Some(name.trim().strip_prefix("refs/heads/")?.to_owned()))
}

fn missing_branches(repo: &git2::Repository) -> Result<HashSet<String>, GitError> {
    let mut missing = HashSet::new();

    for name in repo.worktrees()?.iter().flatten().flatten() {
        if repo.find_worktree(name)?.path().exists() {
            continue;
        }
        let head = repo.commondir().join("worktrees").join(name).join("HEAD");
        let branch = std::fs::read_to_string(head)
            .ok()
            .and_then(|head| Some(head.trim().strip_prefix("ref: refs/heads/")?.to_owned()));
        missing.extend(branch);
    }

    Ok(missing)
}

pub fn is_branch_name(name: &str) -> bool {
    git2::Branch::name_is_valid(name).unwrap_or(false)
}

/// Where a branch exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchSources {
    pub local: bool,
    pub remotes: Vec<String>,
    /// Those of `remotes` the branch was already fetched from.
    pub fetched: Vec<String>,
}

pub fn branch_sources(root: &Path, branch: &str) -> Result<BranchSources, GitError> {
    let repo = git::repository(root)?;
    let exists = |name: &str| repo.find_reference(name).is_ok();
    let remotes: Vec<String> = repo
        .remotes()?
        .iter()
        .flatten()
        .flatten()
        .map(str::to_owned)
        .collect();

    Ok(BranchSources {
        local: exists(&format!("refs/heads/{branch}")),
        fetched: remotes
            .iter()
            .filter(|remote| exists(&format!("refs/remotes/{remote}/{branch}")))
            .cloned()
            .collect(),
        remotes,
    })
}

/// The full name of the ref `name` is short for, or of the repository's
/// default base. `None` when there is no such ref.
pub fn base_ref(root: &Path, name: Option<&str>) -> Result<Option<String>, GitError> {
    let repo = git::repository(root)?;
    let Some(name) = name else {
        return default_base_ref(&repo);
    };

    let found = match repo.resolve_reference_from_short_name(name) {
        Ok(reference) => Ok(Some(git::utf8_path(reference.name_bytes())?)),
        Err(error)
            if matches!(
                error.code(),
                git2::ErrorCode::NotFound | git2::ErrorCode::InvalidSpec
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    };

    found
}

/// The commit a full ref name points at now, if it exists.
pub fn commit_of(root: &Path, reference: &str) -> Result<Option<String>, GitError> {
    match git::repository(root)?.find_reference(reference) {
        Ok(reference) => Ok(Some(reference.peel_to_commit()?.id().to_string())),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::tests::Fixture;

    #[test]
    fn finds_branches_in_every_checkout_and_during_a_rebase() {
        let fixture = Fixture::new();
        let linked = tempfile::tempdir().unwrap();
        let (one, two) = (linked.path().join("one"), linked.path().join("two"));
        fixture.git(&["worktree", "add", "-q", "-b", "one", one.to_str().unwrap()]);
        fixture.git(&["worktree", "add", "-q", "-b", "two", two.to_str().unwrap()]);
        std::fs::remove_dir_all(&two).unwrap();

        let checkouts = Checkouts::read(fixture.root()).unwrap();
        assert!(checkouts.of("feature").unwrap().main);
        assert_eq!(
            checkouts.of("one").unwrap(),
            &Checkout {
                path: one.canonicalize().unwrap(),
                main: false,
                rebasing: false
            }
        );
        assert_eq!(checkouts.at(&one.canonicalize().unwrap()), Some("one"));
        assert_eq!(checkouts.at(linked.path()), None);
        assert_eq!(checkouts.of("main"), None);
        assert_eq!(checkouts.of("two"), None);
        assert!(checkouts.is_missing("two") && !checkouts.is_missing("one"));

        fixture.write("c.txt", "c\n");
        fixture.commit("c");
        fixture.git(&["checkout", "-q", "-b", "stopped"]);
        fixture.git(&[
            "-c",
            "sequence.editor=echo break >",
            "rebase",
            "-q",
            "-i",
            "main",
        ]);
        let checkouts = Checkouts::read(fixture.root()).unwrap();
        assert!(checkouts.of("stopped").unwrap().rebasing);
    }

    #[test]
    fn a_base_is_kept_by_its_full_name() {
        let fixture = Fixture::new();
        let base = |name| base_ref(fixture.root(), name).unwrap();

        assert_eq!(base(None).as_deref(), Some("refs/heads/main"));
        assert_eq!(base(Some("feature")).as_deref(), Some("refs/heads/feature"));
        assert_eq!(base(Some("gone")), None);
        assert_eq!(base(Some("a..b")), None);
    }
}
