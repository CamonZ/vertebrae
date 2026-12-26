use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vertebrae_installer::ServiceRelaunch;
use vertebrae_sacrum_client::{DaemonBootstrap, DaemonServiceError, GraphqlClient, SacrumConfig};

use crate::commands::CommandError;
use crate::install::resolve_component;

const DAEMON_BINARY: &str = "vtb-daemon";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DaemonEnrollment {
    NotEnrolled,
    Enrolled { daemon_id: String, endpoint: String },
    Retired { daemon_id: String, endpoint: String },
    Legacy { daemon_id: String, endpoint: String },
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct LocalDaemonStatus {
    pub enrollment: DaemonEnrollment,
    pub computer_name: String,
    pub registered_name: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub async fn local_daemon_status() -> Result<LocalDaemonStatus, CommandError> {
    let status = run_blocking(read_status).await?;
    Ok(with_registered_name(status).await)
}

#[tauri::command]
#[specta::specta]
pub async fn start_local_daemon_service() -> Result<(), CommandError> {
    let binary = daemon_binary()?;
    run_blocking(move || start_service(&binary)).await
}

#[tauri::command]
#[specta::specta]
pub async fn register_local_daemon() -> Result<LocalDaemonStatus, CommandError> {
    let binary = daemon_binary()?;
    let config = SacrumConfig::load_account()
        .map_err(|error| failure(format!("No backend is configured: {error}")))?;
    let binary_for_service = binary.clone();
    let replace_existing = run_blocking({
        let binary = binary.clone();
        move || enrollment_status(&binary)
    })
    .await?
        != DaemonEnrollment::NotEnrolled;

    let client = GraphqlClient::new(config.clone());
    let bootstrap = create_named_daemon(&client, &computer_name())
        .await
        .map_err(|error| {
            failure(format!(
                "The backend could not register this computer: {error}"
            ))
        })?;
    let daemon_id = bootstrap.daemon.id.clone();
    let bootstrap_name = bootstrap.daemon.display_name.clone();

    let enrolled = run_blocking({
        let daemon_id = daemon_id.clone();
        move || {
            enroll(
                &binary,
                &config.base_url,
                &daemon_id,
                &bootstrap.enrollment_token,
                replace_existing,
            )
        }
    })
    .await;
    if let Err(error) = enrolled {
        if let Err(cleanup) = client.unregister_daemon(&daemon_id).await {
            log::warn!("[LOCAL_DAEMON] Could not remove unenrolled daemon {daemon_id}: {cleanup}");
        }
        return Err(error);
    }

    log::info!("[LOCAL_DAEMON] Enrolled this computer as daemon {daemon_id}");
    if let Err(error) = run_blocking(move || start_service(&binary_for_service)).await {
        log::warn!(
            "[LOCAL_DAEMON] Could not start the daemon service: {}",
            error.message
        );
    }
    let status = run_blocking(read_status).await?;
    Ok(LocalDaemonStatus {
        registered_name: Some(bootstrap_name),
        ..status
    })
}

fn read_status() -> Result<LocalDaemonStatus, CommandError> {
    Ok(LocalDaemonStatus {
        enrollment: enrollment_status(&daemon_binary()?)?,
        computer_name: computer_name(),
        registered_name: None,
    })
}

const NAME_LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);

async fn with_registered_name(status: LocalDaemonStatus) -> LocalDaemonStatus {
    let DaemonEnrollment::Enrolled { daemon_id, .. } = &status.enrollment else {
        return status;
    };
    let Ok(config) = SacrumConfig::load_account() else {
        return status;
    };

    let client = GraphqlClient::new(config);
    let lookup = tokio::time::timeout(NAME_LOOKUP_TIMEOUT, client.get_daemon(daemon_id)).await;
    let registered_name = match lookup {
        Ok(Ok(daemon)) => daemon.map(|daemon| daemon.display_name),
        Ok(Err(error)) => {
            log::warn!("[LOCAL_DAEMON] Could not read the registered daemon name: {error}");
            None
        }
        Err(_) => None,
    };
    LocalDaemonStatus {
        registered_name,
        ..status
    }
}

pub(crate) fn worktree_directory() -> Option<PathBuf> {
    std::env::var_os("VTB_WORKTREE_DAEMON_DIR").map(PathBuf::from)
}

fn worktree_command(
    directory: &Path,
    action: &str,
    binary: Option<&Path>,
) -> Result<String, CommandError> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/worktree-daemon.py");
    let output = Command::new("python3")
        .arg(script)
        .arg(directory)
        .arg(action)
        .args(binary)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| failure(format!("Could not run worktree daemon control: {error}")))?;

    if !output.status.success() {
        return Err(failure(String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub(crate) fn service_state() -> Result<crate::install::ServiceState, CommandError> {
    use crate::install::ServiceState;

    let Some(directory) = worktree_directory() else {
        return vertebrae_installer::service_status_for_installation()
            .map(Into::into)
            .map_err(|error| failure(error.to_string()));
    };

    let pid = worktree_command(&directory, "status", None)?
        .parse::<u32>()
        .map_err(|_| failure("Invalid worktree daemon PID"))?;
    Ok(if pid == 0 {
        ServiceState::WorktreeStopped
    } else {
        ServiceState::Running { pid }
    })
}

fn daemon_binary() -> Result<PathBuf, CommandError> {
    if worktree_directory().is_some() {
        return crate::install::resolve_sidecar_path(DAEMON_BINARY);
    }

    resolve_component(DAEMON_BINARY).ok_or_else(|| failure("vtb-daemon is not installed"))
}

fn resolve_daemon_binary_for_autostart() -> Result<PathBuf, CommandError> {
    if worktree_directory().is_some() {
        return crate::install::resolve_sidecar_path(DAEMON_BINARY);
    }

    resolve_component(DAEMON_BINARY)
        .or_else(|| crate::install::resolve_sidecar_path(DAEMON_BINARY).ok())
        .ok_or_else(|| failure("vtb-daemon is not installed"))
}

static SERVICE_CHANGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn lock_service_change() -> std::sync::MutexGuard<'static, ()> {
    SERVICE_CHANGE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn replacement_reloader(
) -> impl FnMut() -> Result<ServiceRelaunch, vertebrae_installer::InstallerError> {
    vertebrae_installer::relaunch_service_if_registered
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn replacement_reloader_for(
    _registration: vertebrae_installer::StartupDaemonRegistration,
) -> impl FnMut() -> Result<ServiceRelaunch, vertebrae_installer::InstallerError> {
    vertebrae_installer::relaunch_service_if_registered
}

#[cfg(target_os = "macos")]
pub(crate) fn replacement_reloader(
) -> impl FnMut() -> Result<ServiceRelaunch, vertebrae_installer::InstallerError> {
    replacement_reloader_with(vertebrae_installer::macos::Registration::default())
}

#[cfg(target_os = "macos")]
pub(crate) fn replacement_reloader_for(
    registration: vertebrae_installer::StartupDaemonRegistration,
) -> impl FnMut() -> Result<ServiceRelaunch, vertebrae_installer::InstallerError> {
    let handle = match registration {
        vertebrae_installer::StartupDaemonRegistration::InstalledUnloaded => {
            vertebrae_installer::macos::Registration::for_unloaded_plist()
        }
        vertebrae_installer::StartupDaemonRegistration::Loaded
        | vertebrae_installer::StartupDaemonRegistration::NotRegistered => {
            vertebrae_installer::macos::Registration::default()
        }
    };
    replacement_reloader_with(handle)
}

#[cfg(target_os = "macos")]
fn replacement_reloader_with(
    mut registration: vertebrae_installer::macos::Registration,
) -> impl FnMut() -> Result<ServiceRelaunch, vertebrae_installer::InstallerError> {
    use vertebrae_installer::InstallerError;

    move || {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    registration.reload(|pid| tauri::async_runtime::block_on(probe_chat(pid)))
                })
                .join()
                .map_err(|_| InstallerError::ServiceHealth {
                    reason: "Daemon health check interrupted".into(),
                })?
        })
    }
}

#[cfg(target_os = "macos")]
async fn probe_chat(pid: u32) -> Result<(), String> {
    use vertebrae_chat_runtime::uds::client::probe_daemon;

    let data_dir = vertebrae_installer::data_dir().map_err(|error| error.to_string())?;
    let path = vertebrae_chat_runtime::uds::resolve_socket_path(&data_dir);
    tokio::time::timeout(Duration::from_millis(500), probe_daemon(&path, pid))
        .await
        .map_err(|_| format!("Chat handshake timed out at {}", path.display()))?
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn drain_detached_daemon_for_recovery() -> Result<(), vertebrae_installer::InstallerError>
{
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn drain_detached_daemon_for_recovery() -> Result<(), vertebrae_installer::InstallerError>
{
    let lock_path =
        vertebrae_installer::data_dir()?.join(vertebrae_installer::DAEMON_HOST_LOCK_FILENAME);
    vertebrae_installer::drain_detached_daemon_with(
        || vertebrae_installer::host_lock_is_free(&lock_path),
        identify_installation_detached_daemon,
        send_sigterm_to_pid,
        process_is_alive,
        || std::thread::sleep(Duration::from_millis(250)),
    )
}

#[cfg(target_os = "macos")]
fn identify_installation_detached_daemon() -> Result<u32, vertebrae_installer::InstallerError> {
    use vertebrae_installer::InstallerError;

    let data_dir = vertebrae_installer::data_dir()?;
    let socket_path = vertebrae_chat_runtime::uds::resolve_socket_path(&data_dir);

    let peer = std::thread::scope(|scope| {
        scope
            .spawn(|| tauri::async_runtime::block_on(identify_detached_peer(&socket_path)))
            .join()
            .map_err(|_| InstallerError::ServiceHealth {
                reason: "Detached daemon identification interrupted".into(),
            })?
    })?;

    if peer.pid == std::process::id() {
        return Err(InstallerError::ServiceHealth {
            reason: "Refusing to stop the current GUI process while draining detached daemon"
                .into(),
        });
    }

    let expected_uid = current_user_uid()?;
    if peer.uid != expected_uid {
        return Err(InstallerError::ServiceHealth {
            reason: format!(
                "Refusing to stop process PID {} owned by UID {} (expected UID {expected_uid})",
                peer.pid, peer.uid
            ),
        });
    }

    verify_vtb_daemon_executable(peer.pid)?;
    Ok(peer.pid)
}

#[cfg(target_os = "macos")]
async fn identify_detached_peer(
    socket_path: &Path,
) -> Result<
    vertebrae_chat_runtime::uds::security::PeerCredentials,
    vertebrae_installer::InstallerError,
> {
    use vertebrae_chat_runtime::uds::client::identify_daemon_peer;
    use vertebrae_installer::InstallerError;

    tokio::time::timeout(Duration::from_secs(1), identify_daemon_peer(socket_path))
        .await
        .map_err(|_| InstallerError::ServiceHealth {
            reason: format!(
                "Refusing to stop unidentified process holding daemon host lock: timed out probing {}",
                socket_path.display()
            ),
        })?
        .map_err(|error| InstallerError::ServiceHealth {
            reason: format!(
                "Refusing to stop unidentified process holding daemon host lock ({}): {error}",
                socket_path.display()
            ),
        })
}

#[cfg(target_os = "macos")]
fn current_user_uid() -> Result<u32, vertebrae_installer::InstallerError> {
    use vertebrae_installer::InstallerError;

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
fn verify_vtb_daemon_executable(pid: u32) -> Result<(), vertebrae_installer::InstallerError> {
    use vertebrae_installer::InstallerError;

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

#[cfg(target_os = "macos")]
fn send_sigterm_to_pid(pid: u32) -> Result<(), vertebrae_installer::InstallerError> {
    use vertebrae_installer::InstallerError;

    let output = Command::new("/bin/kill")
        .args(["-TERM", &pid.to_string()])
        .output()
        .map_err(|error| InstallerError::ServiceHealth {
            reason: format!("Could not signal detached vtb-daemon (PID {pid}): {error}"),
        })?;
    if !output.status.success() && process_is_alive(pid) {
        return Err(InstallerError::ServiceHealth {
            reason: format!(
                "Failed to stop detached vtb-daemon (PID {pid}): {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    log::info!("[LOCAL_DAEMON] Sent SIGTERM to detached vtb-daemon (PID {pid})");
    Ok(())
}

#[cfg(target_os = "macos")]
fn process_is_alive(pid: u32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Ensure a local `vtb-daemon` process is running for local chat UDS IPC.
///
/// Respects `VTB_WORKTREE_DAEMON_DIR` in worktree dev mode, relaunches an
/// already-registered OS service (`launchd` / `systemd`) when present,
/// bootstraps an installed and enabled macOS LaunchAgent plist if unloaded,
/// and falls back directly to spawning `vtb-daemon` in its own process group
/// without installing a login service on unregistered machines. `vtb-daemon`
/// itself holds an exclusive `DaemonHostLock` (`vtb-daemon.lock`), preventing
/// dual daemons.
pub(crate) fn ensure_local_daemon_running() -> Result<(), String> {
    let binary = resolve_daemon_binary_for_autostart().map_err(|error| error.message)?;
    if worktree_directory().is_some() {
        return start_service(&binary).map_err(|error| error.message);
    }

    let _guard = SERVICE_CHANGE
        .try_lock()
        .map_err(|_| "Daemon replacement in progress")?;
    #[cfg(target_os = "macos")]
    let plist_installed = {
        if vertebrae_installer::macos::service_disabled().map_err(|error| error.to_string())? {
            return Err("Daemon login service is disabled".into());
        }
        vertebrae_installer::macos::plist_installed().map_err(|error| error.to_string())?
    };
    #[cfg(not(target_os = "macos"))]
    let plist_installed = false;

    ensure_non_worktree_daemon_running(
        &binary,
        plist_installed,
        || {
            vertebrae_installer::relaunch_service_if_registered()
                .map_err(|error| format!("Could not restart the daemon service: {error}"))
        },
        || {
            #[cfg(target_os = "macos")]
            {
                vertebrae_installer::macos::bootstrap_installed_service()
                    .map_err(|error| format!("Could not bootstrap the daemon service: {error}"))
            }
            #[cfg(not(target_os = "macos"))]
            {
                Ok(ServiceRelaunch::NotRegistered)
            }
        },
        spawn_detached_daemon,
    )
}

fn ensure_non_worktree_daemon_running<R, B, S>(
    binary: &Path,
    plist_installed: bool,
    relaunch_registered: R,
    bootstrap_installed: B,
    spawn_detached: S,
) -> Result<(), String>
where
    R: FnOnce() -> Result<ServiceRelaunch, String>,
    B: FnOnce() -> Result<ServiceRelaunch, String>,
    S: FnOnce(&Path) -> Result<(), String>,
{
    match relaunch_registered() {
        Ok(ServiceRelaunch::NotRegistered) if plist_installed => {
            log::info!(
                "[LOCAL_DAEMON] LaunchAgent plist is installed and enabled but not loaded; bootstrapping service"
            );
            match bootstrap_installed()? {
                ServiceRelaunch::Restarted { pid } => {
                    log::info!("[LOCAL_DAEMON] Bootstrapped daemon service (PID {pid})");
                    Ok(())
                }
                ServiceRelaunch::NotRegistered => {
                    Err("Daemon LaunchAgent plist disappeared before bootstrap".to_string())
                }
            }
        }
        Ok(ServiceRelaunch::NotRegistered) => {
            log::info!(
                "[LOCAL_DAEMON] OS service is not registered; spawning {} directly",
                binary.display()
            );
            spawn_detached(binary)
        }
        Ok(relaunch) => {
            log::info!("[LOCAL_DAEMON] Service relaunched: {relaunch:?}");
            Ok(())
        }
        #[cfg(target_os = "macos")]
        Err(service_error) => Err(service_error),
        #[cfg(not(target_os = "macos"))]
        Err(service_error) => {
            log::warn!(
                "[LOCAL_DAEMON] Registered OS service relaunch failed ({service_error}); spawning {} directly",
                binary.display()
            );
            spawn_detached(binary).map_err(|spawn_error| {
                format!("{service_error}; direct spawn also failed: {spawn_error}")
            })
        }
    }
}

fn spawn_detached_daemon(binary: &Path) -> Result<(), String> {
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
    log::info!(
        "[LOCAL_DAEMON] Spawned detached vtb-daemon from {}",
        binary.display()
    );
    Ok(())
}

fn enrollment_status(binary: &Path) -> Result<DaemonEnrollment, CommandError> {
    let output = Command::new(binary)
        .arg("enrollment-status")
        .output()
        .map_err(|error| failure(format!("Could not run vtb-daemon: {error}")))?;
    if output.status.code() == Some(USAGE_ERROR) {
        return Err(failure(OUTDATED_DAEMON));
    }
    if !output.status.success() {
        return Err(failure(error_line(
            &output.stderr,
            "vtb-daemon could not read its enrollment",
        )));
    }

    serde_json::from_slice(&output.stdout).map_err(|error| {
        failure(format!(
            "vtb-daemon reported an unreadable enrollment: {error}"
        ))
    })
}

fn enroll(
    binary: &Path,
    endpoint: &str,
    daemon_id: &str,
    token: &str,
    replace_existing: bool,
) -> Result<(), CommandError> {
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
        .map_err(|error| failure(format!("Could not run vtb-daemon: {error}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(token.as_bytes())
            .map_err(|error| failure(format!("Could not hand the token to vtb-daemon: {error}")))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|error| failure(format!("vtb-daemon did not finish enrolling: {error}")))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failure(error_line(
            &output.stderr,
            "vtb-daemon could not enroll this computer",
        )))
    }
}

const USAGE_ERROR: i32 = 2;
const OUTDATED_DAEMON: &str =
    "This vtb-daemon is too old to report its registration. Install it again from Tools.";

fn start_service(binary: &Path) -> Result<(), CommandError> {
    if let Some(directory) = worktree_directory() {
        worktree_command(&directory, "ensure", Some(binary))?;
        return Ok(());
    }

    let _guard = lock_service_change();
    let relaunch = vertebrae_installer::relaunch_service_if_registered()
        .map_err(|error| failure(format!("Could not restart the daemon service: {error}")))?;
    if relaunch != ServiceRelaunch::NotRegistered {
        log::info!("[LOCAL_DAEMON] Service relaunched: {relaunch:?}");
        return Ok(());
    }

    let report = vertebrae_installer::install_service(binary).map_err(|error| {
        failure(format!(
            "Could not set the daemon to start at login: {error}"
        ))
    })?;
    log::info!("[LOCAL_DAEMON] Service set to start at login: {report:?}");
    Ok(())
}

const DAEMON_NAME_MAX_CHARS: usize = 100;

fn computer_name() -> String {
    whoami::devicename().unwrap_or_default()
}

const DAEMON_NAME_ATTEMPTS: usize = 20;

async fn create_named_daemon(
    client: &GraphqlClient,
    computer: &str,
) -> Result<DaemonBootstrap, DaemonServiceError> {
    let mut names = name_candidates(computer);
    let Some(first) = names.next() else {
        return client.create_daemon(None).await;
    };

    let mut result = client.create_daemon(Some(&first)).await;
    for name in names {
        if !is_name_taken(&result) {
            break;
        }
        result = client.create_daemon(Some(&name)).await;
    }
    result
}

fn is_name_taken<T>(result: &Result<T, DaemonServiceError>) -> bool {
    matches!(result, Err(DaemonServiceError::InvalidName(message)) if message.contains("taken"))
}

fn name_candidates(computer: &str) -> impl Iterator<Item = String> + '_ {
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

fn daemon_name(computer: &str, max_chars: usize) -> Option<String> {
    let name: String = computer.trim().chars().take(max_chars).collect();
    let name = name.trim_end();

    (!name.is_empty()).then(|| name.to_string())
}

fn error_line(stderr: &[u8], fallback: &str) -> String {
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

fn failure(message: impl Into<String>) -> CommandError {
    CommandError {
        message: message.into(),
    }
}

/// Connection descriptor for the local `vtb-daemon` loopback HTTP/WS server.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalServerConnection {
    pub protocol_version: u32,
    pub host: String,
    pub port: u16,
    pub http_url: String,
    pub ws_url: String,
    #[specta(type = f64)]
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

/// Read the loopback discovery descriptor written by `vtb-daemon` at
/// `<data_dir>/ipc/local-server.json`.
#[tauri::command]
#[specta::specta]
pub fn get_local_server_connection() -> Result<LocalServerConnection, CommandError> {
    let data_dir = vertebrae_installer::data_dir()
        .map_err(|error| failure(format!("Could not locate daemon data directory: {error}")))?;
    let path = data_dir.join("ipc").join("local-server.json");
    let raw = std::fs::read_to_string(&path).map_err(|error| {
        failure(format!(
            "Local server descriptor unavailable at {}: {error}",
            path.display()
        ))
    })?;
    let desc: RawLocalServerDescriptor = serde_json::from_str(&raw).map_err(|error| {
        failure(format!(
            "Invalid local server descriptor at {}: {error}",
            path.display()
        ))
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

async fn run_blocking<T, F>(work: F) -> Result<T, CommandError>
where
    F: FnOnce() -> Result<T, CommandError> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| failure(format!("Background task failed: {error}")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fake_daemon(dir: &Path, script: &str) -> PathBuf {
        let path = dir.join("vtb-daemon");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn enrollment_status_parses_what_the_daemon_reports() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_daemon(
            dir.path(),
            r#"echo '{"state":"enrolled","daemon_id":"d-1","endpoint":"http://127.0.0.1:4400"}'"#,
        );

        assert_eq!(
            enrollment_status(&binary).unwrap(),
            DaemonEnrollment::Enrolled {
                daemon_id: "d-1".to_string(),
                endpoint: "http://127.0.0.1:4400".to_string(),
            }
        );
    }

    #[test]
    fn enrollment_status_surfaces_the_daemon_error() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_daemon(
            dir.path(),
            "echo 'error: daemon config is corrupt' >&2; exit 1",
        );

        assert_eq!(
            enrollment_status(&binary).unwrap_err().message,
            "daemon config is corrupt"
        );
    }

    #[test]
    fn an_outdated_daemon_is_named_instead_of_its_usage_text() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_daemon(
            dir.path(),
            "echo \"error: unrecognized subcommand 'enrollment-status'\" >&2; echo >&2; echo \"For more information, try '--help'.\" >&2; exit 2",
        );

        assert_eq!(
            enrollment_status(&binary).unwrap_err().message,
            OUTDATED_DAEMON
        );
    }

    #[test]
    fn enroll_passes_the_token_on_stdin_and_never_as_an_argument() {
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join("record");
        let binary = fake_daemon(
            dir.path(),
            &format!(
                r#"echo "$@" > '{0}.args'; cat > '{0}.stdin'"#,
                record.display()
            ),
        );

        enroll(
            &binary,
            "http://127.0.0.1:4400",
            "d-1",
            "one-time-secret",
            true,
        )
        .unwrap();

        let args = std::fs::read_to_string(record.with_extension("args")).unwrap();
        assert_eq!(
            args.trim(),
            "enroll --endpoint http://127.0.0.1:4400 --daemon-id d-1 --token-stdin --replace-existing"
        );
        assert!(!args.contains("one-time-secret"));
        assert_eq!(
            std::fs::read_to_string(record.with_extension("stdin")).unwrap(),
            "one-time-secret"
        );
    }

    #[test]
    fn a_failed_enrollment_reports_the_error_line_not_the_trailing_hint() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_daemon(
            dir.path(),
            "cat > /dev/null; echo 'warming up' >&2; echo 'error: token expired' >&2; echo 'For more information, try --help.' >&2; exit 1",
        );

        let error = enroll(&binary, "http://127.0.0.1:4400", "d-1", "secret", false).unwrap_err();

        assert_eq!(error.message, "token expired");
    }

    #[hegel::test(test_cases = 100)]
    fn name_candidates_are_distinct_trimmed_and_within_the_backend_limit(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let computer = tc.draw(gs::text().max_size(DAEMON_NAME_MAX_CHARS + 20));
        let candidates: Vec<String> = name_candidates(&computer).collect();
        let Some(base) = daemon_name(&computer, DAEMON_NAME_MAX_CHARS) else {
            assert!(candidates.is_empty());
            return;
        };

        assert_eq!(candidates.first(), Some(&base));
        assert_eq!(candidates.len(), DAEMON_NAME_ATTEMPTS);
        assert!(candidates
            .iter()
            .all(|name| name.chars().count() <= DAEMON_NAME_MAX_CHARS));
        assert!(candidates.iter().all(|name| name.trim() == name));
        let unique: std::collections::HashSet<_> = candidates.iter().collect();
        assert_eq!(unique.len(), candidates.len());
    }

    #[tokio::test]
    async fn a_taken_name_falls_back_to_the_next_numbered_name() {
        use serde_json::json;
        use wiremock::matchers::{body_string_contains, method};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let taken = json!({ "errors": [{
            "message": "name: has already been taken",
            "path": ["createDaemon"],
            "field": "name"
        }]});
        Mock::given(method("POST"))
            .and(body_string_contains(r#""name":"Studio""#))
            .respond_with(ResponseTemplate::new(200).set_body_json(taken))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_string_contains(r#""name":"Studio 2""#))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "createDaemon": {
                    "daemon": {
                        "id": "d-2", "status": "pending", "name": "Studio 2",
                        "display_name": "Studio 2", "inserted_at": "2026-09-05T10:00:00Z",
                        "updated_at": "2026-09-05T10:00:00Z"
                    },
                    "enrollment_token": "one-time",
                    "expires_at": "2026-09-05T12:00:00Z"
                }}
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = GraphqlClient::new(SacrumConfig::new(
            server.uri(),
            "account".into(),
            "project".into(),
        ));
        let bootstrap = create_named_daemon(&client, " Studio ").await.unwrap();

        assert_eq!(bootstrap.daemon.name.as_deref(), Some("Studio 2"));
        server.verify().await;
    }

    #[test]
    fn autostart_falls_back_to_detached_spawn_when_service_is_not_registered() {
        let binary = PathBuf::from("/tmp/vtb-daemon");
        let mut spawned: Option<PathBuf> = None;

        ensure_non_worktree_daemon_running(
            &binary,
            false,
            || Ok(ServiceRelaunch::NotRegistered),
            || panic!("must not bootstrap when no plist is installed"),
            |path| {
                spawned = Some(path.to_path_buf());
                Ok(())
            },
        )
        .expect("should fall back to detached spawn");

        assert_eq!(spawned.as_deref(), Some(binary.as_path()));
    }

    #[test]
    fn autostart_bootstraps_installed_unloaded_plist_and_never_spawns_detached() {
        let binary = PathBuf::from("/tmp/vtb-daemon");
        let mut bootstrapped = false;

        ensure_non_worktree_daemon_running(
            &binary,
            true,
            || Ok(ServiceRelaunch::NotRegistered),
            || {
                bootstrapped = true;
                Ok(ServiceRelaunch::Restarted { pid: 55 })
            },
            |_| panic!("must never spawn detached when plist is installed"),
        )
        .expect("should bootstrap installed unloaded plist");

        assert!(bootstrapped);

        let err = ensure_non_worktree_daemon_running(
            &binary,
            true,
            || Ok(ServiceRelaunch::NotRegistered),
            || Err("bootstrap failed".into()),
            |_| panic!("must never fall back to detached spawn when plist bootstrap fails"),
        )
        .expect_err("bootstrap error must propagate");
        assert_eq!(err, "bootstrap failed");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn registered_launch_failure_cannot_spawn_a_detached_daemon() {
        let result = ensure_non_worktree_daemon_running(
            Path::new("vtb-daemon"),
            true,
            || Err("launch constraint violation".into()),
            || panic!("must not bootstrap after relaunch error"),
            |_| panic!("unexpected detached daemon"),
        );
        assert_eq!(result.unwrap_err(), "launch constraint violation");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn autostart_falls_back_to_detached_spawn_when_service_relaunch_errors() {
        let binary = PathBuf::from("/tmp/vtb-daemon");
        let mut spawned: Option<PathBuf> = None;

        ensure_non_worktree_daemon_running(
            &binary,
            false,
            || Err("systemctl unavailable".to_owned()),
            || panic!("must not bootstrap on non-macOS"),
            |path| {
                spawned = Some(path.to_path_buf());
                Ok(())
            },
        )
        .expect("should fall back to detached spawn on relaunch error");

        assert_eq!(spawned.as_deref(), Some(binary.as_path()));
    }

    #[test]
    fn autostart_does_not_spawn_detached_when_registered_service_relaunches() {
        let binary = PathBuf::from("/tmp/vtb-daemon");
        let mut spawned = false;

        ensure_non_worktree_daemon_running(
            &binary,
            true,
            || Ok(ServiceRelaunch::Restarted { pid: 42 }),
            || panic!("must not bootstrap when relaunch succeeded"),
            |_| {
                spawned = true;
                Ok(())
            },
        )
        .expect("should succeed via registered service relaunch");

        assert!(!spawned);
    }
}
