//! Secure discovery descriptor persistence for `local-server`.
//!
//! Writes `<data_dir>/ipc/local-server.json` inside a `0o700` directory with
//! `0o600` file permissions so only the current OS user can read the port and
//! per-boot bearer token.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use crate::local_server::protocol::LocalServerDescriptor;

/// Write `descriptor` atomically with owner-only permissions (`0o600`).
pub fn write_descriptor(path: &Path, descriptor: &LocalServerDescriptor) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }

    let tmp_path = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let json = serde_json::to_vec_pretty(descriptor)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    let mut file = open_private_file(&tmp_path)?;
    file.write_all(&json)?;
    file.sync_all()?;
    drop(file);

    fs::rename(&tmp_path, path)?;
    Ok(())
}

/// Remove the discovery descriptor if it exists (best-effort on shutdown).
pub fn remove_descriptor(path: &Path) {
    let _ = fs::remove_file(path);
}

fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    if dir.exists() {
        let meta = fs::symlink_metadata(dir)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to use symlinked local-server ipc directory",
            ));
        }
    } else {
        fs::create_dir_all(dir)?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn open_private_file(path: &Path) -> io::Result<fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
    }
}
