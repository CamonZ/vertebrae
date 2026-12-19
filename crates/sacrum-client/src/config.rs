use crate::error::{SacrumClientError, SacrumClientResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use vertebrae_core::{ProviderId, ProviderProfile};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SacrumConfig {
    pub base_url: String,
    pub api_token: String,
    pub project_id: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct VertebraeConfigFile {
    #[serde(
        default,
        skip_serializing_if = "vertebrae_core::DecisionModelConfig::is_default"
    )]
    pub decision_model: vertebrae_core::DecisionModelConfig,
    #[serde(skip)]
    pub source_revision: Option<String>,
    #[serde(default)]
    pub sacrum: GlobalSacrumSection,
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectSection>,
    #[serde(default, skip_serializing_if = "TypeSafeSection::is_default")]
    pub typesafe: TypeSafeSection,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<ProviderId, ProviderProfile>,
    #[serde(default, skip_serializing_if = "ObservabilityConfig::is_default")]
    pub observability: ObservabilityConfig,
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

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TypeSafeSection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_secret: Option<String>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSacrumSection {
    #[serde(default = "default_url")]
    pub url: String,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSection {
    #[serde(alias = "project_id")]
    pub id: String,
    #[serde(default)]
    pub path: String,
}

fn default_url() -> String {
    "https://vertebrae.dev".to_string()
}

impl SacrumConfig {
    pub fn load() -> SacrumClientResult<Self> {
        let config = load_config_file()?;
        Self::load_from_config(config)
    }

    fn load_from_config(config: VertebraeConfigFile) -> SacrumClientResult<Self> {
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
                let (_name, section) = find_project_by_path(&config, &cwd)?;
                section.id.clone()
            }
        };

        Ok(SacrumConfig {
            base_url,
            api_token,
            project_id,
        })
    }

    pub fn load_for_project(name: &str) -> SacrumClientResult<Self> {
        let config = load_config_file()?;
        Self::load_for_project_from_config(config, name)
    }

    fn load_for_project_from_config(
        config: VertebraeConfigFile,
        name: &str,
    ) -> SacrumClientResult<Self> {
        let section = config.projects.get(name).ok_or_else(|| {
            SacrumClientError::ConfigError(format!(
                "Project '{}' not found in ~/.config/vertebrae/config.toml",
                name
            ))
        })?;

        let project_id = section.id.clone();
        let mut connection = Self::account_from_config(&config)?;
        connection.project_id = project_id;
        Ok(connection)
    }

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

    pub fn new(base_url: String, api_token: String, project_id: String) -> Self {
        SacrumConfig {
            base_url,
            api_token,
            project_id,
        }
    }
}

fn resolve_project_root_at(cwd: &Path) -> PathBuf {
    let git_root = resolve_git_project_root_at(cwd);
    let jj_root = resolve_jj_project_root_at(cwd);

    match (git_root, jj_root) {
        (Some(git_root), Some(jj_root)) if should_prefer_jj_root(&git_root, &jj_root) => jj_root,
        (Some(git_root), _) => git_root,
        (None, Some(jj_root)) => jj_root,
        (None, None) => cwd.to_path_buf(),
    }
}

fn should_prefer_jj_root(git_root: &Path, jj_root: &Path) -> bool {
    jj_root != git_root && jj_root.starts_with(git_root)
}

fn resolve_git_project_root_at(cwd: &Path) -> Option<PathBuf> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(cwd);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let git_dir = path_from_command_stdout(&out.stdout)?;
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

fn find_project_by_path<'a>(
    config: &'a VertebraeConfigFile,
    cwd: &std::path::Path,
) -> SacrumClientResult<(&'a str, &'a ProjectSection)> {
    let mut best_match: Option<(&str, &ProjectSection, usize)> = None;

    for (name, section) in &config.projects {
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
             Run `vtb init` to register this project, or check ~/.config/vertebrae/config.toml"
                    .to_string(),
            )
        })
}

pub fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("vertebrae").join("config.toml"))
}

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

pub fn load_config_file_at(path: &Path) -> SacrumClientResult<VertebraeConfigFile> {
    parse_config(&read_config_text(path)?)
}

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
        let _ = fs2::FileExt::unlock(&self._lock);
    }
}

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

pub fn config_revision(content: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

pub fn save_config_file(config: &VertebraeConfigFile) -> SacrumClientResult<()> {
    let path = config_path().ok_or_else(|| {
        SacrumClientError::ConfigError("Could not determine config directory".into())
    })?;
    save_config_at(&path, config)
}

fn save_config_at(path: &Path, config: &VertebraeConfigFile) -> SacrumClientResult<()> {
    use fs2::FileExt;
    let lock = open_config_lock(path)?;
    lock.lock_exclusive()
        .map_err(|_| config_error("Could not lock configuration"))?;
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
    let previous: VertebraeConfigFile =
        toml::from_str(&content).map_err(|_| config_error("Configuration is not valid TOML"))?;
    let old =
        toml::to_string(&previous).map_err(|_| config_error("Could not encode configuration"))?;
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

pub fn register_project(name: &str, project_id: &str, path: &str) -> SacrumClientResult<()> {
    let mut config = load_config_file()?;
    config.projects.insert(
        name.to_string(),
        ProjectSection {
            id: project_id.to_string(),
            path: path.to_string(),
        },
    );
    save_config_file(&config)
}

pub fn unregister_project(name: &str) -> SacrumClientResult<bool> {
    let mut config = load_config_file()?;
    let removed = config.projects.remove(name).is_some();
    if removed {
        save_config_file(&config)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serial_test::serial;

    proptest! {
        #[test]
        fn find_project_by_path_prefers_longest_ancestor_and_rejects_sibling_prefix(
            seg_a in "[a-z]{2,8}",
            seg_b in "[a-z]{2,8}",
            leaf in "[a-z]{2,8}",
        ) {
            let mut config = VertebraeConfigFile::default();
            let root = format!("/work/{seg_a}");
            let nested = format!("/work/{seg_a}/{seg_b}");
            config.projects.insert("root".into(), ProjectSection { id: "id-root".into(), path: root.clone() });
            config.projects.insert("nested".into(), ProjectSection { id: "id-nested".into(), path: nested.clone() });

            let (name, _) = find_project_by_path(&config, Path::new(&format!("{nested}/{leaf}"))).unwrap();
            prop_assert_eq!(name, "nested");

            let (exact, _) = find_project_by_path(&config, Path::new(&root)).unwrap();
            prop_assert_eq!(exact, "root");

            let sibling = format!("/work/{seg_a}x/{leaf}");
            prop_assert!(find_project_by_path(&config, Path::new(&sibling)).is_err());
        }
    }

    #[test]
    fn config_deserialization_redaction_and_acp_migration() {
        let minimal: VertebraeConfigFile = toml::from_str("").unwrap();
        assert_eq!(minimal.sacrum.url, "https://vertebrae.dev");
        assert!(minimal.sacrum.token.is_none());

        let with_secrets = parse_config(
            "[typesafe]\napi_key = 'ts-secret'\nurl = 'https://secret.example'\n             [providers.custom]\nharness = 'codex'\nmodels = ['gpt-5']\napi_key = 'prov-secret'\n",
        )
        .unwrap();
        let debug_out = format!("{:?}", with_secrets.typesafe);
        assert!(!debug_out.contains("ts-secret"));
        assert!(!debug_out.contains("secret.example"));
        assert!(!format!("{:?}", with_secrets.providers).contains("prov-secret"));

        assert!(parse_config("[providers.bad]\nmodels = ['x']\n").is_err());

        let legacy = parse_config(
            "[local_chat_acp_agents.demo]\nname = 'Demo'\nexecutable = '/bin/demo'\nargs = ['--flag']\n",
        )
        .unwrap();
        let agents: Vec<_> = legacy.acp_agents().collect();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].1.args, vec!["--flag"]);
    }

    fn clear_vtb_env_vars() {
        unsafe {
            std::env::remove_var("VTB_URL");
            std::env::remove_var("VTB_TOKEN");
            std::env::remove_var("VTB_PROJECT_ID");
        }
    }

    #[test]
    #[serial]
    fn env_var_override_precedence_matrix() {
        clear_vtb_env_vars();

        let mut base = VertebraeConfigFile::default();
        base.sacrum.url = "https://file.example".into();
        base.sacrum.token = Some("file-tok".into());
        base.projects.insert(
            "demo".into(),
            ProjectSection {
                id: "proj-file".into(),
                path: "/nonexistent".into(),
            },
        );

        let from_file = SacrumConfig::load_for_project_from_config(base.clone(), "demo").unwrap();
        assert_eq!(from_file.base_url, "https://file.example");
        assert_eq!(from_file.api_token, "file-tok");
        assert_eq!(from_file.project_id, "proj-file");

        unsafe {
            std::env::set_var("VTB_URL", "https://env.example");
            std::env::set_var("VTB_TOKEN", "env-tok");
            std::env::set_var("VTB_PROJECT_ID", "proj-env");
        }

        let mut no_token = base.clone();
        no_token.sacrum.token = None;
        let overridden = SacrumConfig::load_from_config(no_token).unwrap();
        assert_eq!(overridden.base_url, "https://env.example");
        assert_eq!(overridden.api_token, "env-tok");
        assert_eq!(overridden.project_id, "proj-env");

        unsafe {
            std::env::set_var("VTB_URL", "");
            std::env::set_var("VTB_TOKEN", "");
        }
        let ignored_empty =
            SacrumConfig::load_for_project_from_config(base.clone(), "demo").unwrap();
        assert_eq!(ignored_empty.base_url, "https://file.example");
        assert_eq!(ignored_empty.api_token, "file-tok");

        clear_vtb_env_vars();
        let mut missing_tok = base;
        missing_tok.sacrum.token = None;
        assert!(SacrumConfig::load_for_project_from_config(missing_tok, "demo").is_err());
    }

    #[test]
    #[serial]
    fn resolve_project_root_handles_repo_worktree_and_outside_dir() {
        let original = std::env::current_dir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let worktree = dir.path().join("wt");
        std::fs::create_dir_all(&repo).unwrap();

        let run_git = |cwd: &Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .current_dir(cwd)
                .args(args)
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .output()
                .unwrap();
            assert!(status.status.success(), "{:?}", status);
        };

        run_git(&repo, &["init"]);
        std::fs::write(repo.join("README.md"), "hi").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-m", "init"]);
        run_git(
            &repo,
            &["worktree", "add", "-b", "wt", worktree.to_str().unwrap()],
        );

        std::env::set_current_dir(&worktree).unwrap();
        let resolved = resolve_project_root().unwrap();
        assert_eq!(resolved, repo.canonicalize().unwrap());

        let outside = tempfile::tempdir().unwrap();
        std::env::set_current_dir(outside.path()).unwrap();
        assert_eq!(
            resolve_project_root().unwrap(),
            outside.path().canonicalize().unwrap()
        );

        std::env::set_current_dir(original).unwrap();
    }
}

#[cfg(test)]
mod settings_persistence_tests {
    use super::*;

    fn patch_config(
        initial: Option<&str>,
        edit: impl FnOnce(&mut VertebraeConfigFile),
    ) -> (tempfile::TempDir, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        if let Some(content) = initial {
            std::fs::write(&path, content).unwrap();
        }

        let mut config = parse_config(initial.unwrap_or("")).unwrap();
        edit(&mut config);
        save_config_at(&path, &config).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        (dir, path, saved)
    }

    #[test]
    fn patching_preserves_comments_unknown_keys_inline_tables_and_permissions() {
        let initial = "# personal\nfuture = 'keep'\n[sacrum]\nurl = 'https://old.example' # ep\ntoken = 'tok'\ncustom = 42\n[typesafe]\napi_key = 'legacy-secret'\nother = 1\n[decision_model]\nenabled = true\nmodel = 'a'\n";
        let (_dir, path, text) = patch_config(Some(initial), |c| {
            c.sacrum.url = "https://new.example".into();
            c.typesafe.api_key = None;
            c.typesafe.api_key_secret = Some("11111111-1111-4111-8111-111111111111".into());
            c.decision_model.model = Some("b".into());
            c.observability.enabled = true;
            c.projects.insert(
                "p".into(),
                ProjectSection {
                    id: "id-1".into(),
                    path: "/p".into(),
                },
            );
        });

        assert!(text.contains("# personal") && text.contains("# ep"));
        assert!(
            text.contains("future = 'keep'")
                && text.contains("custom = 42")
                && text.contains("other = 1")
        );
        assert!(!text.contains("legacy-secret"));

        let stored = load_config_file_at(&path).unwrap();
        assert_eq!(stored.sacrum.url, "https://new.example");
        assert_eq!(stored.decision_model.model.as_deref(), Some("b"));
        assert!(stored.observability.enabled);
        assert_eq!(stored.projects["p"].id, "id-1");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let (_dir2, _path2, inline) = patch_config(
            Some("sacrum = { url = 'https://old.example', custom = 1 }\n"),
            |c| c.sacrum.url = "https://new.example".into(),
        );
        assert!(inline.contains("custom = 1"));
        assert_eq!(
            parse_config(&inline).unwrap().sacrum.url,
            "https://new.example"
        );
    }

    #[test]
    fn locking_stale_writers_and_malformed_file_safety() {
        use fs2::FileExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[typesafe]\napi_key_secret = 'ref'\n").unwrap();

        let snapshot = lock_config_snapshot_at(&path).unwrap();
        let writer = open_config_lock(&path).unwrap();
        assert!(writer.try_lock_exclusive().is_err());
        assert_eq!(
            snapshot.config().typesafe.api_key_secret.as_deref(),
            Some("ref")
        );
        drop(snapshot);
        writer.try_lock_exclusive().unwrap();
        drop(writer);

        let stale = parse_config("").unwrap();
        std::fs::write(&path, "# external\n").unwrap();
        assert!(
            save_config_at(&path, &stale)
                .unwrap_err()
                .to_string()
                .contains("changed on disk")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# external\n");

        let malformed = "token = 'do-not-print\n";
        std::fs::write(&path, malformed).unwrap();
        let err = save_config_at(&path, &VertebraeConfigFile::default()).unwrap_err();
        assert!(!err.to_string().contains("do-not-print"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), malformed);
    }
}
