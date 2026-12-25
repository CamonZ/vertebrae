//! Checksums and free space for files the app downloads and verifies.

use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

/// Lowercase hex sha256 of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Lowercase hex sha256 of the file at `path`, read in 1 MB pieces so a
/// gigabyte file is never held in memory.
#[cfg(test)]
pub(crate) fn sha256_file(path: &Path) -> io::Result<String> {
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
pub(crate) fn available_space(path: &Path) -> io::Result<u64> {
    let existing = path
        .ancestors()
        .find(|ancestor| ancestor.exists())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no existing ancestor"))?;
    fs2::available_space(existing)
}

#[cfg(test)]
mod tests {
    use hegel::{generators as gs, TestCase};

    use super::*;

    /// Streaming the file agrees with hashing its bytes at once, for sizes
    /// on both sides of the read buffer.
    #[hegel::test(test_cases = 40)]
    fn file_and_buffer_digests_agree(tc: TestCase) {
        let length = tc.draw(gs::integers::<usize>().max_value(3 << 20));
        let seed = tc.draw(gs::integers::<u8>());
        let bytes: Vec<u8> = (0..length)
            .map(|i| (i as u8).wrapping_mul(31) ^ seed)
            .collect();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file");
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(sha256_file(&path).unwrap(), sha256_hex(&bytes));
        // Measured at the nearest existing ancestor; nothing is created.
        let missing = directory.path().join("not/yet/created");
        assert!(available_space(&missing).is_ok());
        assert!(!missing.exists());
    }
}
