//! Tauri commands that drive the first-run installer flow.
//!
//! These commands are consumed by the machine setup checklist to:
//! 1. Probe the current installation state (`installation_status`).
//! 2. Stage the bundled `vtb`, `vtb-daemon`, `vtb-gate`, and `vtb-scorer` sidecars into
//!    `~/.local/bin`
//!    and (optionally) register the daemon with the OS service manager
//!    (`install_components`).
//!
//! All heavy lifting (copying binaries, writing plist/systemd unit files,
//! invoking `launchctl`/`systemctl`) lives in the shared
//! [`vertebrae_installer`] crate. This module is the thin Tauri-side
//! adapter: it resolves bundled sidecar paths and shapes results into types
//! that tauri-specta can export to TypeScript.
//!
//! # Sidecar path resolution
//!
//! Tauri's `externalBin` configuration (see `tauri.conf.json`) renames each
//! staged binary to include the build target triple — both in dev (under
//! `target/<profile>/`) and in the bundled `.app`
//! (under `Contents/MacOS/`). The renamed file always lives in the same
//! directory as the GUI executable itself, so we resolve sidecars relative
//! to [`std::env::current_exe`] using the target triple baked in by
//! `tauri-build` (`TAURI_ENV_TARGET_TRIPLE`).

use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vertebrae_installer::{
    bin_dir, data_bin_dir, data_dir, install_binary, install_service, symlink_path,
    BinaryTransaction, InstallerError, ServiceStatus,
};

use crate::commands::CommandError;

/// Target triple baked in at build time by `tauri-build`. Used to find the
/// renamed sidecar binary next to the GUI executable.
const TARGET_TRIPLE: &str = env!("TAURI_ENV_TARGET_TRIPLE");

/// Sidecar binary names matching the `externalBin` entries in
/// `tauri.conf.json` (without the target-triple suffix Tauri appends).
const CLI_BIN: &str = "vtb";
const DAEMON_BIN: &str = "vtb-daemon";
const GATE_BIN: &str = "vtb-gate";
pub(crate) const SCORER_BIN: &str = "vtb-scorer";
const LEGACY_MANAGED_COMPONENTS: [&str; 3] = [CLI_BIN, DAEMON_BIN, GATE_BIN];
const COMPONENTS_ADDED_ON_UPGRADE: [&str; 1] = [SCORER_BIN];

// ---------------------------------------------------------------------------
// Response types — these are auto-exported to TypeScript via tauri-specta.
// ---------------------------------------------------------------------------

/// State of a single component (one of `vtb`, `vtb-daemon`, `vtb-gate`, `vtb-scorer`) on
/// this machine.
///
/// The machine setup checklist renders different copy depending on whether the user
/// already has the binary available from a previous `cargo install`,
/// package-manager install, or GUI-managed install. We surface the managed
/// refresh signal separately so PATH-only binaries keep satisfying first-run
/// checks while stale GUI-managed installs can be rewritten from the bundled
/// sidecars.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ComponentStatus {
    /// `true` if `<bin_dir>/<name>` exists (i.e. we previously staged this
    /// component, or another tool did). When this is `true` and
    /// `needs_refresh` is `false`, the installer can be skipped for this
    /// component.
    pub installed_at_symlink: bool,
    /// `true` if this component has an installer-managed staged binary or
    /// managed symlink whose bytes differ from the bundled sidecar shipped
    /// with this GUI. Unrelated PATH-only binaries never set this flag.
    pub needs_refresh: bool,
    /// Absolute path of the symlink we manage in `~/.local/bin`.
    pub symlink_path: String,
    /// `true` if some executable named `<name>` is resolvable on `$PATH`
    /// (anywhere — not necessarily the symlink we manage). Lets the UI
    /// avoid pestering users who already have `vtb` from `cargo install`.
    pub on_path: bool,
}

/// State of the daemon's OS service registration (launchd on macOS, systemd
/// `--user` on Linux). Mirrors [`vertebrae_installer::ServiceStatus`] in a
/// shape that's friendlier to TypeScript.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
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
    fn from(s: ServiceStatus) -> Self {
        match s {
            ServiceStatus::Running { pid } => ServiceState::Running { pid },
            ServiceStatus::Loaded { last_exit_status } => ServiceState::Loaded { last_exit_status },
            ServiceStatus::NotLoaded => ServiceState::NotLoaded,
        }
    }
}

/// Aggregate snapshot of installation state returned from both
/// `installation_status()` and `install_components()`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct InstallationStatus {
    pub cli: ComponentStatus,
    pub daemon: ComponentStatus,
    pub gate: ComponentStatus,
    /// The local scorer, which other tools start on demand; optional.
    pub scorer: ComponentStatus,
    pub service: ServiceState,
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

/// Probe the current install state without making any changes.
///
/// Safe to call on every app launch — performs only filesystem lookups and a
/// single OS service-manager status query (no `launchctl load`, no copy).
#[tauri::command]
#[specta::specta]
pub async fn installation_status() -> Result<InstallationStatus, CommandError> {
    compute_status()
}

/// Which bundled components to install; the machine setup checklist's consent checkboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct InstallSelection {
    pub cli: bool,
    pub daemon: bool,
    pub gate: bool,
    pub scorer: bool,
}

/// Install the selected components from the bundled sidecars.
///
/// Each selected component's sidecar (`<exe_dir>/<name>`) is handed to
/// `vertebrae_installer::install_binary`, which copies it into the per-OS
/// data dir, sets `0o755`, and symlinks it into `~/.local/bin`. Once every
/// binary is in place the daemon is also registered with launchd / systemd
/// `--user` so it starts at login. A failure there is logged rather than
/// returned: the machine setup daemon row owns the service and retries it.
/// The scorer needs no service, since its clients start it.
///
/// Returns the post-install [`InstallationStatus`] so the caller can refresh
/// its UI without a follow-up `installation_status()` round-trip.
#[tauri::command]
#[specta::specta]
pub async fn install_components(
    selection: InstallSelection,
) -> Result<InstallationStatus, CommandError> {
    let InstallSelection {
        cli,
        daemon,
        gate,
        scorer,
    } = selection;

    if !scorer {
        record_upgrade_component_handled(&upgrade_component_marker(SCORER_BIN)?)?;
    }

    let mut daemon_service = None;
    for (selected, name) in [
        (cli, CLI_BIN),
        (
            daemon && crate::local_daemon::worktree_directory().is_none(),
            DAEMON_BIN,
        ),
        (gate, GATE_BIN),
        (scorer, SCORER_BIN),
    ] {
        if !selected {
            continue;
        }

        let source = resolve_sidecar_path(name)?;
        let staged = install_binary(name, &source).map_err(installer_error)?;
        if name == DAEMON_BIN {
            daemon_service = Some(staged);
        }
    }

    if let Some(Err(error)) = daemon_service.map(|staged| install_service(&staged)) {
        log::warn!("[INSTALL] Could not set vtb-daemon to start at login: {error}");
    }

    compute_status()
}

/// Adopt bundled components that the previous updater could not install.
/// A managed core identifies an existing app install. Fresh installs still
/// use the machine setup checklist, which records an explicit choice to skip a component.
pub(crate) fn install_added_upgrade_components() -> Result<(), CommandError> {
    let staged = data_bin_dir().map_err(installer_error)?;
    let links = bin_dir().map_err(installer_error)?;
    if !has_managed_legacy_components(&staged, &links) {
        return Ok(());
    }

    for name in COMPONENTS_ADDED_ON_UPGRADE {
        install_added_upgrade_component(name, &links)?;
    }
    Ok(())
}

fn stale_components_for_refresh(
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

/// Refresh any managed component whose bundled sidecar is newer than the
/// staged binary (`needs_refresh == true`), keeping `vtb-daemon` version-locked
/// with the desktop app after manual app upgrades.
///
/// In worktree dev mode (`VTB_WORKTREE_DAEMON_DIR` set), `vtb-daemon` is
/// supervised by `scripts/worktree-daemon.py` and is not overwritten here.
pub(crate) fn refresh_stale_managed_components() -> Result<bool, CommandError> {
    let status = compute_status()?;
    let worktree_mode = crate::local_daemon::worktree_directory().is_some();
    let stale = stale_components_for_refresh(&status, worktree_mode);

    if stale.is_empty() {
        return Ok(false);
    }

    let mut daemon_refreshed = false;
    let mut sources: Vec<(&str, PathBuf)> = Vec::with_capacity(stale.len());
    for name in &stale {
        if let Ok(source) = resolve_sidecar_path(name) {
            if *name == DAEMON_BIN {
                daemon_refreshed = true;
            }
            sources.push((*name, source));
        }
    }
    if sources.is_empty() {
        return Ok(false);
    }

    let pairs: Vec<(&str, &Path)> = sources
        .iter()
        .map(|(name, path)| (*name, path.as_path()))
        .collect();
    let _guard = crate::local_daemon::lock_service_change();
    let registered = crate::update::inspect_daemon_registration(daemon_refreshed)?;
    let transaction = BinaryTransaction::activate(&pairs).map_err(installer_error)?;
    crate::update::finish_startup_refresh(
        transaction,
        registered,
        crate::local_daemon::replacement_reloader(),
    )?;

    Ok(true)
}

fn install_added_upgrade_component(name: &str, links: &Path) -> Result<(), CommandError> {
    let marker = upgrade_component_marker(name)?;
    if !path_is_missing(&marker)? {
        return Ok(());
    }

    // Serialize first launches. A failed activation leaves the marker absent
    // so the next launch can retry.
    let lock_path = marker.with_extension("lock");
    let lock = open_upgrade_component_file(&lock_path, false).map_err(|error| CommandError {
        message: format!("Could not open {}: {error}", lock_path.display()),
    })?;
    fs2::FileExt::lock_exclusive(&lock).map_err(|error| CommandError {
        message: format!("Could not lock {}: {error}", lock_path.display()),
    })?;
    if !path_is_missing(&marker)? {
        return Ok(());
    }

    if path_is_missing(&links.join(name))? && !is_on_path(name) {
        let source = resolve_sidecar_path(name)?;
        BinaryTransaction::activate(&[(name, &source)])
            .map_err(installer_error)?
            .commit();
    }
    record_upgrade_component_handled(&marker)
}

fn has_managed_legacy_components(staged: &Path, links: &Path) -> bool {
    LEGACY_MANAGED_COMPONENTS.iter().all(|name| {
        let binary = staged.join(name);
        binary.is_file() && symlink_points_to_staged(&links.join(name), &binary)
    })
}

fn upgrade_component_marker(name: &str) -> Result<PathBuf, CommandError> {
    Ok(data_dir()
        .map_err(installer_error)?
        .join("upgrade-components")
        .join(name))
}

fn path_is_missing(path: &Path) -> Result<bool, CommandError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(CommandError {
            message: format!("Could not inspect {}: {error}", path.display()),
        }),
    }
}

fn record_upgrade_component_handled(marker: &Path) -> Result<(), CommandError> {
    open_upgrade_component_file(marker, true)
        .map(drop)
        .or_else(|error| {
            if error.kind() == ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            }
        })
        .map_err(|error| CommandError {
            message: format!("Could not record upgrade for {}: {error}", marker.display()),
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

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn compute_status() -> Result<InstallationStatus, CommandError> {
    let cli = component_status(CLI_BIN)?;
    let daemon = component_status(DAEMON_BIN)?;
    let gate = component_status(GATE_BIN)?;
    let scorer = component_status(SCORER_BIN)?;
    let service = crate::local_daemon::service_state()?;
    Ok(InstallationStatus {
        cli,
        daemon,
        gate,
        scorer,
        service,
    })
}

fn component_status(name: &str) -> Result<ComponentStatus, CommandError> {
    let link = symlink_path(name).map_err(installer_error)?;
    if name == DAEMON_BIN && crate::local_daemon::worktree_directory().is_some() {
        let binary = resolve_sidecar_path(name)?;
        return Ok(component_status_from_paths(&link, &binary, None, true));
    }

    let staged = data_bin_dir().map_err(installer_error)?.join(name);
    let bundled_source = resolve_sidecar_path(name).ok();

    Ok(component_status_from_paths(
        &link,
        &staged,
        bundled_source.as_deref(),
        is_on_path(name),
    ))
}

fn component_status_from_paths(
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

pub(crate) fn resolve_component(name: &str) -> Option<PathBuf> {
    symlink_path(name)
        .ok()
        .filter(|link| installed_at_symlink_path(link))
        .or_else(|| find_on_path(name))
}

fn installed_at_symlink_path(link: &Path) -> bool {
    // `symlink_metadata` so we treat a dangling symlink as "not installed"
    // — that means the staged target was removed and the symlink is junk.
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

fn managed_install_needs_refresh(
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

fn symlink_points_to_staged(link: &Path, staged: &Path) -> bool {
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

/// Search every directory in `$PATH` for an executable named `name`.
///
/// Pure-Rust mini-`which` so we don't pull in the `which` crate just for
/// the machine setup checklist. Honors `PATHEXT` on Windows; on Unix any regular
/// file with the user-exec bit counts.
fn is_on_path(name: &str) -> bool {
    find_on_path(name).is_some()
}

pub(crate) fn find_on_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    env::split_paths(&path_var)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match fs::metadata(path) {
        Ok(m) if m.is_file() => m.permissions().mode() & 0o111 != 0,
        _ => false,
    }
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// Locate a bundled sidecar binary on disk.
///
/// `tauri-build`'s build script copies every `externalBin` entry from
/// `binaries/<name>-<triple>` into the same directory as the GUI executable,
/// stripping the `-<triple>` suffix in the process (see `copy_binaries` in
/// `tauri-build`). So at runtime, sidecars live at `<exe_dir>/<name>` both
/// in dev (`target/<profile>/<name>`) and in the bundled `.app`
/// (`<App>.app/Contents/MacOS/<name>`).
///
/// On Windows the bundled file keeps its `.exe` extension; everywhere else
/// it does not.
pub(crate) fn resolve_sidecar_path(name: &str) -> Result<PathBuf, CommandError> {
    let exe = env::current_exe().map_err(|e| CommandError {
        message: format!("Failed to locate current executable: {e}"),
    })?;
    let dir = exe.parent().ok_or_else(|| CommandError {
        message: format!("Executable path has no parent directory: {}", exe.display()),
    })?;
    let candidate = sidecar_path_in(dir, name, TARGET_TRIPLE);
    if !candidate.exists() {
        return Err(CommandError {
            message: format!(
                "Bundled sidecar '{name}' not found at expected path: {}. \
                 The GUI bundle may be missing its sidecar binaries — try \
                 rebuilding with `npm run tauri:prepare-sidecars`.",
                candidate.display()
            ),
        });
    }
    Ok(candidate)
}

/// Build the expected sidecar path inside `exe_dir` for a binary named
/// `name`, given the build `target_triple`. Pure function so we can unit
/// test the naming convention without needing a real executable on disk.
fn sidecar_path_in(exe_dir: &Path, name: &str, target_triple: &str) -> PathBuf {
    let exe_suffix = if target_triple.contains("windows") {
        ".exe"
    } else {
        ""
    };
    exe_dir.join(format!("{name}{exe_suffix}"))
}

/// Render an [`InstallerError`] into the structured [`CommandError`] the
/// frontend already knows how to display, instead of panicking the command
/// handler.
fn installer_error(err: InstallerError) -> CommandError {
    CommandError {
        message: err.to_string(),
    }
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
    fn target_triple_constant_is_populated() {
        // `tauri-build` sets TAURI_ENV_TARGET_TRIPLE during this crate's
        // build.rs run, so the constant must never be empty.
        assert!(
            !TARGET_TRIPLE.is_empty(),
            "TAURI_ENV_TARGET_TRIPLE should be populated by tauri-build, was empty"
        );
    }

    #[test]
    fn service_state_conversion_running() {
        let state: ServiceState = ServiceStatus::Running { pid: 4242 }.into();
        match state {
            ServiceState::Running { pid } => assert_eq!(pid, 4242, "pid should round-trip"),
            other => panic!("expected Running, got {other:?}"),
        }
    }

    #[test]
    fn service_state_conversion_loaded() {
        let state: ServiceState = ServiceStatus::Loaded {
            last_exit_status: -7,
        }
        .into();
        match state {
            ServiceState::Loaded { last_exit_status } => {
                assert_eq!(last_exit_status, -7, "last_exit_status should round-trip");
            }
            other => panic!("expected Loaded, got {other:?}"),
        }
    }

    #[test]
    fn service_state_conversion_not_loaded() {
        let state: ServiceState = ServiceStatus::NotLoaded.into();
        assert!(
            matches!(state, ServiceState::NotLoaded),
            "ServiceStatus::NotLoaded should map to ServiceState::NotLoaded, got {state:?}"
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

        assert!(
            !status.installed_at_symlink,
            "PATH-only binary should not be reported at the managed symlink path"
        );
        assert!(
            !status.needs_refresh,
            "PATH-only binary should not trigger managed sidecar refresh"
        );
        assert!(
            status.on_path,
            "status should preserve the PATH availability signal"
        );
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

        assert!(
            status.installed_at_symlink,
            "regular files at the symlink path preserve existing installed semantics"
        );
        assert!(
            !status.needs_refresh,
            "unmanaged regular files at the symlink path must not be rewritten as a refresh"
        );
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

        assert!(
            status.installed_at_symlink,
            "regular files at the symlink path preserve existing installed semantics"
        );
        assert!(
            !status.needs_refresh,
            "stale staged bytes must not trigger refresh when the managed symlink path is occupied by an unrelated file"
        );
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

        assert!(
            !status.installed_at_symlink,
            "missing symlink should keep installed_at_symlink false"
        );
        assert!(
            status.needs_refresh,
            "existing managed staged binary should be refreshed from the bundled sidecar"
        );
        assert!(
            status.on_path,
            "PATH availability should be reported without suppressing managed refresh"
        );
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

        assert!(
            status.installed_at_symlink,
            "managed symlink should be reported as installed"
        );
        assert!(
            status.needs_refresh,
            "managed symlink should request refresh when staged bytes differ from bundled sidecar"
        );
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

        assert!(
            status.installed_at_symlink,
            "managed symlink should be reported as installed"
        );
        assert!(
            !status.needs_refresh,
            "matching staged and bundled bytes should not request refresh"
        );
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
        // SAFETY: unit tests in this module run serially under cargo's
        // default single-thread-per-test model for env mutation; we restore
        // PATH below before yielding.
        unsafe { env::set_var("PATH", &new_path) };

        let found = is_on_path(bin_name);

        match prev_path {
            Some(v) => unsafe { env::set_var("PATH", v) },
            None => unsafe { env::remove_var("PATH") },
        }

        assert!(
            found,
            "is_on_path should locate {bin_name} when its directory is on PATH"
        );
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
        unsafe { env::set_var("PATH", &new_path) };

        let found = is_on_path(bin_name);

        match prev_path {
            Some(v) => unsafe { env::set_var("PATH", v) },
            None => unsafe { env::remove_var("PATH") },
        }

        assert!(
            !found,
            "is_on_path should reject {bin_name} when it's not executable"
        );
    }

    #[cfg(unix)]
    #[test]
    fn legacy_upgrade_recognizes_only_an_existing_managed_core() {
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
    fn installer_error_renders_into_command_error_message() {
        let err = InstallerError::SourceNotFound {
            path: PathBuf::from("/tmp/does-not-exist"),
        };
        let cmd_err = installer_error(err);
        assert!(
            cmd_err.message.contains("/tmp/does-not-exist"),
            "CommandError should preserve installer error context, got: {}",
            cmd_err.message
        );
        assert!(
            cmd_err.message.contains("Source binary not found"),
            "CommandError should include the installer error display, got: {}",
            cmd_err.message
        );
    }

    #[test]
    fn sidecar_path_in_omits_triple_suffix_on_unix() {
        // tauri-build's copy_binaries strips the -<triple> suffix, so at
        // runtime the file we look for is just <name> with no suffix on
        // unix-like targets.
        let dir = PathBuf::from("/tmp/example/target/debug");
        let resolved = sidecar_path_in(&dir, "vtb-daemon", "x86_64-apple-darwin");
        assert_eq!(
            resolved,
            PathBuf::from("/tmp/example/target/debug/vtb-daemon"),
            "macOS sidecar should be <exe_dir>/<name> with no extension"
        );
    }

    #[test]
    fn sidecar_path_in_appends_exe_on_windows() {
        let dir = PathBuf::from("C:/Program Files/Vertebrae");
        let resolved = sidecar_path_in(&dir, "vtb", "x86_64-pc-windows-msvc");
        assert_eq!(
            resolved.file_name().and_then(|n| n.to_str()),
            Some("vtb.exe"),
            "Windows sidecar must keep its .exe extension"
        );
    }

    #[test]
    fn resolve_sidecar_path_returns_command_error_when_missing() {
        // Sanity-check the error path: the file we ask for doesn't exist,
        // so we must get a structured CommandError, not a panic. This
        // exercises the constraint that commands must not panic on missing
        // sidecars.
        let err = resolve_sidecar_path("definitely-not-a-real-sidecar-xyzzy")
            .expect_err("missing sidecar must produce an error, not a panic");
        assert!(
            err.message.contains("definitely-not-a-real-sidecar-xyzzy"),
            "error must mention the missing binary name, got: {}",
            err.message
        );
        assert!(
            err.message.contains("tauri:prepare-sidecars"),
            "error should guide the user toward rebuilding, got: {}",
            err.message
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
