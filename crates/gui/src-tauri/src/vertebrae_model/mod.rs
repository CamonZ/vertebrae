//! The vertebrae model on this machine: an opt-in download from Hugging Face
//! or a folder the user points at, and the directory the scoring service
//! loads it from. Nothing here loads the model.
//!
//! One mutex guards the state, the chosen folder and the running job, and
//! every operation holds it from start to finish, so a Cancel has stopped
//! its download and removed the cache before another operation starts.
//!
//! | State          | Operation        | Next                             |
//! |----------------|------------------|----------------------------------|
//! | not downloaded, failed (no folder) | download | downloading      |
//! | downloading    | download         | unchanged (duplicate click)      |
//! | downloading    | job ends         | ready (download) or failed       |
//! | downloading    | cancel           | not downloaded, cache removed    |
//! | ready (download), failed (no folder) | delete | not downloaded, cache removed |
//! | any but downloading | use folder / use download | checking         |
//! | checking       | job ends         | ready, failed or not downloaded  |
//!
//! Cancel and Delete with nothing to remove succeed and change nothing; any
//! other operation outside the table is refused. Jobs report through
//! `Inner::update`, which drops a report once its job has been cancelled.
//! Every change is published as an event.

mod fetch;
mod files;
mod pinned;

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State as TauriState};
use tauri_specta::Event;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::commands::CommandError;
use pinned::ModelFile;

/// Everything that can go wrong with the model, worded for the section.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ModelError {
    #[error("{0} is missing")]
    Missing(&'static str),
    #[error("{0} does not match the expected checksum")]
    Mismatched(&'static str),
    #[error("{0} could not be read: {1}")]
    Unreadable(&'static str, #[source] io::Error),
    #[error("{} is not a folder", .0.display())]
    NotAFolder(PathBuf),
    #[error("Needs {} of free disk space; {} is available", gigabytes(*.needed), gigabytes(*.available))]
    NoSpace { needed: u64, available: u64 },
    #[error("Could not measure free disk space: {0}")]
    FreeSpace(#[source] io::Error),
    /// The transfer stopped; the bytes received so far stay for a retry.
    #[error("Download interrupted: {0}")]
    Interrupted(String),
    /// The finished file was wrong and has been removed.
    #[error("{0} did not match its expected checksum and was discarded")]
    Discarded(&'static str),
    #[error("The download was cancelled")]
    Cancelled,
    #[error("Could not write the model files: {0}")]
    Disk(#[from] io::Error),
    #[error("Could not remove the model files: {0}")]
    Remove(#[source] io::Error),
    #[error("Could not save the folder: {0}")]
    SaveFolder(#[source] io::Error),
    /// An operation the current state does not allow.
    #[error("{0}")]
    Refused(&'static str),
}

impl From<ModelError> for CommandError {
    fn from(error: ModelError) -> Self {
        CommandError {
            message: error.to_string(),
        }
    }
}

pub(crate) fn scoring_sha() -> &'static str {
    pinned::FILES
        .iter()
        .find(|f| f.name.ends_with(".gguf"))
        .expect("pinned scoring backbone")
        .sha256
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// Where a ready model's files are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum VertebraeModelSource {
    Download,
    LocalPath,
}

/// What the user can do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum VertebraeModelAction {
    Download,
    Cancel,
    Delete,
    ChoosePath,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VertebraeModelStatus {
    NotDownloaded,
    Downloading {
        downloaded_bytes: f64,
        total_bytes: f64,
    },
    /// Checking the files on disk against their checksums.
    Checking,
    Ready {
        directory: String,
        source: VertebraeModelSource,
    },
    Failed {
        reason: String,
    },
}

/// The model section's state, emitted whenever it changes.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type, tauri_specta::Event)]
pub struct VertebraeModelSnapshot {
    pub status: VertebraeModelStatus,
    pub local_path: Option<String>,
    pub actions: Vec<VertebraeModelAction>,
    pub size_bytes: f64,
}

#[derive(Debug, Clone, PartialEq)]
enum State {
    NotDownloaded,
    Downloading { downloaded: u64 },
    Checking,
    Ready(VertebraeModelSource),
    Failed(String),
}

struct Model {
    state: State,
    local_path: Option<PathBuf>,
    job: Option<Job>,
}

/// A running download or check.
struct Job {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}

impl Model {
    fn actions(&self) -> Vec<VertebraeModelAction> {
        use VertebraeModelAction::*;
        match (&self.state, self.local_path.is_some()) {
            (State::Downloading { .. }, _) => vec![Cancel],
            (State::NotDownloaded, false) => vec![Download, ChoosePath],
            (State::Failed(_), false) => vec![Download, Delete, ChoosePath],
            (State::Ready(VertebraeModelSource::Download), false) => vec![Delete, ChoosePath],
            _ => vec![ChoosePath],
        }
    }

    fn ready_directory(&self, cache: &Path) -> Option<PathBuf> {
        match self.state {
            State::Ready(VertebraeModelSource::Download) => Some(cache.to_path_buf()),
            State::Ready(VertebraeModelSource::LocalPath) => self.local_path.clone(),
            _ => None,
        }
    }
}

/// The machine-local choice of folder, kept beside the download cache.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Location {
    local_path: Option<PathBuf>,
}

type Publish = Box<dyn Fn(VertebraeModelSnapshot) + Send + Sync>;
type FreeSpace = Box<dyn Fn(&Path) -> io::Result<u64> + Send + Sync>;

pub(crate) struct Config {
    /// `<data dir>/models/vertebrae`; the cache is `<root>/<commit>`.
    pub root: PathBuf,
    pub files: &'static [ModelFile],
    /// Where the files are downloaded from: Hugging Face in the app.
    pub origin: Url,
    pub free_space: FreeSpace,
    pub publish: Publish,
    pub runtime: tokio::runtime::Handle,
}

/// Tauri-managed owner of the model's state and files.
pub struct VertebraeModel {
    inner: Arc<Inner>,
}

struct Inner {
    config: Config,
    cache: PathBuf,
    client: reqwest::Client,
    model: Mutex<Model>,
}

impl VertebraeModel {
    pub fn for_app(app: AppHandle) -> Result<Self, String> {
        let root = vertebrae_installer::data_dir()
            .map_err(|error| error.to_string())?
            .join("models")
            .join("vertebrae");
        let origin = Url::parse(pinned::HUGGING_FACE).map_err(|error| error.to_string())?;
        Self::new(Config {
            root,
            files: pinned::FILES,
            origin,
            free_space: Box::new(crate::disk::available_space),
            publish: Box::new(move |snapshot| {
                if let Err(error) = snapshot.emit(&app) {
                    tracing::warn!(%error, "vertebrae model state was not delivered");
                }
            }),
            runtime: tauri::async_runtime::handle().inner().clone(),
        })
        .map_err(|error| error.to_string())
    }

    /// Starts by checking what is already on disk.
    pub(crate) fn new(config: Config) -> Result<Self, ModelError> {
        let location = read_location(&config.root);
        let inner = Arc::new(Inner {
            cache: config.root.join(pinned::COMMIT),
            client: fetch::client()?,
            config,
            model: Mutex::new(Model {
                state: State::Checking,
                local_path: location.local_path,
                job: None,
            }),
        });
        {
            let mut model = inner
                .model
                .try_lock()
                .expect("nothing else holds a new model");
            inner.start_check(&mut model);
        }
        Ok(Self { inner })
    }

    pub async fn snapshot(&self) -> VertebraeModelSnapshot {
        self.inner.snapshot(&*self.inner.model.lock().await)
    }

    /// The directory holding the verified model files, when there is one.
    pub async fn ready_directory(&self) -> Option<PathBuf> {
        self.inner
            .model
            .lock()
            .await
            .ready_directory(&self.inner.cache)
    }

    /// Download the missing files, resuming any partial ones.
    pub(crate) async fn download(&self) -> Result<(), ModelError> {
        let mut model = self.inner.model.lock().await;
        if model.local_path.is_some() {
            return Err(ModelError::Refused(
                "Clear the local folder to download the model",
            ));
        }
        match model.state {
            State::Downloading { .. } => return Ok(()),
            State::NotDownloaded | State::Failed(_) => {}
            State::Checking | State::Ready(_) => {
                return Err(ModelError::Refused("The model is not ready to download"))
            }
        }
        model.state = State::Downloading { downloaded: 0 };
        self.inner.start_job(&mut model, Inner::run_download);
        self.inner.publish(&model);
        Ok(())
    }

    /// Stop the download and remove what it wrote.
    pub(crate) async fn cancel(&self) -> Result<(), ModelError> {
        let mut model = self.inner.model.lock().await;
        if !matches!(model.state, State::Downloading { .. }) {
            return Ok(());
        }
        if let Some(job) = model.job.take() {
            job.cancel.cancel();
            // Resolves once the download has stopped writing.
            let _ = job.handle.await;
        }
        self.inner.remove_cache(&mut model).await
    }

    /// Remove the downloaded files.
    pub(crate) async fn delete(&self) -> Result<(), ModelError> {
        let mut model = self.inner.model.lock().await;
        if model.local_path.is_some() {
            return Err(ModelError::Refused(
                "A model in a local folder is not deleted by Vertebrae",
            ));
        }
        match model.state {
            State::Ready(VertebraeModelSource::Download) | State::Failed(_) => {}
            State::NotDownloaded => return Ok(()),
            _ => {
                return Err(ModelError::Refused(
                    "Wait for the model to finish before deleting it",
                ))
            }
        }
        self.inner.remove_cache(&mut model).await
    }

    /// Use the files in `path`, or the download when `path` is `None`, and
    /// check them. Choosing the same folder again checks it again.
    pub(crate) async fn use_path(&self, path: Option<PathBuf>) -> Result<(), ModelError> {
        let mut model = self.inner.model.lock().await;
        if matches!(model.state, State::Downloading { .. }) {
            return Err(ModelError::Refused(
                "Cancel the download before choosing a folder",
            ));
        }
        write_location(&self.inner.config.root, path.as_deref()).map_err(ModelError::SaveFolder)?;
        model.local_path = path;
        self.inner.start_check(&mut model);
        self.inner.publish(&model);
        Ok(())
    }
}

impl Inner {
    /// Run `job` in the background as the model's job. A job it replaces
    /// is only ever a check, which writes nothing, so it is cancelled
    /// without waiting for it.
    fn start_job<F>(
        self: &Arc<Self>,
        model: &mut Model,
        job: impl FnOnce(Arc<Self>, CancellationToken) -> F,
    ) where
        F: Future<Output = ()> + Send + 'static,
    {
        if let Some(previous) = model.job.take() {
            previous.cancel.cancel();
        }
        let cancel = CancellationToken::new();
        let handle = self
            .config
            .runtime
            .spawn(job(Arc::clone(self), cancel.clone()));
        model.job = Some(Job { cancel, handle });
    }

    fn start_check(self: &Arc<Self>, model: &mut Model) {
        model.state = State::Checking;
        let local_path = model.local_path.clone();
        self.start_job(model, |inner, cancel| inner.run_check(cancel, local_path));
    }

    async fn remove_cache(&self, model: &mut Model) -> Result<(), ModelError> {
        let removed = files::remove_cache(&self.cache).await;
        model.state = match &removed {
            Ok(()) => State::NotDownloaded,
            Err(error) => State::Failed(error.to_string()),
        };
        self.publish(model);
        removed
    }

    /// Apply a job's report unless the job has been cancelled. Operations
    /// cancel a job while holding the lock, so a report that gets the lock
    /// afterwards sees the cancellation.
    async fn update(&self, cancel: &CancellationToken, change: impl FnOnce(&mut Model)) {
        let mut model = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            model = self.model.lock() => model,
        };
        if cancel.is_cancelled() {
            return;
        }
        change(&mut model);
        self.publish(&model);
    }

    async fn finish(&self, cancel: &CancellationToken, state: State) {
        self.update(cancel, |model| {
            model.state = state;
            model.job = None;
        })
        .await;
    }

    /// Download, forwarding progress from a channel so the transfer never
    /// waits on the lock to report it.
    async fn run_download(self: Arc<Self>, cancel: CancellationToken) {
        let files = self.config.files;
        let (sender, mut progress) = tokio::sync::watch::channel(0);
        let download = async {
            let mut report = move |bytes| {
                sender.send_replace(bytes);
            };
            match (self.config.free_space)(&self.cache) {
                Ok(available) => {
                    let origin = &self.config.origin;
                    fetch::download_all(
                        &self.client,
                        origin,
                        &self.cache,
                        files,
                        available,
                        &cancel,
                        &mut report,
                    )
                    .await
                }
                Err(error) => Err(ModelError::FreeSpace(error)),
            }
        };
        let forward = async {
            let total = pinned::total_size(files).max(1);
            let mut shown = u64::MAX;
            while progress.changed().await.is_ok() {
                let downloaded = *progress.borrow_and_update();
                // One update per tenth of a percent is smooth enough to watch.
                let step = downloaded.saturating_mul(1000) / total;
                if step != shown {
                    shown = step;
                    self.update(&cancel, |model| {
                        model.state = State::Downloading { downloaded };
                    })
                    .await;
                }
            }
        };
        // The sender lives in the download, so forwarding ends with it.
        let (result, ()) = tokio::join!(download, forward);
        let state = match result {
            Ok(()) => State::Ready(VertebraeModelSource::Download),
            Err(error) => State::Failed(error.to_string()),
        };
        self.finish(&cancel, state).await;
    }

    async fn run_check(self: Arc<Self>, cancel: CancellationToken, local_path: Option<PathBuf>) {
        let (files, cache) = (self.config.files, self.cache.clone());
        let state = tokio::task::spawn_blocking(move || match local_path {
            Some(path) => match files::verify_directory(&path, files) {
                Ok(()) => State::Ready(VertebraeModelSource::LocalPath),
                Err(problem) => State::Failed(problem.to_string()),
            },
            None if files::cache_is_complete(&cache, files) => {
                State::Ready(VertebraeModelSource::Download)
            }
            None => State::NotDownloaded,
        })
        .await
        .unwrap_or_else(|error| State::Failed(error.to_string()));
        self.finish(&cancel, state).await;
    }

    fn publish(&self, model: &Model) {
        (self.config.publish)(self.snapshot(model));
    }

    fn snapshot(&self, model: &Model) -> VertebraeModelSnapshot {
        let total = pinned::total_size(self.config.files) as f64;
        let status = match &model.state {
            State::NotDownloaded => VertebraeModelStatus::NotDownloaded,
            State::Downloading { downloaded } => VertebraeModelStatus::Downloading {
                downloaded_bytes: *downloaded as f64,
                total_bytes: total,
            },
            State::Checking => VertebraeModelStatus::Checking,
            State::Ready(source) => VertebraeModelStatus::Ready {
                directory: model
                    .ready_directory(&self.cache)
                    .unwrap_or_default()
                    .display()
                    .to_string(),
                source: *source,
            },
            State::Failed(reason) => VertebraeModelStatus::Failed {
                reason: reason.clone(),
            },
        };
        VertebraeModelSnapshot {
            status,
            local_path: model
                .local_path
                .as_ref()
                .map(|path| path.display().to_string()),
            actions: model.actions(),
            size_bytes: total,
        }
    }
}

fn location_file(root: &Path) -> PathBuf {
    root.join("location.json")
}

fn read_location(root: &Path) -> Location {
    std::fs::read(location_file(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_location(root: &Path, local_path: Option<&Path>) -> io::Result<()> {
    let file = location_file(root);
    let Some(local_path) = local_path else {
        return crate::private_file::remove(&file);
    };
    std::fs::create_dir_all(root)?;
    let location = Location {
        local_path: Some(local_path.to_path_buf()),
    };
    crate::private_file::replace(&file, &serde_json::to_vec(&location)?)
}

#[tauri::command]
#[specta::specta]
pub async fn get_vertebrae_model(
    model: TauriState<'_, VertebraeModel>,
) -> Result<VertebraeModelSnapshot, CommandError> {
    Ok(model.snapshot().await)
}

/// Starts only from an explicit click in Settings.
#[tauri::command]
#[specta::specta]
pub async fn download_vertebrae_model(
    model: TauriState<'_, VertebraeModel>,
) -> Result<(), CommandError> {
    Ok(model.download().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_vertebrae_model_download(
    model: TauriState<'_, VertebraeModel>,
) -> Result<(), CommandError> {
    Ok(model.cancel().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_vertebrae_model(
    model: TauriState<'_, VertebraeModel>,
) -> Result<(), CommandError> {
    Ok(model.delete().await?)
}

/// Use the model files in `path`, or the download when `path` is empty.
/// Choosing the same folder again checks it again.
#[tauri::command]
#[specta::specta]
pub async fn set_vertebrae_model_path(
    model: TauriState<'_, VertebraeModel>,
    path: Option<String>,
) -> Result<(), CommandError> {
    let path = path
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    if path.as_ref().is_some_and(|path| !path.is_absolute()) {
        return Err(ModelError::Refused("Enter the full path of a folder").into());
    }
    Ok(model.use_path(path).await?)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;
    use std::time::Duration;

    use hegel::{generators as gs, TestCase};

    use super::fetch::tests::{Answer, Server};
    use super::files::tests::{fixture_bytes, fixture_files};
    use super::*;

    struct Harness {
        model: VertebraeModel,
        server: Server,
        published: Arc<StdMutex<Vec<VertebraeModelSnapshot>>>,
        root: tempfile::TempDir,
    }

    async fn harness(free_space: u64) -> Harness {
        let root = tempfile::tempdir().unwrap();
        let server = Server::start().await;
        let published = Arc::new(StdMutex::new(Vec::new()));
        let model = open(root.path(), &server, free_space, Arc::clone(&published));
        Harness {
            model,
            server,
            published,
            root,
        }
    }

    fn open(
        root: &Path,
        server: &Server,
        free_space: u64,
        published: Arc<StdMutex<Vec<VertebraeModelSnapshot>>>,
    ) -> VertebraeModel {
        VertebraeModel::new(Config {
            root: root.join("models"),
            files: fixture_files(),
            origin: server.origin.clone(),
            free_space: Box::new(move |_| Ok(free_space)),
            publish: Box::new(move |snapshot| published.lock().unwrap().push(snapshot)),
            runtime: tokio::runtime::Handle::current(),
        })
        .unwrap()
    }

    impl Harness {
        fn cache(&self) -> PathBuf {
            self.model.inner.cache.clone()
        }

        /// Wait until no job runs; returns what the section shows then.
        async fn settle(&self) -> VertebraeModelStatus {
            self.until(|status| {
                !matches!(
                    status,
                    VertebraeModelStatus::Downloading { .. } | VertebraeModelStatus::Checking
                )
            })
            .await
        }

        async fn until(
            &self,
            done: impl Fn(&VertebraeModelStatus) -> bool,
        ) -> VertebraeModelStatus {
            for _ in 0..5_000 {
                let status = self.model.snapshot().await.status;
                if done(&status) {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            panic!("model did not settle: {:?}", self.model.snapshot().await);
        }

        fn folder(&self, name: &str, damage: Option<usize>) -> PathBuf {
            let folder = self.root.path().join(name);
            std::fs::create_dir_all(&folder).unwrap();
            for (index, file) in fixture_files().iter().enumerate() {
                let mut bytes = fixture_bytes(index);
                match damage {
                    Some(damaged) if damaged == index && index == 0 => continue,
                    Some(damaged) if damaged == index => bytes[0] ^= 1,
                    _ => {}
                }
                std::fs::write(folder.join(file.name), bytes).unwrap();
            }
            folder
        }
    }

    fn failed(status: &VertebraeModelStatus) -> &str {
        match status {
            VertebraeModelStatus::Failed { reason } => reason,
            other => panic!("expected failed, got {other:?}"),
        }
    }

    /// Ticket criteria 1–3 and 6, through the operations the commands call.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn downloads_resume_reject_bad_files_and_refuse_without_space() {
        let total = pinned::total_size(fixture_files());
        let tight = harness(total - 1).await;
        assert_eq!(tight.settle().await, VertebraeModelStatus::NotDownloaded);
        tight.model.download().await.unwrap();
        assert!(failed(&tight.settle().await).contains("free disk space"));
        assert!(!tight.cache().exists(), "nothing written before refusing");
        assert!(tight.server.requests().is_empty());

        let h = harness(total).await;
        h.settle().await;
        // The second file drops mid-way, then arrives corrupted.
        h.server.script(&[Answer::Resume, Answer::Drop(120)]);
        h.model.download().await.unwrap();
        assert!(failed(&h.settle().await).contains("interrupted"));
        h.server.script(&[Answer::Corrupt]);
        h.model.download().await.unwrap();
        assert!(failed(&h.settle().await).contains("b.bin did not match"));
        h.model.download().await.unwrap();
        let VertebraeModelStatus::Ready { directory, source } = h.settle().await else {
            panic!("not ready: {:?}", h.model.snapshot().await);
        };
        assert_eq!(
            (PathBuf::from(directory), source),
            (h.cache(), VertebraeModelSource::Download)
        );
        files::verify_directory(&h.cache(), fixture_files()).unwrap();
        let requests = h.server.requests();
        assert_eq!(
            requests[1..4],
            [("b.bin", 0), ("b.bin", 120), ("b.bin", 0)],
            "{requests:?}"
        );
        assert_eq!(h.model.ready_directory().await, Some(h.cache()));
        let published = h.published.lock().unwrap().clone();
        assert_eq!(published.last(), Some(&h.model.snapshot().await));
    }

    /// Ticket criteria 4 and 5.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancel_delete_and_local_folders() {
        let h = harness(u64::MAX).await;
        h.settle().await;
        h.server.script(&[Answer::Resume, Answer::Hold]);
        h.model.download().await.unwrap();
        h.until(|status| {
            matches!(status, VertebraeModelStatus::Downloading { downloaded_bytes, .. } if *downloaded_bytes > 7.0)
        })
        .await;
        h.model.cancel().await.unwrap();
        assert_eq!(
            h.model.snapshot().await.status,
            VertebraeModelStatus::NotDownloaded
        );
        assert!(!h.cache().exists(), "cancel removes partial files");

        h.model.download().await.unwrap();
        assert!(matches!(
            h.settle().await,
            VertebraeModelStatus::Ready { .. }
        ));
        h.model.delete().await.unwrap();
        let snapshot = h.model.snapshot().await;
        assert_eq!(snapshot.status, VertebraeModelStatus::NotDownloaded);
        assert!(!h.cache().exists(), "delete frees the space");
        assert_eq!(
            snapshot.actions,
            [
                VertebraeModelAction::Download,
                VertebraeModelAction::ChoosePath
            ]
        );

        let requests = h.server.requests().len();
        let good = h.folder("good", None);
        h.model.use_path(Some(good.clone())).await.unwrap();
        assert_eq!(
            h.settle().await,
            VertebraeModelStatus::Ready {
                directory: good.display().to_string(),
                source: VertebraeModelSource::LocalPath
            }
        );
        assert_eq!(
            h.server.requests().len(),
            requests,
            "no download for a folder"
        );
        assert!(h.model.download().await.is_err());

        h.model
            .use_path(Some(h.folder("incomplete", Some(0))))
            .await
            .unwrap();
        assert_eq!(failed(&h.settle().await), "a.json is missing");
        h.model
            .use_path(Some(h.folder("mismatched", Some(2))))
            .await
            .unwrap();
        assert_eq!(
            failed(&h.settle().await),
            "c.gguf does not match the expected checksum"
        );

        // The folder is remembered on this machine.
        h.model.use_path(Some(good.clone())).await.unwrap();
        h.settle().await;
        let reopened = Harness {
            model: open(h.root.path(), &h.server, u64::MAX, Arc::default()),
            ..h
        };
        assert!(matches!(
            reopened.settle().await,
            VertebraeModelStatus::Ready { .. }
        ));
        assert_eq!(
            reopened.model.snapshot().await.local_path,
            Some(good.display().to_string())
        );
    }

    /**
     * Generated sequences of user operations, each followed by settling,
     * with the server's answers drawn too. After every step:
     * - an offered action is accepted, and one not offered changes nothing;
     * - ready from the download ⇒ the cache verifies;
     * - not downloaded or failed without a folder ⇒ the cache is incomplete;
     * - after Cancel or Delete ⇒ no cache directory;
     * - with a folder set ⇒ no request reaches the server, and the folder's
     *   own state (complete or not) decides ready/failed;
     * - the last published snapshot is what the section shows.
     */
    #[hegel::test(test_cases = 60)]
    fn the_section_shows_what_is_on_disk(tc: TestCase) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let h = harness(u64::MAX).await;
            h.settle().await;
            let good = h.folder("good", None);
            let broken = h.folder("broken", Some(1));
            for _ in 0..tc.draw(gs::integers::<usize>().max_value(8)) {
                let before = h.model.snapshot().await;
                let requests = h.server.requests().len();
                let (action, result) = match tc.draw(gs::integers::<u8>().max_value(5)) {
                    0 => {
                        let answer = match tc.draw(gs::integers::<u8>().max_value(3)) {
                            0 => Answer::Resume,
                            1 => Answer::Drop(tc.draw(gs::integers::<usize>().max_value(400))),
                            2 => Answer::Corrupt,
                            _ => Answer::Unavailable,
                        };
                        h.server.script(&[answer]);
                        (VertebraeModelAction::Download, h.model.download().await)
                    }
                    1 => (VertebraeModelAction::Delete, h.model.delete().await),
                    2 => (VertebraeModelAction::Cancel, h.model.cancel().await),
                    3 => (
                        VertebraeModelAction::ChoosePath,
                        h.model.use_path(Some(good.clone())).await,
                    ),
                    4 => (
                        VertebraeModelAction::ChoosePath,
                        h.model.use_path(Some(broken.clone())).await,
                    ),
                    _ => (
                        VertebraeModelAction::ChoosePath,
                        h.model.use_path(None).await,
                    ),
                };
                if before.actions.contains(&action) {
                    assert!(result.is_ok(), "{action:?} offered but refused: {result:?}");
                } else {
                    let after = h.model.snapshot().await;
                    assert_eq!(after.status, before.status, "{action:?} not offered");
                }
                h.server.script.lock().unwrap().clear();
                let status = h.settle().await;
                let snapshot = h.model.snapshot().await;
                match (&status, &snapshot.local_path) {
                    (_, Some(path)) => {
                        assert_eq!(h.server.requests().len(), requests);
                        assert_eq!(
                            *path == good.display().to_string(),
                            matches!(status, VertebraeModelStatus::Ready { .. })
                        );
                    }
                    (VertebraeModelStatus::Ready { .. }, None) => {
                        files::verify_directory(&h.cache(), fixture_files()).unwrap();
                    }
                    (
                        VertebraeModelStatus::NotDownloaded | VertebraeModelStatus::Failed { .. },
                        None,
                    ) => {
                        assert!(!files::cache_is_complete(&h.cache(), fixture_files()));
                    }
                    (other, _) => panic!("unsettled {other:?}"),
                }
                let removing = matches!(
                    action,
                    VertebraeModelAction::Delete | VertebraeModelAction::Cancel
                );
                if removing && before.actions.contains(&action) {
                    assert!(!h.cache().exists());
                }
                if let Some(published) = h.published.lock().unwrap().last() {
                    assert_eq!(published, &snapshot);
                }
            }
        });
    }
}
