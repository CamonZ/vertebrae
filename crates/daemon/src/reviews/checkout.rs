//! Where a project's branches are checked out, and checking one out.
//!
//! A new worktree goes beside the main checkout, named after the project's
//! slug and not that checkout's directory: `<project slug>-<ticket short id>`
//! for a branch that names a ticket, else `<project slug>-<branch>`. An
//! operation that fails takes back every worktree and branch it made.

use std::path::{Path, PathBuf};
use std::time::Duration;

use vertebrae_worktree_changes::checkouts::{self, BranchSources, Checkout, Checkouts};

use super::Project;
use super::error::{ReviewError, blocking};
use crate::git;

const FETCH_LIMIT: Duration = Duration::from_secs(120);
/// Covers the user's own `post-checkout` hook.
pub(super) const CHECKOUT_LIMIT: Duration = Duration::from_secs(600);
const NAME_LIMIT: usize = 60;
const NAME_ATTEMPTS: usize = 100;

/// A branch checked out for a review.
#[derive(Debug)]
pub(super) struct Ready {
    pub checkout: Checkout,
    /// What was made to check it out; empty when it already was.
    pub made: Made,
}

/// The branch and worktree this module made, to take back if the operation
/// fails.
#[derive(Debug, Default)]
pub(super) struct Made {
    /// Created by `reserve`, so everything in it is ours.
    path: Option<PathBuf>,
    branch: Option<MadeBranch>,
}

#[derive(Debug)]
struct MadeBranch {
    name: String,
    commit: Option<String>,
}

impl Made {
    /// Whether a worktree was made.
    pub(super) fn worktree(&self) -> bool {
        self.path.is_some()
    }

    pub(super) async fn undo(self, main: &Path) {
        if let Some(path) = &self.path {
            undo_worktree(main, path).await;
        }
        if let Some(branch) = self.branch {
            undo_branch(main, branch).await;
        }
    }
}

async fn undo_worktree(main: &Path, path: &Path) {
    let remove = || {
        let args = ["worktree", "remove", "--force", "--force", "--"].map(PathBuf::from);
        git::run(
            main,
            CHECKOUT_LIMIT,
            args.into_iter().chain([path.to_owned()]),
        )
    };
    let Err(first) = remove().await else {
        return;
    };

    if let Err(error) = tokio::fs::remove_dir_all(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %path.display(), "review worktree left behind");
    }
    // Registered without its directory, it can be removed now.
    if let Err(second) = remove().await {
        tracing::debug!(first, second, "no review worktree to unregister");
    }
}

async fn undo_branch(main: &Path, branch: MadeBranch) {
    let (root, reference) = (main.to_owned(), format!("refs/heads/{}", branch.name));
    let now = blocking(move || checkouts::commit_of(&root, &reference)).await;
    // Someone committed to it meanwhile: it is no longer only ours.
    if now.ok() != Some(branch.commit) {
        tracing::warn!(branch = branch.name, "review branch moved; left in place");
        return;
    }

    let args = ["branch", "--quiet", "-D", "--", &branch.name];
    if let Err(reason) = git::run(main, CHECKOUT_LIMIT, args).await {
        tracing::warn!(reason, branch = branch.name, "review branch left behind");
    }
}

/// Where `branch` is checked out, after checking it out if it is nowhere. A
/// branch that is only on a remote is fetched and made local first.
pub(super) async fn ensure(
    project: &Project,
    branch: &str,
    remote: Option<&str>,
) -> Result<Ready, ReviewError> {
    let main = project.main.as_path();
    let root = main.to_owned();
    let checkouts = blocking(move || Checkouts::read(&root)).await?;
    if let Some(checkout) = checkouts.of(branch) {
        return Ok(Ready {
            checkout: checkout.clone(),
            made: Made::default(),
        });
    }

    let mut made = Made::default();
    // Forced only past a registered worktree whose directory is missing.
    let force = checkouts.is_missing(branch);
    match make(project, branch, remote, force, &mut made).await {
        Ok(path) => Ok(Ready {
            checkout: Checkout {
                path,
                main: false,
                rebasing: false,
            },
            made,
        }),
        Err(error) => {
            made.undo(main).await;
            Err(error)
        }
    }
}

/// Check `branch` out in a new worktree, noting in `made` each thing as soon
/// as it exists.
async fn make(
    project: &Project,
    branch: &str,
    remote: Option<&str>,
    force: bool,
    made: &mut Made,
) -> Result<PathBuf, ReviewError> {
    let main = project.main.as_path();
    let (root, name) = (main.to_owned(), branch.to_owned());
    let sources = blocking(move || checkouts::branch_sources(&root, &name)).await?;
    if !sources.local {
        let remote = choose_remote(&sources, branch, remote)?;
        fetch(main, &remote, branch).await?;
        made.branch = Some(track(main, &remote, branch).await?);
    }

    let (owner, name) = (project.clone(), branch.to_owned());
    let path = blocking(move || reserve(&owner, &name)).await?;
    made.path = Some(path.clone());
    add_worktree(main, &path, branch, force)
        .await
        .map_err(|reason| not_checked_out(branch, reason))?;

    Ok(path.canonicalize().unwrap_or(path))
}

fn not_checked_out(branch: &str, reason: String) -> ReviewError {
    ReviewError::Checkout {
        branch: branch.to_owned(),
        reason,
    }
}

fn choose_remote(
    sources: &BranchSources,
    branch: &str,
    asked: Option<&str>,
) -> Result<String, ReviewError> {
    if let Some(asked) = asked {
        return sources
            .remotes
            .iter()
            .find(|remote| *remote == asked)
            .cloned()
            .ok_or_else(|| ReviewError::NotFound(format!("No remote named {asked}")));
    }

    // Never fetched, it may still be on the usual remote.
    let candidates = match sources.fetched.is_empty() {
        true => &sources.remotes,
        false => &sources.fetched,
    };
    match candidates.as_slice() {
        [] => Err(ReviewError::NotFound(format!("No branch named {branch}"))),
        [only] => Ok(only.clone()),
        several => several
            .iter()
            .find(|remote| *remote == "origin")
            .cloned()
            .ok_or_else(|| {
                ReviewError::Invalid(format!(
                    "Name the remote to take {branch} from: {}",
                    several.join(", ")
                ))
            }),
    }
}

/// Fetch one branch into `refs/remotes`; not found when the remote has none.
pub(super) async fn fetch(main: &Path, remote: &str, branch: &str) -> Result<(), ReviewError> {
    let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
    let args = [
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--",
        remote,
        &refspec,
    ];

    git::run(main, FETCH_LIMIT, args).await.map_err(|reason| {
        if reason.starts_with("couldn't find remote ref") {
            return ReviewError::NotFound(format!("No branch named {branch} on {remote}"));
        }
        ReviewError::Fetch {
            remote: remote.to_owned(),
            branch: branch.to_owned(),
            reason,
        }
    })
}

/// Fetch one commit by its ID, without a ref for it.
pub(super) async fn fetch_commit(main: &Path, remote: &str, commit: &str) -> Result<(), String> {
    let args = [
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--",
        remote,
        commit,
    ];

    git::run(main, FETCH_LIMIT, args).await
}

/// Fetch every branch of `remote`, and forget those it no longer has. The
/// refspec is named so that nothing outside `refs/remotes/<remote>` changes,
/// whatever the user configured.
pub(super) async fn fetch_all(main: &Path, remote: &str) -> Result<(), String> {
    let refspec = format!("+refs/heads/*:refs/remotes/{remote}/*");
    let args = [
        "fetch",
        "--quiet",
        "--prune",
        "--no-tags",
        "--no-write-fetch-head",
        "--",
        remote,
        &refspec,
    ];

    git::run(main, FETCH_LIMIT, args).await
}

/// Make the local branch. Creating it is what claims the name: git fails if
/// someone else made it meanwhile.
async fn track(main: &Path, remote: &str, branch: &str) -> Result<MadeBranch, ReviewError> {
    let upstream = format!("refs/remotes/{remote}/{branch}");
    let args = ["branch", "--quiet", "--track", "--", branch, &upstream];
    git::run(main, CHECKOUT_LIMIT, args)
        .await
        .map_err(|reason| not_checked_out(branch, reason))?;

    let (root, reference) = (main.to_owned(), format!("refs/heads/{branch}"));
    let commit = blocking(move || checkouts::commit_of(&root, &reference)).await;

    Ok(MadeBranch {
        name: branch.to_owned(),
        commit: commit.ok().flatten(),
    })
}

async fn add_worktree(main: &Path, path: &Path, branch: &str, force: bool) -> Result<(), String> {
    let mut args: Vec<PathBuf> = ["worktree", "add"].map(PathBuf::from).to_vec();
    if force {
        args.push("--force".into());
    }
    args.extend(["--".into(), path.to_owned(), branch.into()]);

    git::run(main, CHECKOUT_LIMIT, args).await
}

/// Create the empty directory a new worktree goes in. Creating it is what
/// claims the name, so a directory someone else has is never touched.
fn reserve(project: &Project, branch: &str) -> Result<PathBuf, ReviewError> {
    let failed = |reason| not_checked_out(branch, reason);
    let Some(parent) = project.main.parent() else {
        return Err(failed(
            "the main checkout has no directory beside it".into(),
        ));
    };

    for name in names(&project.slug, branch).take(NAME_ATTEMPTS) {
        let path = parent.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(failed(format!(
                    "could not create {}: {error}",
                    path.display()
                )));
            }
        }
    }

    Err(failed(format!(
        "every name for its directory beside {} is taken",
        project.main.display()
    )))
}

/// Directory names for `branch`'s worktree, best first.
fn names(project_slug: &str, branch: &str) -> impl Iterator<Item = String> {
    // A slug is a key the user may have written by hand. As part of a
    // directory's name it must not lead out of the parent.
    let project = project_slug.replace(['/', '\\'], "-");
    let mut rest = slug::slugify(branch);
    if let Some(unprefixed) = rest.strip_prefix(&format!("{}-", slug::slugify(&project))) {
        rest = unprefixed.to_owned();
    }
    rest.truncate(NAME_LIMIT);
    let rest = match rest.trim_end_matches('-') {
        "" => "review",
        rest => rest,
    };
    let full = format!("{project}-{rest}");
    let numbered = full.clone();

    ticket_short_id(&project, branch)
        .map(|ticket| format!("{project}-{ticket}"))
        .into_iter()
        .chain([full])
        .chain((2..).map(move |number| format!("{numbered}-{number}")))
}

/// The ticket a branch names: `ticket/1a2b3c4d-title`, `1a2b3c4d-title` or
/// `<project slug>-1a2b3c4d`. All digits reads as a date, not a ticket.
fn ticket_short_id<'a>(project: &str, branch: &'a str) -> Option<&'a str> {
    branch.split('/').find_map(|part| {
        let part = part
            .strip_prefix(project)
            .and_then(|rest| rest.strip_prefix('-'))
            .unwrap_or(part);
        let id = part.split('-').next()?;
        let is_id = id.len() == 8
            && id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            && id.bytes().any(|byte| byte.is_ascii_lowercase());
        is_id.then_some(id)
    })
}

/// Remove a worktree. Without `force`, git refuses one holding uncommitted
/// work.
pub(super) async fn remove(main: &Path, path: &Path, force: bool) -> Result<(), String> {
    let mut args: Vec<PathBuf> = ["worktree", "remove"].map(PathBuf::from).to_vec();
    if force {
        args.push("--force".into());
    }
    args.extend(["--".into(), path.to_owned()]);

    git::run(main, CHECKOUT_LIMIT, args).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktrees_are_named_after_the_projects_slug() {
        let first = |branch: &str| names("vertebrae", branch).next().unwrap();

        assert_eq!(first("vertebrae-7765cee8"), "vertebrae-7765cee8");
        assert_eq!(
            first("ticket/55009ce4-review-mockups"),
            "vertebrae-55009ce4"
        );
        assert_eq!(first("3e77b317-tool-mcp-isolation"), "vertebrae-3e77b317");
        assert_eq!(
            first("feature/Faster list"),
            "vertebrae-feature-faster-list"
        );
        assert_eq!(first("20261227-release"), "vertebrae-20261227-release");
        assert_eq!(first("---"), "vertebrae-review");
        assert!(first(&"long/".repeat(40)).len() <= "vertebrae-".len() + NAME_LIMIT);

        let taken: Vec<_> = names("app", "ticket/55009ce4-x").take(4).collect();
        assert_eq!(
            taken,
            [
                "app-55009ce4",
                "app-ticket-55009ce4-x",
                "app-ticket-55009ce4-x-2",
                "app-ticket-55009ce4-x-3"
            ]
        );
    }

    #[test]
    fn a_slug_written_as_a_path_still_names_one_directory() {
        for slug in ["../up", "/abs", "a/b", "a\\b"] {
            for name in names(slug, "ticket/55009ce4-x").take(3) {
                assert!(!name.contains(['/', '\\']), "{slug}: {name}");
            }
        }
    }
}
