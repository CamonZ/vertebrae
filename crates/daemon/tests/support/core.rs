//! A machine's own `vtb-daemon`, on a home directory of its own.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::{Child, Command};
use vertebrae_project_registry::ProjectRegistry;

#[path = "installed_daemon.rs"]
mod installed_daemon;

use installed_daemon::installed_daemon;

/// Start the daemon in `home`, enrolled as `daemon_id`. It logs to `daemon.log`.
pub fn spawn_core(home: &Path, daemon_id: &str, sacrum_url: &str) -> Child {
    let config = config_dir(home);
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("daemon.toml"),
        format!(
            "endpoint = \"{sacrum_url}\"\ndaemon_id = \"{daemon_id}\"\naccess_token = \"a\"\nrefresh_token = \"r\"\n\
             access_token_expires_at = \"2099-01-01T00:00:00Z\"\n\
             refresh_token_expires_at = \"2099-01-01T00:00:00Z\"\n"
        ),
    )
    .unwrap();

    let log = std::fs::File::create(home.join("daemon.log")).unwrap();
    Command::new(installed_daemon(home))
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("SHELL", "/bin/sh")
        .env("PATH", "/usr/bin:/bin")
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

pub fn config_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/vertebrae")
    } else {
        home.join("config/vertebrae")
    }
}

pub fn data_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        config_dir(home)
    } else {
        home.join(".local/share/vertebrae")
    }
}

/// The projects registered with the daemon in `home`.
pub fn project_registry(home: &Path) -> ProjectRegistry {
    ProjectRegistry::in_data_dir(&data_dir(home)).with_config(&config_dir(home).join("config.toml"))
}

pub fn git(directory: &Path, args: &[&str]) -> String {
    let mut command = std::process::Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");

    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
