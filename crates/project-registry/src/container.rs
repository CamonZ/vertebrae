//! The repositories of a project that is registered as the folder around them.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// A folder with more entries is no folder of repositories.
pub const MAX_ENTRIES: usize = 512;

/// The repositories directly in a folder. Nothing deeper is looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    /// Their main checkouts, sorted.
    pub repositories: Vec<PathBuf>,
    /// Whether everything in the folder could be looked at.
    pub complete: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ContainerError {
    #[error("the folder has more than {MAX_ENTRIES} entries")]
    TooManyEntries,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Container {
    /// Only reads directories. Symbolic links are left out because they can
    /// lead elsewhere. So are linked worktrees and submodules, whose `.git` is
    /// a file: they belong to another checkout.
    pub fn read(folder: &Path) -> Result<Self, ContainerError> {
        let folder = folder.canonicalize()?;
        let entries = folder
            .read_dir()?
            .take(MAX_ENTRIES + 1)
            .collect::<Result<Vec<_>, _>>()?;
        if entries.len() > MAX_ENTRIES {
            return Err(ContainerError::TooManyEntries);
        }

        let mut container = Self {
            repositories: Vec::new(),
            complete: true,
        };
        for entry in entries {
            if !entry.file_type()?.is_dir() {
                continue;
            }
            match entry.path().join(".git").symlink_metadata() {
                Ok(git) if git.is_dir() => container.repositories.push(entry.path()),
                Ok(_) => {}
                Err(error) => container.complete &= error.kind() == ErrorKind::NotFound,
            }
        }
        container.repositories.sort();
        Ok(container)
    }
}
