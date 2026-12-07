//! The model files this app version downloads, pinned to one Hugging Face
//! commit so every install of the version fetches identical bytes.

use url::Url;

/// Public repository; downloads never carry a credential.
pub(crate) const HUGGING_FACE: &str = "https://huggingface.co";
const REPOSITORY: &str = "CamonZ/vertebrae";
pub(crate) const COMMIT: &str = "412288c1a642cc2367ff901210cb06f85c086679";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModelFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Download order: the small files first, so a failure in the large backbone
/// leaves the most progress on disk.
pub(crate) const FILES: &[ModelFile] = &[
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

pub(crate) fn total_size(files: &[ModelFile]) -> u64 {
    files.iter().map(|file| file.size).sum()
}

pub(crate) fn download_url(origin: &Url, file: &ModelFile) -> Url {
    let mut url = origin.clone();
    url.path_segments_mut()
        .expect("http(s) URLs have path segments")
        .pop_if_empty()
        .extend(REPOSITORY.split('/'))
        .extend(["resolve", COMMIT, file.name]);
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_resolve_each_file_at_the_pinned_commit() {
        assert_eq!(
            download_url(&Url::parse(HUGGING_FACE).unwrap(), &FILES[2]).as_str(),
            "https://huggingface.co/CamonZ/vertebrae/resolve/\
             412288c1a642cc2367ff901210cb06f85c086679/vertebrae-q4_k_m.gguf"
        );
        assert_eq!(total_size(FILES), 529_953_902);
    }

    /// The probe catalog is checked against a copy of this manifest; a model
    /// bump must refresh that fixture (and so the catalog) to pass.
    #[test]
    fn probe_catalog_fixture_is_the_pinned_manifest() {
        use sha2::{Digest, Sha256};
        let fixture = include_bytes!("../../../../code-scoring/fixtures/heads_manifest.json");
        let manifest = FILES
            .iter()
            .find(|f| f.name == "heads_manifest.json")
            .unwrap();
        assert_eq!(fixture.len() as u64, manifest.size);
        assert_eq!(format!("{:x}", Sha256::digest(fixture)), manifest.sha256);
    }
}
