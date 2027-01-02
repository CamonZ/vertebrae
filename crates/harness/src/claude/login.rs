//! Asks Claude Code whether it is signed in.

use std::{
    path::Path,
    process::{Output, Stdio},
};

use serde::Deserialize;
use tokio::process::Command;

use crate::{Login, claude::ClaudeProviderConfig};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    logged_in: bool,
}

impl ClaudeProviderConfig {
    /// A release without `auth status` would take those words for a prompt and
    /// run it, so its help is asked for first, which no release runs.
    pub(crate) async fn check_login(&self) -> Login {
        let Ok(program) = self.resolve_executable() else {
            return Login::Unknown;
        };

        let help = self.query(&program, &["auth", "status", "--help"]).await;
        if !help.is_some_and(|help| documents_auth_status(&help.stdout)) {
            return Login::Unknown;
        }

        self.query(&program, &["auth", "status", "--json"])
            .await
            .map_or(Login::Unknown, |answer| parse_auth_status(&answer.stdout))
    }

    async fn query(&self, program: &Path, args: &[&str]) -> Option<Output> {
        let mut command = Command::new(program);
        command
            .args(args)
            .envs(&self.environment)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(path) = &self.search_path {
            command.env("PATH", path);
        }
        command.output().await.ok()
    }
}

fn documents_auth_status(help: &[u8]) -> bool {
    String::from_utf8_lossy(help)
        .lines()
        .any(|line| line.trim_start().starts_with("Usage: claude auth status"))
}

fn parse_auth_status(answer: &[u8]) -> Login {
    match serde_json::from_slice(answer) {
        Ok(AuthStatus { logged_in: true }) => Login::SignedIn,
        Ok(AuthStatus { logged_in: false }) => Login::SignedOut,
        Err(_) => Login::Unknown,
    }
}
