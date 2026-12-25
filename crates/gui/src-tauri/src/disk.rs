//! Thin delegation to [`vertebrae_installer::disk`].

#[cfg(test)]
pub(crate) use vertebrae_installer::{available_space, sha256_file, sha256_hex};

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
