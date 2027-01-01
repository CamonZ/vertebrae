//! Keeps this installation up to date: looks for releases, downloads the one
//! that was approved, and has it installed once no work is interrupted.
//!
//! The installation itself runs in a process of its own, see
//! [`vertebrae_installer::bundle_update`]. Its journal is what survives the
//! restart, so a daemon that finds an unfinished update has it finished.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, watch};
use vertebrae_installer::bundle_manifest::{BUNDLE_TARGET, BundleRelease, Channel, select_bundle};
use vertebrae_installer::bundle_update::{
    self, BundleStaging, BundleUpdate, Installation, cancel_waiting_update, expect_app_to_close,
    is_being_applied, latest_update, reopen_closed_app,
};
use vertebrae_installer::daemon_control::LocalServerConnection;
pub use vertebrae_installer::update_status::{
    ActiveWork, OfferedUpdate, UpdateProgress, UpdateStatus,
};
use vertebrae_installer::{
    DAEMON_BIN, DaemonRelease, MAX_MANIFEST_BYTES, ServiceStatus, TRUSTED_MANIFEST_KEYS,
    UpdatePhase,
};

use crate::host::LocalHost;
use crate::resources::StepPause;

/// The hidden `vtb-daemon` subcommand that installs the recorded update.
pub const APPLY_COMMAND: &str = "apply-update";

const CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// How often a waiting update looks whether it can go on.
const IDLE_POLL: Duration = Duration::from_secs(5);
/// How long an app that said it closes may take.
const CLOSE_LIMIT: Duration = Duration::from_secs(30);
const CLOSE_POLL: Duration = Duration::from_millis(250);
/// For one question to a daemon that was just started.
const ANSWER_LIMIT: Duration = Duration::from_secs(1);
/// Before an update that could not be finished is tried again.
const RETRY_INTERVAL: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Without any data. A large package may take much longer in total.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// Work that is held back while the update is installed.
struct Pause {
    _steps: StepPause,
    _chats: vertebrae_chat_runtime::ChatPause,
}

pub struct Updates {
    local_host: Arc<LocalHost>,
    running: DaemonRelease,
    source: UpdateSource,
    state: Mutex<State>,
    /// Held while the waiting update is looked at, so the app's request and
    /// the background task never take each other for running work.
    turn: tokio::sync::Mutex<()>,
    /// Ends the wait for the next check early.
    wake: Notify,
}

#[derive(Default)]
struct State {
    disabled: Option<String>,
    offer: Option<BundleRelease>,
    check_error: Option<String>,
    approved: Option<Approval>,
    /// What the journal does not know. Without it, the journal tells how the
    /// latest update ended.
    progress: Option<UpdateProgress>,
    /// Keeps the computer idle from the app's promise to close on.
    closing: Option<Pause>,
}

/// The release the user agreed to install.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Approval {
    version: String,
    build: String,
}

/// Where releases come from, and who may sign them.
pub struct UpdateSource {
    pub client: Result<reqwest::Client, String>,
    pub trusted_keys: Vec<String>,
    /// Serves the path of every address, in tests.
    pub server: Option<String>,
}

/// The running service. Dropping it does not stop the service.
pub struct UpdateService {
    updates: Arc<Updates>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl UpdateService {
    /// Stop the service and let chats and steps go on. An installation that
    /// was started goes on without this process.
    pub async fn shutdown(self) {
        let _ = self.stop.send(true);
        self.task.abort();
        let _ = self.task.await;
        self.updates.lock().closing = None;
    }
}

impl Updates {
    pub fn new(local_host: Arc<LocalHost>, running: DaemonRelease) -> Self {
        Self::with_source(local_host, running, UpdateSource::github())
    }

    pub fn with_source(
        local_host: Arc<LocalHost>,
        running: DaemonRelease,
        source: UpdateSource,
    ) -> Self {
        Self {
            local_host,
            running,
            source,
            state: Mutex::default(),
            turn: tokio::sync::Mutex::default(),
            wake: Notify::new(),
        }
    }

    /// Look for releases and finish updates in the background, if `data_dir`
    /// belongs to an installation that can be updated.
    pub fn start(self: &Arc<Self>, data_dir: PathBuf) -> UpdateService {
        let (stop, stopped) = watch::channel(false);
        let updates = Arc::clone(self);
        // Nothing can ask for an update before it is known to be possible.
        self.lock().disabled = Some("This installation is still being checked".to_string());

        let task = tokio::spawn(async move {
            let running = updates.running.clone();
            let disabled = blocking(move || Ok(why_disabled(&running, &data_dir)))
                .await
                .unwrap_or_else(Some);
            if let Some(reason) = &disabled {
                tracing::info!(reason, "This installation does not update itself");
            }
            let enabled = disabled.is_none();
            updates.lock().disabled = disabled;
            if enabled {
                updates.run(stopped).await;
            }
        });
        UpdateService {
            updates: Arc::clone(self),
            stop,
            task,
        }
    }

    pub fn status(&self) -> UpdateStatus {
        let state = self.lock();
        let progress = match &state.progress {
            Some(progress) => progress.clone(),
            None if state.disabled.is_some() => UpdateProgress::None,
            None => recorded_progress(),
        };
        UpdateStatus {
            version: self.running.version.clone(),
            build: self.running.build.clone(),
            disabled: state.disabled.clone(),
            available: state.offer.as_ref().map(|offer| OfferedUpdate {
                version: offer.daemon.version.clone(),
                build: offer.daemon.build.clone(),
                download_bytes: offer.artifact.size,
            }),
            check_error: state.check_error.clone(),
            progress,
        }
    }

    /// Look for a newer release.
    pub async fn check(&self) -> UpdateStatus {
        if self.lock().disabled.is_none() {
            let found = self.find_update().await;
            let mut state = self.lock();
            match found {
                Ok(offer) => {
                    state.offer = offer;
                    state.check_error = None;
                }
                Err(error) => {
                    tracing::warn!(error, "Could not look for a newer release");
                    state.check_error = Some(error);
                }
            }
        }
        self.status()
    }

    /// Download the release the user approved, and install it when no work is
    /// interrupted.
    pub fn install(&self, version: String, build: String) -> Result<UpdateStatus, String> {
        {
            let mut state = self.lock();
            if let Some(reason) = &state.disabled {
                return Err(reason.clone());
            }
            let offer = state
                .offer
                .as_ref()
                .filter(|offer| offer.daemon.version == version && offer.daemon.build == build)
                .ok_or_else(|| format!("{version} ({build}) is not the release on offer"))?;
            let total_bytes = offer.artifact.size;

            let recorded = latest_update().map_err(|error| error.to_string())?;
            let unfinished = recorded.is_some_and(|(phase, ..)| !phase.is_terminal());
            if state.approved.is_some() || unfinished {
                return Err("Another update is not finished yet".to_string());
            }
            state.progress = Some(UpdateProgress::Downloading {
                version: version.clone(),
                received_bytes: 0,
                total_bytes,
            });
            state.approved = Some(Approval { version, build });
        }
        self.wake.notify_one();
        Ok(self.status())
    }

    /// Install the update that waits for the app, which closes once this
    /// returns. The app opens again when a daemon serves it.
    pub async fn close_app(&self) -> Result<UpdateStatus, String> {
        if let Some(reason) = &self.lock().disabled {
            return Err(reason.clone());
        }
        let _turn = self.turn.lock().await;

        let waiting = blocking(latest_update).await?;
        let waiting = waiting.filter(|(phase, ..)| *phase == UpdatePhase::Claimed);
        let Some((_, target, bundle)) = waiting else {
            return Err("No update waits for Vertebrae to close".to_string());
        };
        if bundle.reopen_app {
            return Ok(self.status());
        }

        let version = target.version;
        let paused = match self.pause().await {
            Ok(paused) => paused,
            Err(reason) => {
                self.lock().progress = Some(UpdateProgress::Waiting { version, reason });
                let work = match reason {
                    ActiveWork::WorkflowStep => "a workflow step",
                    ActiveWork::Chat | ActiveWork::OpenApp => "a chat",
                };
                return Err(format!("The update cannot start while {work} is running"));
            }
        };
        blocking(expect_app_to_close).await?;
        {
            let mut state = self.lock();
            state.closing = Some(paused);
            state.progress = Some(UpdateProgress::Installing { version });
        }
        self.wake.notify_one();
        Ok(self.status())
    }

    /// Look for releases and finish updates until the future is dropped. Use
    /// [`Self::start`], unless this is known to be the installed daemon.
    pub async fn run(self: Arc<Self>, stopped: watch::Receiver<bool>) {
        if let Err(error) = blocking(bundle_update::remove_leftovers).await {
            tracing::warn!(error, "Could not remove the files of the last update");
        }

        loop {
            let pause = match self.advance(&stopped).await {
                Ok(pause) => pause,
                Err(error) => {
                    tracing::error!(error, "The update could not go on");
                    RETRY_INTERVAL
                }
            };
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = self.wake.notified() => {}
            }
        }
    }

    /// Do what is next, and return when to look again.
    async fn advance(
        self: &Arc<Self>,
        stopped: &watch::Receiver<bool>,
    ) -> Result<Duration, String> {
        let approved = self.lock().approved.clone();
        if let Some(approval) = approved {
            self.download(&approval, stopped).await;
            self.lock().approved = None;
        }

        let Some((phase, target, bundle)) = blocking(latest_update).await? else {
            self.check().await;
            return Ok(CHECK_INTERVAL);
        };
        if phase.is_terminal() {
            if bundle.reopen_app {
                if blocking(is_being_applied).await? {
                    return Ok(IDLE_POLL);
                }
                // The process that installed the update did not get to it.
                blocking(reopen_closed_app).await?;
            }
            self.check().await;
            return Ok(CHECK_INTERVAL);
        }
        self.finish(phase, target, bundle).await
    }

    async fn find_update(&self) -> Result<Option<BundleRelease>, String> {
        let target = BUNDLE_TARGET.ok_or("No release supports this computer")?;
        let channel = Channel::of(&self.running.version).ok_or("This daemon is not a release")?;
        let installation = blocking(Installation::detect).await?;

        let manifest = self.source.manifest(channel).await?;
        let keys: Vec<&str> = self
            .source
            .trusted_keys
            .iter()
            .map(String::as_str)
            .collect();
        let distribution = installation.distribution();
        let release = select_bundle(&manifest, channel, distribution, target, &keys)
            .map_err(|error| error.to_string())?;
        let newer = channel.is_update(&self.running.version, &release.daemon.version);
        Ok(newer.then_some(release))
    }

    async fn download(self: &Arc<Self>, approval: &Approval, stopped: &watch::Receiver<bool>) {
        let result = self.fetch_and_stage(approval, stopped.clone()).await;
        self.lock().progress = result.err().map(|reason| {
            tracing::error!(
                version = approval.version,
                reason,
                "No update was installed"
            );
            UpdateProgress::Failed {
                version: approval.version.clone(),
                reason,
            }
        });
    }

    /// Get the release from a fresh manifest, because the offer may be old.
    async fn fetch_and_stage(
        self: &Arc<Self>,
        approval: &Approval,
        stopped: watch::Receiver<bool>,
    ) -> Result<(), String> {
        let release = self.find_update().await?;
        let release = release
            .filter(|release| {
                release.daemon.version == approval.version && release.daemon.build == approval.build
            })
            .ok_or("This release is no longer on offer")?;

        // One thread keeps the update lock from the download to the journal.
        let updates = Arc::clone(self);
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let installation = Installation::detect().map_err(|error| error.to_string())?;
            let staging = BundleStaging::begin(installation, release.clone())
                .map_err(|error| error.to_string())?;
            runtime.block_on(updates.download_package(&release, &staging, stopped))?;
            staging.finish().map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }

    async fn download_package(
        &self,
        release: &BundleRelease,
        staging: &BundleStaging,
        mut stopped: watch::Receiver<bool>,
    ) -> Result<(), String> {
        let package = staging.package_path();
        let stored = |error: std::io::Error| format!("Could not store the package: {error}");
        let mut file = std::fs::File::create(package).map_err(stored)?;
        let download = async {
            let mut response = self.source.get(&release.artifact.url).await?;
            let mut received_bytes = 0;
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                received_bytes += chunk.len() as u64;
                if received_bytes > release.artifact.size {
                    return Err("The package is larger than the signed manifest says".to_string());
                }
                file.write_all(&chunk).map_err(stored)?;
                self.lock().progress = Some(UpdateProgress::Downloading {
                    version: release.daemon.version.clone(),
                    received_bytes,
                    total_bytes: release.artifact.size,
                });
            }
            Ok(())
        };
        tokio::select! {
            result = download => result,
            _ = stopped.wait_for(|stopped| *stopped) => Err("vtb-daemon is stopping".to_string()),
        }
    }

    /// Install the recorded update, or wait for what it would interrupt.
    async fn finish(
        &self,
        phase: UpdatePhase,
        target: DaemonRelease,
        bundle: BundleUpdate,
    ) -> Result<Duration, String> {
        let version = target.version.clone();
        let turn = self.turn.lock().await;
        if blocking(is_being_applied).await? {
            self.lock().progress = None;
            return Ok(IDLE_POLL);
        }
        if phase == UpdatePhase::Claimed && !self.is_update(&target) {
            let running = self.running.version.clone();
            blocking(move || cancel_waiting_update(&format!("{running} is already installed")))
                .await?;
            self.lock().progress = None;
            return Ok(Duration::ZERO);
        }

        let closing = self.lock().closing.take();
        let app_closes = bundle.reopen_app || closing.is_some();
        let paused = match closing {
            Some(paused) => Ok(paused),
            None => self.pause().await,
        };
        drop(turn);
        let ready = match paused {
            Ok(paused) => self
                .app_closed(bundle.installation, app_closes)
                .await?
                .then_some(paused)
                .ok_or(ActiveWork::OpenApp),
            Err(reason) => Err(reason),
        };
        let paused = match ready {
            Ok(paused) => paused,
            Err(reason) => {
                self.lock().progress = Some(UpdateProgress::Waiting { version, reason });
                if app_closes && phase == UpdatePhase::Claimed {
                    blocking(reopen_closed_app).await?;
                }
                return Ok(IDLE_POLL);
            }
        };

        tracing::info!(version, "Installing an update");
        self.lock().progress = Some(UpdateProgress::Installing { version });
        // Usually this daemon is stopped before the process ends.
        let applied = apply_outside_service().await;
        drop(paused);

        let recorded = blocking(latest_update).await?.map(|(phase, ..)| phase);
        if recorded.is_some_and(UpdatePhase::is_terminal) {
            self.lock().progress = None;
            return Ok(Duration::ZERO);
        }
        let error = applied
            .err()
            .unwrap_or_else(|| "The installation ended early".to_string());
        if app_closes && recorded == Some(UpdatePhase::Claimed) {
            // Nothing changed. The user gets the app back, and the reason.
            blocking(move || cancel_waiting_update(&error)).await?;
            self.lock().progress = None;
            return Ok(Duration::ZERO);
        }
        Err(error)
    }

    /// Whether the app is closed. One that `closes` now gets time for it.
    async fn app_closed(&self, installation: Installation, closes: bool) -> Result<bool, String> {
        let limit = if closes { CLOSE_LIMIT } else { Duration::ZERO };
        let started = tokio::time::Instant::now();
        loop {
            let installation = installation.clone();
            if !blocking(move || installation.is_open()).await? {
                return Ok(true);
            }
            if started.elapsed() >= limit {
                return Ok(false);
            }
            tokio::time::sleep(CLOSE_POLL).await;
        }
    }

    fn is_update(&self, target: &DaemonRelease) -> bool {
        Channel::of(&self.running.version)
            .is_some_and(|channel| channel.is_update(&self.running.version, &target.version))
    }

    /// Hold back new work, unless there is some now.
    async fn pause(&self) -> Result<Pause, ActiveWork> {
        let steps = self.local_host.resources().pause_if_idle();
        let steps = steps.ok_or(ActiveWork::WorkflowStep)?;
        let chats = self.local_host.client().pause_if_idle().await;
        let chats = chats.ok_or(ActiveWork::Chat)?;
        Ok(Pause {
            _steps: steps,
            _chats: chats,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How the latest update went, as the journal tells it.
fn recorded_progress() -> UpdateProgress {
    let (phase, target, bundle) = match latest_update() {
        Ok(Some(update)) => update,
        Ok(None) => return UpdateProgress::None,
        Err(error) => {
            tracing::warn!(%error, "Could not read how the last update went");
            return UpdateProgress::None;
        }
    };

    let version = target.version;
    let reason = bundle.failure.unwrap_or_default();
    match phase {
        UpdatePhase::Done => UpdateProgress::Installed { version },
        UpdatePhase::Rolled | UpdatePhase::Deferred => {
            UpdateProgress::RolledBack { version, reason }
        }
        UpdatePhase::Manual => UpdateProgress::Held { version, reason },
        UpdatePhase::Idle
        | UpdatePhase::Claimed
        | UpdatePhase::Prepared
        | UpdatePhase::Installed
        | UpdatePhase::Undo
        | UpdatePhase::Reserved
        | UpdatePhase::Launched => UpdateProgress::Installing { version },
    }
}

/// Install the recorded update. Runs as [`APPLY_COMMAND`].
pub async fn apply_update() -> Result<(), String> {
    blocking(|| bundle_update::apply_pending_update(serves_release)).await
}

/// Check that the process `pid` answers as `expected` on the local server,
/// asking in the way the app and `vtb` do. Must run on a blocking thread.
fn serves_release(pid: u32, expected: &DaemonRelease) -> Result<(), String> {
    let data_dir = vertebrae_installer::data_dir().map_err(|error| error.to_string())?;
    let server = vertebrae_installer::daemon_control::read_local_server_connection_in(&data_dir)?;
    if server.pid != pid {
        return Err(format!(
            "the local server belongs to process {}",
            server.pid
        ));
    }

    let (version, build) = tokio::runtime::Handle::current()
        .block_on(ask_for_release(&server))
        .map_err(|error| format!("the local server did not answer: {error}"))?;
    if version != expected.version || build != expected.build {
        return Err(format!("the local server belongs to {version} ({build})"));
    }
    Ok(())
}

async fn ask_for_release(server: &LocalServerConnection) -> Result<(String, String), String> {
    let failed = |error: reqwest::Error| error.to_string();
    // A proxy must not see the daemon's token.
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(ANSWER_LIMIT)
        .build()
        .map_err(failed)?;
    let answer: serde_json::Value = client
        .post(format!("{}/api/v1/rpc", server.http_url))
        .bearer_auth(&server.bearer_token)
        .json(&serde_json::json!({ "op": "update_status" }))
        .send()
        .await
        .map_err(failed)?
        .json()
        .await
        .map_err(failed)?;

    // Read loosely, because the daemon may be newer than this one.
    let text = |field: &str| answer["data"]["value"][field].as_str().map(str::to_string);
    text("version")
        .zip(text("build"))
        .ok_or_else(|| format!("it does not say its release: {answer}"))
}

/// Why the daemon running from `data_dir` must not replace the installation.
fn why_disabled(running: &DaemonRelease, data_dir: &Path) -> Option<String> {
    let installed = || -> Result<bool, vertebrae_installer::InstallerError> {
        let binary = vertebrae_installer::data_bin_dir()?.join(DAEMON_BIN);
        let status = vertebrae_installer::service_status()?;
        let pid = std::process::id();
        Ok(
            vertebrae_installer::daemon_control::worktree_directory().is_none()
                && data_dir == vertebrae_installer::data_dir()?
                && is_this_executable(&binary)
                && status == (ServiceStatus::Running { pid }),
        )
    };

    if BUNDLE_TARGET.is_none() {
        return Some("No release supports this computer".to_string());
    }
    if running.build == "dev" {
        return Some("This daemon is not a release".to_string());
    }
    match installed() {
        Ok(true) => None,
        Ok(false) => Some("This daemon is not the installed service".to_string()),
        Err(error) => Some(error.to_string()),
    }
}

fn is_this_executable(binary: &Path) -> bool {
    let this = std::env::current_exe().and_then(|path| path.canonicalize());
    matches!((this, binary.canonicalize()), (Ok(this), Ok(binary)) if this == binary)
}

/// Run [`APPLY_COMMAND`] where stopping this service does not end it.
async fn apply_outside_service() -> Result<(), String> {
    let failed = |error: &dyn std::fmt::Display| format!("Could not install the update: {error}");
    let mut command = apply_command().map_err(|error| failed(&error))?;
    let status = command.status().await.map_err(|error| failed(&error))?;
    if !status.success() {
        return Err(failed(&status));
    }
    Ok(())
}

fn apply_command() -> Result<tokio::process::Command, Box<dyn std::error::Error + Send + Sync>> {
    let daemon = vertebrae_installer::data_bin_dir()?.join(DAEMON_BIN);
    let logs = vertebrae_installer::log_dir()?;
    std::fs::create_dir_all(&logs)?;
    let log_path = logs.join("update.log");
    let log = std::fs::File::options()
        .create(true)
        .append(true)
        .open(&log_path)?;

    // launchd ends a service's process group, and systemd its whole cgroup.
    let mut command = if cfg!(target_os = "linux") {
        let mut command = tokio::process::Command::new("systemd-run");
        command
            .args(["--user", "--quiet", "--collect", "--wait"])
            .arg("--unit=vertebrae-update")
            .arg(format!(
                "--property=StandardError=append:{}",
                log_path.display()
            ))
            .arg("--")
            .arg(daemon);
        command
    } else {
        let mut command = tokio::process::Command::new(daemon);
        #[cfg(unix)]
        command.process_group(0);
        command
    };
    command
        .arg(APPLY_COMMAND)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    Ok(command)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, vertebrae_installer::InstallerError> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

impl UpdateSource {
    fn github() -> Self {
        let client = reqwest::Client::builder()
            .https_only(true)
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .build();
        Self {
            client: client.map_err(|error| error.to_string()),
            trusted_keys: TRUSTED_MANIFEST_KEYS
                .iter()
                .map(ToString::to_string)
                .collect(),
            server: None,
        }
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response, String> {
        let failed = |error: &dyn std::fmt::Display| format!("The download failed: {error}");
        let mut url = reqwest::Url::parse(url).map_err(|error| failed(&error))?;
        if let Some(server) = &self.server {
            url = reqwest::Url::parse(&format!("{server}{}", url.path()))
                .map_err(|error| failed(&error))?;
        }

        let response = self.client.as_ref()?.get(url).send().await;
        response
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| failed(&error))
    }

    async fn manifest(&self, channel: Channel) -> Result<Vec<u8>, String> {
        let mut response = self.get(&channel.manifest_url()).await?;
        let mut manifest = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if manifest.len() + chunk.len() > MAX_MANIFEST_BYTES {
                return Err("The release manifest exceeds the size limit".to_string());
            }
            manifest.extend_from_slice(&chunk);
        }
        Ok(manifest)
    }
}
