//! The speech model this version installs: where its files come from, what
//! they weigh, and the license they are offered under.

use serde::{Deserialize, Serialize};
use vertebrae_code_scoring::pinned::{HUGGING_FACE, ModelFile, total_size};

/// One pinned revision of the model and the exact license text shown for it.
#[derive(Debug)]
pub struct ParakeetRelease {
    pub name: &'static str,
    pub version: &'static str,
    /// Hugging Face repository the files are read from.
    pub repository: &'static str,
    /// Commit every file is read at.
    pub revision: &'static str,
    pub files: &'static [ModelFile],
    pub attribution: &'static str,
    pub license: License,
}

#[derive(Debug)]
pub struct License {
    pub name: &'static str,
    pub url: &'static str,
    pub text: &'static str,
    /// Lowercase hex sha256 of `text`.
    pub digest: &'static str,
}

/// What a license decision covers: this revision under this license text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ParakeetTerms {
    pub revision: String,
    pub license_digest: String,
}

/// Everything the download page shows before asking for a decision.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ParakeetDetails {
    pub name: String,
    pub version: String,
    pub source: String,
    pub source_url: String,
    pub attribution: String,
    pub download_bytes: f64,
    pub disk_bytes: f64,
    pub license_name: String,
    pub license_url: String,
    pub license_text: String,
    /// Sent back with a decision, so it covers what was on screen.
    pub terms: ParakeetTerms,
}

pub static CURRENT: ParakeetRelease = ParakeetRelease {
    name: "Parakeet TDT 0.6B",
    version: "v3 (int8)",
    repository: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
    revision: "1b9656b62082e659d631466eedad15e7fa75b2e0",
    files: &[
        ModelFile {
            name: "tokens.txt",
            size: 93_939,
            sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        },
        ModelFile {
            name: "joiner.int8.onnx",
            size: 6_355_277,
            sha256: "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
        },
        ModelFile {
            name: "decoder.int8.onnx",
            size: 11_845_274,
            sha256: "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
        },
        ModelFile {
            name: "encoder.int8.onnx",
            size: 653_312_901,
            sha256: "75746d7d8c3c386eb12e4a853f97bc821c577f2635aba078777ed3466c5dfd2f",
        },
    ],
    attribution: "Parakeet TDT 0.6B v3 by NVIDIA, licensed under CC BY 4.0. \
                  Converted to ONNX and quantized to int8 for sherpa-onnx.",
    license: License {
        name: "Creative Commons Attribution 4.0 International (CC BY 4.0)",
        url: "https://creativecommons.org/licenses/by/4.0/legalcode.en",
        text: include_str!("CC-BY-4.0.txt"),
        digest: "9ba9550ad48438d0836ddab3da480b3b69ffa0aac7b7878b5a0039e7ab429411",
    },
};

impl ParakeetRelease {
    pub fn terms(&self) -> ParakeetTerms {
        ParakeetTerms {
            revision: self.revision.to_owned(),
            license_digest: self.license.digest.to_owned(),
        }
    }

    pub fn total_bytes(&self) -> u64 {
        total_size(self.files)
    }

    pub fn details(&self) -> ParakeetDetails {
        // The files are stored exactly as they are downloaded.
        let bytes = self.total_bytes() as f64;
        ParakeetDetails {
            name: self.name.to_owned(),
            version: self.version.to_owned(),
            source: format!("Hugging Face · {}", self.repository),
            source_url: format!("{HUGGING_FACE}/{}/tree/{}", self.repository, self.revision),
            attribution: self.attribution.to_owned(),
            download_bytes: bytes,
            disk_bytes: bytes,
            license_name: self.license.name.to_owned(),
            license_url: self.license.url.to_owned(),
            license_text: self.license.text.to_owned(),
            terms: self.terms(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vertebrae_model::disk::sha256_hex;

    #[test]
    fn details_describe_the_pinned_files_and_the_exact_license_text() {
        let details = CURRENT.details();
        assert_eq!(
            sha256_hex(details.license_text.as_bytes()),
            details.terms.license_digest
        );
        assert!(
            details
                .license_text
                .starts_with("Attribution 4.0 International")
        );
        assert_eq!(details.download_bytes, 671_607_391.0);
        assert!(details.source_url.ends_with(&details.terms.revision));
    }
}
