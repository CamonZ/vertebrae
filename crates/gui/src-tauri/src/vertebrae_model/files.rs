//! What is on disk: checking a directory against the pinned files, measuring
//! a partial download, and removing the download cache.
//!
//! Cache invariant: a file appears under its final name in the cache only
//! after its bytes matched the pinned checksum (see `fetch`), so the cache is
//! complete when every final name is present at its pinned size. A directory
//! the user points at carries no such guarantee and is hashed in full.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::pinned::ModelFile;
use super::ModelError;
use crate::disk::sha256_file;

/// Check each file's size, then its sha256, in download order, naming the
/// first file that is missing or different. The size check rejects a wrong
/// file without hashing a gigabyte.
pub(crate) fn verify_directory(directory: &Path, files: &[ModelFile]) -> Result<(), ModelError> {
    if !directory.is_dir() {
        return Err(ModelError::NotAFolder(directory.to_path_buf()));
    }
    for file in files {
        let path = directory.join(file.name);
        let unreadable = |error| ModelError::Unreadable(file.name, error);
        let metadata = match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => return Err(ModelError::Missing(file.name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ModelError::Missing(file.name))
            }
            Err(error) => return Err(unreadable(error)),
        };
        if metadata.len() != file.size || sha256_file(&path).map_err(unreadable)? != file.sha256 {
            return Err(ModelError::Mismatched(file.name));
        }
    }
    Ok(())
}

/// Whether the app-owned cache holds every file (see the cache invariant).
pub(crate) fn cache_is_complete(cache: &Path, files: &[ModelFile]) -> bool {
    files.iter().all(|file| {
        fs::metadata(final_path(cache, file)).is_ok_and(|m| m.is_file() && m.len() == file.size)
    })
}

/// Bytes of the model already in the cache: complete files plus the usable
/// prefix of each partial download.
pub(crate) fn bytes_on_disk(cache: &Path, files: &[ModelFile]) -> u64 {
    files
        .iter()
        .map(|file| {
            let len = |path: PathBuf| fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            match len(final_path(cache, file)) {
                complete if complete == file.size => complete,
                _ => len(part_path(cache, file)).min(file.size),
            }
        })
        .sum()
}

/// Remove the download cache. A cache that is already gone is removed.
pub(crate) async fn remove_cache(cache: &Path) -> Result<(), ModelError> {
    match tokio::fs::remove_dir_all(cache).await {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(ModelError::Remove(error)),
        _ => Ok(()),
    }
}

pub(crate) fn final_path(cache: &Path, file: &ModelFile) -> PathBuf {
    cache.join(file.name)
}

pub(crate) fn part_path(cache: &Path, file: &ModelFile) -> PathBuf {
    cache.join(format!("{}.part", file.name))
}

#[cfg(test)]
pub(crate) mod tests {
    use hegel::{generators as gs, TestCase};

    use super::*;
    use crate::disk::sha256_hex;

    /// Three small files with real checksums, standing in for the model.
    pub(crate) fn fixture_files() -> &'static [ModelFile] {
        static FILES: std::sync::OnceLock<Vec<ModelFile>> = std::sync::OnceLock::new();
        FILES.get_or_init(|| {
            ["a.json", "b.bin", "c.gguf"]
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    let bytes = fixture_bytes(index);
                    ModelFile {
                        name,
                        size: bytes.len() as u64,
                        sha256: Box::leak(sha256_hex(&bytes).into_boxed_str()),
                    }
                })
                .collect()
        })
    }

    pub(crate) fn fixture_bytes(index: usize) -> Vec<u8> {
        (0..[7_usize, 300, 5_000][index])
            .map(|byte| (byte * 31 + index) as u8)
            .collect()
    }

    /// Each fixture file is written as itself, left out, truncated, padded,
    /// or replaced by same-length bytes. The oracle is written from the
    /// contract, not from the implementation: the directory verifies exactly
    /// when every file is intact, and otherwise the first damaged file in
    /// download order is named, as missing only when it is absent.
    #[hegel::test(test_cases = 150)]
    fn verification_names_the_first_damaged_file(tc: TestCase) {
        let files = fixture_files();
        let directory = tempfile::tempdir().unwrap();
        let mut expected = Ok(());
        for (index, file) in files.iter().enumerate() {
            let mut bytes = fixture_bytes(index);
            let damage = tc.draw(gs::integers::<u8>().max_value(4));
            match damage {
                0 => {}
                1 => {
                    if expected.is_ok() {
                        expected = Err(ModelError::Missing(file.name).to_string());
                    }
                    continue;
                }
                2 => {
                    bytes.truncate(bytes.len() - 1);
                }
                3 => bytes.push(0),
                _ => {
                    let at = tc.draw(gs::integers::<usize>().max_value(bytes.len() - 1));
                    bytes[at] ^= 0x5a;
                }
            }
            if damage != 0 && expected.is_ok() {
                expected = Err(ModelError::Mismatched(file.name).to_string());
            }
            fs::write(directory.path().join(file.name), bytes).unwrap();
        }
        let actual = verify_directory(directory.path(), files).map_err(|e| e.to_string());
        assert_eq!(actual, expected);
    }

    #[tokio::test]
    async fn folders_in_place_of_files_and_absent_caches() {
        let files = fixture_files();
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join(files[0].name)).unwrap();
        assert!(matches!(
            verify_directory(directory.path(), files),
            Err(ModelError::Missing("a.json"))
        ));
        let not_a_folder = directory.path().join("plain");
        fs::write(&not_a_folder, b"x").unwrap();
        assert!(matches!(
            verify_directory(&not_a_folder, files),
            Err(ModelError::NotAFolder(_))
        ));
        let cache = directory.path().join("cache");
        remove_cache(&cache).await.unwrap();
        fs::create_dir(&cache).unwrap();
        remove_cache(&cache).await.unwrap();
        assert!(!cache.exists());
    }
}
