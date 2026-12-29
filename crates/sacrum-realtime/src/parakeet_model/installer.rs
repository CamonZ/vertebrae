//! Fetches the model's files into a staging folder, checks them there and
//! moves the whole folder into place.
//!
//! ```text
//! <root>/staging/<revision>/    a download in progress, kept for a retry
//! <root>/revisions/<revision>/  installed, always complete and verified
//! ```
//!
//! The rename into `revisions` is the only step that activates anything.
//! Every step before it leaves an installed revision alone. A crash at any
//! step leaves the same files as an error at that step, so a restart needs no
//! separate recovery.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;
use vertebrae_code_scoring::pinned::{HUGGING_FACE, complete};

use super::{DownloadGrant, InstallProgress, ParakeetInstaller, ParakeetRelease};
use crate::vertebrae_model::fetch::{self, FetchContext};
use crate::vertebrae_model::files::{remove_cache, verify_directory};
use crate::vertebrae_model::private_file::sync_directory;
use crate::vertebrae_model::{FreeSpace, ModelError, disk};

/// Where `release` is installed under `root`, if it is. Only verified files
/// get there, so this reads their sizes and not their contents.
pub fn installed_directory(root: &Path, release: &ParakeetRelease) -> Option<PathBuf> {
    let directory = revisions(root).join(release.revision);
    complete(&directory, release.files).then_some(directory)
}

fn revisions(root: &Path) -> PathBuf {
    root.join("revisions")
}

fn staging(root: &Path) -> PathBuf {
    root.join("staging")
}

/// The steps after the last byte arrived, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Step {
    Verify,
    SyncStaged,
    Activate,
    SyncActivated,
    Tidy,
}

/// Called before each step. An error stops there, as a full or failing disk
/// would. Tests use it to fail, pause and observe an install.
pub(super) type BeforeStep = Box<dyn Fn(Step) -> io::Result<()> + Send + Sync>;

pub(super) struct NativeInstaller {
    pub(super) origin: Url,
    pub(super) free_space: FreeSpace,
    pub(super) client: reqwest::Client,
    pub(super) disk: Arc<Disk>,
}

impl NativeInstaller {
    pub(super) fn new(root: PathBuf) -> Result<Self, ModelError> {
        Ok(Self {
            origin: Url::parse(HUGGING_FACE).map_err(io::Error::other)?,
            free_space: Box::new(disk::available_space),
            client: fetch::client()?,
            disk: Arc::new(Disk {
                root,
                before: Box::new(|_| Ok(())),
            }),
        })
    }

    async fn run(
        &self,
        release: &'static ParakeetRelease,
        progress: &watch::Sender<InstallProgress>,
        cancel: &CancellationToken,
    ) -> Result<(), ModelError> {
        let _lock = self.disk.lock()?;
        if installed_directory(&self.disk.root, release).is_some() {
            return Ok(());
        }
        let result = self.fetch_and_activate(release, progress, cancel).await;
        if result.is_err() && cancel.is_cancelled() {
            remove_cache(&staging(&self.disk.root)).await?;
        }
        result
    }

    async fn fetch_and_activate(
        &self,
        release: &'static ParakeetRelease,
        progress: &watch::Sender<InstallProgress>,
        cancel: &CancellationToken,
    ) -> Result<(), ModelError> {
        // What is left of another revision's download is of no use any more.
        keep_only(&staging(&self.disk.root), Some(release.revision))?;
        let staged = staging(&self.disk.root).join(release.revision);
        let available = (self.free_space)(&staged).map_err(ModelError::FreeSpace)?;
        let source = FetchContext {
            client: &self.client,
            origin: &self.origin,
            repository: release.repository,
            revision: release.revision,
            cache: &staged,
            cancel,
        };
        fetch::download_all(&source, release.files, available, &mut |bytes| {
            progress.send_replace(InstallProgress::Downloading(bytes));
        })
        .await?;
        progress.send_replace(InstallProgress::Verifying);
        let (disk, cancel) = (Arc::clone(&self.disk), cancel.clone());
        tokio::task::spawn_blocking(move || disk.activate(release, &cancel))
            .await
            .map_err(io::Error::other)?
    }
}

impl ParakeetInstaller for NativeInstaller {
    fn is_installed<'a>(
        &'a self,
        release: &'static ParakeetRelease,
    ) -> BoxFuture<'a, Result<bool, String>> {
        let disk = Arc::clone(&self.disk);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || disk.is_installed(release))
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn install<'a>(
        &'a self,
        grant: DownloadGrant,
        progress: watch::Sender<InstallProgress>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.run(grant.release(), &progress, &cancel)
                .await
                .map_err(|error| error.to_string())
        })
    }
}

pub(super) struct Disk {
    pub(super) root: PathBuf,
    pub(super) before: BeforeStep,
}

impl Disk {
    /// Held while the folders change. The system releases it when the process
    /// ends, however it ends.
    fn lock(&self) -> Result<File, ModelError> {
        fs::create_dir_all(&self.root)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join("install.lock"))?;
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(file),
            Err(error) if error.kind() == fs2::lock_contended_error().kind() => Err(
                ModelError::Refused("Another copy of Vertebrae is installing the speech model"),
            ),
            Err(error) => Err(error.into()),
        }
    }

    fn is_installed(&self, release: &ParakeetRelease) -> bool {
        let installed = installed_directory(&self.root, release).is_some();
        // Finishes what a crash right after an activation left undone.
        if installed && let Ok(_lock) = self.lock() {
            self.settle(release);
        }
        installed
    }

    /// Check the staged files, all of them again since some may be from before
    /// a restart, and make them the installed ones.
    fn activate(
        &self,
        release: &ParakeetRelease,
        cancel: &CancellationToken,
    ) -> Result<(), ModelError> {
        let staged = staging(&self.root).join(release.revision);
        let installed = revisions(&self.root).join(release.revision);

        (self.before)(Step::Verify)?;
        if let Err(error) = verify_directory(&staged, release.files) {
            fs::remove_dir_all(&staged)?;
            return Err(error);
        }
        (self.before)(Step::SyncStaged)?;
        sync_directory(&staged)?;
        fs::create_dir_all(revisions(&self.root))?;
        if cancel.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        (self.before)(Step::Activate)?;
        if installed.exists() {
            // `run` found it incomplete, so nothing valid is lost.
            fs::remove_dir_all(&installed)?;
        }
        fs::rename(&staged, &installed)?;

        // Installed. Trouble from here on must not report a failure.
        self.settle(release);
        Ok(())
    }

    /// Make an activation durable, then remove what it replaced. In that
    /// order, so a power loss cannot take both.
    fn settle(&self, release: &ParakeetRelease) {
        let settled = (self.before)(Step::SyncActivated)
            .and_then(|()| sync_directory(&revisions(&self.root)))
            .and_then(|()| sync_directory(&self.root))
            .and_then(|()| (self.before)(Step::Tidy))
            .and_then(|()| keep_only(&revisions(&self.root), Some(release.revision)))
            .and_then(|()| keep_only(&staging(&self.root), None));
        if let Err(error) = settled {
            tracing::warn!(%error, "could not finish cleaning up after a speech model install");
        }
    }
}

/// Remove every folder in `directory` except `kept`.
fn keep_only(directory: &Path, kept: Option<&str>) -> io::Result<()> {
    let entries = match fs::read_dir(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() && kept.is_none_or(|kept| entry.file_name() != kept) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}
