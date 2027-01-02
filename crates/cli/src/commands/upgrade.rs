//! New releases of Vertebrae on this computer.
//!
//! Implements the `vtb upgrade` command group. The local daemon looks for
//! releases and installs them. These commands ask it, and need neither a
//! project nor Sacrum.

use std::fmt::Write;
use std::time::Duration;

use clap::Subcommand;
use tokio::time::Instant;
use vertebrae_core::ServiceError;
use vertebrae_installer::update_status::{ActiveWork, UpdateProgress, UpdateStatus};

use super::{CommandResult, json_value};
use crate::local_daemon::{self, DaemonError};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// The daemon does not answer while it is replaced. This is longer than it may
/// take to start the new one, and the previous one after that.
const RECONNECT_LIMIT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Subcommand)]
pub enum UpgradeCommand {
    /// Show the installed release, what is newer, and how the last update went
    Status,
    /// Look for a newer release now
    Check,
    /// Install the newest release, and wait until it runs. The daemon installs
    /// it once no chat or workflow step runs, and restarts an open desktop app
    Install,
}

/// The daemon's answer, and whether the command did what was asked.
struct Outcome {
    status: UpdateStatus,
    succeeded: bool,
}

impl UpgradeCommand {
    pub async fn execute(&self) -> Result<CommandResult, ServiceError> {
        let outcome = self.ask().await?;
        let text = CommandResult::Message(describe(&outcome.status));
        Ok(outcome.finish(text))
    }

    pub async fn execute_json(&self) -> Result<CommandResult, ServiceError> {
        let outcome = self.ask().await?;
        let json = CommandResult::Json(json_value(&outcome.status)?);
        Ok(outcome.finish(json))
    }

    async fn ask(&self) -> Result<Outcome, ServiceError> {
        match self {
            Self::Status => {
                let status = local_daemon::update_status().await.map_err(service_error)?;
                Ok(Outcome {
                    status,
                    succeeded: true,
                })
            }
            Self::Check => {
                let status = check().await?;
                Ok(Outcome {
                    succeeded: status.disabled.is_none() && status.check_error.is_none(),
                    status,
                })
            }
            Self::Install => install().await,
        }
    }
}

impl Outcome {
    fn finish(&self, output: CommandResult) -> CommandResult {
        if self.succeeded {
            output
        } else {
            CommandResult::Incomplete(Box::new(output))
        }
    }
}

async fn check() -> Result<UpdateStatus, ServiceError> {
    local_daemon::check_for_update()
        .await
        .map_err(service_error)
}

/// Install what is on offer. An update that someone else started is followed
/// instead of starting another one.
async fn install() -> Result<Outcome, ServiceError> {
    let mut status = check().await?;

    if !status.progress.is_unfinished() {
        let Some(offer) = status.available.clone() else {
            return Ok(Outcome {
                succeeded: status.disabled.is_none() && status.check_error.is_none(),
                status,
            });
        };
        status = match local_daemon::install_update(&offer).await {
            Ok(status) => status,
            Err(refused) => local_daemon::update_status()
                .await
                .ok()
                .filter(|status| status.progress.is_unfinished())
                .ok_or_else(|| service_error(refused))?,
        };
    }

    let Some(version) = status.progress.version().map(str::to_string) else {
        return Err(interrupted("The update"));
    };
    let status = follow(&version, local_daemon::update_status, |line| {
        eprintln!("{line}");
    })
    .await?;
    Ok(Outcome {
        succeeded: matches!(status.progress, UpdateProgress::Installed { .. }),
        status,
    })
}

/// Report how the update to `version` goes until it ended, through the restart
/// of the daemon.
async fn follow(
    version: &str,
    status: impl AsyncFn() -> Result<UpdateStatus, DaemonError>,
    mut report: impl FnMut(&str),
) -> Result<UpdateStatus, ServiceError> {
    let mut last_answer = Instant::now();
    let mut reported = String::new();
    loop {
        let (line, silence) = match status().await {
            Ok(status) if status.disabled.is_none() => {
                if status.progress.version() != Some(version) {
                    return Err(interrupted(&format!("The update to {version}")));
                }
                if !status.progress.is_unfinished() {
                    return Ok(status);
                }
                last_answer = Instant::now();
                (describe_progress(&status.progress), None)
            }
            // A daemon that just started first checks its own installation.
            Ok(status) => (None, status.disabled),
            Err(DaemonError::Unavailable(reason)) => (None, Some(reason)),
            Err(error @ DaemonError::Refused(_)) => return Err(service_error(error)),
        };

        if let Some(reason) = silence
            && last_answer.elapsed() > RECONNECT_LIMIT
        {
            return Err(ServiceError::network_error(format!(
                "the daemon did not come back during the update to {version} ({reason}). \
                 Its log is update.log, beside the daemon's logs"
            )));
        }
        let line = line.unwrap_or_else(|| "Waiting for the daemon to restart".to_string());
        if line != reported {
            report(&line);
            reported = line;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

fn interrupted(update: &str) -> ServiceError {
    ServiceError::network_error(format!(
        "{update} was interrupted before anything was installed. Run the command again"
    ))
}

fn service_error(error: DaemonError) -> ServiceError {
    match error {
        DaemonError::Unavailable(_) => ServiceError::network_error(error.to_string()),
        DaemonError::Refused(reason) => ServiceError::validation_failed(reason),
    }
}

fn describe(status: &UpdateStatus) -> String {
    let mut text = format!(
        "Vertebrae {} ({}) is installed.",
        status.version, status.build
    );
    let mut add = |line: String| {
        let _ = write!(text, "\n{line}");
    };

    if let Some(reason) = &status.disabled {
        add(format!("It cannot update itself. {reason}."));
        return text;
    }
    if let Some(line) = describe_progress(&status.progress) {
        add(line);
    }
    if let Some(error) = &status.check_error {
        add(format!("Could not look for a newer release: {error}."));
    }
    match &status.available {
        Some(_) if status.progress.is_unfinished() => {}
        Some(offer) => add(format!(
            "{} ({}) is available, {} MB. Run 'vtb upgrade install' to install it.",
            offer.version,
            offer.build,
            megabytes(offer.download_bytes)
        )),
        None if status.check_error.is_none() && !status.progress.is_unfinished() => {
            add("No newer release is known.".to_string());
        }
        None => {}
    }
    text
}

fn describe_progress(progress: &UpdateProgress) -> Option<String> {
    Some(match progress {
        UpdateProgress::None => return None,
        UpdateProgress::Downloading {
            version,
            received_bytes,
            total_bytes,
        } => format!(
            "Downloading {version}: {} of {} MB",
            megabytes(*received_bytes),
            megabytes(*total_bytes)
        ),
        UpdateProgress::Waiting { version, reason } => {
            let wait = match reason {
                ActiveWork::WorkflowStep => "running workflow steps end",
                ActiveWork::Chat => "running chats end",
                ActiveWork::OpenApp => {
                    return Some(format!(
                        "{version} is installed. Waiting for the Vertebrae app to restart"
                    ));
                }
            };
            format!("{version} is ready. The daemon installs it once {wait}")
        }
        UpdateProgress::Installing { version } => format!("Installing {version}"),
        UpdateProgress::Installed { version } => format!("The update to {version} succeeded."),
        UpdateProgress::Failed { version, reason } => {
            format!("The update to {version} failed, and nothing was installed: {reason}.")
        }
        UpdateProgress::RolledBack { version, reason } => format!(
            "The update to {version} failed, and the previous release was restored: {reason}."
        ),
        UpdateProgress::Held { version, reason } => {
            format!("The update to {version} is installed, but did not prove to work: {reason}.")
        }
    })
}

const fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1_000_000)
}

#[cfg(test)]
mod tests;
