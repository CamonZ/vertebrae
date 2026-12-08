//! The model this version scores with, pinned to one Hugging Face commit so
//! every install fetches identical bytes, and where a machine keeps it: the
//! GUI's download cache or a folder the user chose. Any surface that scores
//! (the GUI, vtb-daemon, the scorer daemon) finds the model here; only the
//! GUI downloads it.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Public repository; downloads never carry a credential.
pub const HUGGING_FACE: &str = "https://huggingface.co";
pub const REPOSITORY: &str = "CamonZ/vertebrae";
/// The commit every file below is read at: backbone and heads together.
pub const COMMIT: &str = "412288c1a642cc2367ff901210cb06f85c086679";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Download order: the small files first, so a failure in the large backbone
/// leaves the most progress on disk.
pub const FILES: &[ModelFile] = &[
    ModelFile {
        name: "heads_manifest.json",
        size: 6_374,
        sha256: "36c7dd90a593a7703593b336984cfe909764fa068cc5e2bdcf7d014091724ea1",
    },
    ModelFile {
        name: "heads.safetensors",
        size: 650_536,
        sha256: "4fb5f5a3d986500b2ba2453bbab11cc08ace09badc9812894ba849efcaba605c",
    },
    ModelFile {
        name: "vertebrae-q4_k_m.gguf",
        size: 529_296_992,
        sha256: "4e33443abb7bcf48bdc21e1f8a57e1c8587bca845bb8ed90089c6adbbf869520",
    },
];

/// Names the whole pinned model, backbone and heads: scores made with
/// another version are not reused.
pub const fn version() -> &'static str {
    COMMIT
}

pub fn total_size(files: &[ModelFile]) -> u64 {
    files.iter().map(|file| file.size).sum()
}

/// `<data dir>/models/vertebrae`: the model's root on this machine.
pub fn models_root(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("vertebrae")
}

/// This version's download cache under `root`.
pub fn download_cache(root: &Path) -> PathBuf {
    root.join(COMMIT)
}

/// The machine-local choice of folder, kept beside the download cache.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub local_path: Option<PathBuf>,
}

pub fn location_file(root: &Path) -> PathBuf {
    root.join("location.json")
}

/// The saved choice; none when nothing (readable) is saved.
pub fn read_location(root: &Path) -> Location {
    fs::read(location_file(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Whether `directory` holds every file at its pinned size. The download
/// cache only names a file once its checksum matched, so for the cache
/// this is completeness; a chosen folder is checked in full by the GUI.
pub fn complete(directory: &Path, files: &[ModelFile]) -> bool {
    files.iter().all(|file| {
        fs::metadata(directory.join(file.name)).is_ok_and(|m| m.is_file() && m.len() == file.size)
    })
}

/// The folder a scorer loads under `root`: the user's chosen folder when
/// there is one, else the download cache when it is complete.
pub fn installed_directory(root: &Path) -> Option<PathBuf> {
    installed(root, FILES)
}

fn installed(root: &Path, files: &[ModelFile]) -> Option<PathBuf> {
    match read_location(root).local_path {
        Some(chosen) => Some(chosen),
        None => {
            let cache = download_cache(root);
            complete(&cache, files).then_some(cache)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::{generators as gs, TestCase};

    /// The probe catalog is checked against a copy of this manifest; a model
    /// bump must refresh that fixture (and so the catalog) to pass.
    #[test]
    fn probe_catalog_fixture_is_the_pinned_manifest() {
        use sha2::{Digest, Sha256};
        let fixture = include_bytes!("../fixtures/heads_manifest.json");
        let manifest = FILES
            .iter()
            .find(|f| f.name == "heads_manifest.json")
            .unwrap();
        assert_eq!(fixture.len() as u64, manifest.size);
        assert_eq!(format!("{:x}", Sha256::digest(fixture)), manifest.sha256);
        assert_eq!(total_size(FILES), 529_953_902);
    }

    /// Model: a chosen folder wins whatever the cache holds; otherwise the
    /// cache is installed only once every file has its pinned size.
    #[hegel::test]
    fn installed_directory_prefers_the_chosen_folder_then_a_complete_cache(tc: TestCase) {
        let temp = tempfile::tempdir().unwrap();
        let root = models_root(temp.path());
        let cache = download_cache(&root);
        fs::create_dir_all(&cache).unwrap();
        let files = [
            ModelFile {
                name: "heads_manifest.json",
                size: 3,
                sha256: "",
            },
            ModelFile {
                name: "heads.safetensors",
                size: 5,
                sha256: "",
            },
        ];
        let mut sizes = Vec::new();
        for file in &files {
            let written = tc.draw(gs::sampled_from(vec![None, Some(file.size), Some(1)]));
            if let Some(size) = written {
                fs::write(cache.join(file.name), vec![0u8; size as usize]).unwrap();
            }
            sizes.push(written == Some(file.size));
        }
        let chosen = tc.draw(gs::booleans()).then(|| temp.path().join("chosen"));
        if let Some(folder) = &chosen {
            fs::write(
                location_file(&root),
                serde_json::to_vec(&Location {
                    local_path: Some(folder.clone()),
                })
                .unwrap(),
            )
            .unwrap();
        }
        let whole = sizes.iter().all(|ok| *ok);
        assert_eq!(complete(&cache, &files), whole);
        let expected = chosen.or_else(|| whole.then(|| cache.clone()));
        assert_eq!(installed(&root, &files), expected);
    }
}
