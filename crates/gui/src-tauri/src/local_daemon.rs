//! Thin Tauri bootstrap and OS-service adapter over
//! [`vertebrae_installer::daemon_control`].

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
#[cfg(target_os = "macos")]
use std::time::Duration;

use vertebrae_installer::daemon_control;
use vertebrae_installer::{
    DaemonCallbacks, DaemonRelease, InstallerError, StartupDaemonRegistration,
};

use crate::commands::CommandError;

pub use vertebrae_installer::daemon_control::{
    worktree_directory, DaemonEnrollment, EnrollmentCheck, LocalDaemonStatus, LocalServerConnection,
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
    run_blocking(|| {
        daemon_control::read_daemon_status(TARGET_TRIPLE, whoami::devicename().unwrap_or_default())
            .map_err(failure)
    })
    .await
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
    run_blocking(|| {
        let binary =
            daemon_control::resolve_daemon_binary(TARGET_TRIPLE, false).map_err(failure)?;
        let replace_existing = daemon_control::enrollment_status(&binary).map_err(failure)?
            != DaemonEnrollment::NotEnrolled;
        let computer = whoami::devicename().unwrap_or_default();
        let registered = daemon_control::register_daemon(&binary, &computer, replace_existing)
            .map_err(failure)?;
        let _ = daemon_control::start_daemon_service(&worktree_script(), &binary, &SERVICE_CHANGE);
        Ok(LocalDaemonStatus {
            enrollment: DaemonEnrollment::Enrolled {
                daemon_id: registered.daemon_id,
                endpoint: registered.endpoint,
            },
            check: EnrollmentCheck::Verified {
                registered_name: registered.display_name,
            },
            computer_name: computer,
        })
    })
    .await
}

/// The release this app was built as, together with its bundled daemon.
pub(crate) fn app_release() -> DaemonRelease {
    DaemonRelease::current(vertebrae_installer::release_identity!())
}

/// Service control for replacing the daemon that `registration` describes.
pub(crate) fn replacement_callbacks(
    registration: StartupDaemonRegistration,
) -> Result<DaemonCallbacks<'static>, InstallerError> {
    let start = Rc::new(RefCell::new(daemon_control::ServiceReplacer::new(
        registration,
    )?));
    let stop = Rc::clone(&start);
    Ok(DaemonCallbacks {
        drain_detached: if should_drain_detached(registration) {
            Box::new(drain_detached_daemon_for_recovery)
        } else {
            Box::new(|| Ok(()))
        },
        start: Box::new(move |release| start.borrow_mut().start(release)),
        stop: Box::new(move || stop.borrow_mut().stop()),
        stored_schema: Box::new(|| {
            vertebrae_installer::chat_store::stored_schema(&vertebrae_installer::data_dir()?)
        }),
    })
}

fn should_drain_detached(registration: StartupDaemonRegistration) -> bool {
    matches!(registration, StartupDaemonRegistration::InstalledUnloaded)
}

#[cfg(not(target_os = "macos"))]
fn drain_detached_daemon_for_recovery() -> Result<(), InstallerError> {
    Ok(())
}

#[cfg(target_os = "macos")]
fn drain_detached_daemon_for_recovery() -> Result<(), InstallerError> {
    let lock_path =
        vertebrae_installer::data_dir()?.join(vertebrae_installer::DAEMON_HOST_LOCK_FILENAME);
    vertebrae_installer::drain_detached_daemon_with(
        || vertebrae_installer::host_lock_is_free(&lock_path),
        || {
            let socket_path = vertebrae_installer::daemon_probe::resolve_socket_path(
                &vertebrae_installer::data_dir()?,
            );
            let peer = vertebrae_installer::daemon_probe::identify_daemon_peer(
                &socket_path,
                Duration::from_secs(1),
            )
            .map_err(|e| InstallerError::ServiceHealth {
                reason: format!("Failed probing {}: {e}", socket_path.display()),
            })?;
            daemon_control::validate_detached_daemon_peer(peer.pid, peer.uid)
        },
        daemon_control::send_sigterm_to_pid,
        daemon_control::process_is_alive,
        || std::thread::sleep(Duration::from_millis(250)),
    )
}

/// Read the loopback discovery descriptor written by `vtb-daemon` at
/// `<daemon_data_dir>/ipc/local-server.json`.
#[tauri::command]
#[specta::specta]
pub fn get_local_server_connection() -> Result<LocalServerConnection, CommandError> {
    daemon_control::read_local_server_connection().map_err(failure)
}

pub(crate) async fn run_blocking<T, F>(work: F) -> Result<T, CommandError>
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
    use vertebrae_installer::ServiceRelaunch;

    #[test]
    fn detached_daemon_drain_runs_only_for_installed_unloaded_registration() {
        assert!(!should_drain_detached(
            StartupDaemonRegistration::NotRegistered
        ));
        assert!(!should_drain_detached(StartupDaemonRegistration::Loaded));
        assert!(should_drain_detached(
            StartupDaemonRegistration::InstalledUnloaded
        ));
    }

    fn fake_daemon(dir: &Path, script: &str) -> PathBuf {
        vertebrae_test_executables::fake_executable(dir, "vtb-daemon", script).unwrap()
    }

    #[test]
    fn concurrent_enrollment_calls_each_run_their_own_daemon() {
        const THREADS: usize = 8;
        const LAUNCHES: usize = 10;
        let start = std::sync::Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    start.wait();
                    for _ in 0..LAUNCHES {
                        enrollment_status_parses_what_the_daemon_reports();
                        a_failed_enrollment_reports_the_error_line_not_the_trailing_hint();
                    }
                });
            }
        });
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
    fn an_enrollment_is_verified_only_by_a_daemon_that_says_so() {
        let verified = EnrollmentCheck::Verified {
            registered_name: "Studio".to_string(),
        };
        for (script, expected) in [
            (
                r#"echo '{"result":"verified","registered_name":"Studio"}'"#,
                verified,
            ),
            (
                r#"echo '{"result":"other_account"}'"#,
                EnrollmentCheck::OtherAccount,
            ),
            // Releases before locations only report the name.
            (
                r#"echo '{"registered_name":"Studio"}'"#,
                EnrollmentCheck::Unverified,
            ),
            ("exit 1", EnrollmentCheck::Unverified),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let binary = fake_daemon(dir.path(), script);
            assert_eq!(daemon_control::check_enrollment(&binary, "d-1"), expected);
        }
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
