//! Shared Tauri-free daemon enrollment, worktree control, detached-process
//! identification/drain, and autostart bootstrap helpers.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::disk::FileLock;
use crate::error::InstallerError;
use crate::release::{BinaryRelease, DaemonRelease};
use crate::service::ServiceRelaunch;

pub const DAEMON_BINARY: &str = "vtb-daemon";
/// Overrides the daemon data directory so worktree daemons do not collide with
/// the installed one.
pub const WORKTREE_DAEMON_DIR_ENV: &str = "VTB_WORKTREE_DAEMON_DIR";
pub const USAGE_ERROR: i32 = 2;
pub const OUTDATED_DAEMON: &str =
    "This vtb-daemon is too old to report its registration. Install it again from Tools.";
pub const DAEMON_NAME_MAX_CHARS: usize = 100;
pub const DAEMON_NAME_ATTEMPTS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DaemonEnrollment {
    NotEnrolled,
    Enrolled { daemon_id: String, endpoint: String },
    Retired { daemon_id: String, endpoint: String },
    Legacy { daemon_id: String, endpoint: String },
}

/// What the connected account's backend says about this computer's enrollment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum EnrollmentCheck {
    /// Nothing is enrolled, or the backend did not answer.
    Unverified,
    /// The connected account has no such daemon.
    OtherAccount,
    /// The daemon is bound to another installation.
    OtherLocation,
    /// The account's daemon, not bound to any installation.
    Unlinked {
        registered_name: String,
        /// Whether the backend supports binding it.
        can_link: bool,
    },
    /// The account's daemon, bound to this installation.
    Verified { registered_name: String },
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalDaemonStatus {
    pub enrollment: DaemonEnrollment,
    pub check: EnrollmentCheck,
    pub computer_name: String,
}

/// Loopback discovery descriptor written by `vtb-daemon` at
/// `<daemon_data_dir>/ipc/local-server.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LocalServerConnection {
    pub protocol_version: u32,
    pub host: String,
    pub port: u16,
    pub http_url: String,
    pub ws_url: String,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub boot_epoch: u64,
    pub pid: u32,
    pub bearer_token: String,
}

#[derive(Deserialize)]
struct RawLocalServerDescriptor {
    protocol_version: u32,
    host: String,
    port: u16,
    http_url: String,
    ws_url: String,
    boot_epoch: u64,
    pid: u32,
    bearer_token: String,
}

/// Read the loopback discovery descriptor from
/// `<daemon_data_dir>/ipc/local-server.json`.
pub fn read_local_server_connection() -> Result<LocalServerConnection, String> {
    let data_dir = daemon_data_dir()
        .map_err(|error| format!("Could not locate daemon data directory: {error}"))?;
    read_local_server_connection_in(&data_dir)
}

/// [`read_local_server_connection`] of the daemon that runs in `data_dir`.
pub fn read_local_server_connection_in(data_dir: &Path) -> Result<LocalServerConnection, String> {
    let path = data_dir.join("ipc").join("local-server.json");
    let raw = std::fs::read_to_string(&path).map_err(|error| {
        format!(
            "Local server descriptor unavailable at {}: {error}",
            path.display()
        )
    })?;
    let desc: RawLocalServerDescriptor = serde_json::from_str(&raw).map_err(|error| {
        format!(
            "Invalid local server descriptor at {}: {error}",
            path.display()
        )
    })?;
    Ok(LocalServerConnection {
        protocol_version: desc.protocol_version,
        host: desc.host,
        port: desc.port,
        http_url: desc.http_url,
        ws_url: desc.ws_url,
        boot_epoch: desc.boot_epoch,
        pid: desc.pid,
        bearer_token: desc.bearer_token,
    })
}

/// The worktree daemon's directory: `VTB_WORKTREE_DAEMON_DIR` when set,
/// otherwise the one inside the checkout this process runs from. `None` for an
/// installed app.
pub fn worktree_directory() -> Option<PathBuf> {
    std::env::var_os(WORKTREE_DAEMON_DIR_ENV)
        .filter(|directory| !directory.is_empty())
        // The daemon runs in another directory, so a relative path would name
        // a different place there.
        .map(|directory| std::path::absolute(&directory).unwrap_or_else(|_| directory.into()))
        .or_else(|| crate::checkout::root().map(|root| crate::checkout::daemon_directory(&root)))
}

/// The data directory of the daemon this process belongs with: the worktree
/// daemon's directory in worktree mode, otherwise the app data directory.
///
/// The daemon and its clients both resolve it here so they agree on where the
/// daemon keeps its files.
pub fn daemon_data_dir() -> Result<PathBuf, crate::error::InstallerError> {
    worktree_directory().map_or_else(crate::paths::data_dir, Ok)
}

pub fn worktree_command(
    script: &Path,
    directory: &Path,
    action: &str,
    binary: Option<&Path>,
) -> Result<String, String> {
    let output = Command::new("python3")
        .arg(script)
        .arg(directory)
        .arg(action)
        .args(binary)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Could not run worktree daemon control: {error}"))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Result reported by `vtb-daemon register`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredDaemon {
    pub daemon_id: String,
    pub endpoint: String,
    pub display_name: String,
    /// Absent when the backend predates locations.
    pub location_id: Option<String>,
}

/// Register and enroll this computer via `vtb-daemon register`.
pub fn register_daemon(
    binary: &Path,
    computer: &str,
    replace_existing: bool,
) -> Result<RegisteredDaemon, String> {
    let mut command = Command::new(binary);
    command.args(["register", "--computer", computer]);
    if replace_existing {
        command.arg("--replace-existing");
    }
    let output = command
        .output()
        .map_err(|error| format!("Could not run vtb-daemon: {error}"))?;
    if output.status.code() == Some(USAGE_ERROR) {
        return Err(OUTDATED_DAEMON.to_string());
    }
    if !output.status.success() {
        return Err(error_line(
            &output.stderr,
            "vtb-daemon could not register this computer",
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| {
        format!(
            "vtb-daemon reported an unreadable registration: {error} (stdout {} bytes, stderr {} bytes)",
            output.stdout.len(),
            output.stderr.len()
        )
    })
}

/// Ask `vtb-daemon` what the backend knows about `daemon_id`.
pub fn check_enrollment(binary: &Path, daemon_id: &str) -> EnrollmentCheck {
    Command::new(binary)
        .args(["registered-name", "--daemon-id", daemon_id])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice(&output.stdout).ok())
        .unwrap_or(EnrollmentCheck::Unverified)
}

pub fn enrollment_status(binary: &Path) -> Result<DaemonEnrollment, String> {
    let output = Command::new(binary)
        .arg("enrollment-status")
        .output()
        .map_err(|error| format!("Could not run vtb-daemon: {error}"))?;
    if output.status.code() == Some(USAGE_ERROR) {
        return Err(OUTDATED_DAEMON.to_string());
    }
    if !output.status.success() {
        return Err(error_line(
            &output.stderr,
            "vtb-daemon could not read its enrollment",
        ));
    }

    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("vtb-daemon reported an unreadable enrollment: {error}"))
}

pub fn enroll(
    binary: &Path,
    endpoint: &str,
    daemon_id: &str,
    token: &str,
    replace_existing: bool,
) -> Result<(), String> {
    let mut command = Command::new(binary);
    command
        .args([
            "enroll",
            "--endpoint",
            endpoint,
            "--daemon-id",
            daemon_id,
            "--token-stdin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if replace_existing {
        command.arg("--replace-existing");
    }

    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not run vtb-daemon: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(token.as_bytes())
            .map_err(|error| format!("Could not hand the token to vtb-daemon: {error}"))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|error| format!("vtb-daemon did not finish enrolling: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(error_line(
            &output.stderr,
            "vtb-daemon could not enroll this computer",
        ))
    }
}

pub fn name_candidates(computer: &str) -> impl Iterator<Item = String> + '_ {
    (1..=DAEMON_NAME_ATTEMPTS).filter_map(move |attempt| {
        let suffix = if attempt == 1 {
            String::new()
        } else {
            format!(" {attempt}")
        };
        let base = daemon_name(computer, DAEMON_NAME_MAX_CHARS - suffix.chars().count())?;
        Some(format!("{base}{suffix}"))
    })
}

pub fn daemon_name(computer: &str, max_chars: usize) -> Option<String> {
    let name: String = computer.trim().chars().take(max_chars).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_string())
}

pub fn error_line(stderr: &[u8], fallback: &str) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    lines
        .iter()
        .rev()
        .find_map(|line| line.strip_prefix("error: "))
        .or_else(|| lines.last().copied())
        .map_or_else(|| fallback.to_string(), str::to_string)
}

pub fn spawn_detached_daemon(binary: &Path) -> Result<(), String> {
    let mut command = Command::new(binary);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .spawn()
        .map_err(|error| format!("Could not spawn {}: {error}", binary.display()))?;
    Ok(())
}

pub fn ensure_non_worktree_daemon_running<R, B, S>(
    binary: &Path,
    plist_installed: bool,
    start_registered: R,
    bootstrap_installed: B,
    spawn_detached: S,
) -> Result<(), String>
where
    R: FnOnce() -> Result<ServiceRelaunch, String>,
    B: FnOnce() -> Result<ServiceRelaunch, String>,
    S: FnOnce(&Path) -> Result<(), String>,
{
    match start_registered() {
        Ok(ServiceRelaunch::NotRegistered) if plist_installed => match bootstrap_installed()? {
            ServiceRelaunch::Restarted { .. } => Ok(()),
            ServiceRelaunch::NotRegistered => {
                Err("Daemon LaunchAgent plist disappeared before bootstrap".to_string())
            }
        },
        Ok(ServiceRelaunch::NotRegistered) => spawn_detached(binary),
        Ok(_) => Ok(()),
        #[cfg(target_os = "macos")]
        Err(service_error) => Err(service_error),
        #[cfg(not(target_os = "macos"))]
        Err(service_error) => spawn_detached(binary).map_err(|spawn_error| {
            format!("{service_error}; direct spawn also failed: {spawn_error}")
        }),
    }
}

#[cfg(target_os = "macos")]
pub fn current_user_uid() -> Result<u32, InstallerError> {
    let output =
        Command::new("id")
            .arg("-u")
            .output()
            .map_err(|error| InstallerError::ServiceHealth {
                reason: format!("Could not determine current UID: {error}"),
            })?;
    if !output.status.success() {
        return Err(InstallerError::ServiceHealth {
            reason: format!(
                "Could not determine current UID: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u32>()
        .map_err(|error| InstallerError::ServiceHealth {
            reason: format!("Unexpected current UID output: {error}"),
        })
}

#[cfg(target_os = "macos")]
pub fn verify_vtb_daemon_executable(pid: u32) -> Result<(), InstallerError> {
    let output = Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .map_err(|error| InstallerError::ServiceHealth {
            reason: format!("Could not inspect process PID {pid}: {error}"),
        })?;
    if !output.status.success() {
        return Err(InstallerError::ServiceHealth {
            reason: format!("Refusing to stop PID {pid}: process inspection failed"),
        });
    }
    let comm = String::from_utf8_lossy(&output.stdout);
    let trimmed = comm.trim();
    let is_daemon = Path::new(trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        == Some(DAEMON_BINARY);
    if !is_daemon {
        return Err(InstallerError::ServiceHealth {
            reason: format!(
                "Refusing to stop PID {pid}: executable '{trimmed}' is not {DAEMON_BINARY}"
            ),
        });
    }
    Ok(())
}

/// Validate that a detached daemon peer PID belongs to the current user and
/// is a `vtb-daemon` executable before trusting its answers.
#[cfg(target_os = "macos")]
pub fn validate_detached_daemon_peer(pid: u32, uid: u32) -> Result<u32, InstallerError> {
    if pid == std::process::id() {
        return Err(InstallerError::ServiceHealth {
            reason: "Refusing to stop the current GUI process while draining detached daemon"
                .into(),
        });
    }
    let expected_uid = current_user_uid()?;
    if uid != expected_uid {
        return Err(InstallerError::ServiceHealth {
            reason: format!(
                "Refusing to stop process PID {pid} owned by UID {uid} (expected UID {expected_uid})"
            ),
        });
    }
    verify_vtb_daemon_executable(pid)?;
    Ok(pid)
}

pub fn resolve_daemon_binary(
    target_triple: &str,
    allow_sidecar_fallback: bool,
) -> Result<PathBuf, String> {
    if worktree_directory().is_some() {
        return crate::components::resolve_sidecar_path_for(DAEMON_BINARY, target_triple)
            .map_err(|e| e.to_string());
    }
    crate::components::resolve_component(DAEMON_BINARY)
        .or_else(|| {
            allow_sidecar_fallback
                .then(|| {
                    crate::components::resolve_sidecar_path_for(DAEMON_BINARY, target_triple).ok()
                })
                .flatten()
        })
        .ok_or_else(|| "vtb-daemon is not installed".to_string())
}

pub fn service_state_for_script(script: &Path) -> Result<crate::components::ServiceState, String> {
    use crate::components::ServiceState;
    let Some(directory) = worktree_directory() else {
        return crate::service::service_status_for_installation()
            .map(Into::into)
            .map_err(|e| e.to_string());
    };
    let pid = worktree_command(script, &directory, "status", None)?
        .parse::<u32>()
        .map_err(|_| "Invalid worktree daemon PID".to_string())?;
    Ok(if pid == 0 {
        ServiceState::WorktreeStopped
    } else {
        ServiceState::Running { pid }
    })
}

/// Start the daemon at login and now. A running daemon is left alone.
pub fn start_daemon_service(
    script: &Path,
    binary: &Path,
    service_lock: &std::sync::Mutex<()>,
) -> Result<(), String> {
    if let Some(directory) = worktree_directory() {
        worktree_command(script, &directory, "ensure", Some(binary))?;
        return Ok(());
    }
    launch_installed_service(
        binary,
        service_lock,
        crate::service::start_service_if_stopped,
    )
}

/// Run `launch`, and register the service first if that was not done yet.
fn launch_installed_service(
    binary: &Path,
    service_lock: &std::sync::Mutex<()>,
    launch: fn() -> Result<ServiceRelaunch, InstallerError>,
) -> Result<(), String> {
    let _guard = service_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    refuse_during_update()?;
    require_compatible_daemon(binary)?;

    let launched = launch().map_err(|e| format!("Could not start the daemon service: {e}"))?;
    if launched != ServiceRelaunch::NotRegistered {
        return Ok(());
    }
    crate::service::install_service(binary)
        .map(|_| ())
        .map_err(|e| format!("Could not set the daemon to start at login: {e}"))
}

/// An update stops and starts the daemon itself.
fn refuse_during_update() -> Result<(), String> {
    if crate::bundle_update::is_being_applied().map_err(|error| error.to_string())? {
        return Err("An update is being installed, which starts the daemon".to_string());
    }
    Ok(())
}

/// Whether a daemon runs for this installation, ready or not, and started by
/// the service manager or not.
pub fn daemon_is_running() -> Result<bool, InstallerError> {
    use crate::service::{ServiceStatus, service_status_for_installation};

    if let Ok(ServiceStatus::Running { .. }) = service_status_for_installation() {
        return Ok(true);
    }
    crate::host_lock_is_free(&host_lock_path()?).map(|free| !free)
}

fn host_lock_path() -> Result<PathBuf, InstallerError> {
    Ok(crate::paths::data_dir()?.join(crate::DAEMON_HOST_LOCK_FILENAME))
}

/// Start the daemon if none runs. A running one is never stopped or replaced,
/// however long it takes to answer, because that would interrupt its chats and
/// steps.
pub fn ensure_daemon_running(
    script: &Path,
    target_triple: &str,
    service_lock: &std::sync::Mutex<()>,
) -> Result<(), String> {
    let binary = resolve_daemon_binary(target_triple, true)?;
    if worktree_directory().is_some() {
        return start_daemon_service(script, &binary, service_lock);
    }
    let _guard = service_lock
        .try_lock()
        .map_err(|_| "Daemon replacement in progress")?;
    if daemon_is_running().map_err(|error| error.to_string())? {
        return match crate::release::inspect_daemon_binary(&binary) {
            Ok(BinaryRelease::Known(installed)) => wait_for_running_daemon(&installed)
                .map_err(|error| format!("The running daemon was left alone: {error}")),
            Ok(BinaryRelease::Legacy | BinaryRelease::Unrunnable(_)) | Err(_) => Ok(()),
        };
    }
    refuse_during_update()?;
    require_compatible_daemon(&binary)?;
    #[cfg(target_os = "macos")]
    let plist_installed = {
        if crate::macos::service_disabled().map_err(|e| e.to_string())? {
            return Err("Daemon login service is disabled".into());
        }
        crate::macos::plist_installed().map_err(|e| e.to_string())?
    };
    #[cfg(not(target_os = "macos"))]
    let plist_installed = false;

    ensure_non_worktree_daemon_running(
        &binary,
        plist_installed,
        || {
            crate::service::start_service_if_stopped()
                .map_err(|e| format!("Could not start the daemon service: {e}"))
        },
        || {
            #[cfg(target_os = "macos")]
            {
                crate::macos::bootstrap_installed_service()
                    .map_err(|e| format!("Could not bootstrap the daemon service: {e}"))
            }
            #[cfg(not(target_os = "macos"))]
            {
                Ok(ServiceRelaunch::NotRegistered)
            }
        },
        spawn_detached_daemon,
    )
}

const READINESS_TIMEOUT: Duration = Duration::from_millis(500);
const STOPPED_LOCK_ATTEMPTS: usize = 20;
const STOPPED_LOCK_INTERVAL: Duration = Duration::from_millis(250);

/// Proof that no daemon runs for a data directory, and that none can open its
/// store: holds the daemon host lock until dropped.
#[derive(Debug)]
pub struct StoppedDaemon {
    _lock: FileLock,
}

impl StoppedDaemon {
    /// Take the daemon host lock at `lock_path`, waiting for a daemon that is
    /// still exiting.
    pub fn hold(lock_path: &Path) -> Result<Self, InstallerError> {
        Self::hold_within(lock_path, STOPPED_LOCK_ATTEMPTS)
    }

    fn hold_within(lock_path: &Path, attempts: usize) -> Result<Self, InstallerError> {
        let failure = |reason: String| InstallerError::ServiceHealth {
            reason: format!(
                "Could not hold the daemon lock {}: {reason}",
                lock_path.display()
            ),
        };
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut lock = options
            .open(lock_path)
            .map_err(|error| failure(error.to_string()))?;
        let mut last = String::new();
        for attempt in 0..attempts {
            if attempt > 0 {
                std::thread::sleep(STOPPED_LOCK_INTERVAL);
            }
            match FileLock::try_exclusive(lock) {
                Ok(lock) => return Ok(Self { _lock: lock }),
                Err((file, error)) => {
                    lock = file;
                    last = error.to_string();
                }
            }
        }
        Err(failure(format!("a daemon still runs ({last})")))
    }
}

/// Replace managed components with the ones bundled with the running app.
/// Returns whether they were replaced.
///
/// Tools and daemon belong together, so nothing changes while a daemon runs
/// that would be replaced. Its next start, or an update, changes it.
pub fn refresh_managed_components(components: &[(&str, &Path)]) -> Result<bool, InstallerError> {
    let replaces_daemon = components.iter().any(|(name, _)| *name == DAEMON_BINARY);
    if replaces_daemon && daemon_is_running()? {
        return Ok(false);
    }

    let _stopped = replaces_daemon
        .then(|| StoppedDaemon::hold_within(&host_lock_path()?, 1))
        .transpose()?;
    crate::binary::BinaryTransaction::activate(components)?.commit();
    Ok(true)
}

/// Install the daemon at `source` and return where it is. Beside a running
/// daemon, an installed binary stays and only its link is repaired.
pub fn install_daemon_binary(source: &Path) -> Result<PathBuf, InstallerError> {
    let staged = crate::data_bin_dir()?.join(DAEMON_BINARY);
    if staged.exists() && daemon_is_running()? {
        crate::binary::link_binary(DAEMON_BINARY, &staged)?;
        return Ok(staged);
    }
    crate::install_binary(DAEMON_BINARY, source)
}

/// Register the service of the daemon at `staged`, and start it unless a daemon
/// already runs. That one goes on until it ends.
pub fn install_daemon_service(staged: &Path) -> Result<(), InstallerError> {
    if daemon_is_running()? {
        return crate::service::register_service(staged);
    }
    crate::install_service(staged).map(drop)
}

/// Checks that a process serves the given release on its local server, where
/// the app and `vtb` connect. The readiness probe uses the chat socket.
pub type LocalServerProbe = fn(pid: u32, expected: &DaemonRelease) -> Result<(), String>;

/// Starts and stops the registered daemon while an update replaces it.
pub struct ServiceReplacer {
    data_dir: PathBuf,
    client_probe: Option<LocalServerProbe>,
    #[cfg(target_os = "macos")]
    registration: crate::macos::Registration,
}

impl ServiceReplacer {
    pub fn new(
        registration: crate::update_machine::StartupDaemonRegistration,
    ) -> Result<Self, InstallerError> {
        #[cfg(not(target_os = "macos"))]
        let _ = registration;
        Ok(Self {
            data_dir: crate::paths::data_dir()?,
            client_probe: None,
            #[cfg(target_os = "macos")]
            registration: match registration {
                crate::update_machine::StartupDaemonRegistration::InstalledUnloaded => {
                    crate::macos::Registration::for_unloaded_plist()
                }
                crate::update_machine::StartupDaemonRegistration::Loaded
                | crate::update_machine::StartupDaemonRegistration::NotRegistered => {
                    crate::macos::Registration::default()
                }
            },
        })
    }

    /// Count a daemon as started only once it also passes `probe`.
    #[must_use]
    pub fn with_client_probe(mut self, probe: LocalServerProbe) -> Self {
        self.client_probe = Some(probe);
        self
    }

    /// Restart the service and wait until its process proves to be `expected`.
    pub fn start(&mut self, expected: &DaemonRelease) -> Result<ServiceRelaunch, InstallerError> {
        let data_dir = self.data_dir.clone();
        let client_probe = self.client_probe;
        let probe = move |pid| {
            probe_release(&data_dir, pid, expected)?;
            client_probe.map_or(Ok(()), |probe| probe(pid, expected))
        };
        #[cfg(target_os = "macos")]
        {
            self.registration.reload(probe)
        }
        #[cfg(not(target_os = "macos"))]
        {
            match crate::service::relaunch_service_if_registered()? {
                ServiceRelaunch::NotRegistered => Ok(ServiceRelaunch::NotRegistered),
                ServiceRelaunch::Restarted { .. } => {
                    crate::service::wait_until_ready(crate::service::service_status, probe, || {
                        std::thread::sleep(crate::service::SERVICE_HEALTH_POLL_INTERVAL);
                    })
                }
            }
        }
    }

    /// Stop the service and keep every daemon out of the data directory until
    /// the result is dropped.
    pub fn stop(&mut self) -> Result<StoppedDaemon, InstallerError> {
        #[cfg(target_os = "macos")]
        self.registration.stop()?;
        #[cfg(target_os = "linux")]
        crate::service::stop_service()?;
        StoppedDaemon::hold(&self.data_dir.join(crate::DAEMON_HOST_LOCK_FILENAME))
    }
}

#[cfg(unix)]
fn probe_release(data_dir: &Path, pid: u32, expected: &DaemonRelease) -> Result<(), String> {
    let socket = crate::daemon_probe::resolve_socket_path(data_dir);
    crate::daemon_probe::probe_readiness(&socket, pid, expected, READINESS_TIMEOUT)
        .map_err(|error| format!("{}: {error}", socket.display()))
}

/// The release of the installed daemon that runs now, if that is not
/// `expected`. Waits for a daemon that is still starting, and says `None` when
/// none answers.
#[cfg(unix)]
pub fn other_running_release(expected: &DaemonRelease) -> Option<String> {
    use crate::daemon_probe::{ProbeError, probe_readiness, resolve_socket_path};

    let socket = resolve_socket_path(&crate::paths::data_dir().ok()?);
    for attempt in 0..crate::service::SERVICE_READY_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(crate::service::SERVICE_HEALTH_POLL_INTERVAL);
        }
        let Ok(pid) = running_daemon_pid() else {
            continue;
        };
        match probe_readiness(&socket, pid, expected, READINESS_TIMEOUT) {
            Ok(()) => return None,
            Err(ProbeError::WrongRelease { actual, .. }) => {
                return (!actual.is_same_build(expected))
                    .then(|| format!("{} ({})", actual.version, actual.build));
            }
            Err(ProbeError::NoReadiness) => return Some("an older release".to_string()),
            Err(_) => {}
        }
    }
    None
}

#[cfg(not(unix))]
pub fn other_running_release(_: &DaemonRelease) -> Option<String> {
    None
}

#[cfg(not(unix))]
fn probe_release(_: &Path, _: u32, _: &DaemonRelease) -> Result<(), String> {
    Err("Daemon readiness cannot be verified on this platform".to_string())
}

/// Check once that the installed daemon runs and is the `expected` release.
///
/// A registered service must own the process. Without one, the socket's owner
/// must be this user's `vtb-daemon`.
pub fn verify_running_daemon(expected: &DaemonRelease) -> Result<(), String> {
    let data_dir = crate::paths::data_dir().map_err(|error| error.to_string())?;
    probe_release(&data_dir, running_daemon_pid()?, expected)
}

fn running_daemon_pid() -> Result<u32, String> {
    let status = crate::service::service_status_for_installation().map_err(|e| e.to_string())?;
    match status {
        crate::service::ServiceStatus::Running { pid } => Ok(pid),
        crate::service::ServiceStatus::Loaded { .. } => Err(format!("vtb-daemon is {status}")),
        crate::service::ServiceStatus::NotLoaded => {
            let data_dir = crate::paths::data_dir().map_err(|error| error.to_string())?;
            detached_daemon_pid(&data_dir)
        }
    }
}

#[cfg(target_os = "macos")]
fn detached_daemon_pid(data_dir: &Path) -> Result<u32, String> {
    let socket = crate::daemon_probe::resolve_socket_path(data_dir);
    let peer = crate::daemon_probe::identify_daemon_peer(&socket, READINESS_TIMEOUT)
        .map_err(|error| format!("{}: {error}", socket.display()))?;
    validate_detached_daemon_peer(peer.pid, peer.uid).map_err(|error| error.to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detached_daemon_pid(data_dir: &Path) -> Result<u32, String> {
    let socket = crate::daemon_probe::resolve_socket_path(data_dir);
    crate::daemon_probe::identify_daemon_peer(&socket, READINESS_TIMEOUT)
        .map(|peer| peer.pid)
        .map_err(|error| format!("{}: {error}", socket.display()))
}

#[cfg(not(unix))]
fn detached_daemon_pid(_: &Path) -> Result<u32, String> {
    Err("Daemon readiness cannot be verified on this platform".to_string())
}

/// [`verify_running_daemon`], waiting for a daemon that is still starting.
pub fn wait_for_running_daemon(expected: &DaemonRelease) -> Result<(), String> {
    let mut last = String::new();
    for attempt in 0..crate::service::SERVICE_READY_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(crate::service::SERVICE_HEALTH_POLL_INTERVAL);
        }
        match verify_running_daemon(expected) {
            Ok(()) => return Ok(()),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// Refuse to start a daemon binary that is not proven to open the chat store.
fn require_compatible_daemon(binary: &Path) -> Result<(), String> {
    let data_dir = crate::paths::data_dir().map_err(|error| error.to_string())?;
    let stored = crate::chat_store::stored_schema(&data_dir).map_err(|error| error.to_string())?;
    if stored.is_none() {
        return Ok(());
    }
    let release = crate::release::inspect_daemon_binary(binary).map_err(|e| e.to_string())?;
    check_daemon_opens_store(binary, &release, stored)
}

fn check_daemon_opens_store(
    binary: &Path,
    release: &BinaryRelease,
    stored: Option<u32>,
) -> Result<(), String> {
    let Some(schema) = stored else {
        return Ok(());
    };
    let reason = match release {
        BinaryRelease::Known(release) if release.opens_store(stored) => return Ok(()),
        BinaryRelease::Known(release) => {
            format!("it supports up to schema {}", release.storage_schema)
        }
        BinaryRelease::Legacy => "it is too old to say which schemas it supports".to_string(),
        BinaryRelease::Unrunnable(reason) => format!("it does not run: {reason}"),
    };
    Err(format!(
        "Not starting {}: the chat store is at schema {schema}, and {reason}. Install the current Vertebrae release.",
        binary.display()
    ))
}

pub fn read_daemon_status(
    target_triple: &str,
    computer_name: String,
) -> Result<LocalDaemonStatus, String> {
    let binary = resolve_daemon_binary(target_triple, false)?;
    let enrollment = enrollment_status(&binary)?;
    let check = match &enrollment {
        DaemonEnrollment::Enrolled { daemon_id, .. } => check_enrollment(&binary, daemon_id),
        DaemonEnrollment::NotEnrolled
        | DaemonEnrollment::Retired { .. }
        | DaemonEnrollment::Legacy { .. } => EnrollmentCheck::Unverified,
    };

    Ok(LocalDaemonStatus {
        enrollment,
        check,
        computer_name,
    })
}

/// Enroll this computer with the configured account and start its daemon.
///
/// A connected daemon keeps the enrollment it connected with, so replacing an
/// enrollment also restarts the daemon.
pub fn register_computer(
    script: &Path,
    binary: &Path,
    computer_name: String,
    service_lock: &std::sync::Mutex<()>,
) -> Result<LocalDaemonStatus, String> {
    let replace_existing = enrollment_status(binary)? != DaemonEnrollment::NotEnrolled;
    let registered = register_daemon(binary, &computer_name, replace_existing)?;

    match worktree_directory() {
        Some(directory) if replace_existing => {
            worktree_command(script, &directory, "restart", Some(binary)).map_err(|error| {
                format!("This computer is registered, but its daemon did not restart: {error}")
            })?;
        }
        None if replace_existing => {
            let restart = crate::service::relaunch_service_if_registered;
            let _ = launch_installed_service(binary, service_lock, restart);
        }
        Some(_) | None => {
            let _ = start_daemon_service(script, binary, service_lock);
        }
    }

    Ok(LocalDaemonStatus {
        enrollment: DaemonEnrollment::Enrolled {
            daemon_id: registered.daemon_id,
            endpoint: registered.endpoint,
        },
        check: EnrollmentCheck::Verified {
            registered_name: registered.display_name,
        },
        computer_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{OsStr, OsString};

    struct EnvGuard(Vec<(&'static str, Option<OsString>)>);

    impl EnvGuard {
        fn set(vars: &[(&'static str, Option<&OsStr>)]) -> Self {
            let previous = vars
                .iter()
                .map(|(name, _)| (*name, std::env::var_os(name)))
                .collect();
            for (name, value) in vars {
                Self::apply(name, *value);
            }
            Self(previous)
        }

        fn apply(name: &str, value: Option<&OsStr>) {
            // SAFETY: every test that changes the environment is serialized.
            match value {
                Some(value) => unsafe { std::env::set_var(name, value) },
                None => unsafe { std::env::remove_var(name) },
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.0 {
                Self::apply(name, value.as_deref());
            }
        }
    }

    fn write_descriptor(data_dir: &Path, pid: u32) {
        let ipc = data_dir.join("ipc");
        std::fs::create_dir_all(&ipc).unwrap();
        let descriptor = serde_json::json!({
            "protocol_version": 1,
            "host": "127.0.0.1",
            "port": 4100,
            "http_url": "http://127.0.0.1:4100",
            "ws_url": "ws://127.0.0.1:4100",
            "boot_epoch": 1,
            "pid": pid,
            "bearer_token": "token",
        });
        std::fs::write(ipc.join("local-server.json"), descriptor.to_string()).unwrap();
    }

    const APP_PID: u32 = 11;
    const WORKTREE_PID: u32 = 22;

    #[test]
    fn only_a_daemon_proven_to_open_the_store_may_start() {
        let release = |storage_schema| {
            BinaryRelease::Known(DaemonRelease {
                storage_schema,
                ..DaemonRelease::current(crate::release_identity!())
            })
        };
        let check = |release: &BinaryRelease, stored| {
            check_daemon_opens_store(Path::new("vtb-daemon"), release, stored)
        };
        assert!(check(&release(11), Some(11)).is_ok());
        assert!(check(&release(11), Some(9)).is_ok());
        assert!(check(&BinaryRelease::Legacy, None).is_ok());
        for refused in [
            release(9),
            BinaryRelease::Legacy,
            BinaryRelease::Unrunnable("killed".to_string()),
        ] {
            let error = check(&refused, Some(11)).unwrap_err();
            assert!(error.contains("schema 11"), "{error}");
        }
    }

    #[test]
    fn a_stopped_daemon_keeps_the_host_lock_until_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vtb-daemon.lock");
        let stopped = StoppedDaemon::hold(&path).unwrap();
        assert!(!crate::update_machine::host_lock_is_free(&path).unwrap());
        drop(stopped);
        assert!(crate::update_machine::host_lock_is_free(&path).unwrap());
    }

    #[test]
    #[serial_test::serial]
    fn worktree_connection_wins_over_the_app_data_directory() {
        let home = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let _env = EnvGuard::set(&[
            ("HOME", Some(home.path().as_os_str())),
            (WORKTREE_DAEMON_DIR_ENV, Some(worktree.path().as_os_str())),
        ]);
        write_descriptor(&crate::paths::data_dir().unwrap(), APP_PID);

        let error = read_local_server_connection().unwrap_err();
        assert!(
            error.contains(&worktree.path().display().to_string()),
            "a missing worktree descriptor must not fall back to the installed daemon: {error}"
        );

        write_descriptor(worktree.path(), WORKTREE_PID);
        assert_eq!(read_local_server_connection().unwrap().pid, WORKTREE_PID);
    }

    #[test]
    #[serial_test::serial]
    fn unset_or_empty_worktree_directory_reads_the_app_data_directory() {
        let home = tempfile::tempdir().unwrap();
        for value in [None, Some(OsStr::new(""))] {
            let _env = EnvGuard::set(&[
                ("HOME", Some(home.path().as_os_str())),
                (WORKTREE_DAEMON_DIR_ENV, value),
            ]);
            write_descriptor(&crate::paths::data_dir().unwrap(), APP_PID);

            assert_eq!(worktree_directory(), None);
            assert_eq!(read_local_server_connection().unwrap().pid, APP_PID);
        }
    }
}
