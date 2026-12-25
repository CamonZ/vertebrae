//! Checksums and free space for files the installer verifies and stages.

use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Lowercase hex SHA-256 of the file at `path`, read in 1 MB pieces so a
/// large file is never held in memory.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    use std::fs::File;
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
}
