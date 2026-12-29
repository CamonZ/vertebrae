//! The license decision kept on this machine, and the check every download
//! passes first.

use std::path::{Path, PathBuf};

use super::ParakeetError;
use super::release::{ParakeetRelease, ParakeetTerms};
use crate::vertebrae_model::private_file;

/// Proof that the user accepted `release`'s current terms. Only
/// [`Consent::authorize`] makes one, so an installer cannot be asked to fetch
/// anything without that check.
#[derive(Debug)]
pub struct DownloadGrant {
    release: &'static ParakeetRelease,
}

impl DownloadGrant {
    pub fn release(&self) -> &'static ParakeetRelease {
        self.release
    }
}

pub(super) struct Consent {
    file: PathBuf,
}

impl Consent {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            file: root.join("license-acceptance.json"),
        }
    }

    /// Whether the saved decision covers `release`. A missing, unreadable or
    /// corrupt record is no acceptance.
    pub(super) fn covers(&self, release: &ParakeetRelease) -> bool {
        std::fs::read(&self.file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<ParakeetTerms>(&bytes).ok())
            .is_some_and(|accepted| accepted == release.terms())
    }

    /// Save that the user accepted `shown`, the terms that were on screen.
    pub(super) fn accept(
        &self,
        release: &ParakeetRelease,
        shown: &ParakeetTerms,
    ) -> Result<(), ParakeetError> {
        require_current(release, shown)?;
        let save = || {
            if let Some(directory) = self.file.parent() {
                std::fs::create_dir_all(directory)?;
            }
            private_file::replace(&self.file, &serde_json::to_vec(shown)?)
        };
        save().map_err(ParakeetError::SaveAcceptance)
    }

    pub(super) fn authorize(
        &self,
        release: &'static ParakeetRelease,
        shown: &ParakeetTerms,
    ) -> Result<DownloadGrant, ParakeetError> {
        require_current(release, shown)?;
        if self.covers(release) {
            Ok(DownloadGrant { release })
        } else {
            Err(ParakeetError::LicenseNotAccepted)
        }
    }
}

fn require_current(release: &ParakeetRelease, shown: &ParakeetTerms) -> Result<(), ParakeetError> {
    if *shown == release.terms() {
        Ok(())
    } else {
        Err(ParakeetError::TermsChanged)
    }
}
