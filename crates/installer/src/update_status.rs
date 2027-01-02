//! What the daemon tells its clients about updates of this installation.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UpdateStatus {
    /// The release that is running.
    pub version: String,
    pub build: String,
    /// Why this installation does not update itself.
    pub disabled: Option<String>,
    /// The newest release, when it is newer than the running one.
    pub available: Option<OfferedUpdate>,
    /// Why the last look for a newer release failed.
    pub check_error: Option<String>,
    pub progress: UpdateProgress,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct OfferedUpdate {
    pub version: String,
    pub build: String,
    pub download_bytes: u64,
}

/// How far the latest approved update is, or how it ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UpdateProgress {
    None,
    Downloading {
        version: String,
        received_bytes: u64,
        total_bytes: u64,
    },
    /// Goes on once `reason` is over.
    Waiting {
        version: String,
        reason: ActiveWork,
    },
    Installing {
        version: String,
    },
    Installed {
        version: String,
    },
    /// Nothing was installed.
    Failed {
        version: String,
        reason: String,
    },
    /// The previous release is installed again.
    RolledBack {
        version: String,
        reason: String,
    },
    /// The new release stays installed, although it did not prove to work,
    /// because the previous one can no longer read the chats.
    Held {
        version: String,
        reason: String,
    },
}

/// What an update waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ActiveWork {
    WorkflowStep,
    Chat,
    /// The release is installed and its daemon works. Only the desktop app
    /// still runs the previous one. It saves its work and quits, and the daemon
    /// opens it again.
    OpenApp,
}

impl UpdateProgress {
    /// Whether the update still goes on, so no other one can start.
    pub const fn is_unfinished(&self) -> bool {
        match self {
            Self::Downloading { .. } | Self::Waiting { .. } | Self::Installing { .. } => true,
            Self::None
            | Self::Installed { .. }
            | Self::Failed { .. }
            | Self::RolledBack { .. }
            | Self::Held { .. } => false,
        }
    }

    /// The release that is or was being installed.
    pub fn version(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Downloading { version, .. }
            | Self::Waiting { version, .. }
            | Self::Installing { version }
            | Self::Installed { version }
            | Self::Failed { version, .. }
            | Self::RolledBack { version, .. }
            | Self::Held { version, .. } => Some(version),
        }
    }
}
