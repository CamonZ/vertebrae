//! Configuration for Sacrum client
//!
//! Loads configuration from ~/.config/vertebrae/config.toml (global config).
//!
//! Configuration resolution:
//! - `[sacrum].token` in config file for API token
//! - `[sacrum].url` in config file for base URL (default: https://vertebrae.dev)
//! - The project comes from the registry in the daemon's database, matched by CWD
//!   longest-prefix. `[projects.<name>]` entries are only where it was kept before.
//! - `[providers.<id>]` custom provider profiles used by steps and local chat

use crate::capability_checks::CapabilityChecks;
use crate::error::{SacrumClientError, SacrumClientResult};
use crate::resources::ResourceLimits;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use vertebrae_core::{ProviderId, ProviderProfile};

/// Configuration for Sacrum client
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SacrumConfig {
    /// Base URL for Sacrum API (e.g., https://vertebrae.dev)
    pub base_url: String,
    /// API authentication token
    pub api_token: String,
    /// Project ID in Sacrum
    pub project_id: String,
}

/// Top-level config file structure for ~/.config/vertebrae/config.toml
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct VertebraeConfigFile {
    /// Optional decision role; does not affect ordinary chat or workflow models.
    #[serde(
        default,
        skip_serializing_if = "vertebrae_core::DecisionModelConfig::is_default"
    )]
    pub decision_model: vertebrae_core::DecisionModelConfig,
    /// Revision of the loaded file, used to reject stale configuration writes.
    #[serde(skip)]
    pub source_revision: Option<String>,
    /// Global sacrum defaults
    #[serde(default)]
    pub sacrum: GlobalSacrumSection,
    /// Checkouts registered before the daemon's database held them. Only
    /// `vertebrae-project-registry` reads or writes these.
    #[serde(
        default,
        rename = "projects",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub legacy_projects: Projects,
    /// Optional server-owned provider configuration.
    #[serde(default, skip_serializing_if = "TypeSafeSection::is_default")]
    pub typesafe: TypeSafeSection,
    /// Per-machine custom providers keyed by provider ID. Built-in providers
    /// (anthropic, openai, typesafe) need no entry. ACP requires a named
    /// profile. Profile Debug output
    /// redacts credentials.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<ProviderId, ProviderProfile>,
    #[serde(default, skip_serializing_if = "ObservabilityConfig::is_default")]
    pub observability: ObservabilityConfig,
    /// The most that Sacrum's work may reserve on this machine.
    #[serde(default, skip_serializing_if = "ResourceLimits::is_default")]
    pub resource_limits: ResourceLimits,
    /// How to check tools and services that the daemon does not know.
    #[serde(default, skip_serializing_if = "CapabilityChecks::is_empty")]
    pub capability_checks: CapabilityChecks,
}
impl VertebraeConfigFile {
    pub fn acp_agents(&self) -> impl Iterator<Item = (&ProviderId, &ProviderProfile)> {
        self.providers
            .iter()
            .filter(|(_, profile)| profile.harness == vertebrae_core::StepHarness::Acp)
    }
}

#[derive(Deserialize)]
struct LegacyAcpAgent {
    name: Option<String>,
    executable: PathBuf,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Deserialize)]
struct ConfigWithLegacyAcp {
    #[serde(flatten)]
    config: VertebraeConfigFile,
    #[serde(default)]
    local_chat_acp_agents: BTreeMap<ProviderId, LegacyAcpAgent>,
}

/// TypeSafe provider settings shared with the daemon at startup.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TypeSafeSection {
    /// Server-side API credential. Its Debug representation is always redacted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// UUID reference to an API key in the local OS credential store.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_secret: Option<String>,
    /// Full System One endpoint URL. Its Debug representation is always redacted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl TypeSafeSection {
    fn is_default(&self) -> bool {
        self.api_key.is_none() && self.api_key_secret.is_none() && self.url.is_none()
    }
}

impl fmt::Debug for TypeSafeSection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TypeSafeSection")
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("url", &self.url.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ObservabilityConfig {
    pub enabled: bool,
    pub endpoint: String,
    pub protocol: ObservabilityProtocol,
    pub signals: Vec<ObservabilitySignal>,
    pub subsystems: Vec<ObservabilitySubsystem>,
    pub level: ObservabilityLevel,
    pub capture_message_content: bool,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: "http://localhost:4318".to_string(),
            protocol: ObservabilityProtocol::HttpProtobuf,
            signals: Vec::new(),
            subsystems: Vec::new(),
            level: ObservabilityLevel::Info,
            capture_message_content: false,
        }
    }
}

impl ObservabilityConfig {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObservabilityProtocol {
    #[serde(rename = "http/protobuf")]
    HttpProtobuf,
    Grpc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservabilitySignal {
    Traces,
    Metrics,
    Logs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservabilitySubsystem {
    LocalChat,
    ClaudeCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservabilityLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// Global sacrum settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSacrumSection {
    /// Default Sacrum API URL
    #[serde(default = "default_url")]
    pub url: String,
    /// API token for authentication
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl Default for GlobalSacrumSection {
    fn default() -> Self {
        Self {
            url: default_url(),
            token: None,
        }
    }
}

/// The projects with a checkout on this machine, by slug.
pub type Projects = BTreeMap<String, ProjectSection>;

/// A project's checkout on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSection {
    /// Sacrum project ID (UUID)
    #[serde(alias = "project_id")]
    pub id: String,
    /// Git root path for the project
    #[serde(default)]
    pub path: String,
}

fn default_url() -> String {
    "https://vertebrae.dev".to_string()
}

impl SacrumConfig {
    /// Load configuration by matching CWD against the paths of `projects`.
    ///
    /// 1. Reads ~/.config/vertebrae/config.toml
    /// 2. Applies env var overrides (`VTB_URL`, `VTB_TOKEN`, `VTB_PROJECT_ID`)
    /// 3. Extracts token from env or config (error if neither is set)
    /// 4. If `VTB_PROJECT_ID` is set, uses it directly; otherwise resolves via CWD
    /// 5. Returns `SacrumConfig { base_url, api_token, project_id }`
    pub fn load(
        projects: impl FnOnce() -> SacrumClientResult<Projects>,
    ) -> SacrumClientResult<Self> {
        let config = load_config_file()?;
        Self::load_from_config(config, projects)
    }

    /// Build a SacrumConfig from a parsed config file, applying env var overrides.
    ///
    /// Env var precedence (highest wins):
    /// - `VTB_URL` overrides `[sacrum].url`
    /// - `VTB_TOKEN` overrides `[sacrum].token`
    /// - `VTB_PROJECT_ID` overrides CWD-based project resolution entirely
    fn load_from_config(
        config: VertebraeConfigFile,
        projects: impl FnOnce() -> SacrumClientResult<Projects>,
    ) -> SacrumClientResult<Self> {
        let base_url = resolve_base_url(&config.sacrum.url);

        let api_token = std::env::var("VTB_TOKEN")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| config.sacrum.token.clone())
            .ok_or_else(|| {
                SacrumClientError::ConfigError(
                    "No API token found. Set VTB_TOKEN env var or [sacrum].token in ~/.config/vertebrae/config.toml"
                        .to_string(),
                )
            })?;

        let project_id = match std::env::var("VTB_PROJECT_ID")
            .ok()
            .filter(|v| !v.is_empty())
        {
            Some(id) => id,
            None => {
                let cwd = resolve_project_root()?;
                find_project_by_path(&projects()?, &cwd)?.1.id.clone()
            }
        };

        Ok(SacrumConfig {
            base_url,
            api_token,
            project_id,
        })
    }

    /// The configured account's connection to one project.
    pub fn load_for_project(project_id: &str) -> SacrumClientResult<Self> {
        Self::project_from_config(&load_config_file()?, project_id)
    }

    fn project_from_config(
        config: &VertebraeConfigFile,
        project_id: &str,
    ) -> SacrumClientResult<Self> {
        let mut connection = Self::account_from_config(config)?;
        connection.project_id = project_id.to_string();
        Ok(connection)
    }

    /// Credentials for account-wide GUI subscriptions before a project is selected.
    pub fn load_account() -> SacrumClientResult<Self> {
        Self::account_from_config(&load_config_file()?)
    }

    fn account_from_config(config: &VertebraeConfigFile) -> SacrumClientResult<Self> {
        let base_url = resolve_base_url(&config.sacrum.url);

        let api_token = config.sacrum.token.clone().ok_or_else(|| {
            SacrumClientError::ConfigError(
                "No API token found. Set [sacrum].token in ~/.config/vertebrae/config.toml"
                    .to_string(),
            )
        })?;

        Ok(Self::new(base_url, api_token, String::new()))
    }

    /// Create a new SacrumConfig with explicit values (useful for testing)
    pub fn new(base_url: String, api_token: String, project_id: String) -> Self {
        SacrumConfig {
            base_url,
            api_token,
            project_id,
        }
    }
}

/// Resolve the place in the main checkout that the current working directory
/// stands for, so that projects in a directory of a repository, and folders
/// around several repositories, are found from all worktrees.
///
/// Worktree paths do not prefix the main repo path, so configured project paths
/// would never match. `git rev-parse --git-common-dir` returns the main repo's
/// `.git` directory even from a worktree; stripping `/.git` yields the main root,
/// and the place within the worktree is the same there.
/// Non-colocated JJ workspaces usually do not expose Git metadata to the working
/// copy, but they can still live under an unrelated ancestor Git repository.
/// In that case Git succeeds with the wrong root, so use JJ's `default`
/// workspace root when it identifies a workspace nested below the Git root.
/// Falls back to the input `cwd` when not in a repo or VCS tools are unavailable.
fn resolve_project_root_at(cwd: &Path) -> PathBuf {
    let git_root = resolve_git_project_root_at(cwd);
    let jj_root = resolve_jj_project_root_at(cwd);

    match (git_root, jj_root) {
        (Some(git_root), Some(jj_root)) if should_prefer_jj_root(&git_root, &jj_root) => jj_root,
        (Some(git_root), _) => git_root.join(git_prefix_at(cwd)),
        (None, Some(jj_root)) => jj_root,
        (None, None) => cwd.to_path_buf(),
    }
}

/// Where `cwd` is inside its worktree. Empty at the root of one.
fn git_prefix_at(cwd: &Path) -> PathBuf {
    git_stdout_at(cwd, &["rev-parse", "--show-prefix"])
        .and_then(|prefix| String::from_utf8(prefix).ok())
        .map(|prefix| PathBuf::from(prefix.trim_end_matches(['\n', '/'])))
        .unwrap_or_default()
}

fn should_prefer_jj_root(git_root: &Path, jj_root: &Path) -> bool {
    jj_root != git_root && jj_root.starts_with(git_root)
}

fn git_stdout_at(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(args).current_dir(cwd);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let out = cmd.output().ok()?;
    out.status.success().then_some(out.stdout)
}

fn resolve_git_project_root_at(cwd: &Path) -> Option<PathBuf> {
    let common_dir = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let git_dir = path_from_command_stdout(&git_stdout_at(cwd, &common_dir)?)?;
    let root = if git_dir.file_name() == Some(std::ffi::OsStr::new(".git")) {
        git_dir.parent().map(Path::to_path_buf).unwrap_or(git_dir)
    } else {
        git_dir
    };
    Some(root.canonicalize().unwrap_or(root))
}

fn resolve_jj_project_root_at(cwd: &Path) -> Option<PathBuf> {
    let out = std::process::Command::new("jj")
        .args([
            "workspace",
            "root",
            "--name",
            "default",
            "--ignore-working-copy",
        ])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    path_from_command_stdout(&out.stdout)
}

fn path_from_command_stdout(stdout: &[u8]) -> Option<PathBuf> {
    let raw = String::from_utf8_lossy(stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let root = PathBuf::from(raw);
    Some(root.canonicalize().unwrap_or(root))
}

/// Resolve the base URL using `VTB_URL` env var precedence.
///
/// When `VTB_URL` is set and non-empty it wins; otherwise the provided
/// config-file value is returned.
fn resolve_base_url(config_url: &str) -> String {
    std::env::var("VTB_URL")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| config_url.to_string())
}

fn resolve_project_root() -> SacrumClientResult<PathBuf> {
    let cwd = std::env::current_dir().map_err(|e| {
        SacrumClientError::ConfigError(format!("Failed to get current directory: {}", e))
    })?;
    Ok(resolve_project_root_at(&cwd))
}

/// Find the project whose path is the longest prefix of the given directory.
fn find_project_by_path<'a>(
    projects: &'a Projects,
    cwd: &std::path::Path,
) -> SacrumClientResult<(&'a str, &'a ProjectSection)> {
    let mut best_match: Option<(&str, &ProjectSection, usize)> = None;

    for (name, section) in projects {
        let project_path = std::path::Path::new(&section.path);
        let project_path = project_path
            .canonicalize()
            .unwrap_or_else(|_| project_path.to_path_buf());

        if cwd.starts_with(&project_path) {
            let depth = project_path.components().count();
            if best_match.as_ref().is_none_or(|(_, _, d)| depth > *d) {
                best_match = Some((name, section, depth));
            }
        }
    }

    best_match
        .map(|(name, section, _)| (name, section))
        .ok_or_else(|| {
            SacrumClientError::ConfigError(
                "No vertebrae project found for the current directory.\n\
             Run `vtb init` to register this project, or check `vtb checkout list`"
                    .to_string(),
            )
        })
}

/// Returns the path to ~/.config/vertebrae/config.toml
pub fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("vertebrae").join("config.toml"))
}

/// Load and parse the global config file. Returns Default if file is missing.
pub fn load_config_file() -> SacrumClientResult<VertebraeConfigFile> {
    let path = config_path().ok_or_else(|| {
        SacrumClientError::ConfigError("Could not determine config directory".to_string())
    })?;

    if !path.exists() {
        return parse_config("");
    }

    let content = std::fs::read_to_string(&path).map_err(|e| {
        SacrumClientError::ConfigError(format!(
            "Failed to read config file at {}: {}",
            path.display(),
            e
        ))
    })?;

    parse_config(&content)
}

/// Read an application-selected config path without credential access. Atomic
/// file replacement makes this sufficient for catalog/telemetry metadata.
pub fn load_config_file_at(path: &Path) -> SacrumClientResult<VertebraeConfigFile> {
    parse_config(&read_config_text(path)?)
}

/// A coherent config read. Keep this guard alive while resolving referenced
/// credentials, so a cooperating save cannot retire a key mid-read. Never
/// attempt a config write while holding this guard.
pub struct ConfigReadGuard {
    config: VertebraeConfigFile,
    _lock: std::fs::File,
}

impl ConfigReadGuard {
    pub fn config(&self) -> &VertebraeConfigFile {
        &self.config
    }
}

impl Drop for ConfigReadGuard {
    fn drop(&mut self) {
        // The guard owns the lock lifetime. A descriptor inherited by a
        // concurrently spawned child must not extend credential capture.
        let _ = fs2::FileExt::unlock(&self._lock);
    }
}

/// Internal application paths only; no frontend-supplied filesystem authority.
pub fn lock_config_snapshot_at(path: &Path) -> SacrumClientResult<ConfigReadGuard> {
    use fs2::FileExt;
    let lock = open_config_lock(path)?;
    FileExt::lock_shared(&lock).map_err(|_| config_error("Could not lock configuration"))?;
    let config = parse_config(&read_config_text(path)?)?;
    Ok(ConfigReadGuard {
        config,
        _lock: lock,
    })
}

fn open_config_lock(path: &Path) -> SacrumClientResult<std::fs::File> {
    let parent = path
        .parent()
        .ok_or_else(|| config_error("Invalid config path"))?;
    std::fs::create_dir_all(parent)
        .map_err(|_| config_error("Could not create config directory"))?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(parent.join("config.lock"))
        .map_err(|_| config_error("Could not open configuration lock"))
}

fn parse_config(content: &str) -> SacrumClientResult<VertebraeConfigFile> {
    let ConfigWithLegacyAcp { mut config, local_chat_acp_agents } = toml::from_str(content).map_err(|_| {
        SacrumClientError::ConfigError("Configuration is not valid TOML or contains invalid settings. Fix the file before saving.".into())
    })?;
    for (id, agent) in local_chat_acp_agents {
        config
            .providers
            .entry(id)
            .or_insert_with(|| ProviderProfile {
                name: agent.name,
                executable: Some(agent.executable),
                args: agent.args,
                ..ProviderProfile::new(vertebrae_core::StepHarness::Acp)
            });
    }
    config.source_revision = Some(config_revision(content));
    Ok(config)
}

/// Opaque revision; never exposes configuration contents.
pub fn config_revision(content: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

/// Serialize known changes while retaining comments and unknown settings.
/// All application writers share an advisory lock in the trusted user config
/// directory. Revisions reject stale read/modify/write cycles. Non-cooperating
/// external editors are detected before activation, but cannot honor our lock.
pub fn save_config_file(config: &VertebraeConfigFile) -> SacrumClientResult<()> {
    let path = config_path().ok_or_else(|| {
        SacrumClientError::ConfigError("Could not determine config directory".into())
    })?;
    save_config_at(&path, config)
}

fn save_config_at(path: &Path, config: &VertebraeConfigFile) -> SacrumClientResult<()> {
    ConfigWriteGuard::lock(path)?.save(config)
}

/// The exclusive right to change the config file. Until it is dropped, no
/// cooperating process saves the file or holds a [`ConfigReadGuard`].
pub struct ConfigWriteGuard {
    path: PathBuf,
    lock: std::fs::File,
}

impl Drop for ConfigWriteGuard {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.lock);
    }
}

impl ConfigWriteGuard {
    pub fn lock(path: &Path) -> SacrumClientResult<Self> {
        let lock = open_config_lock(path)?;
        fs2::FileExt::lock_exclusive(&lock)
            .map_err(|_| config_error("Could not lock configuration"))?;
        Ok(Self {
            path: path.to_path_buf(),
            lock,
        })
    }

    pub fn read(&self) -> SacrumClientResult<VertebraeConfigFile> {
        load_config_file_at(&self.path)
    }

    pub fn save(&self, config: &VertebraeConfigFile) -> SacrumClientResult<()> {
        let path = &self.path;
        let content = read_config_text(path)?;
        if config
            .source_revision
            .as_ref()
            .is_some_and(|rev| *rev != config_revision(&content))
        {
            return Err(config_error(
                "Configuration changed on disk. Reload and reapply your edits.",
            ));
        }

        let previous: VertebraeConfigFile = toml::from_str(&content)
            .map_err(|_| config_error("Configuration is not valid TOML"))?;
        let old = toml::to_string(&previous)
            .map_err(|_| config_error("Could not encode configuration"))?;
        let new =
            toml::to_string(config).map_err(|_| config_error("Could not encode configuration"))?;
        let old = old
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| config_error("Could not encode configuration"))?;
        let new = new
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| config_error("Could not encode configuration"))?;

        let mut document = content
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| config_error("Configuration is not valid TOML"))?;
        merge_config_table(document.as_table_mut(), old.as_table(), new.as_table());
        document.remove("local_chat_acp_agents");
        if read_config_text(path)? != content {
            return Err(config_error(
                "Configuration changed on disk. Reload and reapply your edits.",
            ));
        }
        write_config_atomically(path, document.to_string().as_bytes())
    }
}

fn config_error(message: &str) -> SacrumClientError {
    SacrumClientError::ConfigError(message.into())
}

fn read_config_text(path: &Path) -> SacrumClientResult<String> {
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(content),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(_) => Err(config_error("Could not read configuration file")),
    }
}

fn config_items_equal(left: &toml_edit::Item, right: &toml_edit::Item) -> bool {
    match (left.as_table_like(), right.as_table_like()) {
        (Some(left), Some(right)) => {
            left.len() == right.len()
                && left.iter().all(|(key, value)| {
                    right
                        .get(key)
                        .is_some_and(|other| config_items_equal(value, other))
                })
        }
        _ => left.to_string() == right.to_string(),
    }
}

fn merge_config_table(
    target: &mut dyn toml_edit::TableLike,
    old: &dyn toml_edit::TableLike,
    new: &dyn toml_edit::TableLike,
) {
    for (key, old_item) in old.iter() {
        if !new.contains_key(key) {
            if let (Some(target_table), Some(old_table)) = (
                target
                    .get_mut(key)
                    .and_then(toml_edit::Item::as_table_like_mut),
                old_item.as_table_like(),
            ) {
                merge_config_table(target_table, old_table, &toml_edit::Table::new());
                if !target_table.is_empty() {
                    continue;
                }
            }
            target.remove(key);
        }
    }
    for (key, item) in new.iter() {
        if let Some(old_item) = old.get(key) {
            if config_items_equal(old_item, item) {
                continue;
            }
            if let (Some(target_table), Some(old_table), Some(new_table)) = (
                target
                    .get_mut(key)
                    .and_then(toml_edit::Item::as_table_like_mut),
                old_item.as_table_like(),
                item.as_table_like(),
            ) {
                merge_config_table(target_table, old_table, new_table);
                continue;
            }
        }
        let mut replacement = item.clone();
        if let (Some(existing), Some(value)) = (
            target.get(key).and_then(toml_edit::Item::as_value),
            replacement.as_value_mut(),
        ) {
            *value.decor_mut() = existing.decor().clone();
        }
        target.insert(key, replacement);
    }
}

fn write_config_atomically(path: &Path, content: &[u8]) -> SacrumClientResult<()> {
    let parent = path.parent().ok_or_else(|| {
        SacrumClientError::ConfigError(format!(
            "Failed to write config file at {}: no parent directory",
            path.display()
        ))
    })?;
    let temp = parent.join(format!(".config.toml.{}.tmp", uuid::Uuid::new_v4()));

    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp).map_err(|error| {
            SacrumClientError::ConfigError(format!(
                "Failed to write config file at {}: {}",
                path.display(),
                error
            ))
        })?;
        file.write_all(content)
            .and_then(|()| file.sync_all())
            .map_err(|error| {
                SacrumClientError::ConfigError(format!(
                    "Failed to write config file at {}: {}",
                    path.display(),
                    error
                ))
            })?;
        std::fs::rename(&temp, path).map_err(|error| {
            SacrumClientError::ConfigError(format!(
                "Failed to replace config file at {}: {}",
                path.display(),
                error
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(
                |error| {
                    SacrumClientError::ConfigError(format!(
                        "Failed to set permissions on config file at {}: {}",
                        path.display(),
                        error
                    ))
                },
            )?;
        }
        Ok(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    /// Resolve against the projects in the file, as before the registry had them.
    fn load_from(config: VertebraeConfigFile) -> SacrumClientResult<SacrumConfig> {
        let projects = config.legacy_projects.clone();
        SacrumConfig::load_from_config(config, || Ok(projects))
    }

    #[test]
    fn test_config_creation() {
        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "test-token".to_string(),
            vertebrae_core::fixture_id("test-project"),
        );

        assert_eq!(config.base_url, "http://localhost:4000");
        assert_eq!(config.api_token, "test-token");
        assert_eq!(
            config.project_id,
            vertebrae_core::fixture_id("test-project")
        );
    }

    #[test]
    fn test_config_with_different_base_urls() {
        let config1 = SacrumConfig::new(
            "http://localhost:3000".to_string(),
            "token".to_string(),
            "proj1".to_string(),
        );
        assert_eq!(config1.base_url, "http://localhost:3000");

        let config2 = SacrumConfig::new(
            "https://api.example.com".to_string(),
            "token".to_string(),
            "proj2".to_string(),
        );
        assert_eq!(config2.base_url, "https://api.example.com");
    }

    #[test]
    fn test_config_with_different_tokens() {
        let config1 = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token1".to_string(),
            vertebrae_core::fixture_id("proj"),
        );
        assert_eq!(config1.api_token, "token1");

        let config2 = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "very-long-token-string-with-special-chars-123".to_string(),
            vertebrae_core::fixture_id("proj"),
        );
        assert_eq!(
            config2.api_token,
            "very-long-token-string-with-special-chars-123"
        );
    }

    #[test]
    fn test_config_with_different_project_ids() {
        let config1 = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            "my-project".to_string(),
        );
        assert_eq!(config1.project_id, "my-project");

        let config2 = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            "another-project-uuid".to_string(),
        );
        assert_eq!(config2.project_id, "another-project-uuid");
    }

    #[test]
    fn test_find_project_by_path_longest_prefix() {
        let config = VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "http://localhost:4000".to_string(),
                token: Some("test".to_string()),
            },
            legacy_projects: BTreeMap::from([
                (
                    "parent".to_string(),
                    ProjectSection {
                        id: "id-parent".to_string(),
                        path: "/home/user/code".to_string(),
                    },
                ),
                (
                    "child".to_string(),
                    ProjectSection {
                        id: "id-child".to_string(),
                        path: "/home/user/code/child-project".to_string(),
                    },
                ),
            ]),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        };

        // CWD inside child-project should match the child (longer prefix)
        let cwd = std::path::Path::new("/home/user/code/child-project/src");
        let (name, section) = find_project_by_path(&config.legacy_projects, cwd).unwrap();
        assert_eq!(name, "child");
        assert_eq!(section.id, "id-child");

        // CWD inside parent but not child should match parent
        let cwd = std::path::Path::new("/home/user/code/other-stuff");
        let (name, section) = find_project_by_path(&config.legacy_projects, cwd).unwrap();
        assert_eq!(name, "parent");
        assert_eq!(section.id, "id-parent");
    }

    #[test]
    fn test_find_project_by_path_no_match() {
        let config = VertebraeConfigFile {
            sacrum: GlobalSacrumSection::default(),
            legacy_projects: BTreeMap::from([(
                "myproject".to_string(),
                ProjectSection {
                    id: "id1".to_string(),
                    path: "/home/user/code/myproject".to_string(),
                },
            )]),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        };

        let cwd = std::path::Path::new("/tmp/unrelated");
        let result = find_project_by_path(&config.legacy_projects, cwd);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("No vertebrae project found")
        );
    }

    #[test]
    fn test_find_project_by_path_exact_match() {
        let config = VertebraeConfigFile {
            sacrum: GlobalSacrumSection::default(),
            legacy_projects: BTreeMap::from([(
                "myproject".to_string(),
                ProjectSection {
                    id: "id1".to_string(),
                    path: "/home/user/code/myproject".to_string(),
                },
            )]),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        };

        let cwd = std::path::Path::new("/home/user/code/myproject");
        let (name, section) = find_project_by_path(&config.legacy_projects, cwd).unwrap();
        assert_eq!(name, "myproject");
        assert_eq!(section.id, "id1");
    }

    #[test]
    fn test_global_sacrum_section_default() {
        let section = GlobalSacrumSection::default();
        assert_eq!(section.url, "https://vertebrae.dev");
        assert!(section.token.is_none());
    }

    #[test]
    fn test_config_file_deserialize_without_url_uses_production_default() {
        let toml_str = r#"
[sacrum]
token = "sac_mytoken"

[projects.vertebrae]
id = "bb747fd8"
path = "/Users/test/vertebrae"
"#;

        let config: VertebraeConfigFile = toml::from_str(toml_str).unwrap();
        assert_eq!(config.sacrum.url, "https://vertebrae.dev");
        assert_eq!(config.sacrum.token.as_deref(), Some("sac_mytoken"));
        assert!(config.typesafe.api_key.is_none());
    }

    #[test]
    fn config_file_loads_typesafe_api_key_and_redacts_debug_output() {
        let config: VertebraeConfigFile = toml::from_str(
            r#"
[typesafe]
api_key = "typesafe-config-secret"
url = "https://url-user:url-secret@example.test/v1/systemone"
"#,
        )
        .unwrap();

        assert_eq!(
            config.typesafe.api_key.as_deref(),
            Some("typesafe-config-secret")
        );
        assert_eq!(
            config.typesafe.url.as_deref(),
            Some("https://url-user:url-secret@example.test/v1/systemone")
        );
        let debug = format!("{config:?}");
        assert!(!debug.contains("typesafe-config-secret"));
        assert!(!debug.contains("url-secret"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn config_file_loads_custom_providers_and_redacts_debug_output() {
        let config: VertebraeConfigFile = toml::from_str(
            r#"
[providers.OpenRouter]
harness = "claude"
base_url = "https://openrouter.ai/api"
api_key_env = "OPENROUTER_API_KEY"
api_key = "literal-provider-secret"
models = ["anthropic/claude-sonnet-4.5", "moonshotai/kimi-k2"]
default_model = "moonshotai/kimi-k2"

[providers.OpenRouter.env]
EXTRA_TOKEN = "env-provider-secret"

[providers.local]
harness = "codex"
base_url = "http://localhost:8080/v1"
wire_api = "chat"
models = ["qwen3-coder"]
"#,
        )
        .unwrap();

        let openrouter = ProviderId::new("openrouter").unwrap();
        let profile = &config.providers[&openrouter];
        assert_eq!(profile.harness, vertebrae_core::StepHarness::Claude);
        assert_eq!(profile.api_key_env.as_deref(), Some("OPENROUTER_API_KEY"));
        assert_eq!(profile.default_model.as_deref(), Some("moonshotai/kimi-k2"));
        assert_eq!(profile.env["EXTRA_TOKEN"], "env-provider-secret");
        let local = &config.providers[&ProviderId::new("local").unwrap()];
        assert_eq!(local.wire_api, Some(vertebrae_core::ProviderWireApi::Chat));

        let debug = format!("{config:?}");
        assert!(!debug.contains("literal-provider-secret"), "{debug}");
        assert!(!debug.contains("env-provider-secret"), "{debug}");

        let round_tripped: VertebraeConfigFile =
            toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(round_tripped.providers, config.providers);
    }

    #[test]
    fn acp_profiles_preserve_literal_argv_and_migrate_old_desktop_connections_on_save() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            r#"
[local_chat_acp_agents.previous]
name = "Previous agent"
executable = "previous-agent"
args = ["", "two words"]

[providers.gemini-neon]
harness = "acp"
executable = "neon"
args = ["--acp", "secret-like option"]
models = ["selected"]

[providers.gemini-neon.env]
AGENT_KEY = "secret-like environment"
"#,
        )
        .unwrap();
        let config = load_config_file_at(&path).unwrap();
        let agents = config.acp_agents().collect::<Vec<_>>();
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[0].0.as_str(), "gemini-neon");
        assert_eq!(agents[0].1.args, ["--acp", "secret-like option"]);
        assert_eq!(agents[1].1.args, ["", "two words"]);
        assert!(!format!("{config:?}").contains("secret-like"));
        save_config_at(&path, &config).unwrap();
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("[providers.previous]"));
        assert!(!contents.contains("local_chat_acp_agents"));
        assert_eq!(
            load_config_file_at(&path).unwrap().providers,
            config.providers
        );
    }

    #[test]
    fn config_file_rejects_custom_provider_without_harness() {
        let error = toml::from_str::<VertebraeConfigFile>(
            r#"
[providers.openrouter]
base_url = "https://openrouter.ai/api"
models = ["kimi-k2"]
"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("harness"), "{error}");

        let error = toml::from_str::<VertebraeConfigFile>(
            r#"
[providers."bad id"]
harness = "codex"
models = ["kimi-k2"]
"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("Invalid provider ID"), "{error}");
    }

    #[test]
    fn test_vertebrae_config_file_roundtrip() {
        let config = VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "http://localhost:4000".to_string(),
                token: Some("sac_test123".to_string()),
            },
            legacy_projects: BTreeMap::from([(
                "vertebrae".to_string(),
                ProjectSection {
                    id: "bb747fd8-5395-486f-bc8b-24ccd1615e18".to_string(),
                    path: "/Users/test/code/vertebrae".to_string(),
                },
            )]),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        };

        let serialized = toml::to_string_pretty(&config).unwrap();
        let deserialized: VertebraeConfigFile = toml::from_str(&serialized).unwrap();

        assert_eq!(deserialized.sacrum.url, "http://localhost:4000");
        assert_eq!(deserialized.sacrum.token.as_deref(), Some("sac_test123"));
        assert_eq!(deserialized.legacy_projects.len(), 1);
        let project = deserialized.legacy_projects.get("vertebrae").unwrap();
        assert_eq!(project.id, "bb747fd8-5395-486f-bc8b-24ccd1615e18");
        assert_eq!(project.path, "/Users/test/code/vertebrae");
    }

    #[test]
    fn test_config_file_deserialize_without_token() {
        let toml_str = r#"
[sacrum]
url = "http://localhost:4000"

[projects.myproject]
id = "abc123"
path = "/tmp/myproject"
"#;

        let config: VertebraeConfigFile = toml::from_str(toml_str).unwrap();
        assert!(config.sacrum.token.is_none());
        assert_eq!(config.sacrum.url, "http://localhost:4000");
        assert_eq!(config.legacy_projects.len(), 1);
    }

    #[test]
    fn test_config_file_deserialize_with_token() {
        let toml_str = r#"
[sacrum]
url = "http://localhost:4000"
token = "sac_mytoken"

[projects.vertebrae]
id = "bb747fd8"
path = "/Users/test/vertebrae"

[projects.other]
id = "other-id"
path = "/Users/test/other"
"#;

        let config: VertebraeConfigFile = toml::from_str(toml_str).unwrap();
        assert_eq!(config.sacrum.token.as_deref(), Some("sac_mytoken"));
        assert_eq!(config.legacy_projects.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn config_writer_replaces_atomically_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().expect("create temp dir");
        let path = temp.path().join("config.toml");
        write_config_atomically(&path, b"[sacrum]\nurl = \"http://127.0.0.1:4400\"\n")
            .expect("write config");

        assert_eq!(
            std::fs::metadata(&path)
                .expect("config metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(
            std::fs::read_dir(temp.path())
                .expect("read config directory")
                .all(|entry| entry.expect("directory entry").file_name() == "config.toml")
        );
    }

    /// Helper: build a VertebraeConfigFile with a token and a project whose path
    /// matches the resolved project root so CWD-based resolution succeeds.
    fn config_with_cwd_project() -> VertebraeConfigFile {
        let cwd = resolve_project_root()
            .unwrap()
            .to_string_lossy()
            .to_string();

        VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "http://file-url:4000".to_string(),
                token: Some("file-token".to_string()),
            },
            legacy_projects: BTreeMap::from([(
                "testproject".to_string(),
                ProjectSection {
                    id: "file-project-id".to_string(),
                    path: cwd,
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

    /// Helper: clean up all VTB_ env vars to ensure a pristine state.
    fn clear_vtb_env_vars() {
        unsafe {
            std::env::remove_var("VTB_URL");
            std::env::remove_var("VTB_TOKEN");
            std::env::remove_var("VTB_PROJECT_ID");
        }
    }

    #[test]
    #[serial]
    fn test_load_from_config_without_env_vars_uses_file_values() {
        clear_vtb_env_vars();
        let config = config_with_cwd_project();
        let result = load_from(config).unwrap();

        assert_eq!(result.base_url, "http://file-url:4000");
        assert_eq!(result.api_token, "file-token");
        assert_eq!(result.project_id, "file-project-id");
    }

    #[test]
    #[serial]
    fn test_vtb_url_overrides_config_file_url() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_URL", "http://env-url:9999");
        }
        let config = config_with_cwd_project();
        let result = load_from(config).unwrap();

        assert_eq!(result.base_url, "http://env-url:9999");
        assert_eq!(result.api_token, "file-token");
        assert_eq!(result.project_id, "file-project-id");
        clear_vtb_env_vars();
    }

    #[test]
    #[serial]
    fn test_vtb_token_overrides_config_file_token() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_TOKEN", "env-token");
        }
        let config = config_with_cwd_project();
        let result = load_from(config).unwrap();

        assert_eq!(result.base_url, "http://file-url:4000");
        assert_eq!(result.api_token, "env-token");
        assert_eq!(result.project_id, "file-project-id");
        clear_vtb_env_vars();
    }

    #[test]
    #[serial]
    fn test_vtb_project_id_overrides_cwd_resolution() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_PROJECT_ID", "env-project-id");
        }
        let config = config_with_cwd_project();
        let result = load_from(config).unwrap();

        assert_eq!(result.base_url, "http://file-url:4000");
        assert_eq!(result.api_token, "file-token");
        assert_eq!(result.project_id, "env-project-id");
        clear_vtb_env_vars();
    }

    #[test]
    #[serial]
    fn test_vtb_project_id_skips_cwd_lookup_entirely() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_PROJECT_ID", "env-project-id");
        }
        // Config has no projects at all -- CWD lookup would fail without the env var
        let config = VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "http://localhost:4000".to_string(),
                token: Some("some-token".to_string()),
            },
            legacy_projects: BTreeMap::new(),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        };
        let result = load_from(config).unwrap();

        assert_eq!(result.project_id, "env-project-id");
        assert_eq!(result.api_token, "some-token");
        clear_vtb_env_vars();
    }

    #[test]
    #[serial]
    fn test_vtb_token_relaxes_config_file_token_requirement() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_TOKEN", "env-token");
            std::env::set_var("VTB_PROJECT_ID", "env-project-id");
        }
        // Config has no token -- would normally error
        let config = VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "http://localhost:4000".to_string(),
                token: None,
            },
            legacy_projects: BTreeMap::new(),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        };
        let result = load_from(config).unwrap();

        assert_eq!(result.api_token, "env-token");
        assert_eq!(result.project_id, "env-project-id");
        clear_vtb_env_vars();
    }

    #[test]
    #[serial]
    fn test_all_env_vars_override_all_config_values() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_URL", "http://env-url:8080");
            std::env::set_var("VTB_TOKEN", "env-token-all");
            std::env::set_var("VTB_PROJECT_ID", "env-project-all");
        }
        let config = config_with_cwd_project();
        let result = load_from(config).unwrap();

        assert_eq!(result.base_url, "http://env-url:8080");
        assert_eq!(result.api_token, "env-token-all");
        assert_eq!(result.project_id, "env-project-all");
        clear_vtb_env_vars();
    }

    #[test]
    #[serial]
    fn test_empty_env_vars_are_ignored() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_URL", "");
            std::env::set_var("VTB_TOKEN", "");
            std::env::set_var("VTB_PROJECT_ID", "");
        }
        let config = config_with_cwd_project();
        let result = load_from(config).unwrap();

        assert_eq!(result.base_url, "http://file-url:4000");
        assert_eq!(result.api_token, "file-token");
        assert_eq!(result.project_id, "file-project-id");
        clear_vtb_env_vars();
    }

    fn run_git(repo: &Path, args: &[&str]) {
        let mut cmd = std::process::Command::new("git");
        cmd.args(args).current_dir(repo);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(key);
            }
        }
        let status = cmd.status().unwrap();
        assert!(status.success(), "git {:?} failed", args);
    }

    fn jj_available() -> bool {
        std::process::Command::new("jj")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    fn run_jj(repo: &Path, args: &[&str]) {
        let output = std::process::Command::new("jj")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "jj {:?} failed in {:?}: stdout={} stderr={}",
            args,
            repo,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    struct CurrentDirGuard {
        original: PathBuf,
    }

    impl CurrentDirGuard {
        fn push(path: &Path) -> Self {
            let original = std::env::current_dir().unwrap();
            std::env::set_current_dir(path).unwrap();
            Self { original }
        }
    }

    impl Drop for CurrentDirGuard {
        fn drop(&mut self) {
            std::env::set_current_dir(&self.original).unwrap();
        }
    }

    #[test]
    fn test_resolve_project_root_in_repo_keeps_the_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().canonicalize().unwrap();
        run_git(&repo, &["init", "-q"]);

        let subdir = repo.join("src");
        std::fs::create_dir_all(&subdir).unwrap();

        assert_eq!(resolve_project_root_at(&subdir), subdir);
    }

    #[test]
    fn test_resolve_project_root_in_worktree_returns_main_repo_root() {
        let tmp = tempfile::tempdir().unwrap();
        let main_repo = tmp.path().join("main");
        std::fs::create_dir_all(&main_repo).unwrap();
        let main_repo = main_repo.canonicalize().unwrap();

        run_git(&main_repo, &["init", "-q", "-b", "main"]);
        run_git(&main_repo, &["config", "user.email", "test@example.com"]);
        run_git(&main_repo, &["config", "user.name", "Test"]);
        std::fs::write(main_repo.join("README.md"), "init").unwrap();
        run_git(&main_repo, &["add", "."]);
        run_git(&main_repo, &["commit", "-q", "-m", "init"]);

        let worktree_path = tmp.path().join("wt");
        run_git(
            &main_repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                worktree_path.to_str().unwrap(),
            ],
        );
        let worktree_path = worktree_path.canonicalize().unwrap();

        assert_eq!(resolve_project_root_at(&worktree_path), main_repo);

        let subdir = worktree_path.join("apps/web");
        std::fs::create_dir_all(&subdir).unwrap();
        assert_eq!(resolve_project_root_at(&subdir), main_repo.join("apps/web"));
    }

    #[test]
    fn test_resolve_project_root_in_colocated_jj_workspace_uses_git_root() {
        if !jj_available() {
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();

        run_jj(&repo, &["git", "init", "--colocate"]);

        let subdir = repo.join("src");
        std::fs::create_dir_all(&subdir).unwrap();

        assert_eq!(resolve_git_project_root_at(&subdir), Some(repo.clone()));
        assert_eq!(resolve_project_root_at(&subdir), subdir);
    }

    #[test]
    fn test_resolve_project_root_in_non_colocated_jj_workspace_uses_jj_root() {
        if !jj_available() {
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();

        run_jj(&repo, &["git", "init", "--no-colocate"]);

        let subdir = repo.join("src");
        std::fs::create_dir_all(&subdir).unwrap();

        assert_eq!(resolve_git_project_root_at(&subdir), None);
        assert_eq!(resolve_project_root_at(&subdir), repo);
    }

    #[test]
    fn test_resolve_project_root_in_non_colocated_jj_workspace_under_ancestor_git_uses_default_jj_root()
     {
        if !jj_available() {
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let outer_repo = tmp.path().join("outer");
        std::fs::create_dir_all(&outer_repo).unwrap();
        let outer_repo = outer_repo.canonicalize().unwrap();
        run_git(&outer_repo, &["init", "-q"]);

        let workspace = outer_repo.join("jj-workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let workspace = workspace.canonicalize().unwrap();
        run_jj(&workspace, &["git", "init", "--no-colocate"]);

        let subdir = workspace.join("nested");
        std::fs::create_dir_all(&subdir).unwrap();

        assert_eq!(resolve_git_project_root_at(&subdir), Some(outer_repo));
        assert_eq!(resolve_jj_project_root_at(&subdir), Some(workspace.clone()));
        assert_eq!(resolve_project_root_at(&subdir), workspace);
    }

    #[test]
    fn test_resolve_project_root_in_secondary_jj_workspace_under_ancestor_git_uses_default_workspace_root()
     {
        if !jj_available() {
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let outer_repo = tmp.path().join("outer");
        std::fs::create_dir_all(&outer_repo).unwrap();
        let outer_repo = outer_repo.canonicalize().unwrap();
        run_git(&outer_repo, &["init", "-q"]);

        let default_workspace = outer_repo.join("repo");
        std::fs::create_dir_all(&default_workspace).unwrap();
        let default_workspace = default_workspace.canonicalize().unwrap();

        run_jj(&default_workspace, &["git", "init", "--no-colocate"]);

        let secondary_workspace = outer_repo.join("repo-984cd381");
        run_jj(
            &default_workspace,
            &[
                "workspace",
                "add",
                "--name",
                "task-984cd381",
                secondary_workspace.to_str().unwrap(),
            ],
        );
        let secondary_workspace = secondary_workspace.canonicalize().unwrap();

        let subdir = secondary_workspace.join("nested");
        std::fs::create_dir_all(&subdir).unwrap();

        assert_eq!(resolve_git_project_root_at(&subdir), Some(outer_repo));
        assert_eq!(
            resolve_jj_project_root_at(&subdir),
            Some(default_workspace.clone())
        );
        assert_eq!(resolve_project_root_at(&subdir), default_workspace);
    }

    /// A folder around repositories, a directory of a repository and a whole
    /// repository are registered; each is found from inside, also from linked
    /// worktrees elsewhere, and not through a link that leads out.
    #[test]
    fn projects_of_every_layout_are_found_from_their_checkouts_and_worktrees() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let repository = |path: &str, directory: &str| {
            let path = home.join(path);
            std::fs::create_dir_all(path.join(directory)).unwrap();
            run_git(&path, &["init", "-q"]);
            run_git(&path, &["config", "user.email", "test@example.com"]);
            run_git(&path, &["config", "user.name", "Test"]);
            std::fs::write(path.join(directory).join("file"), "").unwrap();
            run_git(&path, &["add", "."]);
            run_git(&path, &["commit", "-q", "-m", "init"]);
            path
        };
        let worktree = |of: &Path, name: &str| {
            let path = home.join(name);
            run_git(of, &["worktree", "add", "-q", path.to_str().unwrap()]);
        };
        let market = repository("tradebananas/market_processor", "src");
        let mono = repository("mono", "apps/web");
        repository("outside", "src");
        worktree(&market, "market-task");
        worktree(&mono, "mono-task");
        std::fs::create_dir(mono.join("docs")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(home.join("outside"), home.join("tradebananas/link")).unwrap();

        let projects: Projects = ["tradebananas", "mono", "mono/apps/web"]
            .map(|path| {
                let section = ProjectSection {
                    id: path.to_string(),
                    path: home.join(path).to_str().unwrap().to_string(),
                };
                (path.replace('/', "-"), section)
            })
            .into();
        let found = |cwd: &str| {
            let cwd = home.join(cwd).canonicalize().unwrap();
            find_project_by_path(&projects, &resolve_project_root_at(&cwd))
                .ok()
                .map(|(_, project)| project.id.clone())
        };

        for (cwd, project) in [
            ("tradebananas", Some("tradebananas")),
            ("tradebananas/market_processor", Some("tradebananas")),
            ("tradebananas/market_processor/src", Some("tradebananas")),
            ("market-task/src", Some("tradebananas")),
            ("mono/docs", Some("mono")),
            ("mono/apps/web", Some("mono/apps/web")),
            ("mono-task/apps/web", Some("mono/apps/web")),
            ("mono-task/apps", Some("mono")),
            ("outside/src", None),
        ] {
            assert_eq!(found(cwd).as_deref(), project, "{cwd}");
        }
        #[cfg(unix)]
        assert_eq!(found("tradebananas/link/src"), None);

        // Also when the folder is inside an unrelated repository.
        run_git(&home, &["init", "-q"]);
        assert_eq!(found("tradebananas").as_deref(), Some("tradebananas"));
        assert!(!home.join("tradebananas/.git").exists());
    }

    #[test]
    fn test_resolve_project_root_outside_repo_falls_back_to_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();

        assert_eq!(resolve_project_root_at(&dir), dir);
    }

    #[test]
    #[serial]
    fn test_load_from_config_resolves_non_colocated_jj_workspace_without_project_env() {
        if !jj_available() {
            return;
        }
        clear_vtb_env_vars();

        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();

        run_jj(&repo, &["git", "init", "--no-colocate"]);

        let subdir = repo.join("nested");
        std::fs::create_dir_all(&subdir).unwrap();

        let config = VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "http://file-url:4000".to_string(),
                token: Some("file-token".to_string()),
            },
            legacy_projects: BTreeMap::from([(
                "jj-project".to_string(),
                ProjectSection {
                    id: "jj-project-id".to_string(),
                    path: repo.to_string_lossy().to_string(),
                },
            )]),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        };

        let _cwd = CurrentDirGuard::push(&subdir);
        let result = load_from(config).unwrap();

        assert_eq!(result.base_url, "http://file-url:4000");
        assert_eq!(result.api_token, "file-token");
        assert_eq!(result.project_id, "jj-project-id");
        clear_vtb_env_vars();
    }

    /// Helper: build a VertebraeConfigFile for `load_for_project` tests with a
    /// named project entry. The project path is not used by `load_for_project`,
    /// so we can hardcode it.
    fn config_for_named_project() -> VertebraeConfigFile {
        VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "http://file-url:4000".to_string(),
                token: Some("file-token".to_string()),
            },
            legacy_projects: BTreeMap::from([(
                "myproject".to_string(),
                ProjectSection {
                    id: "named-project-id".to_string(),
                    path: "/some/path".to_string(),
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
    #[serial]
    fn test_load_for_project_uses_config_url_when_env_unset() {
        clear_vtb_env_vars();
        let config = config_for_named_project();
        let result = SacrumConfig::project_from_config(&config, "named-project-id").unwrap();

        assert_eq!(result.base_url, "http://file-url:4000");
        assert_eq!(result.api_token, "file-token");
        assert_eq!(result.project_id, "named-project-id");
    }

    #[test]
    #[serial]
    fn test_load_for_project_vtb_url_env_var_overrides_config() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_URL", "http://env-override:7777");
        }
        let config = config_for_named_project();
        let result = SacrumConfig::project_from_config(&config, "named-project-id").unwrap();

        assert_eq!(result.base_url, "http://env-override:7777");
        assert_eq!(result.api_token, "file-token");
        assert_eq!(result.project_id, "named-project-id");
        clear_vtb_env_vars();
    }

    #[test]
    #[serial]
    fn test_load_for_project_empty_vtb_url_falls_back_to_config() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_URL", "");
        }
        let config = config_for_named_project();
        let result = SacrumConfig::project_from_config(&config, "named-project-id").unwrap();

        assert_eq!(result.base_url, "http://file-url:4000");
        assert_eq!(result.api_token, "file-token");
        assert_eq!(result.project_id, "named-project-id");
        clear_vtb_env_vars();
    }

    #[test]
    #[serial]
    fn test_missing_token_in_both_env_and_config_errors() {
        clear_vtb_env_vars();
        unsafe {
            std::env::set_var("VTB_PROJECT_ID", "env-project-id");
        }
        let config = VertebraeConfigFile {
            sacrum: GlobalSacrumSection {
                url: "http://localhost:4000".to_string(),
                token: None,
            },
            legacy_projects: BTreeMap::new(),

            typesafe: Default::default(),
            providers: Default::default(),
            observability: Default::default(),
            resource_limits: Default::default(),
            capability_checks: Default::default(),
            decision_model: Default::default(),
            source_revision: None,
        };
        let result = load_from(config);
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("No API token found"),
            "Expected error about missing token, got: {}",
            err_msg
        );
        clear_vtb_env_vars();
    }
}

#[cfg(test)]
mod settings_persistence_tests {
    use super::*;

    #[test]
    fn patches_known_values_preserving_comments_unknown_keys_and_projects() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let original = "# personal configuration\nfuture = 'keep'\n[sacrum]\nurl = 'https://old.example' # endpoint\ntoken = 'stored-secret'\ncustom = 42\n[projects.existing]\nid = 'project-id'\npath = '/code/project'\n";
        std::fs::write(&path, original).unwrap();
        let mut config = parse_config(original).unwrap();
        config.sacrum.url = "https://new.example".into();
        save_config_at(&path, &config).unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("# personal configuration"));
        assert!(text.contains("# endpoint"));
        assert!(text.contains("future = 'keep'"));
        assert!(text.contains("custom = 42"));
        assert!(text.contains("[projects.existing]"));
        let stored = parse_config(&text).unwrap();
        assert_eq!(stored.sacrum.url, "https://new.example");
        assert_eq!(stored.sacrum.token.as_deref(), Some("stored-secret"));
        assert_eq!(stored.legacy_projects["existing"].path, "/code/project");
    }

    #[test]
    fn credential_snapshot_holds_a_shared_lock_until_values_are_captured() {
        use fs2::FileExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, "[typesafe]\napi_key_secret = 'old-reference'\n").unwrap();
        let snapshot = lock_config_snapshot_at(&path).unwrap();
        let inherited_descriptor = snapshot._lock.try_clone().unwrap();
        let writer = open_config_lock(&path).unwrap();
        assert!(
            writer.try_lock_exclusive().is_err(),
            "a save must wait for credential capture"
        );
        let captured = snapshot.config().typesafe.api_key_secret.clone();
        drop(snapshot);
        writer.try_lock_exclusive().unwrap();
        drop(inherited_descriptor);
        assert_eq!(captured.as_deref(), Some("old-reference"));
    }

    #[test]
    fn secure_references_round_trip_and_replacing_inline_key_removes_plaintext() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let original = "[typesafe]\napi_key = 'legacy-secret'\n";
        std::fs::write(&path, original).unwrap();
        let mut config = parse_config(original).unwrap();
        config.typesafe.api_key = None;
        config.typesafe.api_key_secret = Some("11111111-1111-4111-8111-111111111111".into());
        save_config_at(&path, &config).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("legacy-secret"));
        let stored = parse_config(&text).unwrap();
        assert_eq!(
            stored.typesafe.api_key_secret,
            config.typesafe.api_key_secret
        );
        assert!(stored.typesafe.api_key.is_none());
    }

    #[test]
    fn registers_nested_projects_and_provider_tables() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let mut config = parse_config("").unwrap();
        config.legacy_projects.insert(
            "first".into(),
            ProjectSection {
                id: "id-1".into(),
                path: "/first".into(),
            },
        );
        let mut provider = ProviderProfile::new(vertebrae_core::StepHarness::Codex);
        provider.models = vec!["model-a".into()];
        config
            .providers
            .insert(ProviderId::new("custom").unwrap(), provider);
        save_config_at(&path, &config).unwrap();
        let mut saved = parse_config(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.legacy_projects["first"].id, "id-1");
        assert_eq!(
            saved.providers[&ProviderId::new("custom").unwrap()].models,
            vec!["model-a"]
        );
        saved.legacy_projects.insert(
            "second".into(),
            ProjectSection {
                id: "id-2".into(),
                path: "/second".into(),
            },
        );
        save_config_at(&path, &saved).unwrap();
        let saved = parse_config(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved.legacy_projects.len(), 2);
    }

    #[test]
    fn creates_changed_default_sections_in_a_missing_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let mut config = parse_config("").unwrap();
        config.observability.enabled = true;
        config.sacrum.url = "https://custom.example".into();
        save_config_at(&path, &config).unwrap();
        let saved = parse_config(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(saved.observability.enabled);
        assert_eq!(saved.sacrum.url, "https://custom.example");
    }

    #[test]
    fn clearing_optional_settings_keeps_unknown_sibling_keys() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let original = "[typesafe]\napi_key = 'secret'\nfuture = 'keep'\n";
        std::fs::write(&path, original).unwrap();
        let mut config = parse_config(original).unwrap();
        config.typesafe.api_key = None;
        save_config_at(&path, &config).unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(!text.contains("secret"));
        assert!(text.contains("future = 'keep'"));
    }

    #[test]
    fn rejects_stale_writers_and_keeps_the_external_edit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let stale = parse_config("").unwrap();
        std::fs::write(&path, "# external edit\n").unwrap();
        let error = save_config_at(&path, &stale).unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "# external edit\n");
    }

    #[test]
    fn malformed_config_is_not_overwritten_and_errors_are_redacted() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let malformed = "token = 'do-not-print\n";
        std::fs::write(&path, malformed).unwrap();
        let error = save_config_at(&path, &VertebraeConfigFile::default()).unwrap_err();
        assert!(!error.to_string().contains("do-not-print"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), malformed);
    }

    #[test]
    fn patches_inline_tables_and_uses_private_permissions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let original = "sacrum = { url = 'https://old.example', custom = 1 }\n";
        std::fs::write(&path, original).unwrap();
        let mut config = parse_config(original).unwrap();
        config.sacrum.url = "https://new.example".into();
        save_config_at(&path, &config).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("custom = 1"));
        assert_eq!(
            parse_config(&text).unwrap().sacrum.url,
            "https://new.example"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}

#[cfg(test)]
mod decision_model_tests {
    use super::*;

    #[test]
    fn decision_settings_are_optional_and_round_trip_without_losing_other_fields() {
        let mut config: VertebraeConfigFile = toml::from_str("").unwrap();
        assert!(!config.decision_model.enabled);
        assert!(!toml::to_string(&config).unwrap().contains("decision_model"));
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(&path, "# keep this comment\nfuture_setting = 'preserved'\n[decision_model]\nenabled = true\nprovider = 'custom'\nmodel = 'model-a'\n[providers.custom]\nharness = 'codex'\nmodels = ['model-a']\n").unwrap();
        config = load_config_file_at(&path).unwrap();
        config.decision_model.model = Some("model-b".into());
        save_config_at(&path, &config).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# keep this comment"));
        assert!(saved.contains("future_setting = 'preserved'"));
        let reloaded = load_config_file_at(&path).unwrap();
        assert_eq!(reloaded.decision_model, config.decision_model);
        assert_eq!(reloaded.providers, config.providers);
    }
}
