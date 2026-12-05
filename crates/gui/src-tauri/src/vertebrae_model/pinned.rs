//! The model files this app version downloads, pinned to one Hugging Face
//! commit so every install of the version fetches identical bytes.

use url::Url;

/// Public repository; downloads never carry a credential.
pub(crate) const HUGGING_FACE: &str = "https://huggingface.co";
const REPOSITORY: &str = "CamonZ/vertebrae";
pub(crate) const COMMIT: &str = "1811b9e52bf8f9bf01045ad393a0020f2d47d85c";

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
        size: 3_500,
        sha256: "b6877c9d8a193f32e1952351f268359687d087df599e8cbea05eba3dd2456078",
    },
    ModelFile {
        name: "heads.safetensors",
        size: 820_912,
        sha256: "708b27d90a623cfe5c78f3c07eb95208aad8bb016916e3ac050440ecffa418ed",
    },
    ModelFile {
        name: "vertebrae-q4_k_m.gguf",
        size: 1_107_408_640,
        sha256: "d1adb8442261a3963ccf16030e9275206aeee654c892cdfa6b558173ccda3cbc",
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
             1811b9e52bf8f9bf01045ad393a0020f2d47d85c/vertebrae-q4_k_m.gguf"
        );
        assert_eq!(total_size(FILES), 1_108_233_052);
    }
}
