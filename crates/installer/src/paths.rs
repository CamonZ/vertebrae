//! Per-OS location helpers used by the installer.
//!
//! - **Data directory** (`data_dir`) is the single per-OS root every client
//!   shares for app data: staged binaries, GUI app state, etc.
//! - **Staged binary location** (`data_bin_dir`) is `data_dir()/bin`.
//! - **Installed skills location** (`installed_skills_dir`) is
//!   `data_dir()/skills`; [`provision_installed_skills_dir`] creates this root
//!   without modifying any project or provider-specific directory.
//! - **Agent-context docs location** (`installed_agent_context_dir`) is
//!   `data_dir()/agent-context`; the GUI stages the embedded docs there for
//!   local chat sessions to read.
//! - **User-facing symlink location** (`bin_dir`) is `~/.local/bin` on every
//!   Unix so the same `PATH` setup works everywhere.
//! - **Daemon log directory** (`log_dir`) is fixed at
//!   `~/Library/Logs/vertebrae/` on macOS (matches the old CLI install) and
//!   `~/.local/state/vertebrae/logs` on Linux.

use std::fs;
use std::path::{Path, PathBuf};

use crate::checkout;
use crate::error::InstallerError;

/// The user's home, or a checkout's own home when running from a checkout, so
/// development never touches the installed app's files.
fn home() -> Result<PathBuf, InstallerError> {
    let home = dirs::home_dir();
    match checkout::root() {
        Some(root) => Ok(checkout::app_home(&root, home)),
        None => home.ok_or(InstallerError::HomeDir),
    }
}

/// Return the single per-OS data directory shared by every Vertebrae client.
///
/// This is the one place app data (staged binaries, GUI state, ...) lives, so
/// the CLI, daemon, and GUI all agree on it instead of each rolling their own
/// (bundle-id) directory. A build running from a checkout on macOS uses the
/// same layout under that checkout's `test-output/macos-gui-home`.
///
/// - macOS: `~/Library/Application Support/Vertebrae`
/// - Linux / other Unix: `~/.local/share/vertebrae`
pub fn data_dir() -> Result<PathBuf, InstallerError> {
    Ok(data_dir_in(&home()?))
}

/// [`data_dir`] of the user's own home, even when running from a checkout.
///
/// Only for state tied to the user's shared `config.toml`, such as the local
/// backend that file points at.
pub fn user_data_dir() -> Result<PathBuf, InstallerError> {
    dirs::home_dir()
        .map(|home| data_dir_in(&home))
        .ok_or(InstallerError::HomeDir)
}

fn data_dir_in(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Library")
            .join("Application Support")
            .join("Vertebrae")
    }

    #[cfg(not(target_os = "macos"))]
    {
        home.join(".local").join("share").join("vertebrae")
    }
}

/// The directory for a checkout's own daemon enrollment, or `None` for an
/// installed app, which keeps it beside the user's `config.toml`.
///
/// Two daemons sharing one enrollment would rotate each other's credentials
/// and compete for the same work.
pub fn checkout_enrollment_dir() -> Option<PathBuf> {
    let root = checkout::root()?;
    // The config directory's name, which differs from the data directory's
    // only in case and so is the same place on most macOS volumes.
    Some(data_dir_in(&checkout::app_home(&root, dirs::home_dir())).with_file_name("vertebrae"))
}

/// Return the directory where we stage Vertebrae binaries before symlinking
/// them into `~/.local/bin`. Always `data_dir()/bin`.
pub fn data_bin_dir() -> Result<PathBuf, InstallerError> {
    Ok(bin_dir_in(&data_dir()?))
}

/// The staged binary directory of the data directory `data_dir`.
pub fn bin_dir_in(data_dir: &Path) -> PathBuf {
    data_dir.join("bin")
}

/// Return the provider-neutral root for Vertebrae-installed skills.
///
/// Each installed skill occupies `<name>/SKILL.md` below this directory.
/// Provider integrations append this absolute root to their normal discovery
/// mechanism; they must not copy it into the active project or create
/// provider-specific `.claude`, `.agents`, or `.codex` directories.
///
/// - macOS: `~/Library/Application Support/Vertebrae/skills`
/// - Linux / other Unix: `~/.local/share/vertebrae/skills`
pub fn installed_skills_dir() -> Result<PathBuf, InstallerError> {
    Ok(data_dir()?.join("skills"))
}

/// Ensure the provider-neutral installed-skills root exists and return it.
///
/// The installer owns creation of the root; skill bundle installers own the
/// contents below it. Creation is idempotent and leaves every existing file in
/// place. This function has no dependency on, and performs no writes to, the
/// current working directory.
pub fn provision_installed_skills_dir() -> Result<PathBuf, InstallerError> {
    let path = installed_skills_dir()?;
    fs::create_dir_all(&path).map_err(|error| InstallerError::CreateDir {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    Ok(path)
}

/// Return the root where the GUI stages the embedded agent-context docs.
///
/// Local chat sessions receive the root index with absolute links into this
/// directory and read the linked docs on demand. The GUI replaces the whole
/// directory on startup, so nothing else should write below it.
///
/// - macOS: `~/Library/Application Support/Vertebrae/agent-context`
/// - Linux / other Unix: `~/.local/share/vertebrae/agent-context`
pub fn installed_agent_context_dir() -> Result<PathBuf, InstallerError> {
    Ok(data_dir()?.join("agent-context"))
}

/// Return the user-facing `bin` directory we symlink binaries into.
///
/// Always `~/.local/bin` so a single `PATH` entry works across machines.
pub fn bin_dir() -> Result<PathBuf, InstallerError> {
    Ok(home()?.join(".local").join("bin"))
}

/// Return the path of the symlink we will create for `name` in `bin_dir()`.
pub fn symlink_path(name: &str) -> Result<PathBuf, InstallerError> {
    Ok(bin_dir()?.join(name))
}

/// Return the log directory used by the daemon service.
///
/// - macOS: `~/Library/Logs/vertebrae` (kept stable so the launchd plist
///   keeps writing to the same files as previous CLI installs).
/// - Linux: `~/.local/state/vertebrae/logs` (XDG-ish, also where the
///   generated systemd unit points its `StandardOutput`/`StandardError`
///   `append:` paths).
pub fn log_dir() -> Result<PathBuf, InstallerError> {
    let home = home()?;
    #[cfg(target_os = "macos")]
    {
        Ok(home.join("Library").join("Logs").join("vertebrae"))
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(home
            .join(".local")
            .join("state")
            .join("vertebrae")
            .join("logs"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct HomeGuard {
        _tempdir: tempfile::TempDir,
        previous_home: Option<std::ffi::OsString>,
    }

    impl HomeGuard {
        fn new() -> Self {
            let tempdir = tempfile::tempdir().expect("create temporary home");
            let previous_home = std::env::var_os("HOME");
            // SAFETY: every test that changes HOME is serialized.
            unsafe { std::env::set_var("HOME", tempdir.path()) };
            Self {
                _tempdir: tempdir,
                previous_home,
            }
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            match &self.previous_home {
                Some(home) => unsafe { std::env::set_var("HOME", home) },
                None => unsafe { std::env::remove_var("HOME") },
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn bin_dir_is_under_local_bin() {
        let dir = bin_dir().expect("home dir resolvable in tests");
        assert!(
            dir.ends_with(".local/bin"),
            "bin_dir should end with .local/bin, got {dir:?}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn symlink_path_uses_provided_name() {
        let path = symlink_path("vtb-daemon").expect("home dir resolvable in tests");
        assert!(
            path.ends_with("vtb-daemon"),
            "symlink_path should end with the binary name, got {path:?}"
        );
        assert!(
            path.parent()
                .expect("symlink has parent")
                .ends_with(".local/bin"),
            "symlink_path parent should be .local/bin, got {path:?}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn data_bin_dir_is_data_dir_plus_bin() {
        let data = data_dir().expect("home dir resolvable in tests");
        let bin = data_bin_dir().expect("home dir resolvable in tests");
        assert_eq!(
            bin,
            data.join("bin"),
            "data_bin_dir should be data_dir()/bin"
        );
    }

    #[test]
    #[serial_test::serial]
    fn installed_agent_context_dir_is_absolute_data_dir_plus_agent_context() {
        let data = data_dir().expect("home dir resolvable in tests");
        let docs = installed_agent_context_dir().expect("home dir resolvable in tests");

        assert_eq!(docs, data.join("agent-context"));
        assert!(docs.is_absolute(), "agent-context root should be absolute");
    }

    #[test]
    #[serial_test::serial]
    fn installed_skills_dir_is_absolute_data_dir_plus_skills() {
        let data = data_dir().expect("home dir resolvable in tests");
        let skills = installed_skills_dir().expect("home dir resolvable in tests");

        assert_eq!(skills, data.join("skills"));
        assert!(
            skills.is_absolute(),
            "installed skills root should be absolute"
        );
        assert_eq!(
            skills.join("example").join("SKILL.md"),
            data.join("skills/example/SKILL.md")
        );
    }

    #[test]
    #[serial_test::serial]
    fn provisioning_is_idempotent_and_preserves_existing_files() {
        let home = HomeGuard::new();
        let root = provision_installed_skills_dir().expect("provision installed skills root");
        let existing = root.join("existing/SKILL.md");
        fs::create_dir_all(existing.parent().expect("skill has parent"))
            .expect("create existing skill directory");
        fs::write(&existing, "existing skill").expect("write existing skill");

        let provisioned =
            provision_installed_skills_dir().expect("provision installed skills root again");

        assert_eq!(provisioned, root);
        assert_eq!(
            fs::read_to_string(existing).expect("read existing skill"),
            "existing skill"
        );
        for provider_dir in [".claude", ".agents", ".codex"] {
            assert!(
                !home._tempdir.path().join(provider_dir).exists(),
                "provisioning must not create {provider_dir}"
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn provisioning_reports_a_clear_error_when_root_cannot_be_created() {
        let _home = HomeGuard::new();
        let root = installed_skills_dir().expect("resolve installed skills root");
        fs::create_dir_all(root.parent().expect("skills root has parent"))
            .expect("create data directory");
        fs::write(&root, "blocks directory creation").expect("create blocking file");

        let error = provision_installed_skills_dir().expect_err("provisioning should fail");

        assert!(matches!(
            error,
            InstallerError::CreateDir { path, .. } if path == root
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[serial_test::serial]
    fn data_dir_is_under_application_support_on_macos() {
        let dir = data_dir().expect("home dir resolvable in tests");
        let s = dir.to_string_lossy();
        assert!(
            s.ends_with("Library/Application Support/Vertebrae"),
            "data_dir on macOS should be ~/Library/Application Support/Vertebrae, got {s}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[serial_test::serial]
    fn installed_skills_dir_is_under_application_support_on_macos() {
        let dir = installed_skills_dir().expect("home dir resolvable in tests");
        assert!(
            dir.ends_with("Library/Application Support/Vertebrae/skills"),
            "installed skills on macOS should be under Application Support, got {dir:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[serial_test::serial]
    fn data_bin_dir_is_under_application_support_on_macos() {
        let dir = data_bin_dir().expect("home dir resolvable in tests");
        let s = dir.to_string_lossy();
        assert!(
            s.contains("Library/Application Support/Vertebrae/bin"),
            "data_bin_dir on macOS should be under Application Support, got {s}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[serial_test::serial]
    fn data_bin_dir_is_under_xdg_data_on_linux() {
        let dir = data_bin_dir().expect("home dir resolvable in tests");
        let s = dir.to_string_lossy();
        assert!(
            s.contains(".local/share/vertebrae/bin"),
            "data_bin_dir on linux should be under .local/share/vertebrae/bin, got {s}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[serial_test::serial]
    fn installed_skills_dir_is_under_xdg_data_on_linux() {
        let dir = installed_skills_dir().expect("home dir resolvable in tests");
        assert!(
            dir.ends_with(".local/share/vertebrae/skills"),
            "installed skills on Linux should be under the data root, got {dir:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[serial_test::serial]
    fn log_dir_is_under_library_logs_on_macos() {
        let dir = log_dir().expect("home dir resolvable in tests");
        let s = dir.to_string_lossy();
        assert!(
            s.contains("Library/Logs/vertebrae"),
            "log_dir on macOS must stay under Library/Logs/vertebrae for idempotent re-install, got {s}"
        );
    }
}
