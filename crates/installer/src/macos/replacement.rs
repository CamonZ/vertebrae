#[cfg(target_os = "macos")]
use std::process::Command;

use super::LAUNCHD_LABEL;
#[cfg(target_os = "macos")]
use super::{kickstart_target, plist_path, service_status, user_id};
use crate::error::InstallerError;
use crate::service::{SERVICE_HEALTH_ATTEMPTS, ServiceRelaunch, ServiceStatus};

#[cfg(target_os = "macos")]
fn launchctl(arguments: &[&str]) -> Result<String, InstallerError> {
    let failure = |reason| InstallerError::Launchctl {
        action: arguments.join(" "),
        reason,
    };
    let output = Command::new("launchctl")
        .args(arguments)
        .output()
        .map_err(|error| failure(error.to_string()))?;
    if !output.status.success() {
        return Err(failure(format!(
            "{}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

const BOOTOUT_WAIT_ATTEMPTS: usize = 80;
const BOOTSTRAP_RETRY_ATTEMPTS: usize = 40;

#[cfg(target_os = "macos")]
pub fn plist_installed() -> Result<bool, InstallerError> {
    Ok(plist_path()?.is_file())
}

#[cfg(target_os = "macos")]
pub fn service_disabled() -> Result<bool, InstallerError> {
    let domain = format!("gui/{}", user_id()?);
    let output = launchctl(&["print-disabled", &domain])?;
    Ok(disabled(&output))
}

#[cfg(target_os = "macos")]
pub fn bootstrap_installed_service() -> Result<ServiceRelaunch, InstallerError> {
    let uid = user_id()?;
    let domain = format!("gui/{uid}");
    let plist = plist_path()?;
    let Some(path) = plist.to_str().filter(|_| plist.is_file()) else {
        return Ok(ServiceRelaunch::NotRegistered);
    };

    let overrides = launchctl(&["print-disabled", &domain])?;
    bootstrap_installed_with(
        service_status,
        disabled(&overrides),
        || launchctl(&["bootstrap", &domain, path]).map(drop),
        || std::thread::sleep(crate::service::SERVICE_HEALTH_POLL_INTERVAL),
    )
}

fn disabled(output: &str) -> bool {
    output
        .lines()
        .filter_map(|line| line.split_once("=>"))
        .any(|(label, value)| {
            label.trim().trim_matches('"') == LAUNCHD_LABEL
                && matches!(value.trim(), "disabled" | "true")
        })
}

#[cfg(target_os = "macos")]
fn set_interactive_priority(path: &str) -> Result<(), InstallerError> {
    let failure = |reason| InstallerError::ServiceHealth {
        reason: format!("Could not set ProcessType in {path}: {reason}"),
    };
    let output = Command::new("/usr/bin/plutil")
        .args(["-replace", "ProcessType", "-string", "Interactive", path])
        .output()
        .map_err(|error| failure(error.to_string()))?;
    if !output.status.success() {
        return Err(failure(format!(
            "{}: {}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

fn is_operation_already_in_progress(error: &InstallerError) -> bool {
    let InstallerError::Launchctl { reason, .. } = error else {
        return false;
    };
    let lower = reason.to_ascii_lowercase();
    lower.contains("37: operation already in progress")
        || lower.contains("operation already in progress")
        || lower.starts_with("exit status: 37:")
        || lower == "exit status: 37"
}

fn wait_for_unloaded(
    status: &mut impl FnMut() -> Result<ServiceStatus, InstallerError>,
    wait: &mut impl FnMut(),
) -> Result<(), InstallerError> {
    let mut last_status = ServiceStatus::NotLoaded;
    for attempt in 0..BOOTOUT_WAIT_ATTEMPTS {
        if attempt > 0 {
            wait();
        }
        last_status = status()?;
        if last_status == ServiceStatus::NotLoaded {
            return Ok(());
        }
    }

    Err(InstallerError::ServiceHealth {
        reason: format!(
            "Timed out waiting for launchd to unload {LAUNCHD_LABEL} after bootout (still {last_status}); the old daemon did not exit in time. Inspect launchctl list {LAUNCHD_LABEL} and ~/Library/Logs/vertebrae/daemon.error.log"
        ),
    })
}

fn bootstrap_with_retry(
    mut bootstrap: impl FnMut() -> Result<(), InstallerError>,
    wait: &mut impl FnMut(),
) -> Result<(), InstallerError> {
    for attempt in 0..BOOTSTRAP_RETRY_ATTEMPTS {
        if attempt > 0 {
            wait();
        }
        match bootstrap() {
            Ok(()) => return Ok(()),
            Err(error) if is_operation_already_in_progress(&error) => {
                if attempt + 1 == BOOTSTRAP_RETRY_ATTEMPTS {
                    return Err(InstallerError::ServiceHealth {
                        reason: format!(
                            "launchd kept reporting operation already in progress (error 37) while bootstrapping {LAUNCHD_LABEL} after {BOOTSTRAP_RETRY_ATTEMPTS} attempts: {error}"
                        ),
                    });
                }
            }
            Err(error) => return Err(error),
        }
    }

    unreachable!("BOOTSTRAP_RETRY_ATTEMPTS is non-zero")
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn bootstrap_installed_with(
    mut status: impl FnMut() -> Result<ServiceStatus, InstallerError>,
    is_disabled: bool,
    mut bootstrap: impl FnMut() -> Result<(), InstallerError>,
    mut wait: impl FnMut(),
) -> Result<ServiceRelaunch, InstallerError> {
    if is_disabled {
        return Err(InstallerError::ServiceHealth {
            reason: "Daemon login service is disabled".into(),
        });
    }

    match status()? {
        ServiceStatus::Running { pid } => return Ok(ServiceRelaunch::Restarted { pid }),
        ServiceStatus::NotLoaded => bootstrap_with_retry(&mut bootstrap, &mut wait)?,
        ServiceStatus::Loaded { .. } => {}
    }

    let mut last_status = ServiceStatus::NotLoaded;
    for attempt in 0..SERVICE_HEALTH_ATTEMPTS {
        if attempt > 0 {
            wait();
        }
        last_status = status()?;
        if let ServiceStatus::Running { pid } = last_status {
            return Ok(ServiceRelaunch::Restarted { pid });
        }
    }

    Err(InstallerError::ServiceHealth {
        reason: format!(
            "expected a running process after {SERVICE_HEALTH_ATTEMPTS} checks, got {last_status}"
        ),
    })
}

#[derive(Default)]
pub struct Registration {
    booted_out: bool,
}

impl Registration {
    /// Authorize bootstrapping an already-installed, enabled LaunchAgent plist
    /// that is not currently loaded in launchd (for example, startup refresh
    /// recovering after a prior failed reload).
    pub fn for_unloaded_plist() -> Self {
        Self { booted_out: true }
    }

    #[cfg(target_os = "macos")]
    pub fn reload(
        &mut self,
        probe: impl FnMut(u32) -> Result<(), String>,
    ) -> Result<ServiceRelaunch, InstallerError> {
        let uid = user_id()?;
        let domain = format!("gui/{uid}");
        let target = kickstart_target(&uid);
        let plist = plist_path()?;
        let path = plist.to_str().filter(|_| plist.is_file()).ok_or_else(|| {
            InstallerError::ServiceHealth {
                reason: format!(
                    "Cannot reload {}. Reinstall the daemon login service.",
                    plist.display()
                ),
            }
        })?;

        let overrides = launchctl(&["print-disabled", &domain])?;
        self.replace(
            service_status,
            disabled(&overrides),
            |operation| match operation {
                Operation::Bootout => {
                    // Updates bootstrap the existing plist. Preserve local settings and
                    // leave the running daemon alone if migration fails.
                    set_interactive_priority(path)?;
                    launchctl(&["bootout", &target]).map(drop)
                }
                Operation::Bootstrap => launchctl(&["bootstrap", &domain, path]).map(drop),
            },
            || std::thread::sleep(crate::service::SERVICE_HEALTH_POLL_INTERVAL),
        )?;

        wait_for_chat(service_status, probe, || {
            std::thread::sleep(crate::service::SERVICE_HEALTH_POLL_INTERVAL)
        })
    }

    fn replace(
        &mut self,
        mut status: impl FnMut() -> Result<ServiceStatus, InstallerError>,
        disabled: bool,
        mut run: impl FnMut(Operation) -> Result<(), InstallerError>,
        mut wait: impl FnMut(),
    ) -> Result<(), InstallerError> {
        if disabled {
            return Err(InstallerError::ServiceHealth {
                reason: "Daemon login service is disabled".into(),
            });
        }

        if status()? != ServiceStatus::NotLoaded {
            match run(Operation::Bootout) {
                Ok(()) => {
                    self.booted_out = true;
                }
                Err(error) if is_operation_already_in_progress(&error) => {
                    self.booted_out = true;
                }
                Err(error) => return Err(error),
            }
            wait_for_unloaded(&mut status, &mut wait)?;
        } else if !self.booted_out {
            return Err(InstallerError::ServiceHealth {
                reason: "Daemon registration disappeared before replacement".into(),
            });
        }

        bootstrap_with_retry(|| run(Operation::Bootstrap), &mut wait)?;
        self.booted_out = false;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Operation {
    Bootout,
    Bootstrap,
}

fn wait_for_chat(
    mut status: impl FnMut() -> Result<ServiceStatus, InstallerError>,
    mut probe: impl FnMut(u32) -> Result<(), String>,
    mut wait: impl FnMut(),
) -> Result<ServiceRelaunch, InstallerError> {
    let mut reason = String::new();
    for attempt in 0..SERVICE_HEALTH_ATTEMPTS {
        if attempt > 0 {
            wait();
        }

        reason = match status()? {
            ServiceStatus::Running { pid } => match probe(pid) {
                Ok(()) if status()? == (ServiceStatus::Running { pid }) => {
                    return Ok(ServiceRelaunch::Restarted { pid });
                }
                Ok(()) => format!("launchd lost PID {pid} during chat handshake"),
                Err(error) => error,
            },
            other @ (ServiceStatus::Loaded { .. } | ServiceStatus::NotLoaded) => other.to_string(),
        };
    }

    Err(InstallerError::ServiceHealth {
        reason: format!(
            "{reason}. Inspect launchctl list {LAUNCHD_LABEL} and ~/Library/Logs/vertebrae/daemon.error.log"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Operation::{Bootout, Bootstrap};

    #[cfg(target_os = "macos")]
    #[test]
    fn upgrade_preserves_custom_daemon_path_and_accepts_repeated_updates()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("daemon.plist");
        let path = file.to_str().ok_or("invalid path")?;
        let original = crate::macos::generate_plist("/custom path/vtb-daemon");
        std::fs::write(&file, original.replace("Interactive", "Background"))?;
        set_interactive_priority(path)?;
        set_interactive_priority(path)?;
        for (key, expected) in [
            ("ProcessType", "Interactive"),
            ("ProgramArguments.0", "/custom path/vtb-daemon"),
        ] {
            let output = Command::new("/usr/bin/plutil")
                .args(["-extract", key, "raw", path])
                .output()?;
            assert!(output.status.success());
            assert_eq!(String::from_utf8(output.stdout)?.trim(), expected);
        }
        std::fs::write(&file, "invalid plist")?;
        assert!(set_interactive_priority(path).is_err());
        Ok(())
    }

    #[test]
    fn only_a_successful_bootout_authorizes_recovery_of_an_absent_service() {
        use std::cell::Cell;

        for failure in [Some(Bootout), Some(Bootstrap), None] {
            let mut registration = Registration::default();
            let mut trace = Vec::new();
            let booted_out = Cell::new(false);
            let result = registration.replace(
                || {
                    Ok(if booted_out.get() {
                        ServiceStatus::NotLoaded
                    } else {
                        ServiceStatus::Loaded {
                            last_exit_status: 78,
                        }
                    })
                },
                false,
                |op| {
                    let failed = Some(&op) == failure.as_ref();
                    trace.push(op);
                    if failed {
                        Err(InstallerError::ServiceHealth {
                            reason: "launch constraint violation".into(),
                        })
                    } else {
                        if trace.last() == Some(&Bootout) {
                            booted_out.set(true);
                        }
                        Ok(())
                    }
                },
                || {},
            );
            assert_eq!(result.is_err(), failure.is_some());
            assert_eq!(
                trace,
                if failure == Some(Bootout) {
                    vec![Bootout]
                } else {
                    vec![Bootout, Bootstrap]
                }
            );

            trace.clear();
            let recovery = registration.replace(
                || Ok(ServiceStatus::NotLoaded),
                false,
                |op| {
                    trace.push(op);
                    Ok(())
                },
                || {},
            );
            assert_eq!(recovery.is_ok(), failure == Some(Bootstrap));
            assert_eq!(
                trace,
                if recovery.is_ok() {
                    vec![Bootstrap]
                } else {
                    vec![]
                }
            );
        }
    }

    #[test]
    fn reload_waits_for_service_to_unload_after_bootout_before_bootstrapping() {
        use std::cell::Cell;

        let mut registration = Registration::default();
        let status_polls = Cell::new(0usize);
        let mut waits = 0usize;
        let mut trace = Vec::new();

        registration
            .replace(
                || {
                    let poll = status_polls.get() + 1;
                    status_polls.set(poll);
                    // Poll 1: initial status check before bootout.
                    // Polls 2..=4: service stays loaded/running while old daemon shuts down.
                    // Poll 5: launchd has removed the service.
                    if poll <= 4 {
                        Ok(ServiceStatus::Running { pid: 100 })
                    } else {
                        Ok(ServiceStatus::NotLoaded)
                    }
                },
                false,
                |op| {
                    if op == Bootstrap {
                        assert!(
                            status_polls.get() >= 5,
                            "bootstrap must not be attempted while service is still loaded"
                        );
                    }
                    trace.push(op);
                    Ok(())
                },
                || waits += 1,
            )
            .expect("reload should succeed once service unloads");

        assert_eq!(trace, vec![Bootout, Bootstrap]);
        assert_eq!(status_polls.get(), 5);
        assert_eq!(waits, 3);
    }

    #[test]
    fn reload_times_out_without_bootstrapping_when_old_daemon_never_exits() {
        let mut registration = Registration::default();
        let mut waits = 0usize;
        let mut trace = Vec::new();

        let error = registration
            .replace(
                || Ok(ServiceStatus::Running { pid: 100 }),
                false,
                |op| {
                    trace.push(op);
                    Ok(())
                },
                || waits += 1,
            )
            .expect_err("reload must fail when old daemon never exits");

        assert_eq!(trace, vec![Bootout]);
        assert_eq!(waits, BOOTOUT_WAIT_ATTEMPTS - 1);
        assert!(
            error
                .to_string()
                .contains("Timed out waiting for launchd to unload"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn bootstrap_retries_error_37_within_limit_and_does_not_retry_other_errors() {
        // Error 37 retried and succeeds within limit.
        {
            let mut registration = Registration::for_unloaded_plist();
            let mut attempts = 0usize;
            let mut waits = 0usize;
            registration
                .replace(
                    || Ok(ServiceStatus::NotLoaded),
                    false,
                    |op| {
                        assert_eq!(op, Bootstrap);
                        attempts += 1;
                        if attempts < 4 {
                            Err(InstallerError::Launchctl {
                                action: "bootstrap gui/501 plist".into(),
                                reason: "exit status: 37: Bootstrap failed: 37: Operation already in progress"
                                    .into(),
                            })
                        } else {
                            Ok(())
                        }
                    },
                    || waits += 1,
                )
                .expect("bootstrap should succeed after transient error 37");
            assert_eq!(attempts, 4);
            assert_eq!(waits, 3);
        }

        // Persistent error 37 fails clearly after bounded retries.
        {
            let mut registration = Registration::for_unloaded_plist();
            let mut attempts = 0usize;
            let mut waits = 0usize;
            let error = registration
                .replace(
                    || Ok(ServiceStatus::NotLoaded),
                    false,
                    |_| {
                        attempts += 1;
                        Err(InstallerError::Launchctl {
                            action: "bootstrap gui/501 plist".into(),
                            reason: "exit status: 37: Bootstrap failed: 37: Operation already in progress"
                                .into(),
                        })
                    },
                    || waits += 1,
                )
                .expect_err("persistent error 37 must fail at limit");
            assert_eq!(attempts, BOOTSTRAP_RETRY_ATTEMPTS);
            assert_eq!(waits, BOOTSTRAP_RETRY_ATTEMPTS - 1);
            assert!(error.to_string().contains("error 37"));
        }

        // Other bootstrap errors are NOT retried.
        {
            let mut registration = Registration::for_unloaded_plist();
            let mut attempts = 0usize;
            let mut waits = 0usize;
            let error = registration
                .replace(
                    || Ok(ServiceStatus::NotLoaded),
                    false,
                    |_| {
                        attempts += 1;
                        Err(InstallerError::Launchctl {
                            action: "bootstrap gui/501 plist".into(),
                            reason: "exit status: 5: Bootstrap failed: 5: Input/output error"
                                .into(),
                        })
                    },
                    || waits += 1,
                )
                .expect_err("non-37 bootstrap error must fail immediately");
            assert_eq!(attempts, 1);
            assert_eq!(waits, 0);
            assert!(error.to_string().contains("Input/output error"));
        }
    }

    #[test]
    fn bootstrap_installed_with_retries_error_37_and_refuses_disabled_service() {
        let disabled_err = bootstrap_installed_with(
            || panic!("must not query status when disabled"),
            true,
            || panic!("must not bootstrap disabled service"),
            || {},
        )
        .expect_err("disabled service must not bootstrap");
        assert!(disabled_err.to_string().contains("disabled"));

        let mut bootstrap_calls = 0usize;
        let mut status_calls = 0usize;
        let outcome = bootstrap_installed_with(
            || {
                status_calls += 1;
                if status_calls == 1 {
                    Ok(ServiceStatus::NotLoaded)
                } else {
                    Ok(ServiceStatus::Running { pid: 88 })
                }
            },
            false,
            || {
                bootstrap_calls += 1;
                if bootstrap_calls == 1 {
                    Err(InstallerError::Launchctl {
                        action: "bootstrap gui/501 plist".into(),
                        reason:
                            "exit status: 37: Bootstrap failed: 37: Operation already in progress"
                                .into(),
                    })
                } else {
                    Ok(())
                }
            },
            || {},
        )
        .expect("bootstrap_installed_with should retry error 37 and reach Running");
        assert_eq!(bootstrap_calls, 2);
        assert_eq!(outcome, ServiceRelaunch::Restarted { pid: 88 });
    }

    #[test]
    fn disabled_service_never_changes_registration() {
        for value in ["disabled", "true", "enabled", "false"] {
            let output =
                format!("\"{LAUNCHD_LABEL}.other\" => disabled\n\t\"{LAUNCHD_LABEL}\" => {value}");
            assert_eq!(disabled(&output), matches!(value, "disabled" | "true"));
        }

        let result = Registration::default().replace(
            || Ok(ServiceStatus::Running { pid: 7 }),
            true,
            |_| panic!("disabled service"),
            || {},
        );
        assert!(result.is_err());
    }

    #[test]
    fn health_requires_a_stable_launchd_owner_across_the_handshake() {
        for running in [false, true] {
            for compatible in [false, true] {
                for stable in [false, true] {
                    let mut pid = 7;
                    let mut waits = 0;
                    let result = wait_for_chat(
                        || {
                            if !stable {
                                pid += 1;
                            }
                            Ok(if running {
                                ServiceStatus::Running { pid }
                            } else {
                                ServiceStatus::Loaded {
                                    last_exit_status: 78,
                                }
                            })
                        },
                        |_| {
                            assert!(running);
                            if compatible {
                                Ok(())
                            } else {
                                Err("incompatible".into())
                            }
                        },
                        || waits += 1,
                    );
                    let ready = running && compatible && stable;
                    assert_eq!(result.is_ok(), ready);
                    assert_eq!(
                        waits,
                        if ready {
                            0
                        } else {
                            SERVICE_HEALTH_ATTEMPTS - 1
                        }
                    );
                }
            }
        }
    }
}
