//! Tauri-free owner of the Parakeet speech model on this machine: the license
//! decision, the check before every download, and the installation state.
//! Fetching and verifying files belongs to a [`ParakeetInstaller`], in the app
//! the one in `installer`.

mod consent;
#[cfg(test)]
mod install_tests;
mod installer;
mod release;
#[cfg(test)]
mod tests;

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use futures::future::BoxFuture;
use serde::Serialize;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use consent::Consent;
pub use consent::DownloadGrant;
use installer::NativeInstaller;
pub use installer::installed_directory;
pub use release::{CURRENT, License, ParakeetDetails, ParakeetRelease, ParakeetTerms};

/// Everything that can go wrong, worded for the download page.
#[derive(Debug, thiserror::Error)]
pub enum ParakeetError {
    #[error("Accept the model license before downloading")]
    LicenseNotAccepted,
    #[error("The model or its license changed. Open this page again to review the current terms")]
    TermsChanged,
    #[error("Could not save your license decision: {0}")]
    SaveAcceptance(#[source] io::Error),
    /// An operation the current state does not allow.
    #[error("{0}")]
    Refused(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallProgress {
    /// Bytes of the release received so far.
    Downloading(u64),
    /// Every byte arrived; the files are being checked and activated.
    Verifying,
}

/// Fetches, verifies and activates the model files.
pub trait ParakeetInstaller: Send + Sync {
    /// Whether `release` is installed and usable. Makes no network request.
    fn is_installed<'a>(
        &'a self,
        release: &'static ParakeetRelease,
    ) -> BoxFuture<'a, Result<bool, String>>;

    /// Install the granted release. An error is a sentence for the user. After
    /// `cancel` the install stops and leaves nothing partial active.
    fn install<'a>(
        &'a self,
        grant: DownloadGrant,
        progress: watch::Sender<InstallProgress>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<(), String>>;
}

/// What the user can do now. The license is a separate condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ParakeetAction {
    Download,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ParakeetStatus {
    /// Looking for an installed model.
    Checking,
    NotInstalled,
    Downloading {
        downloaded_bytes: f64,
        total_bytes: f64,
    },
    Verifying,
    Installed,
    Failed {
        reason: String,
    },
}

/// The page's state, published whenever it changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ParakeetSnapshot {
    pub status: ParakeetStatus,
    /// Whether the saved decision covers the current revision and license.
    pub license_accepted: bool,
    pub actions: Vec<ParakeetAction>,
}

fn default_root() -> Result<PathBuf, vertebrae_installer::InstallerError> {
    Ok(vertebrae_installer::data_dir()?
        .join("models")
        .join("parakeet"))
}

/// The folder with the verified files of the current release, if this app
/// installed it. Makes no network request.
pub fn installed_model() -> Option<PathBuf> {
    installed_directory(&default_root().ok()?, &CURRENT)
}

pub type Publish = Box<dyn Fn(ParakeetSnapshot) + Send + Sync>;

pub struct Config {
    /// `<data dir>/models/parakeet`.
    pub root: PathBuf,
    pub release: &'static ParakeetRelease,
    pub installer: Arc<dyn ParakeetInstaller>,
    pub publish: Publish,
    pub runtime: tokio::runtime::Handle,
}

#[derive(Clone)]
pub struct ParakeetModel {
    inner: Arc<Inner>,
}

struct Inner {
    release: &'static ParakeetRelease,
    installer: Arc<dyn ParakeetInstaller>,
    publish: Publish,
    runtime: tokio::runtime::Handle,
    consent: Consent,
    model: Mutex<Model>,
}

struct Model {
    status: ParakeetStatus,
    job: Option<Job>,
}

struct Job {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}

impl ParakeetModel {
    /// The current release in the default data directory, from Hugging Face.
    pub fn with_publisher(
        runtime: tokio::runtime::Handle,
        publish: Publish,
    ) -> Result<Self, String> {
        let root = default_root().map_err(|error| error.to_string())?;
        let installer = NativeInstaller::new(root.clone()).map_err(|error| error.to_string())?;
        Ok(Self::new(Config {
            root,
            release: &CURRENT,
            installer: Arc::new(installer),
            publish,
            runtime,
        }))
    }

    /// Starts by asking the installer what is already on this machine.
    pub fn new(config: Config) -> Self {
        let inner = Arc::new(Inner {
            consent: Consent::new(&config.root),
            release: config.release,
            publish: config.publish,
            runtime: config.runtime,
            model: Mutex::new(Model {
                status: ParakeetStatus::Checking,
                job: None,
            }),
            installer: config.installer,
        });
        let checking = Arc::clone(&inner);
        // Holds no job: downloads are refused until the check answers.
        drop(inner.runtime.spawn(async move {
            let status = checking.installed_status().await;
            let mut model = checking.model.lock().await;
            model.status = status;
            checking.publish(&model);
        }));
        Self { inner }
    }

    pub fn details(&self) -> ParakeetDetails {
        self.inner.release.details()
    }

    pub async fn snapshot(&self) -> ParakeetSnapshot {
        self.inner.snapshot(&*self.inner.model.lock().await)
    }

    /// Save the user's explicit acceptance of the terms they were shown.
    pub async fn accept_license(&self, shown: &ParakeetTerms) -> Result<(), ParakeetError> {
        let model = self.inner.model.lock().await;
        self.inner.consent.accept(self.inner.release, shown)?;
        self.inner.publish(&model);
        Ok(())
    }

    /// Install the model, first try or retry. The saved license decision is
    /// read again each time, before the installer hears about it.
    pub async fn download(&self, shown: &ParakeetTerms) -> Result<(), ParakeetError> {
        let mut model = self.inner.model.lock().await;
        let grant = self.inner.consent.authorize(self.inner.release, shown)?;
        match model.status {
            ParakeetStatus::NotInstalled | ParakeetStatus::Failed { .. } => {}
            ParakeetStatus::Downloading { .. } | ParakeetStatus::Verifying => return Ok(()),
            ParakeetStatus::Checking | ParakeetStatus::Installed => {
                return Err(ParakeetError::Refused("The model is not ready to download"));
            }
        }
        model.status = self.inner.downloading(0);
        let cancel = CancellationToken::new();
        let handle = self
            .inner
            .runtime
            .spawn(Arc::clone(&self.inner).install(grant, cancel.clone()));
        model.job = Some(Job { cancel, handle });
        self.inner.publish(&model);
        Ok(())
    }

    /// Stop a running install and wait until it has.
    pub async fn cancel(&self) -> Result<(), ParakeetError> {
        let mut model = self.inner.model.lock().await;
        let Some(job) = model.job.take() else {
            return Ok(());
        };
        job.cancel.cancel();
        // A failed join means the install panicked: it has stopped either way.
        let _ = job.handle.await;
        // The install may have finished just before it was asked to stop.
        model.status = self.inner.installed_status().await;
        self.inner.publish(&model);
        Ok(())
    }
}

impl Inner {
    async fn installed_status(&self) -> ParakeetStatus {
        match self.installer.is_installed(self.release).await {
            Ok(true) => ParakeetStatus::Installed,
            Ok(false) => ParakeetStatus::NotInstalled,
            Err(reason) => ParakeetStatus::Failed { reason },
        }
    }

    async fn install(self: Arc<Self>, grant: DownloadGrant, cancel: CancellationToken) {
        let (sender, mut progress) = watch::channel(InstallProgress::Downloading(0));
        let install = self.installer.install(grant, sender, cancel.clone());
        let forward = async {
            let mut shown = None;
            while progress.changed().await.is_ok() {
                let status = match *progress.borrow_and_update() {
                    InstallProgress::Downloading(bytes) => self.downloading(bytes),
                    InstallProgress::Verifying => ParakeetStatus::Verifying,
                };
                let step = step(&status);
                if shown != Some(step) {
                    shown = Some(step);
                    self.update(&cancel, |model| model.status = status).await;
                }
            }
        };
        let (result, ()) = tokio::join!(install, forward);
        self.update(&cancel, |model| {
            model.status = match result {
                Ok(()) => ParakeetStatus::Installed,
                Err(reason) => ParakeetStatus::Failed { reason },
            };
            model.job = None;
        })
        .await;
    }

    /// Change the state unless the install was cancelled. `cancel` holds the
    /// lock while it waits for the install, so this must not wait for it then.
    async fn update(&self, cancel: &CancellationToken, change: impl FnOnce(&mut Model)) {
        let mut model = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            model = self.model.lock() => model,
        };
        change(&mut model);
        self.publish(&model);
    }

    fn downloading(&self, bytes: u64) -> ParakeetStatus {
        ParakeetStatus::Downloading {
            downloaded_bytes: bytes as f64,
            total_bytes: self.release.total_bytes() as f64,
        }
    }

    fn publish(&self, model: &Model) {
        (self.publish)(self.snapshot(model));
    }

    fn snapshot(&self, model: &Model) -> ParakeetSnapshot {
        ParakeetSnapshot {
            status: model.status.clone(),
            license_accepted: self.consent.covers(self.release),
            actions: match model.status {
                ParakeetStatus::NotInstalled | ParakeetStatus::Failed { .. } => {
                    vec![ParakeetAction::Download]
                }
                ParakeetStatus::Downloading { .. } | ParakeetStatus::Verifying => {
                    vec![ParakeetAction::Cancel]
                }
                ParakeetStatus::Checking | ParakeetStatus::Installed => vec![],
            },
        }
    }
}

/// Coarse position of an install, so a chunk does not publish an event each.
fn step(status: &ParakeetStatus) -> Option<u64> {
    if let ParakeetStatus::Downloading {
        downloaded_bytes,
        total_bytes,
    } = status
    {
        Some((downloaded_bytes * 1000.0 / total_bytes.max(1.0)) as u64)
    } else {
        None
    }
}
