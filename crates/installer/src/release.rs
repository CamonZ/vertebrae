//! What a `vtb-daemon` build is and can read: its release identity, chat
//! protocol, and storage schema.
//!
//! The same document is printed by `vtb-daemon release-info`, published as the
//! signed `daemon-release` component of a release, and kept in the update
//! journal, so one definition decides which daemon an update may start.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::daemon_probe::{PROTOCOL_VERSION, READINESS_PROBE_VERSION, STORAGE_SCHEMA_VERSION};
use crate::error::InstallerError;

/// Version of the [`DaemonRelease`] document itself.
pub const RELEASE_DOCUMENT_VERSION: u32 = 1;
/// Largest accepted [`DaemonRelease`] document.
pub const MAX_RELEASE_DOCUMENT_BYTES: usize = 16 * 1024;
/// `vtb-daemon` subcommand that prints a [`DaemonRelease`].
pub const RELEASE_INFO_COMMAND: &str = "release-info";

const RELEASE_INFO_TIMEOUT: Duration = Duration::from_secs(10);
const ANSWER_POLL: Duration = Duration::from_millis(20);

/// Version and build a binary was released as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseIdentity {
    pub version: String,
    pub build: String,
}

/// The release version of the crate that expands this macro.
///
/// Release builds set `UPDATE_VERSION` and `UPDATE_BUILD`. These are macros so
/// only the final binaries are rebuilt when they change.
#[macro_export]
macro_rules! release_version {
    () => {
        option_env!("UPDATE_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
    };
}

/// The [`ReleaseIdentity`] of the crate that expands this macro.
#[macro_export]
macro_rules! release_identity {
    () => {
        $crate::ReleaseIdentity {
            version: $crate::release_version!().to_string(),
            build: option_env!("UPDATE_BUILD").unwrap_or("dev").to_string(),
        }
    };
}

/// Identity and compatibility of one `vtb-daemon` build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonRelease {
    pub document: u32,
    pub version: String,
    pub build: String,
    /// Newest readiness probe the daemon answers. It answers older ones too.
    pub readiness_probe: u32,
    pub chat_protocol: u32,
    /// Newest storage schema the daemon can open, and the one it migrates to.
    pub storage_schema: u32,
}

impl DaemonRelease {
    /// The release built from this source tree under `identity`.
    pub fn current(identity: ReleaseIdentity) -> Self {
        Self {
            document: RELEASE_DOCUMENT_VERSION,
            version: identity.version,
            build: identity.build,
            readiness_probe: READINESS_PROBE_VERSION,
            chat_protocol: PROTOCOL_VERSION,
            storage_schema: STORAGE_SCHEMA_VERSION,
        }
    }

    /// Read a release document, rejecting anything incomplete or unsupported.
    pub fn parse(bytes: &[u8]) -> Result<Self, InstallerError> {
        let invalid = |reason: String| InstallerError::Update {
            reason: format!("Daemon release metadata is invalid: {reason}"),
        };
        if bytes.len() > MAX_RELEASE_DOCUMENT_BYTES {
            return Err(invalid("it exceeds the size limit".to_string()));
        }
        let release: Self =
            serde_json::from_slice(bytes).map_err(|error| invalid(error.to_string()))?;
        if release.document != RELEASE_DOCUMENT_VERSION {
            return Err(invalid(format!(
                "unsupported document version {}",
                release.document
            )));
        }
        if release.version.is_empty() || release.build.is_empty() {
            return Err(invalid("it names no version or build".to_string()));
        }
        if release.readiness_probe == 0 || release.chat_protocol == 0 || release.storage_schema == 0
        {
            return Err(invalid("a compatibility version is zero".to_string()));
        }
        Ok(release)
    }

    pub fn is_same_build(&self, other: &Self) -> bool {
        self.version == other.version && self.build == other.build
    }

    /// Whether this daemon can open a store at `stored` (`None` before the
    /// first start creates one).
    pub fn opens_store(&self, stored: Option<u32>) -> bool {
        stored.is_none_or(|stored| stored <= self.storage_schema)
    }
}

impl std::fmt::Display for DaemonRelease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({}), chat protocol {}, storage schema {}",
            self.version, self.build, self.chat_protocol, self.storage_schema
        )
    }
}

/// What a daemon binary on disk says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinaryRelease {
    Known(DaemonRelease),
    /// Built before `release-info`, so its compatibility cannot be proven.
    Legacy,
    /// Missing, or the system will not run it.
    Unrunnable(String),
}

impl BinaryRelease {
    pub fn known(self) -> Option<DaemonRelease> {
        match self {
            Self::Known(release) => Some(release),
            Self::Legacy | Self::Unrunnable(_) => None,
        }
    }
}

/// Ask the daemon binary at `path` what it is, without starting a daemon.
pub fn inspect_daemon_binary(path: &Path) -> Result<BinaryRelease, InstallerError> {
    inspect_with_timeout(path, RELEASE_INFO_TIMEOUT)
}

fn inspect_with_timeout(path: &Path, timeout: Duration) -> Result<BinaryRelease, InstallerError> {
    let failure = |reason: String| InstallerError::Update {
        reason: format!("Could not inspect {}: {reason}", path.display()),
    };
    let child = match spawn_query(path, RELEASE_INFO_COMMAND, Stdio::null()) {
        Ok(child) => child,
        Err(error) => return Ok(BinaryRelease::Unrunnable(error.to_string())),
    };
    let (status, output) = wait_for_answer(child, timeout).map_err(failure)?;
    match status.code() {
        Some(0) => {}
        Some(crate::daemon_control::USAGE_ERROR) => return Ok(BinaryRelease::Legacy),
        _ => return Ok(BinaryRelease::Unrunnable(status.to_string())),
    }
    DaemonRelease::parse(&output).map(BinaryRelease::Known)
}

/// Ask the tool at `path` the question `argument`.
pub(crate) fn spawn_query(path: &Path, argument: &str, stderr: Stdio) -> std::io::Result<Child> {
    Command::new(path)
        .arg(argument)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
}

/// Wait for the short answer of [`spawn_query`], killing a tool that is stuck.
pub(crate) fn wait_for_answer(
    mut child: Child,
    timeout: Duration,
) -> Result<(ExitStatus, Vec<u8>), String> {
    let deadline = Instant::now() + timeout;
    let status = loop {
        let failure = match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(ANSWER_POLL);
                continue;
            }
            Ok(None) => "it did not answer in time".to_string(),
            Err(error) => error.to_string(),
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(failure);
    };

    let mut answer = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(MAX_RELEASE_DOCUMENT_BYTES as u64 + 1)
            .read_to_end(&mut answer)
            .map_err(|error| error.to_string())?;
    }
    Ok((status, answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> DaemonRelease {
        DaemonRelease::current(ReleaseIdentity {
            version: "1.2.3".to_string(),
            build: "b7".to_string(),
        })
    }

    #[test]
    fn a_release_document_must_be_complete_and_supported() {
        let valid = serde_json::to_value(release()).unwrap();
        let parse = |value: &serde_json::Value| DaemonRelease::parse(value.to_string().as_bytes());
        assert_eq!(parse(&valid).unwrap(), release());

        let mut extended = valid.clone();
        extended["future"] = serde_json::json!(true);
        assert_eq!(parse(&extended).unwrap(), release());

        for field in [
            "document",
            "version",
            "build",
            "readiness_probe",
            "chat_protocol",
            "storage_schema",
        ] {
            for bad in [
                None,
                Some(serde_json::Value::Null),
                Some(serde_json::json!(0)),
                Some(serde_json::json!("")),
                Some(serde_json::json!(-1)),
            ] {
                let mut document = valid.clone();
                match &bad {
                    Some(bad) => document[field] = bad.clone(),
                    None => drop(document.as_object_mut().unwrap().remove(field)),
                }
                assert!(parse(&document).is_err(), "{field} = {bad:?}");
            }
        }
        assert!(DaemonRelease::parse(b"not json").is_err());
        assert!(DaemonRelease::parse(&vec![b' '; MAX_RELEASE_DOCUMENT_BYTES + 1]).is_err());
    }

    #[test]
    fn a_daemon_opens_stores_up_to_its_own_schema() {
        let release = release();
        assert!(release.opens_store(None));
        assert!(release.opens_store(Some(release.storage_schema)));
        assert!(!release.opens_store(Some(release.storage_schema + 1)));
    }

    #[cfg(unix)]
    #[test]
    fn binaries_are_known_legacy_unrunnable_or_stuck() {
        let dir = tempfile::tempdir().unwrap();
        let fake = |name: &str, script: &str| {
            vertebrae_test_executables::fake_executable(dir.path(), name, script).unwrap()
        };
        let document = serde_json::to_string(&release()).unwrap();
        let known = fake(
            "known",
            &format!("[ \"$1\" = release-info ] && echo '{document}'"),
        );
        assert_eq!(
            inspect_daemon_binary(&known).unwrap(),
            BinaryRelease::Known(release())
        );
        assert_eq!(
            inspect_daemon_binary(&fake("legacy", "exit 2")).unwrap(),
            BinaryRelease::Legacy
        );
        assert!(matches!(
            inspect_daemon_binary(&fake("killed", "kill -9 $$")).unwrap(),
            BinaryRelease::Unrunnable(_)
        ));
        assert!(matches!(
            inspect_daemon_binary(&dir.path().join("missing")).unwrap(),
            BinaryRelease::Unrunnable(_)
        ));
        assert!(inspect_daemon_binary(&fake("garbled", "echo nonsense")).is_err());
        assert!(
            inspect_with_timeout(&fake("stuck", "exec sleep 30"), Duration::from_millis(200))
                .is_err()
        );
    }
}
