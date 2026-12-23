//! Daemon-lifetime exclusive lock file.
//!
//! Ensures at most one `vtb-daemon` instance writes to a given `data_dir` at any
//! time. Held unconditionally from daemon boot until graceful shutdown completes.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

/// Optional environment variable overriding the daemon data directory in dev
/// worktrees so multiple worktree daemons do not collide with the user's primary
/// `vertebrae_installer::data_dir()`.
pub const WORKTREE_DAEMON_DIR_ENV: &str = "VTB_WORKTREE_DAEMON_DIR";

const DAEMON_INSTANCE_LOCK_FILENAME: &str = "vtb-daemon.lock";

#[derive(Debug, thiserror::Error)]
pub enum HostLockError {
    #[error("Failed to resolve daemon data directory: {0}")]
    ResolveDir(String),
    #[error("Failed to create daemon data directory {path}: {source}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Failed to open daemon lock file {path}: {source}")]
    OpenLock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Another vtb-daemon instance is already running for {path}")]
    AlreadyRunning { path: PathBuf },
}

/// Resolve the data directory for this daemon instance.
///
/// Uses `VTB_WORKTREE_DAEMON_DIR` when set to a non-empty path; otherwise falls
/// back to `vertebrae_installer::data_dir()`.
pub fn resolve_daemon_data_dir() -> Result<PathBuf, HostLockError> {
    if let Some(override_dir) = std::env::var_os(WORKTREE_DAEMON_DIR_ENV)
        && !override_dir.is_empty()
    {
        return Ok(PathBuf::from(override_dir));
    }
    vertebrae_installer::data_dir().map_err(|error| HostLockError::ResolveDir(error.to_string()))
}

/// Exclusive daemon-lifetime lock held on `<data_dir>/vtb-daemon.lock`.
///
/// The lock file itself is never unlinked so all competing instances synchronize
/// on the same inode.
pub struct DaemonHostLock {
    path: PathBuf,
    file: File,
}

impl DaemonHostLock {
    /// Acquire the exclusive lock in the resolved daemon data directory.
    pub fn acquire() -> Result<Self, HostLockError> {
        let dir = resolve_daemon_data_dir()?;
        Self::acquire_in(&dir)
    }

    /// Acquire the exclusive lock in an explicit `data_dir`.
    pub fn acquire_in(data_dir: &Path) -> Result<Self, HostLockError> {
        std::fs::create_dir_all(data_dir).map_err(|source| HostLockError::CreateDir {
            path: data_dir.to_path_buf(),
            source,
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(0o700)).map_err(
                |source| HostLockError::CreateDir {
                    path: data_dir.to_path_buf(),
                    source,
                },
            )?;
        }

        let lock_path = data_dir.join(DAEMON_INSTANCE_LOCK_FILENAME);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let file = options
            .open(&lock_path)
            .map_err(|source| HostLockError::OpenLock {
                path: lock_path.clone(),
                source,
            })?;

        file.try_lock().map_err(|_| HostLockError::AlreadyRunning {
            path: lock_path.clone(),
        })?;

        Ok(Self {
            path: lock_path,
            file,
        })
    }

    /// Path to the held lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for DaemonHostLock {
    fn drop(&mut self) {
        // Explicit unlock releases the lock even if a child process briefly
        // inherited the file descriptor before exec.
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn second_instance_against_same_data_dir_fails_cleanly() {
        let dir = tempdir().unwrap();
        let first = DaemonHostLock::acquire_in(dir.path()).unwrap();
        assert!(first.path().exists());

        let second = DaemonHostLock::acquire_in(dir.path());
        assert!(matches!(second, Err(HostLockError::AlreadyRunning { .. })));

        // Releasing the first lock allows a subsequent instance to acquire it.
        drop(first);
        let third = DaemonHostLock::acquire_in(dir.path()).unwrap();
        assert!(third.path().exists());
    }
}
