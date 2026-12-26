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

#[cfg(target_os = "macos")]
pub fn service_disabled() -> Result<bool, InstallerError> {
    let domain = format!("gui/{}", user_id()?);
    let output = launchctl(&["print-disabled", &domain])?;
    Ok(disabled(&output))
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

#[derive(Default)]
pub struct Registration {
    booted_out: bool,
}

impl Registration {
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
            service_status()?,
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
        )?;

        wait_for_chat(service_status, probe, || {
            std::thread::sleep(crate::service::SERVICE_HEALTH_POLL_INTERVAL)
        })
    }

    fn replace(
        &mut self,
        status: ServiceStatus,
        disabled: bool,
        mut run: impl FnMut(Operation) -> Result<(), InstallerError>,
    ) -> Result<(), InstallerError> {
        if disabled {
            return Err(InstallerError::ServiceHealth {
                reason: "Daemon login service is disabled".into(),
            });
        }

        if status != ServiceStatus::NotLoaded {
            run(Operation::Bootout)?;
            self.booted_out = true;
        } else if !self.booted_out {
            return Err(InstallerError::ServiceHealth {
                reason: "Daemon registration disappeared before replacement".into(),
            });
        }

        run(Operation::Bootstrap)?;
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
        for failure in [Some(Bootout), Some(Bootstrap), None] {
            let mut registration = Registration::default();
            let mut trace = Vec::new();
            let result = registration.replace(
                ServiceStatus::Loaded {
                    last_exit_status: 78,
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
                        Ok(())
                    }
                },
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
            let recovery = registration.replace(ServiceStatus::NotLoaded, false, |op| {
                trace.push(op);
                Ok(())
            });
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
    fn disabled_service_never_changes_registration() {
        for value in ["disabled", "true", "enabled", "false"] {
            let output =
                format!("\"{LAUNCHD_LABEL}.other\" => disabled\n\t\"{LAUNCHD_LABEL}\" => {value}");
            assert_eq!(disabled(&output), matches!(value, "disabled" | "true"));
        }

        let result =
            Registration::default().replace(ServiceStatus::Running { pid: 7 }, true, |_| {
                panic!("disabled service")
            });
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
