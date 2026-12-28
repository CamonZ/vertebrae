//! Shared Tauri-free daemon enrollment, worktree control, detached-process
//! identification/drain, and autostart bootstrap helpers.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
use crate::error::InstallerError;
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

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalDaemonStatus {
    pub enrollment: DaemonEnrollment,
    pub computer_name: String,
    pub registered_name: Option<String>,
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
}

#[derive(Deserialize)]
struct RegisteredDaemonNameResponse {
    registered_name: Option<String>,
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

/// Ask `vtb-daemon` to look up the backend display name for `daemon_id`.
pub fn registered_name(binary: &Path, daemon_id: &str) -> Option<String> {
    let output = Command::new(binary)
        .args(["registered-name", "--daemon-id", daemon_id])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let parsed: RegisteredDaemonNameResponse = serde_json::from_slice(&output.stdout).ok()?;
    parsed.registered_name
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

#[cfg(target_os = "macos")]
pub fn send_sigterm_to_pid(pid: u32) -> Result<(), InstallerError> {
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
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn process_is_alive(pid: u32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Validate that a detached daemon peer PID belongs to the current user and
/// is a `vtb-daemon` executable before sending SIGTERM.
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

pub fn start_daemon_service(
    script: &Path,
    binary: &Path,
    service_lock: &std::sync::Mutex<()>,
) -> Result<(), String> {
    if let Some(directory) = worktree_directory() {
        worktree_command(script, &directory, "ensure", Some(binary))?;
        return Ok(());
    }
    let _guard = service_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let relaunch = crate::service::relaunch_service_if_registered()
        .map_err(|e| format!("Could not restart the daemon service: {e}"))?;
    if relaunch != ServiceRelaunch::NotRegistered {
        return Ok(());
    }
    crate::service::install_service(binary)
        .map(|_| ())
        .map_err(|e| format!("Could not set the daemon to start at login: {e}"))
}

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
            crate::service::relaunch_service_if_registered()
                .map_err(|e| format!("Could not restart the daemon service: {e}"))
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

#[cfg(target_os = "macos")]
pub fn macos_replacement_reloader(
    registration: crate::update_machine::StartupDaemonRegistration,
    probe: impl Fn(u32) -> Result<(), String> + Send + Sync + 'static,
) -> impl FnMut() -> Result<ServiceRelaunch, InstallerError> {
    let mut handle = match registration {
        crate::update_machine::StartupDaemonRegistration::InstalledUnloaded => {
            crate::macos::Registration::for_unloaded_plist()
        }
        crate::update_machine::StartupDaemonRegistration::Loaded
        | crate::update_machine::StartupDaemonRegistration::NotRegistered => {
            crate::macos::Registration::default()
        }
    };
    move || {
        std::thread::scope(|scope| {
            scope.spawn(|| handle.reload(&probe)).join().map_err(|_| {
                InstallerError::ServiceHealth {
                    reason: "Daemon health check interrupted".into(),
                }
            })?
        })
    }
}

pub fn read_daemon_status(
    target_triple: &str,
    computer_name: String,
) -> Result<LocalDaemonStatus, String> {
    let binary = resolve_daemon_binary(target_triple, false)?;
    Ok(LocalDaemonStatus {
        enrollment: enrollment_status(&binary)?,
        computer_name,
        registered_name: None,
    })
}

/// Parameters for enrolling a local daemon and starting its service.
pub struct DaemonEnrollmentRequest<'a> {
    pub script: &'a Path,
    pub binary: &'a Path,
    pub endpoint: &'a str,
    pub daemon_id: &'a str,
    pub token: &'a str,
    pub replace_existing: bool,
    pub service_lock: &'a std::sync::Mutex<()>,
}

/// Apply the enrollment subcommand with a freshly issued token and start the
/// daemon service on success.
pub fn finish_daemon_enrollment(request: DaemonEnrollmentRequest<'_>) -> Result<(), String> {
    enroll(
        request.binary,
        request.endpoint,
        request.daemon_id,
        request.token,
        request.replace_existing,
    )?;
    let _ = start_daemon_service(request.script, request.binary, request.service_lock);
    Ok(())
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
