//! Worktrees for tasks, each on a branch of its own that starts from the tip
//! the integration branch has when the worktree is first asked for.
//!
//! Git holds everything there is to know about one, so a retry, another step
//! or another daemon finds it again:
//!
//! - its record, a ref made together with the branch, names the branch and the
//!   commit it started from. Only the first request chooses that commit;
//! - the worktree stays locked for `preparing` until Git and the user's hooks
//!   are done. One found like that was given to nobody, and is made again;
//! - a file lock lets one request at a time work on it. Git inherits it, so it
//!   outlasts a daemon that is killed while Git still writes.
//!
//! `model/Workspaces.tla` models requests, crashes and removal.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use vertebrae_core::TaskId;
use vertebrae_worktree_changes::checkouts::{Checkout, Checkouts, commit_of};
use vertebrae_worktree_changes::git::{GitError, main_worktree, repository_at};
use vertebrae_worktree_changes::workspaces::{self as records, Record};

use crate::git;
use crate::integration::{IntegrationBranches, blocking};

/// Covers the user's own `post-checkout` hook.
const CHECKOUT_LIMIT: Duration = Duration::from_secs(600);

/// A task's worktree, ready to work in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub path: PathBuf,
    pub branch: String,
    /// The commit the branch started from, whatever was committed since.
    pub base: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorkspaceError {
    #[error("the project has no Git checkout here: {0}")]
    NoRepository(String),
    /// Going on would take or lose someone's work.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Unavailable(String),
}

use WorkspaceError::{NoRepository, Refused, Unavailable};

/// Makes and removes the workspaces of this machine's projects.
#[derive(Clone, Default)]
pub struct Workspaces {
    branches: Arc<IntegrationBranches>,
}

impl Workspaces {
    pub fn new(branches: Arc<IntegrationBranches>) -> Self {
        Self { branches }
    }

    /// The workspace of `task`, made if it has none. Every worktree in
    /// `assigned` has to be this one: a workspace never replaces another.
    ///
    /// Dropping the future only stops the wait for other requests. Work that
    /// has begun runs to its end.
    pub async fn prepare(
        &self,
        project_root: &Path,
        task: TaskId,
        assigned: Vec<PathBuf>,
    ) -> Result<Workspace, WorkspaceError> {
        let turn = self.turn(project_root, task).await?;

        to_the_end(async move { turn.prepare(&assigned).await }).await
    }

    /// Remove the worktree and branch of `task`, unless work would be lost.
    /// Returns where the worktree was, or would have been if it had none.
    /// Dropping the future is as for [`Self::prepare`].
    pub async fn remove(
        &self,
        project_root: &Path,
        task: TaskId,
    ) -> Result<PathBuf, WorkspaceError> {
        let turn = self.turn(project_root, task).await?;

        to_the_end(async move { turn.remove().await }).await
    }

    async fn turn(&self, project_root: &Path, task: TaskId) -> Result<Turn, WorkspaceError> {
        let root = project_root.to_owned();
        let (main, shared) = blocking(move || repository_of(&root))
            .await
            .map_err(NoRepository)?;
        let task = task.to_string();
        let lock = git::lock(&shared.join("vertebrae/workspaces"), &task)
            .await
            .map_err(|error| Unavailable(format!("the workspace cannot be locked: {error}")))?;

        Ok(Turn {
            branches: Arc::clone(&self.branches),
            main,
            preparing: format!("Vertebrae is preparing the workspace of task {task}"),
            task,
            lock,
        })
    }
}

/// The main checkout and the shared Git directory of the project at `root`.
fn repository_of(root: &Path) -> Result<(PathBuf, PathBuf), GitError> {
    let repo = repository_at(root)?;
    let main = main_worktree(&repo)?
        .ok_or_else(|| GitError::Failed("the repository has no main checkout".into()))?;

    Ok((
        main.canonicalize().unwrap_or(main),
        repo.commondir().to_owned(),
    ))
}

async fn to_the_end<T: Send + 'static>(
    work: impl Future<Output = Result<T, WorkspaceError>> + Send + 'static,
) -> Result<T, WorkspaceError> {
    tokio::spawn(work)
        .await
        .map_err(|error| Unavailable(error.to_string()))?
}

/// The right to change one task's workspace.
struct Turn {
    branches: Arc<IntegrationBranches>,
    main: PathBuf,
    task: String,
    /// Why Git keeps the worktree locked until it is ready.
    preparing: String,
    lock: File,
}

impl Turn {
    async fn prepare(&self, assigned: &[PathBuf]) -> Result<Workspace, WorkspaceError> {
        let record = match self.record().await? {
            Some(record) => {
                self.clear_unfinished().await?;
                self.ensure_branch(&record).await?;
                record
            }
            None => {
                // It may be at another location, or have been removed here.
                if let Some(other) = assigned.first() {
                    return Err(Refused(format!(
                        "worktree {} is assigned, but was not prepared in this repository",
                        other.display()
                    )));
                }
                self.claim().await?
            }
        };

        let checkouts = self.checkouts().await?;
        let path = match checkouts.of(&record.branch) {
            Some(checkout) => {
                let path = linked(checkout, &record.branch)?;
                check_assigned(assigned, path)?;
                path.to_owned()
            }
            None => {
                let path = self.default_path()?;
                check_assigned(assigned, &path)?;
                // Forced only past a worktree whose directory is missing.
                let force = checkouts.is_missing(&record.branch);
                self.add_worktree(&path, &record.branch, force).await?;
                path
            }
        };

        Ok(Workspace {
            path,
            branch: record.branch,
            base: record.base,
        })
    }

    /// Choose the commit the workspace starts from, for good.
    async fn claim(&self) -> Result<Record, WorkspaceError> {
        let path = self.default_path()?;
        if path.symlink_metadata().is_ok() {
            return Err(Refused(format!(
                "{} exists and is not this task's workspace",
                path.display()
            )));
        }

        let tip = self.branches.fetch(&self.main).await;
        let record = Record {
            branch: self.default_name(),
            base: tip
                .map_err(|error| Unavailable(error.to_string()))?
                .revision,
        };
        let claimed = {
            let (main, task, record) = (self.main.clone(), self.task.clone(), record.clone());
            read(move || records::claim(&main, &task, &record)).await?
        };
        if !claimed {
            return Err(Refused(format!(
                "branch {} exists and was not made for this task",
                record.branch
            )));
        }

        Ok(record)
    }

    async fn ensure_branch(&self, record: &Record) -> Result<(), WorkspaceError> {
        if self.tip(record).await?.is_none() {
            let (main, record) = (self.main.clone(), record.clone());
            read(move || records::restore_branch(&main, &record)).await?;
        }

        Ok(())
    }

    async fn add_worktree(
        &self,
        path: &Path,
        branch: &str,
        force: bool,
    ) -> Result<(), WorkspaceError> {
        let mut args: Vec<PathBuf> = ["worktree", "add", "--quiet", "--lock", "--reason"]
            .map(PathBuf::from)
            .to_vec();
        args.push(self.preparing.clone().into());
        if force {
            args.push("--force".into());
        }
        args.extend(["--".into(), path.to_owned(), branch.into()]);

        self.git(args).await?;
        self.git(["worktree".into(), "unlock".into(), path.to_owned()])
            .await
    }

    /// Delete what a request left that did not get to its end.
    async fn clear_unfinished(&self) -> Result<(), WorkspaceError> {
        let (main, reason) = (self.main.clone(), self.preparing.clone());

        for path in read(move || records::locked_for(&main, &reason)).await? {
            // Git does not remove a directory it had not written to yet.
            // This only succeeds on an empty one.
            let _ = tokio::fs::remove_dir(&path).await;
            let args = ["worktree", "remove", "--force", "--force", "--"].map(PathBuf::from);
            self.git(args.into_iter().chain([path])).await?;
        }

        Ok(())
    }

    async fn remove(&self) -> Result<PathBuf, WorkspaceError> {
        let default_path = self.default_path()?;
        let Some(record) = self.record().await? else {
            return Ok(default_path);
        };
        self.clear_unfinished().await?;

        let checkouts = self.checkouts().await?;
        let worktree = checkouts
            .of(&record.branch)
            .map(|checkout| match checkout.rebasing {
                true => Err(Refused(format!("{} is being rebased", record.branch))),
                false => linked(checkout, &record.branch),
            })
            .transpose()?;
        if worktree.is_none() && default_path.symlink_metadata().is_ok() {
            return Err(Refused(format!(
                "{} is not on branch {} anymore",
                default_path.display(),
                record.branch
            )));
        }

        let tip = self.tip(&record).await?;
        self.check_published(&record, tip.as_deref()).await?;
        if let Some(path) = worktree {
            // Git refuses when there are changes. The user may have set it not
            // to look for new files.
            let args = [
                "-c",
                "status.showUntrackedFiles=normal",
                "worktree",
                "remove",
                "--",
            ];
            self.run(args.map(PathBuf::from).into_iter().chain([path.to_owned()]))
                .await
                .map_err(Refused)?;
        }
        self.forget(&record, tip).await?;

        Ok(worktree.map_or(default_path, Path::to_owned))
    }

    async fn check_published(
        &self,
        record: &Record,
        tip: Option<&str>,
    ) -> Result<(), WorkspaceError> {
        let Some(tip) = tip.map(str::to_owned) else {
            return Ok(());
        };
        let (main, of) = (self.main.clone(), record.clone());

        match read(move || records::unpublished(&main, &of, &tip)).await? {
            0 => Ok(()),
            count => Err(Refused(format!(
                "branch {} has commits that no remote is known to have: {count}",
                record.branch
            ))),
        }
    }

    async fn forget(&self, record: &Record, tip: Option<String>) -> Result<(), WorkspaceError> {
        let (main, task, of) = (self.main.clone(), self.task.clone(), record.clone());
        let forgotten = read(move || records::forget(&main, &task, &of, tip.as_deref())).await?;

        if forgotten {
            Ok(())
        } else {
            Err(Refused(format!(
                "branch {} changed while its worktree was removed",
                record.branch
            )))
        }
    }

    async fn record(&self) -> Result<Option<Record>, WorkspaceError> {
        let (main, task) = (self.main.clone(), self.task.clone());

        read(move || records::record(&main, &task)).await
    }

    async fn tip(&self, record: &Record) -> Result<Option<String>, WorkspaceError> {
        let (main, name) = (self.main.clone(), format!("refs/heads/{}", record.branch));

        read(move || commit_of(&main, &name)).await
    }

    async fn checkouts(&self) -> Result<Checkouts, WorkspaceError> {
        let main = self.main.clone();

        read(move || Checkouts::read(&main)).await
    }

    /// Names both the branch and the directory: that of the main checkout and
    /// the task's short ID, as in `vertebrae-1a2b3c4d`.
    fn default_name(&self) -> String {
        let directory = self.main.file_name().unwrap_or_default().to_string_lossy();
        let project = match slug::slugify(directory) {
            slug if slug.is_empty() => "workspace".to_owned(),
            slug => slug,
        };
        let short_id: String = self.task.chars().take(8).collect();

        format!("{project}-{short_id}")
    }

    fn default_path(&self) -> Result<PathBuf, WorkspaceError> {
        self.main
            .parent()
            .map(|parent| parent.join(self.default_name()))
            .ok_or_else(|| Refused("the main checkout has no directory beside it".into()))
    }

    async fn git(&self, args: impl IntoIterator<Item = PathBuf>) -> Result<(), WorkspaceError> {
        self.run(args).await.map_err(Unavailable)
    }

    async fn run(&self, args: impl IntoIterator<Item = PathBuf>) -> Result<(), String> {
        git::run_locked(&self.main, CHECKOUT_LIMIT, args, &self.lock).await
    }
}

/// Where `branch` is checked out, which must not be the main checkout.
fn linked<'a>(checkout: &'a Checkout, branch: &str) -> Result<&'a Path, WorkspaceError> {
    if checkout.main {
        return Err(Refused(format!(
            "branch {branch} is checked out in the main checkout"
        )));
    }

    Ok(&checkout.path)
}

fn check_assigned(assigned: &[PathBuf], path: &Path) -> Result<(), WorkspaceError> {
    match assigned.iter().find(|assigned| !is_same(assigned, path)) {
        Some(other) => Err(Refused(format!(
            "worktree {} is already assigned, which is not the workspace {}",
            other.display(),
            path.display()
        ))),
        None => Ok(()),
    }
}

/// Whether both name one directory, which may not exist.
pub(crate) fn is_same(one: &Path, other: &Path) -> bool {
    one == other
        || one
            .canonicalize()
            .is_ok_and(|one| other.canonicalize().is_ok_and(|other| one == other))
}

async fn read<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, GitError> + Send + 'static,
) -> Result<T, WorkspaceError> {
    blocking(work).await.map_err(Unavailable)
}
