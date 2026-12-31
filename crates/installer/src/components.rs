//! Tauri-free component installation inspection, refresh, and sidecar path
//! resolution shared between the GUI and headless installer flows.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::binary::BinaryTransaction;
use crate::error::InstallerError;
use crate::paths::{bin_dir, data_bin_dir, data_dir, symlink_path};
use crate::service::ServiceStatus;

/// Sidecar binary names matching the managed Vertebrae components.
pub const CLI_BIN: &str = "vtb";
pub const DAEMON_BIN: &str = "vtb-daemon";
pub const GATE_BIN: &str = "vtb-gate";
pub const SCORER_BIN: &str = "vtb-scorer";
pub const LEGACY_MANAGED_COMPONENTS: [&str; 3] = [CLI_BIN, DAEMON_BIN, GATE_BIN];
pub const COMPONENTS_ADDED_ON_UPGRADE: [&str; 1] = [SCORER_BIN];

/// State of a single component (`vtb`, `vtb-daemon`, `vtb-gate`, `vtb-scorer`)
/// on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ComponentStatus {
    /// `true` if `<bin_dir>/<name>` exists (i.e. we previously staged this
    /// component, or another tool did).
    pub installed_at_symlink: bool,
    /// `true` if this component has an installer-managed staged binary or
    /// managed symlink whose bytes differ from the bundled sidecar shipped
    /// with this GUI. Unrelated PATH-only binaries never set this flag.
    pub needs_refresh: bool,
    /// Absolute path of the symlink we manage in `~/.local/bin`.
    pub symlink_path: String,
    /// `true` if some executable named `<name>` is resolvable on `$PATH`.
    pub on_path: bool,
}

/// State of the daemon's OS service registration (launchd on macOS, systemd
/// `--user` on Linux).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServiceState {
    /// Service is registered and currently running.
    Running {
        pid: u32,
    },
    /// Service is registered but not currently running.
    Loaded {
        last_exit_status: i32,
    },
    /// Service is not registered with the OS service manager.
    NotLoaded,
    WorktreeStopped,
}

impl From<ServiceStatus> for ServiceState {
    fn from(status: ServiceStatus) -> Self {
        match status {
            ServiceStatus::Running { pid } => ServiceState::Running { pid },
            ServiceStatus::Loaded { last_exit_status } => ServiceState::Loaded { last_exit_status },
            ServiceStatus::NotLoaded => ServiceState::NotLoaded,
        }
    }
}

/// Aggregate snapshot of installation state returned from both
/// `installation_status()` and `install_components()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct InstallationStatus {
    pub cli: ComponentStatus,
    pub daemon: ComponentStatus,
    pub gate: ComponentStatus,
    /// The local scorer, which other tools start on demand; optional.
    pub scorer: ComponentStatus,
    pub service: ServiceState,
}

/// Which bundled components to install; the machine setup checklist's consent
/// checkboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct InstallSelection {
    pub cli: bool,
    pub daemon: bool,
    pub gate: bool,
    pub scorer: bool,
}

/// Adopt bundled components that a previous updater could not install.
/// A managed core identifies an existing app install. Fresh installs still
/// use the machine setup checklist, which records an explicit choice to skip a
/// component.
pub fn install_added_upgrade_components_with<F>(
    mut resolve_sidecar: F,
) -> Result<(), InstallerError>
where
    F: FnMut(&str) -> Result<PathBuf, InstallerError>,
{
    let staged = data_bin_dir()?;
    let links = bin_dir()?;
    if !has_managed_legacy_components(&staged, &links) {
        return Ok(());
    }

    for name in COMPONENTS_ADDED_ON_UPGRADE {
        install_added_upgrade_component(name, &links, &mut resolve_sidecar)?;
    }
    Ok(())
}

fn install_added_upgrade_component<F>(
    name: &str,
    links: &Path,
    resolve_sidecar: &mut F,
) -> Result<(), InstallerError>
where
    F: FnMut(&str) -> Result<PathBuf, InstallerError>,
{
    let marker = upgrade_component_marker(name)?;
    if !path_is_missing(&marker)? {
        return Ok(());
    }

    // Serialize first launches. A failed activation leaves the marker absent
    // so the next launch can retry.
    let lock_path = marker.with_extension("lock");
    let lock =
        open_upgrade_component_file(&lock_path, false).map_err(|error| InstallerError::Update {
            reason: format!("Could not open {}: {error}", lock_path.display()),
        })?;
    fs2::FileExt::lock_exclusive(&lock).map_err(|error| InstallerError::Update {
        reason: format!("Could not lock {}: {error}", lock_path.display()),
    })?;
    if !path_is_missing(&marker)? {
        return Ok(());
    }

    if path_is_missing(&links.join(name))? && !is_on_path(name) {
        let source = resolve_sidecar(name)?;
        BinaryTransaction::activate(&[(name, &source)])?.commit();
    }
    record_upgrade_component_handled(&marker)
}

/// Return the managed components whose bundled sidecar differs from the staged
/// binary. In worktree dev mode, `vtb-daemon` is excluded.
pub fn stale_components_for_refresh(
    status: &InstallationStatus,
    worktree_mode: bool,
) -> Vec<&'static str> {
    [
        (CLI_BIN, status.cli.needs_refresh),
        (DAEMON_BIN, status.daemon.needs_refresh && !worktree_mode),
        (GATE_BIN, status.gate.needs_refresh),
        (SCORER_BIN, status.scorer.needs_refresh),
    ]
    .into_iter()
    .filter_map(|(name, needs_refresh)| needs_refresh.then_some(name))
    .collect()
}

pub fn has_managed_legacy_components(staged: &Path, links: &Path) -> bool {
    LEGACY_MANAGED_COMPONENTS.iter().all(|name| {
        let binary = staged.join(name);
        binary.is_file() && symlink_points_to_staged(&links.join(name), &binary)
    })
}

pub fn upgrade_component_marker(name: &str) -> Result<PathBuf, InstallerError> {
    Ok(data_dir()?.join("upgrade-components").join(name))
}

pub fn path_is_missing(path: &Path) -> Result<bool, InstallerError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(InstallerError::Update {
            reason: format!("Could not inspect {}: {error}", path.display()),
        }),
    }
}

pub fn record_upgrade_component_handled(marker: &Path) -> Result<(), InstallerError> {
    open_upgrade_component_file(marker, true)
        .map(drop)
        .or_else(|error| {
            if error.kind() == ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            }
        })
        .map_err(|error| InstallerError::Update {
            reason: format!("Could not record upgrade for {}: {error}", marker.display()),
        })
}

fn open_upgrade_component_file(path: &Path, exclusive: bool) -> std::io::Result<fs::File> {
    let root = path
        .parent()
        .ok_or_else(|| std::io::Error::other("upgrade component path has no parent"))?;
    fs::create_dir_all(root)?;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .create_new(exclusive)
        .open(path)
}

pub fn component_status_from_paths(
    link: &Path,
    staged: &Path,
    bundled_source: Option<&Path>,
    on_path: bool,
) -> ComponentStatus {
    let installed_at_symlink = installed_at_symlink_path(link);
    let needs_refresh = managed_install_needs_refresh(link, staged, bundled_source);

    ComponentStatus {
        installed_at_symlink,
        needs_refresh,
        symlink_path: link.to_string_lossy().into_owned(),
        on_path,
    }
}

pub fn resolve_component(name: &str) -> Option<PathBuf> {
    symlink_path(name)
        .ok()
        .filter(|link| installed_at_symlink_path(link))
        .or_else(|| find_on_path(name))
}

pub fn installed_at_symlink_path(link: &Path) -> bool {
    fs::symlink_metadata(link)
        .ok()
        .and_then(|m| {
            if m.file_type().is_symlink() {
                fs::metadata(link).ok().map(|_| true)
            } else if m.file_type().is_file() {
                Some(true)
            } else {
                None
            }
        })
        .unwrap_or(false)
}

pub fn managed_install_needs_refresh(
    link: &Path,
    staged: &Path,
    bundled_source: Option<&Path>,
) -> bool {
    let Some(source) = bundled_source else {
        return false;
    };
    if !source.is_file() || !is_managed_artifact_present(link, staged) {
        return false;
    }

    if !staged.is_file() {
        return true;
    }

    !same_file_contents(source, staged)
}

fn is_managed_artifact_present(link: &Path, staged: &Path) -> bool {
    match fs::symlink_metadata(link) {
        Ok(meta) if meta.file_type().is_symlink() => symlink_points_to_staged(link, staged),
        Ok(_) => false,
        Err(_) => staged.is_file(),
    }
}

pub fn symlink_points_to_staged(link: &Path, staged: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(link) else {
        return false;
    };
    if !meta.file_type().is_symlink() {
        return false;
    }

    let Ok(target) = fs::read_link(link) else {
        return false;
    };
    let target = if target.is_absolute() {
        target
    } else {
        link.parent().unwrap_or_else(|| Path::new("")).join(target)
    };

    paths_equivalent(&target, staged)
}

fn paths_equivalent(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn same_file_contents(left: &Path, right: &Path) -> bool {
    match (fs::read(left), fs::read(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

pub fn is_on_path(name: &str) -> bool {
    find_on_path(name).is_some()
}

pub fn find_on_path(name: &str) -> Option<PathBuf> {
    find_in_search_path(name, &env::var_os("PATH")?)
}

/// First executable called `name` in a `PATH`-style list of directories.
pub fn find_in_search_path(name: &str, search_path: &OsStr) -> Option<PathBuf> {
    env::split_paths(search_path)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

#[cfg(unix)]
pub fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match fs::metadata(path) {
        Ok(m) if m.is_file() => m.permissions().mode() & 0o111 != 0,
        _ => false,
    }
}

#[cfg(not(unix))]
pub fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// Build the expected sidecar path inside `exe_dir` for a binary named `name`,
/// given the build `target_triple`.
pub fn sidecar_path_in(exe_dir: &Path, name: &str, target_triple: &str) -> PathBuf {
    let exe_suffix = if target_triple.contains("windows") {
        ".exe"
    } else {
        ""
    };
    exe_dir.join(format!("{name}{exe_suffix}"))
}

/// Locate a bundled sidecar binary next to the current executable.
pub fn resolve_sidecar_path_for(
    name: &str,
    target_triple: &str,
) -> Result<PathBuf, InstallerError> {
    let exe = env::current_exe().map_err(|e| InstallerError::Update {
        reason: format!("Failed to locate current executable: {e}"),
    })?;
    let dir = exe.parent().ok_or_else(|| InstallerError::Update {
        reason: format!("Executable path has no parent directory: {}", exe.display()),
    })?;
    let candidate = sidecar_path_in(dir, name, target_triple);
    if !candidate.exists() {
        return Err(InstallerError::Update {
            reason: format!(
                "Bundled sidecar '{name}' not found at expected path: {}. \
                 The GUI bundle may be missing its sidecar binaries — try \
                 rebuilding with `npm run tauri:prepare-sidecars`.",
                candidate.display()
            ),
        });
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, body: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(path, body).expect("write test file");
    }

    #[test]
    fn service_state_conversion_running() {
        assert_eq!(
            ServiceState::from(ServiceStatus::Running { pid: 4242 }),
            ServiceState::Running { pid: 4242 }
        );
    }

    #[test]
    fn service_state_conversion_loaded() {
        assert_eq!(
            ServiceState::from(ServiceStatus::Loaded {
                last_exit_status: -7
            }),
            ServiceState::Loaded {
                last_exit_status: -7
            }
        );
    }

    #[test]
    fn service_state_conversion_not_loaded() {
        assert_eq!(
            ServiceState::from(ServiceStatus::NotLoaded),
            ServiceState::NotLoaded
        );
    }

    #[test]
    fn component_status_does_not_refresh_path_only_binary() {
        let tempdir = tempfile::tempdir().expect("create tempdir");
        let source = tempdir.path().join("bundle").join("vtb");
        let link = tempdir.path().join("links").join("vtb");
        let staged = tempdir.path().join("data").join("vtb");
        write_file(&source, b"bundled-v2");

        let status = component_status_from_paths(&link, &staged, Some(&source), true);
        assert!(!status.installed_at_symlink);
        assert!(!status.needs_refresh);
        assert!(status.on_path);
    }

    #[test]
    fn component_status_does_not_refresh_unmanaged_file_at_symlink_path() {
        let tempdir = tempfile::tempdir().expect("create tempdir");
        let source = tempdir.path().join("bundle").join("vtb");
        let link = tempdir.path().join("links").join("vtb");
        let staged = tempdir.path().join("data").join("vtb");
        write_file(&source, b"bundled-v2");
        write_file(&link, b"unrelated-user-binary");

        let status = component_status_from_paths(&link, &staged, Some(&source), false);
        assert!(status.installed_at_symlink);
        assert!(!status.needs_refresh);
    }

    #[test]
    fn component_status_does_not_refresh_staged_binary_when_symlink_path_is_unmanaged() {
        let tempdir = tempfile::tempdir().expect("create tempdir");
        let source = tempdir.path().join("bundle").join("vtb");
        let link = tempdir.path().join("links").join("vtb");
        let staged = tempdir.path().join("data").join("vtb");
        write_file(&source, b"bundled-v2");
        write_file(&staged, b"staged-v1");
        write_file(&link, b"unrelated-user-binary");

        let status = component_status_from_paths(&link, &staged, Some(&source), false);
        assert!(status.installed_at_symlink);
        assert!(!status.needs_refresh);
    }

    #[test]
    fn component_status_refreshes_managed_staged_binary_even_when_on_path() {
        let tempdir = tempfile::tempdir().expect("create tempdir");
        let source = tempdir.path().join("bundle").join("vtb");
        let link = tempdir.path().join("links").join("vtb");
        let staged = tempdir.path().join("data").join("vtb");
        write_file(&source, b"bundled-v2");
        write_file(&staged, b"staged-v1");

        let status = component_status_from_paths(&link, &staged, Some(&source), true);
        assert!(!status.installed_at_symlink);
        assert!(status.needs_refresh);
        assert!(status.on_path);
    }

    #[cfg(unix)]
    #[test]
    fn component_status_refreshes_managed_symlink_when_staged_binary_differs() {
        use std::os::unix::fs as unix_fs;

        let tempdir = tempfile::tempdir().expect("create tempdir");
        let source = tempdir.path().join("bundle").join("vtb-daemon");
        let link = tempdir.path().join("links").join("vtb-daemon");
        let staged = tempdir.path().join("data").join("vtb-daemon");
        write_file(&source, b"bundled-v2");
        write_file(&staged, b"staged-v1");
        fs::create_dir_all(link.parent().expect("link parent")).expect("create link parent");
        unix_fs::symlink(&staged, &link).expect("create managed symlink");

        let status = component_status_from_paths(&link, &staged, Some(&source), false);
        assert!(status.installed_at_symlink);
        assert!(status.needs_refresh);
    }

    #[cfg(unix)]
    #[test]
    fn component_status_does_not_refresh_current_managed_symlink() {
        use std::os::unix::fs as unix_fs;

        let tempdir = tempfile::tempdir().expect("create tempdir");
        let source = tempdir.path().join("bundle").join("vtb-gate");
        let link = tempdir.path().join("links").join("vtb-gate");
        let staged = tempdir.path().join("data").join("vtb-gate");
        write_file(&source, b"bundled-v2");
        write_file(&staged, b"bundled-v2");
        fs::create_dir_all(link.parent().expect("link parent")).expect("create link parent");
        unix_fs::symlink(&staged, &link).expect("create managed symlink");

        let status = component_status_from_paths(&link, &staged, Some(&source), false);
        assert!(status.installed_at_symlink);
        assert!(!status.needs_refresh);
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial(env_path)]
    fn is_on_path_finds_executable_in_path_dir() {
        use std::os::unix::fs::PermissionsExt;

        let tempdir = tempfile::tempdir().expect("create tempdir");
        let bin_name = "vtb-installer-test-marker-xyz";
        let bin_path = tempdir.path().join(bin_name);
        fs::write(&bin_path, b"#!/bin/sh\n").expect("write fake binary");
        let mut perms = fs::metadata(&bin_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&bin_path, perms).unwrap();

        let prev_path = env::var_os("PATH");
        let new_path = env::join_paths([tempdir.path().to_path_buf()]).unwrap();
        // SAFETY: serialized via #[serial_test::serial(env_path)] and restored below.
        unsafe { env::set_var("PATH", &new_path) };

        let found = is_on_path(bin_name);

        match prev_path {
            Some(v) => unsafe { env::set_var("PATH", v) },
            None => unsafe { env::remove_var("PATH") },
        }

        assert!(found);
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial(env_path)]
    fn is_on_path_ignores_non_executable_files() {
        use std::os::unix::fs::PermissionsExt;

        let tempdir = tempfile::tempdir().expect("create tempdir");
        let bin_name = "vtb-installer-test-marker-nonexec";
        let bin_path = tempdir.path().join(bin_name);
        fs::write(&bin_path, b"not executable").expect("write file");
        let mut perms = fs::metadata(&bin_path).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&bin_path, perms).unwrap();

        let prev_path = env::var_os("PATH");
        let new_path = env::join_paths([tempdir.path().to_path_buf()]).unwrap();
        // SAFETY: serialized via #[serial_test::serial(env_path)] and restored below.
        unsafe { env::set_var("PATH", &new_path) };

        let found = is_on_path(bin_name);

        match prev_path {
            Some(v) => unsafe { env::set_var("PATH", v) },
            None => unsafe { env::remove_var("PATH") },
        }

        assert!(!found);
    }

    #[cfg(unix)]
    #[test]
    fn legacy_upgrade_recognizes_only_managed_core() {
        let root = tempfile::tempdir().unwrap();
        let staged = root.path().join("staged");
        let links = root.path().join("links");
        fs::create_dir(&staged).unwrap();
        fs::create_dir(&links).unwrap();

        assert!(!has_managed_legacy_components(&staged, &links));
        for name in LEGACY_MANAGED_COMPONENTS {
            let binary = staged.join(name);
            fs::write(&binary, name).unwrap();
            std::os::unix::fs::symlink(binary, links.join(name)).unwrap();
        }
        assert!(has_managed_legacy_components(&staged, &links));
        assert!(path_is_missing(&links.join(SCORER_BIN)).unwrap());

        let marker = root.path().join("migration").join(SCORER_BIN);
        assert!(path_is_missing(&marker).unwrap());
        record_upgrade_component_handled(&marker).unwrap();
        record_upgrade_component_handled(&marker).unwrap();
        assert!(!path_is_missing(&marker).unwrap());

        fs::remove_file(links.join(CLI_BIN)).unwrap();
        fs::write(links.join(CLI_BIN), b"external").unwrap();
        assert!(!has_managed_legacy_components(&staged, &links));
    }

    #[test]
    fn sidecar_path_in_omits_triple_suffix_on_unix() {
        let dir = PathBuf::from("/tmp/example/target/debug");
        assert_eq!(
            sidecar_path_in(&dir, "vtb-daemon", "x86_64-apple-darwin"),
            PathBuf::from("/tmp/example/target/debug/vtb-daemon")
        );
    }

    #[test]
    fn sidecar_path_in_appends_exe_on_windows() {
        let dir = PathBuf::from("C:/Program Files/Vertebrae");
        assert_eq!(
            sidecar_path_in(&dir, "vtb", "x86_64-pc-windows-msvc")
                .file_name()
                .and_then(|n| n.to_str()),
            Some("vtb.exe")
        );
    }

    fn component_with_refresh(needs_refresh: bool) -> ComponentStatus {
        ComponentStatus {
            installed_at_symlink: true,
            needs_refresh,
            symlink_path: "/tmp/bin/comp".into(),
            on_path: true,
        }
    }

    fn status_with_refresh(
        cli: bool,
        daemon: bool,
        gate: bool,
        scorer: bool,
    ) -> InstallationStatus {
        InstallationStatus {
            cli: component_with_refresh(cli),
            daemon: component_with_refresh(daemon),
            gate: component_with_refresh(gate),
            scorer: component_with_refresh(scorer),
            service: ServiceState::Running { pid: 1234 },
        }
    }

    #[test]
    fn stale_components_refreshes_vtb_daemon_when_needs_refresh_is_true() {
        let status = status_with_refresh(false, true, false, false);
        assert_eq!(
            stale_components_for_refresh(&status, false),
            vec![DAEMON_BIN]
        );
    }

    #[test]
    fn stale_components_skips_vtb_daemon_in_worktree_dev_mode() {
        let status = status_with_refresh(true, true, true, false);
        assert_eq!(
            stale_components_for_refresh(&status, true),
            vec![CLI_BIN, GATE_BIN]
        );
    }

    #[test]
    fn stale_components_is_empty_when_nothing_needs_refresh() {
        let status = status_with_refresh(false, false, false, false);
        assert!(stale_components_for_refresh(&status, false).is_empty());
    }
}
