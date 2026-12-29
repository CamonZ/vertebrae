//! Checksums, free space, and locks for files the installer verifies and
//! stages.

use std::fs::File;
use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

/// An exclusive advisory lock, freed on drop.
///
/// Closing the file is not enough: a child process that another thread is just
/// starting shares the open file, and with it the lock, until it execs.
#[derive(Debug)]
pub(crate) struct FileLock(File);

impl FileLock {
    pub(crate) fn try_exclusive(file: File) -> Result<Self, (File, io::Error)> {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Self(file)),
            Err(error) => Err((file, error)),
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Lowercase hex SHA-256 of the file at `path`, read in 1 MB pieces so a
/// large file is never held in memory.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    use std::io::Read;
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(format!("{:x}", hasher.finalize())),
            read => hasher.update(&buffer[..read]),
        }
    }
}

/// Free space on the volume that holds or will hold `path`, measured at its
/// nearest existing ancestor so nothing has to be created first.
pub fn available_space(path: &Path) -> io::Result<u64> {
    let existing = path
        .ancestors()
        .find(|ancestor| ancestor.exists())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no existing ancestor"))?;
    fs2::available_space(existing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_file_agrees_with_sha256_hex_and_available_space_uses_ancestor() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let file = dir.path().join("sample.bin");
        let data = b"vertebrae-installer-checksum-test";
        std::fs::write(&file, data).expect("write sample");
        assert_eq!(sha256_file(&file).expect("hash file"), sha256_hex(data));

        let missing = dir.path().join("nonexistent/nested/path");
        assert!(available_space(&missing).is_ok());
        assert!(!missing.exists());
    }

    #[test]
    fn a_dropped_lock_is_free_although_a_forked_child_still_shares_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let file = File::create(&path).unwrap();
        // Shares the open file, like a child between fork and exec.
        let inherited = file.try_clone().unwrap();
        let lock = FileLock::try_exclusive(file).unwrap();
        assert!(FileLock::try_exclusive(File::open(&path).unwrap()).is_err());
        drop(lock);
        FileLock::try_exclusive(File::open(&path).unwrap()).unwrap();
        drop(inherited);
    }
}
