//! Thin Tauri bootstrap and OS-service adapter over
//! [`vertebrae_installer::daemon_control`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use vertebrae_installer::daemon_control;
use vertebrae_installer::ServiceRelaunch;
use vertebrae_sacrum_client::{DaemonBootstrap, DaemonServiceError, GraphqlClient, SacrumConfig};

use crate::commands::CommandError;

pub use vertebrae_installer::daemon_control::{
    worktree_directory, DaemonEnrollment, LocalDaemonStatus, LocalServerConnection,
};

const TARGET_TRIPLE: &str = env!("TAURI_ENV_TARGET_TRIPLE");
static SERVICE_CHANGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn worktree_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/worktree-daemon.py")
}

fn failure(message: impl Into<String>) -> CommandError {
    CommandError {
        message: message.into(),
    }
}

pub(crate) fn lock_service_change() -> std::sync::MutexGuard<'static, ()> {
    SERVICE_CHANGE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn service_state() -> Result<crate::install::ServiceState, CommandError> {
    daemon_control::service_state_for_script(&worktree_script()).map_err(failure)
}

pub(crate) fn ensure_local_daemon_running() -> Result<(), String> {
    daemon_control::ensure_daemon_running(&worktree_script(), TARGET_TRIPLE, &SERVICE_CHANGE)
}

#[tauri::command]
#[specta::specta]
pub async fn local_daemon_status() -> Result<LocalDaemonStatus, CommandError> {
    let status = run_blocking(|| {
        daemon_control::read_daemon_status(TARGET_TRIPLE, whoami::devicename().unwrap_or_default())
            .map_err(failure)
    })
    .await?;
    Ok(with_registered_name(status).await)
}

#[tauri::command]
#[specta::specta]
pub async fn start_local_daemon_service() -> Result<(), CommandError> {
    let binary = daemon_control::resolve_daemon_binary(TARGET_TRIPLE, false).map_err(failure)?;
    run_blocking(move || {
        daemon_control::start_daemon_service(&worktree_script(), &binary, &SERVICE_CHANGE)
            .map_err(failure)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn register_local_daemon() -> Result<LocalDaemonStatus, CommandError> {
    let binary = daemon_control::resolve_daemon_binary(TARGET_TRIPLE, false).map_err(failure)?;
    let config = SacrumConfig::load_account()
        .map_err(|error| failure(format!("No backend is configured: {error}")))?;
    let replace_existing = run_blocking({
        let binary = binary.clone();
        move || daemon_control::enrollment_status(&binary).map_err(failure)
    })
    .await?
        != DaemonEnrollment::NotEnrolled;
    let client = GraphqlClient::new(config.clone());
    let bootstrap = create_named_daemon(&client, &whoami::devicename().unwrap_or_default())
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
            daemon_control::finish_daemon_enrollment(daemon_control::DaemonEnrollmentRequest {
                script: &worktree_script(),
                binary: &binary,
                endpoint: &config.base_url,
                daemon_id: &daemon_id,
                token: &bootstrap.enrollment_token,
                replace_existing,
                service_lock: &SERVICE_CHANGE,
            })
            .map_err(failure)
        }
    })
    .await;
    if let Err(error) = enrolled {
        if let Err(cleanup) = client.unregister_daemon(&daemon_id).await {
            log::warn!("[LOCAL_DAEMON] Could not remove unenrolled daemon {daemon_id}: {cleanup}");
        }
        return Err(error);
    }
    let status = run_blocking(|| {
        daemon_control::read_daemon_status(TARGET_TRIPLE, whoami::devicename().unwrap_or_default())
            .map_err(failure)
    })
    .await?;
    Ok(LocalDaemonStatus {
        registered_name: Some(bootstrap_name),
        ..status
    })
}

async fn with_registered_name(status: LocalDaemonStatus) -> LocalDaemonStatus {
    let DaemonEnrollment::Enrolled { daemon_id, .. } = &status.enrollment else {
        return status;
    };
    let Ok(config) = SacrumConfig::load_account() else {
        return status;
    };
    let client = GraphqlClient::new(config);
    let lookup = tokio::time::timeout(Duration::from_secs(2), client.get_daemon(daemon_id)).await;
    let registered_name = match lookup {
        Ok(Ok(daemon)) => daemon.map(|daemon| daemon.display_name),
        _ => None,
    };
    LocalDaemonStatus {
        registered_name,
        ..status
    }
}

async fn create_named_daemon(
    client: &GraphqlClient,
    computer: &str,
) -> Result<DaemonBootstrap, DaemonServiceError> {
    let mut names = daemon_control::name_candidates(computer);
    let Some(first) = names.next() else {
        return client.create_daemon(None).await;
    };
    let mut result = client.create_daemon(Some(&first)).await;
    for name in names {
        if !matches!(&result, Err(DaemonServiceError::InvalidName(m)) if m.contains("taken")) {
            break;
        }
        result = client.create_daemon(Some(&name)).await;
    }
    result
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
    replacement_reloader_for(vertebrae_installer::StartupDaemonRegistration::Loaded)
}

#[cfg(target_os = "macos")]
pub(crate) fn replacement_reloader_for(
    registration: vertebrae_installer::StartupDaemonRegistration,
) -> impl FnMut() -> Result<ServiceRelaunch, vertebrae_installer::InstallerError> {
    daemon_control::macos_replacement_reloader(registration, |pid| {
        tauri::async_runtime::block_on(async {
            let data_dir = vertebrae_installer::data_dir().map_err(|e| e.to_string())?;
            let path = vertebrae_chat_runtime::uds::resolve_socket_path(&data_dir);
            tokio::time::timeout(
                Duration::from_millis(500),
                vertebrae_chat_runtime::uds::client::probe_daemon(&path, pid),
            )
            .await
            .map_err(|_| format!("Chat handshake timed out at {}", path.display()))?
            .map_err(|e| format!("{}: {e}", path.display()))
        })
    })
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
        || {
            use vertebrae_installer::InstallerError;
            let socket_path =
                vertebrae_chat_runtime::uds::resolve_socket_path(&vertebrae_installer::data_dir()?);
            let peer = std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        tauri::async_runtime::block_on(async {
                            tokio::time::timeout(
                                Duration::from_secs(1),
                                vertebrae_chat_runtime::uds::client::identify_daemon_peer(
                                    &socket_path,
                                ),
                            )
                            .await
                            .map_err(|_| InstallerError::ServiceHealth {
                                reason: format!("Timed out probing {}", socket_path.display()),
                            })?
                            .map_err(|e| {
                                InstallerError::ServiceHealth {
                                    reason: format!(
                                        "Failed probing {}: {e}",
                                        socket_path.display()
                                    ),
                                }
                            })
                        })
                    })
                    .join()
                    .map_err(|_| InstallerError::ServiceHealth {
                        reason: "Detached daemon identification interrupted".into(),
                    })?
            })?;
            daemon_control::validate_detached_daemon_peer(peer.pid, peer.uid)
        },
        daemon_control::send_sigterm_to_pid,
        daemon_control::process_is_alive,
        || std::thread::sleep(Duration::from_millis(250)),
    )
}

/// Read the loopback discovery descriptor written by `vtb-daemon` at
/// `<data_dir>/ipc/local-server.json`.
#[tauri::command]
#[specta::specta]
pub fn get_local_server_connection() -> Result<LocalServerConnection, CommandError> {
    daemon_control::read_local_server_connection().map_err(failure)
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
            daemon_control::enrollment_status(&binary).unwrap(),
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
            daemon_control::enrollment_status(&binary).unwrap_err(),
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
            daemon_control::enrollment_status(&binary).unwrap_err(),
            daemon_control::OUTDATED_DAEMON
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
        daemon_control::enroll(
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
        let error =
            daemon_control::enroll(&binary, "http://127.0.0.1:4400", "d-1", "secret", false)
                .unwrap_err();
        assert_eq!(error, "token expired");
    }

    #[hegel::test(test_cases = 100)]
    fn name_candidates_are_distinct_trimmed_and_within_the_backend_limit(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let computer = tc.draw(gs::text().max_size(daemon_control::DAEMON_NAME_MAX_CHARS + 20));
        let candidates: Vec<String> = daemon_control::name_candidates(&computer).collect();
        let Some(base) =
            daemon_control::daemon_name(&computer, daemon_control::DAEMON_NAME_MAX_CHARS)
        else {
            assert!(candidates.is_empty());
            return;
        };
        assert_eq!(candidates.first(), Some(&base));
        assert_eq!(candidates.len(), daemon_control::DAEMON_NAME_ATTEMPTS);
        assert!(candidates
            .iter()
            .all(|name| name.chars().count() <= daemon_control::DAEMON_NAME_MAX_CHARS));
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
        daemon_control::ensure_non_worktree_daemon_running(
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
        daemon_control::ensure_non_worktree_daemon_running(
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
        let err = daemon_control::ensure_non_worktree_daemon_running(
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
        let result = daemon_control::ensure_non_worktree_daemon_running(
            Path::new("vtb-daemon"),
            true,
            || Err("launch constraint violation".into()),
            || panic!("must not bootstrap after relaunch error"),
            |_| panic!("unexpected detached daemon"),
        );
        assert_eq!(result.unwrap_err(), "launch constraint violation");
    }

    #[test]
    fn autostart_does_not_spawn_detached_when_registered_service_relaunches() {
        let binary = PathBuf::from("/tmp/vtb-daemon");
        let mut spawned = false;
        daemon_control::ensure_non_worktree_daemon_running(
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
