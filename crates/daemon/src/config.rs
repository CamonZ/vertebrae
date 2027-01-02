//! Daemon configuration and protected standalone identity storage.
//!
//! Project mappings are in the daemon's database. Standalone enrollment is kept
//! in a separate `daemon.toml` so GUI/CLI account configuration writes cannot
//! replace the daemon's stable identity.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use vertebrae_core::{ProviderId, ProviderProfile};
use vertebrae_project_registry::ProjectRegistry;
use vertebrae_sacrum_client::{Projects, VertebraeConfigFile, config_path, load_config_file};

const DAEMON_CONFIG_FILENAME: &str = "daemon.toml";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("Failed to load config file: {0}")]
    LoadFailed(String),
    #[error("Missing required configuration: {0}")]
    Missing(String),
    #[error("Standalone daemon identity is retired; re-enrollment is required")]
    Retired,
    #[error(
        "Legacy daemon credentials require re-enrollment; run vtb-daemon enroll --replace-existing with a fresh bootstrap token"
    )]
    LegacyCredentials,
    #[error("Daemon is already enrolled as {daemon_id}; use explicit credential re-enrollment")]
    AlreadyEnrolled { daemon_id: String },
    #[error("Cannot replace enrolled daemon {existing_id} with a different identity")]
    IdentityMismatch { existing_id: String },
    #[error("Failed to persist daemon configuration: {0}")]
    PersistFailed(String),
    #[error("Daemon credential changed on disk; a newer enrollment takes precedence")]
    CredentialChanged,
}

#[derive(Clone, PartialEq, Eq)]
pub struct DaemonIdentity {
    pub endpoint: String,
    pub daemon_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub refresh_token_expires_at: String,
    pub access_token_expires_at: String,
}

#[derive(Deserialize, Serialize)]
struct PersistedDaemonIdentity {
    endpoint: String,
    daemon_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    access_token: Option<String>,
    #[serde(default, rename = "reconnect_token", skip_serializing)]
    legacy_reconnect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token_expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    access_token_expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    retired: bool,
}

/// The daemon that `daemon.toml` names, whatever became of its credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolledDaemon {
    pub endpoint: String,
    pub daemon_id: String,
}

#[derive(Debug)]
enum PersistedDaemonState {
    Active(DaemonIdentity),
    Legacy(EnrolledDaemon),
    Retired(EnrolledDaemon),
}

impl PersistedDaemonState {
    fn into_daemon(self) -> EnrolledDaemon {
        match self {
            Self::Active(identity) => EnrolledDaemon {
                endpoint: identity.endpoint,
                daemon_id: identity.daemon_id,
            },
            Self::Legacy(daemon) | Self::Retired(daemon) => daemon,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

impl PersistedDaemonIdentity {
    fn into_state(self) -> Result<PersistedDaemonState, ConfigError> {
        if self.retired {
            let has_credentials = self.access_token.is_some()
                || self.access_token_expires_at.is_some()
                || self.refresh_token.is_some()
                || self.refresh_token_expires_at.is_some()
                || self.legacy_reconnect.is_some();

            if has_credentials {
                return Err(ConfigError::LoadFailed(
                    "retired daemon config must not contain active credentials".to_string(),
                ));
            }

            return Ok(PersistedDaemonState::Retired(EnrolledDaemon {
                endpoint: self.endpoint,
                daemon_id: self.daemon_id,
            }));
        }

        if self.legacy_reconnect.is_some() {
            return Ok(PersistedDaemonState::Legacy(EnrolledDaemon {
                endpoint: self.endpoint,
                daemon_id: self.daemon_id,
            }));
        }

        let access_token = self.access_token.ok_or_else(|| {
            ConfigError::LoadFailed(
                "active daemon config is missing its access token; re-enrollment is required"
                    .to_string(),
            )
        })?;
        let access_token_expires_at = self.access_token_expires_at.ok_or_else(|| {
            ConfigError::LoadFailed("active daemon config is missing its expiry".to_string())
        })?;

        let refresh_token = self.refresh_token.ok_or_else(|| {
            ConfigError::LoadFailed(
                "legacy or incomplete daemon credentials; re-enrollment is required".into(),
            )
        })?;
        let refresh_token_expires_at = self.refresh_token_expires_at.ok_or_else(|| {
            ConfigError::LoadFailed("missing refresh expiry; re-enrollment is required".into())
        })?;

        Ok(PersistedDaemonState::Active(DaemonIdentity {
            endpoint: self.endpoint,
            daemon_id: self.daemon_id,
            access_token,
            refresh_token,
            refresh_token_expires_at,
            access_token_expires_at,
        }))
    }
}

impl From<&DaemonIdentity> for PersistedDaemonIdentity {
    fn from(value: &DaemonIdentity) -> Self {
        Self {
            endpoint: value.endpoint.clone(),
            daemon_id: value.daemon_id.clone(),
            access_token: Some(value.access_token.clone()),
            legacy_reconnect: None,
            refresh_token: Some(value.refresh_token.clone()),
            refresh_token_expires_at: Some(value.refresh_token_expires_at.clone()),
            access_token_expires_at: Some(value.access_token_expires_at.clone()),
            retired: false,
        }
    }
}

impl fmt::Debug for DaemonIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonIdentity")
            .field("endpoint", &self.endpoint)
            .field("daemon_id", &self.daemon_id)
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("access_token_expires_at", &"<redacted>")
            .field("refresh_token_expires_at", &"<redacted>")
            .finish()
    }
}

/// A project entry with its Sacrum ID and local path.
#[derive(Debug, Clone)]
pub struct ProjectEntry {
    /// The slug the project is registered as.
    pub slug: String,
    /// Sacrum project ID (UUID).
    pub project_id: String,
    /// Git root path for the project.
    pub path: String,
}

impl ProjectEntry {
    fn all_in(projects: Projects) -> Vec<Self> {
        projects
            .into_iter()
            .map(|(slug, project)| Self {
                slug,
                project_id: project.id,
                path: project.path,
            })
            .collect()
    }
}

/// The projects mapped to a checkout on this machine now.
pub fn load_projects(registry: &ProjectRegistry) -> Result<Vec<ProjectEntry>, ConfigError> {
    registry
        .projects()
        .map(ProjectEntry::all_in)
        .map_err(|error| ConfigError::LoadFailed(error.to_string()))
}

#[derive(Clone)]
pub struct ResolvedConfig {
    pub sacrum_url: String,
    pub api_token: Option<String>,
    pub typesafe_api_key: Option<String>,
    pub typesafe_api_key_secret: Option<String>,
    pub typesafe_url: Option<String>,
    /// Custom `[providers.<id>]` profiles; Debug output redacts secrets.
    pub provider_profiles: BTreeMap<ProviderId, ProviderProfile>,
    pub daemon_identity: Option<DaemonIdentity>,
}

impl fmt::Debug for ResolvedConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedConfig")
            .field("sacrum_url", &self.sacrum_url)
            .field("api_token", &self.api_token.as_ref().map(|_| "<redacted>"))
            .field(
                "typesafe_api_key",
                &self.typesafe_api_key.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "typesafe_url",
                &self.typesafe_url.as_ref().map(|_| "<redacted>"),
            )
            .field("provider_profiles", &self.provider_profiles)
            .field("daemon_identity", &self.daemon_identity)
            .finish()
    }
}

/// Where this daemon keeps its enrollment: beside the shared configuration, or
/// inside the checkout for a daemon running from one.
pub fn daemon_config_path() -> Result<PathBuf, ConfigError> {
    vertebrae_installer::checkout_enrollment_dir()
        .or_else(|| config_path().and_then(|path| path.parent().map(Path::to_path_buf)))
        .map(|directory| directory.join(DAEMON_CONFIG_FILENAME))
        .ok_or_else(|| ConfigError::LoadFailed("could not determine config directory".to_string()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EnrollmentStatus {
    NotEnrolled,
    Enrolled { daemon_id: String, endpoint: String },
    Retired { daemon_id: String, endpoint: String },
    Legacy { daemon_id: String, endpoint: String },
}

pub fn enrollment_status() -> Result<EnrollmentStatus, ConfigError> {
    enrollment_status_at(&daemon_config_path()?)
}

fn enrollment_status_at(path: &Path) -> Result<EnrollmentStatus, ConfigError> {
    let status = match load_daemon_state_at(path)? {
        None => EnrollmentStatus::NotEnrolled,
        Some(PersistedDaemonState::Active(identity)) => EnrollmentStatus::Enrolled {
            daemon_id: identity.daemon_id,
            endpoint: identity.endpoint,
        },
        Some(PersistedDaemonState::Retired(identity)) => EnrollmentStatus::Retired {
            daemon_id: identity.daemon_id,
            endpoint: identity.endpoint,
        },
        Some(PersistedDaemonState::Legacy(identity)) => EnrollmentStatus::Legacy {
            daemon_id: identity.daemon_id,
            endpoint: identity.endpoint,
        },
    };

    Ok(status)
}

pub fn load_daemon_identity() -> Result<Option<DaemonIdentity>, ConfigError> {
    load_daemon_identity_at(&daemon_config_path()?)
}

fn load_daemon_identity_at(path: &Path) -> Result<Option<DaemonIdentity>, ConfigError> {
    match load_daemon_state_at(path)? {
        Some(PersistedDaemonState::Active(identity)) => Ok(Some(identity)),
        Some(PersistedDaemonState::Retired(_)) => Err(ConfigError::Retired),
        Some(PersistedDaemonState::Legacy(_)) => Err(ConfigError::LegacyCredentials),
        None => Ok(None),
    }
}

fn load_daemon_state_at(path: &Path) -> Result<Option<PersistedDaemonState>, ConfigError> {
    if !path.exists() {
        return Ok(None);
    }

    let content = std::fs::read_to_string(path).map_err(|error| {
        ConfigError::LoadFailed(format!("failed to read daemon config: {error}"))
    })?;
    let state = toml::from_str::<PersistedDaemonIdentity>(&content)
        .map_err(|error| {
            // Parser messages and source excerpts can both contain credentials.
            let location = error
                .span()
                .map(|span| format!(" at byte {}", span.start))
                .unwrap_or_default();
            ConfigError::LoadFailed(format!("failed to parse daemon config{location}"))
        })?
        .into_state()?;
    let endpoint = match &state {
        PersistedDaemonState::Active(identity) => &identity.endpoint,
        PersistedDaemonState::Retired(identity) | PersistedDaemonState::Legacy(identity) => {
            &identity.endpoint
        }
    };
    let endpoint = url::Url::parse(endpoint)
        .map_err(|error| ConfigError::LoadFailed(format!("invalid daemon endpoint: {error}")))?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || !crate::phoenix::endpoint_allows_cleartext(&endpoint)
    {
        return Err(ConfigError::LoadFailed(
            "daemon endpoint must use HTTPS, except for loopback HTTP".to_string(),
        ));
    }
    Ok(Some(state))
}

/// Owns the enrollment transaction, including the remote one-time exchange.
/// The persistent lock file must not be removed: all writers lock the same inode.
/// Its parent is the user's trusted, owner-only configuration directory.
pub struct DaemonEnrollmentStorage {
    path: PathBuf,
    previous: Option<EnrolledDaemon>,
    replace_existing: bool,
    lock: std::fs::File,
}

impl Drop for DaemonEnrollmentStorage {
    fn drop(&mut self) {
        // Explicit unlock also releases the lock if a concurrent fork inherited
        // a descriptor before exec. File drop alone can leave that copy locked.
        let _ = self.lock.unlock();
    }
}

impl DaemonEnrollmentStorage {
    pub fn begin(replace_existing: bool) -> Result<Self, ConfigError> {
        Self::begin_at(&daemon_config_path()?, replace_existing)
    }

    pub(crate) fn begin_at(path: &Path, replace_existing: bool) -> Result<Self, ConfigError> {
        let parent = path.parent().ok_or_else(|| {
            ConfigError::PersistFailed("daemon config has no parent directory".to_string())
        })?;
        std::fs::create_dir_all(parent).map_err(|error| {
            ConfigError::PersistFailed(format!("create config directory: {error}"))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).map_err(
                |error| ConfigError::PersistFailed(format!("protect config directory: {error}")),
            )?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(parent.join("daemon.lock")).map_err(|error| {
            ConfigError::PersistFailed(format!("open enrollment lock: {error}"))
        })?;
        lock.try_lock().map_err(|error| {
            ConfigError::PersistFailed(format!(
                "cannot lock enrollment; another enrollment may be running: {error}"
            ))
        })?;
        let mut storage = Self {
            path: path.to_owned(),
            previous: None,
            replace_existing,
            lock,
        };

        storage.previous = load_daemon_state_at(path)?.map(PersistedDaemonState::into_daemon);
        match &storage.previous {
            Some(previous) if !replace_existing => Err(ConfigError::AlreadyEnrolled {
                daemon_id: previous.daemon_id.clone(),
            }),
            _ => Ok(storage),
        }
    }

    /// The daemon this enrollment replaces.
    pub fn previous(&self) -> Option<&EnrolledDaemon> {
        self.previous.as_ref()
    }

    pub fn save(self, identity: &DaemonIdentity) -> Result<(), ConfigError> {
        write_daemon_identity(&self.path, identity, self.replace_existing)
    }

    fn retire(self, daemon_id: &str) -> Result<(), ConfigError> {
        let previous = self.previous.as_ref().ok_or_else(|| {
            ConfigError::Missing("daemon identity disappeared before retirement".to_string())
        })?;
        if previous.daemon_id != daemon_id {
            return Err(ConfigError::IdentityMismatch {
                existing_id: previous.daemon_id.clone(),
            });
        }
        write_retired_daemon_identity(&self.path, &previous.endpoint, daemon_id)
    }
}

pub fn save_daemon_identity(
    identity: &DaemonIdentity,
    replace_existing: bool,
) -> Result<(), ConfigError> {
    DaemonEnrollmentStorage::begin(replace_existing)?.save(identity)
}

/// Remove the reconnect credential while leaving a retired marker in place.
///
/// The marker prevents startup from treating the missing identity as permission
/// to use the account token. The enrollment lock file is deliberately retained
/// so a later explicit re-enrollment uses the same synchronization boundary.
pub fn retire_daemon_identity(daemon_id: &str) -> Result<(), ConfigError> {
    DaemonEnrollmentStorage::begin(true)?.retire(daemon_id)
}

/// Replace `previous` with its renewed successor in `daemon.toml`.
///
/// Uses the enrollment lock and the same atomic write as enrollment. A file
/// that no longer holds `previous` (for example after a concurrent
/// `vtb-daemon enroll --replace-existing`) is left untouched.
pub fn persist_renewed_credential(
    previous: &DaemonIdentity,
    renewed: &DaemonIdentity,
) -> Result<(), ConfigError> {
    persist_renewed_credential_at(&daemon_config_path()?, previous, renewed)
}

pub(crate) fn persist_renewed_credential_at(
    path: &Path,
    previous: &DaemonIdentity,
    renewed: &DaemonIdentity,
) -> Result<(), ConfigError> {
    let storage = DaemonEnrollmentStorage::begin_at(path, true)?;
    match load_daemon_state_at(path)? {
        Some(PersistedDaemonState::Active(current)) if current == *previous => {
            storage.save(renewed)
        }
        _ => Err(ConfigError::CredentialChanged),
    }
}

#[cfg(test)]
pub(crate) fn save_daemon_identity_for_test(path: &Path, identity: &DaemonIdentity) {
    save_daemon_identity_at(path, identity, true).expect("save test daemon identity");
}

#[cfg(test)]
pub(crate) fn load_daemon_identity_for_test(path: &Path) -> DaemonIdentity {
    load_daemon_identity_at(path)
        .expect("load test daemon identity")
        .expect("test daemon identity exists")
}

#[cfg(test)]
fn save_daemon_identity_at(
    path: &Path,
    identity: &DaemonIdentity,
    replace_existing: bool,
) -> Result<(), ConfigError> {
    DaemonEnrollmentStorage::begin_at(path, replace_existing)?.save(identity)
}

fn write_daemon_identity(
    path: &Path,
    identity: &DaemonIdentity,
    replace_existing: bool,
) -> Result<(), ConfigError> {
    write_daemon_config(
        path,
        &PersistedDaemonIdentity::from(identity),
        replace_existing,
    )
}

fn write_retired_daemon_identity(
    path: &Path,
    endpoint: &str,
    daemon_id: &str,
) -> Result<(), ConfigError> {
    write_daemon_config(
        path,
        &PersistedDaemonIdentity {
            endpoint: endpoint.to_string(),
            daemon_id: daemon_id.to_string(),
            access_token: None,
            legacy_reconnect: None,
            refresh_token: None,
            refresh_token_expires_at: None,
            access_token_expires_at: None,
            retired: true,
        },
        true,
    )
}

fn write_daemon_config(
    path: &Path,
    persisted: &PersistedDaemonIdentity,
    replace_existing: bool,
) -> Result<(), ConfigError> {
    let parent = path.parent().ok_or_else(|| {
        ConfigError::PersistFailed("daemon config has no parent directory".to_string())
    })?;
    let content = toml::to_string_pretty(persisted)
        .map_err(|error| ConfigError::PersistFailed(format!("serialize daemon config: {error}")))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|error| {
        ConfigError::PersistFailed(format!("create temporary daemon config: {error}"))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|error| {
                ConfigError::PersistFailed(format!("protect temporary daemon config: {error}"))
            })?;
    }
    temp.write_all(content.as_bytes())
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|error| ConfigError::PersistFailed(format!("write daemon config: {error}")))?;
    let activated = if replace_existing {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    };
    activated.map_err(|error| {
        ConfigError::PersistFailed(format!("activate daemon config: {}", error.error))
    })?;
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| {
            ConfigError::PersistFailed(format!(
                "daemon config activated but directory sync failed: {error}"
            ))
        })?;
    Ok(())
}

impl ResolvedConfig {
    pub fn load() -> Result<Self, ConfigError> {
        let config = load_config_file().map_err(|e| ConfigError::LoadFailed(e.to_string()))?;
        let identity = load_daemon_identity()?;
        Self::from_config_file_and_identity(&config, identity)
    }

    pub fn from_config_file(config: &VertebraeConfigFile) -> Result<Self, ConfigError> {
        Self::from_config_file_and_identity(config, None)
    }

    pub fn from_config_file_and_identity(
        config: &VertebraeConfigFile,
        daemon_identity: Option<DaemonIdentity>,
    ) -> Result<Self, ConfigError> {
        if daemon_identity.is_none() && config.sacrum.token.is_none() {
            return Err(ConfigError::Missing(
                "API token not found. Set [sacrum].token in ~/.config/vertebrae/config.toml or enroll this daemon"
                    .to_string(),
            ));
        }

        let sacrum_url = daemon_identity
            .as_ref()
            .map(|identity| identity.endpoint.clone())
            .unwrap_or_else(|| config.sacrum.url.clone());

        Ok(ResolvedConfig {
            sacrum_url,
            api_token: config.sacrum.token.clone(),
            typesafe_api_key: config.typesafe.api_key.clone(),
            typesafe_api_key_secret: config.typesafe.api_key_secret.clone(),
            typesafe_url: config.typesafe.url.clone(),
            provider_profiles: config.providers.clone(),
            daemon_identity,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tempfile::tempdir;
    use vertebrae_sacrum_client::{GlobalSacrumSection, ProjectSection};

    fn config(token: Option<&str>) -> VertebraeConfigFile {
        VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "https://sacrum.example.com".to_string(),
                token: token.map(str::to_string),
            },
            legacy_projects: BTreeMap::from([(
                "vertebrae".to_string(),
                ProjectSection {
                    id: "proj-1".to_string(),
                    path: "/home/user/vertebrae".to_string(),
                },
            )]),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        }
    }

    #[test]
    fn a_projects_slug_is_its_key_in_the_registry() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(
            &config,
            "[projects.atlas]\nid = \"p1\"\npath = \"/code/work\"\n",
        )
        .unwrap();
        let registry = ProjectRegistry::in_data_dir(dir.path()).with_config(&config);

        let [project] = load_projects(&registry).unwrap().try_into().unwrap();
        assert_eq!(project.slug, "atlas");
        assert_eq!(project.project_id, "p1");
        assert_eq!(project.path, "/code/work");
    }

    fn identity(id: &str, token: &str) -> DaemonIdentity {
        DaemonIdentity {
            endpoint: "https://sacrum.example.com/base".to_string(),
            daemon_id: id.to_string(),
            access_token: token.to_string(),
            refresh_token: token.to_string(),
            refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30))
                .to_rfc3339(),
            access_token_expires_at: "2026-09-07T12:00:00Z".to_string(),
        }
    }

    #[test]
    fn legacy_credentials_are_rejected_but_explicit_reenrollment_can_replace_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        std::fs::write(&path, "endpoint = \"https://sacrum.example.test\"\ndaemon_id = \"daemon-1\"\nreconnect_token = \"old-secret\"\nexpires_at = \"2099-01-01T00:00:00Z\"\n").unwrap();
        assert!(matches!(
            load_daemon_identity_at(&path),
            Err(ConfigError::LegacyCredentials)
        ));
        assert!(matches!(
            DaemonEnrollmentStorage::begin_at(&path, false),
            Err(ConfigError::AlreadyEnrolled { .. })
        ));
        let next = identity("daemon-1", "new-secret");
        DaemonEnrollmentStorage::begin_at(&path, true)
            .unwrap()
            .save(&next)
            .unwrap();
        assert_eq!(load_daemon_identity_at(&path).unwrap(), Some(next));
        assert!(
            !std::fs::read_to_string(path)
                .unwrap()
                .contains("old-secret")
        );
    }

    #[test]
    fn enrollment_status_reports_each_state_without_secrets() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        assert_eq!(
            enrollment_status_at(&path).unwrap(),
            EnrollmentStatus::NotEnrolled
        );

        let enrolled = identity("daemon-1", "status-secret");
        save_daemon_identity_at(&path, &enrolled, false).unwrap();
        let status = enrollment_status_at(&path).unwrap();
        assert_eq!(
            status,
            EnrollmentStatus::Enrolled {
                daemon_id: "daemon-1".to_string(),
                endpoint: enrolled.endpoint.clone(),
            }
        );
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains(r#""state":"enrolled""#));
        assert!(!json.contains("status-secret"));

        DaemonEnrollmentStorage::begin_at(&path, true)
            .unwrap()
            .retire("daemon-1")
            .unwrap();
        assert_eq!(
            enrollment_status_at(&path).unwrap(),
            EnrollmentStatus::Retired {
                daemon_id: "daemon-1".to_string(),
                endpoint: enrolled.endpoint,
            }
        );
    }

    #[test]
    fn enrollment_status_flags_legacy_credentials() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        std::fs::write(&path, "endpoint = \"https://sacrum.example.test\"\ndaemon_id = \"daemon-1\"\nreconnect_token = \"old-secret\"\nexpires_at = \"2099-01-01T00:00:00Z\"\n").unwrap();

        assert_eq!(
            enrollment_status_at(&path).unwrap(),
            EnrollmentStatus::Legacy {
                daemon_id: "daemon-1".to_string(),
                endpoint: "https://sacrum.example.test".to_string(),
            }
        );
    }

    #[test]
    fn standalone_identity_does_not_require_account_token() {
        let resolved = ResolvedConfig::from_config_file_and_identity(
            &config(None),
            Some(identity("daemon-1", "secret")),
        )
        .unwrap();
        assert_eq!(resolved.api_token, None);
        assert_eq!(resolved.sacrum_url, "https://sacrum.example.com/base");
    }

    #[test]
    fn missing_authentication_is_rejected() {
        let error = ResolvedConfig::from_config_file(&config(None)).unwrap_err();
        assert!(error.to_string().contains("enroll this daemon"));
    }

    #[test]
    fn identity_debug_redacts_access_token() {
        let identity = identity("daemon-1", "do-not-log");
        let debug = format!("{identity:?}");
        assert!(!debug.contains("do-not-log"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn resolved_config_keeps_typesafe_key_daemon_side_and_redacts_debug() {
        let mut config = config(Some("account-token"));
        config.typesafe.api_key = Some("typesafe-config-secret".into());
        config.typesafe.api_key_secret = Some("11111111-1111-4111-8111-111111111111".into());
        config.typesafe.url =
            Some("https://config-user:typesafe-url-secret@example.test/v1/systemone".into());

        config.providers.insert(
            ProviderId::new("openrouter").unwrap(),
            ProviderProfile {
                api_key: Some("provider-config-secret".into()),
                models: vec!["kimi-k2".into()],
                ..ProviderProfile::new(vertebrae_core::StepHarness::Claude)
            },
        );

        let resolved = ResolvedConfig::from_config_file(&config).unwrap();
        assert_eq!(resolved.provider_profiles, config.providers);
        assert_eq!(
            resolved.typesafe_api_key_secret,
            config.typesafe.api_key_secret
        );
        assert_eq!(
            resolved.typesafe_api_key.as_deref(),
            Some("typesafe-config-secret")
        );
        assert_eq!(
            resolved.typesafe_url.as_deref(),
            Some("https://config-user:typesafe-url-secret@example.test/v1/systemone")
        );
        let debug = format!("{resolved:?}");
        assert!(!debug.contains("typesafe-config-secret"));
        assert!(!debug.contains("typesafe-url-secret"));
        assert!(!debug.contains("provider-config-secret"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn identity_write_is_atomic_protected_and_duplicate_safe() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested").join("daemon.toml");
        let first = identity("daemon-1", "first-secret");
        save_daemon_identity_at(&path, &first, false).unwrap();
        assert_eq!(load_daemon_identity_at(&path).unwrap(), Some(first.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let duplicate =
            save_daemon_identity_at(&path, &identity("daemon-1", "second-secret"), false)
                .unwrap_err();
        assert!(matches!(duplicate, ConfigError::AlreadyEnrolled { .. }));
        save_daemon_identity_at(&path, &identity("daemon-1", "second-secret"), true).unwrap();
        assert_eq!(
            load_daemon_identity_at(&path)
                .unwrap()
                .unwrap()
                .access_token,
            "second-secret"
        );
    }

    #[test]
    fn replace_existing_allows_replacing_active_or_retired_different_daemon_id() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        save_daemon_identity_at(&path, &identity("daemon-1", "secret"), false).unwrap();

        // Replacing an active identity with a different daemon_id succeeds.
        let replacement = identity("daemon-2", "other");
        save_daemon_identity_at(&path, &replacement, true).unwrap();
        assert_eq!(load_daemon_identity_at(&path).unwrap(), Some(replacement));

        // Retiring daemon-2 and replacing with daemon-3 also succeeds.
        DaemonEnrollmentStorage::begin_at(&path, true)
            .unwrap()
            .retire("daemon-2")
            .unwrap();
        assert!(matches!(
            load_daemon_identity_at(&path),
            Err(ConfigError::Retired)
        ));

        let replacement_after_retire = identity("daemon-3", "fresh");
        save_daemon_identity_at(&path, &replacement_after_retire, true).unwrap();
        assert_eq!(
            load_daemon_identity_at(&path).unwrap(),
            Some(replacement_after_retire)
        );
    }

    #[test]
    fn corrupt_identity_is_not_replaced() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        std::fs::write(&path, "not = [valid").unwrap();
        let error =
            save_daemon_identity_at(&path, &identity("daemon-1", "secret"), true).unwrap_err();
        assert!(error.to_string().contains("failed to parse daemon config"));
    }

    #[test]
    fn retirement_removes_credential_preserves_lock_and_allows_reenrollment() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        let original = identity("daemon-1", "retired-secret");
        save_daemon_identity_at(&path, &original, false).unwrap();
        let lock_path = dir.path().join("daemon.lock");
        assert!(lock_path.exists());

        DaemonEnrollmentStorage::begin_at(&path, true)
            .unwrap()
            .retire(&original.daemon_id)
            .unwrap();

        let retired = std::fs::read_to_string(&path).unwrap();
        assert!(retired.contains("retired = true"));
        assert!(!retired.contains("access_token"));
        assert!(matches!(
            load_daemon_identity_at(&path),
            Err(ConfigError::Retired)
        ));
        assert!(lock_path.exists());

        let replacement = identity("daemon-1", "fresh-secret");
        save_daemon_identity_at(&path, &replacement, true).unwrap();
        assert_eq!(load_daemon_identity_at(&path).unwrap(), Some(replacement));
        let reenrolled = std::fs::read_to_string(&path).unwrap();
        assert!(!reenrolled.contains("retired = true"));
        assert!(reenrolled.contains("access_token"));
        assert!(lock_path.exists());
    }

    #[test]
    fn malformed_secret_diagnostics_never_echo_input() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        for content in [
            "access_token = \"PRIVATE-CREDENTIAL\" trailing",
            "access_token = [\"PRIVATE-CREDENTIAL\"]",
        ] {
            std::fs::write(&path, content).unwrap();
            let error = load_daemon_identity_at(&path).unwrap_err();
            assert!(!format!("{error:?}: {error}").contains("PRIVATE-CREDENTIAL"));
            assert!(error.to_string().contains("failed to parse daemon config"));
        }
    }

    #[test]
    fn enrollment_lock_covers_exchange_and_is_released_on_failure() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        let transaction = DaemonEnrollmentStorage::begin_at(&path, false).unwrap();
        let other_path = path.clone();
        let competing = std::thread::spawn(move || {
            save_daemon_identity_at(&other_path, &identity("daemon-2", "other"), false)
        })
        .join()
        .unwrap();
        assert!(competing.is_err());
        assert!(!path.exists(), "neither exchange has committed");
        drop(transaction); // Exchange failed: permit a later explicit retry.
        save_daemon_identity_at(&path, &identity("daemon-2", "other"), false).unwrap();
    }

    #[test]
    fn concurrent_first_enrollments_cannot_replace_each_other() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let writers: Vec<_> = ["daemon-1", "daemon-2"]
            .into_iter()
            .map(|id| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    (
                        id,
                        save_daemon_identity_at(&path, &identity(id, "secret"), false),
                    )
                })
            })
            .collect();
        let results: Vec<_> = writers
            .into_iter()
            .map(|writer| writer.join().unwrap())
            .collect();
        let winners: Vec<_> = results
            .iter()
            .filter(|(_, result)| result.is_ok())
            .collect();
        assert_eq!(winners.len(), 1);
        assert_eq!(
            load_daemon_identity_at(&path).unwrap().unwrap().daemon_id,
            winners[0].0
        );
    }

    #[test]
    fn renewal_replaces_only_the_credential_it_renewed() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        let original = identity("daemon-1", "original-secret");
        save_daemon_identity_at(&path, &original, false).unwrap();
        let renewed = DaemonIdentity {
            access_token: "renewed-secret".to_string(),
            refresh_token: "renewed-secret".to_string(),
            refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30))
                .to_rfc3339(),
            access_token_expires_at: "2026-10-07T12:00:00Z".to_string(),
            ..original.clone()
        };
        persist_renewed_credential_at(&path, &original, &renewed).unwrap();
        assert_eq!(
            load_daemon_identity_at(&path).unwrap(),
            Some(renewed.clone())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // A stale renewal must not overwrite a newer enrollment.
        let stale = DaemonIdentity {
            access_token: "stale-secret".to_string(),
            refresh_token: "stale-secret".to_string(),
            refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30))
                .to_rfc3339(),
            ..original.clone()
        };
        assert!(matches!(
            persist_renewed_credential_at(&path, &original, &stale),
            Err(ConfigError::CredentialChanged)
        ));
        assert_eq!(load_daemon_identity_at(&path).unwrap(), Some(renewed));
    }

    #[test]
    fn failed_renewal_write_leaves_the_previous_config_intact() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("daemon.toml");
        let original = identity("daemon-1", "original-secret");
        save_daemon_identity_at(&path, &original, false).unwrap();
        let renewed = DaemonIdentity {
            access_token: "renewed-secret".to_string(),
            refresh_token: "renewed-secret".to_string(),
            refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30))
                .to_rfc3339(),
            ..original.clone()
        };
        // An in-progress enrollment holds the lock: renewal fails before writing.
        let held = DaemonEnrollmentStorage::begin_at(&path, true).unwrap();
        assert!(persist_renewed_credential_at(&path, &original, &renewed).is_err());
        drop(held);
        assert_eq!(
            load_daemon_identity_at(&path).unwrap(),
            Some(original.clone())
        );
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "daemon.toml" && name != "daemon.lock")
            .collect();
        assert!(
            leftovers.is_empty(),
            "no partial files remain: {leftovers:?}"
        );
        persist_renewed_credential_at(&path, &original, &renewed).unwrap();
        assert_eq!(load_daemon_identity_at(&path).unwrap(), Some(renewed));
    }
}
