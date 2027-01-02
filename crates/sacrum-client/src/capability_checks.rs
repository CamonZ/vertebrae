//! `[[capability_checks]]` in `config.toml`: commands with which the owner of a
//! machine says how to check a tool or service.
//!
//! Only this file can name a command. Sacrum and repositories cannot, and the
//! command stays out of Debug output because its arguments can hold secrets.

use std::collections::HashSet;
use std::fmt;
use std::ops::RangeInclusive;
use std::path::Path;

use serde::{Deserialize, Serialize};
use vertebrae_core::ProjectId;

const MAX_CHECKS: usize = 32;
const MAX_NAME_LENGTH: usize = 64;
const TIMEOUT_SECONDS: RangeInclusive<u64> = 1..=10;
const CACHE_SECONDS: RangeInclusive<u64> = 20..=300;

/// How Sacrum recognizes credentials that could pass as a name. It refuses a
/// whole report because of one.
const CREDENTIAL_PREFIXES: [&str; 21] = [
    "sac_",
    "sacd_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxa-",
    "xoxb-",
    "xoxe-",
    "xoxo-",
    "xoxp-",
    "xoxr-",
    "xoxs-",
    "sk-",
    "sk_live_",
    "rk_live_",
    "npm_",
    "hf_",
];
const MIN_CREDENTIAL_LENGTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckedKind {
    Tool,
    Service,
}

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityCheck {
    pub kind: CheckedKind,
    pub name: String,
    /// The program, by absolute path or by name, and its arguments.
    pub command: Vec<String>,
    /// Runs in this project's checkout and counts only for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
    /// How long a result is used before the command runs again.
    #[serde(default = "default_cache_seconds")]
    pub cache_seconds: u64,
}

fn default_timeout_seconds() -> u64 {
    5
}

fn default_cache_seconds() -> u64 {
    60
}

impl fmt::Debug for CapabilityCheck {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CapabilityCheck")
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("project_id", &self.project_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidCapabilityCheck {
    #[error("there can be at most {MAX_CHECKS} capability checks")]
    TooMany,
    #[error(
        "a capability name has up to {MAX_NAME_LENGTH} lowercase letters, digits, dots, dashes, underscores and plus signs, starts with a letter or digit, and is no credential"
    )]
    Name,
    #[error("the command of '{0}' must start with an absolute path or the name of a program")]
    Command(String),
    #[error("timeout_seconds of '{0}' must be from 1 to 10")]
    Timeout(String),
    #[error("cache_seconds of '{0}' must be from 20 to 300")]
    Cache(String),
    #[error("'{0}' is checked twice")]
    Repeated(String),
}

/// Valid checks, each of a different capability or project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<CapabilityCheck>", into = "Vec<CapabilityCheck>")]
pub struct CapabilityChecks(Vec<CapabilityCheck>);

impl CapabilityChecks {
    pub fn iter(&self) -> impl Iterator<Item = &CapabilityCheck> {
        self.0.iter()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<CapabilityChecks> for Vec<CapabilityCheck> {
    fn from(checks: CapabilityChecks) -> Self {
        checks.0
    }
}

impl TryFrom<Vec<CapabilityCheck>> for CapabilityChecks {
    type Error = InvalidCapabilityCheck;

    fn try_from(checks: Vec<CapabilityCheck>) -> Result<Self, Self::Error> {
        if checks.len() > MAX_CHECKS {
            return Err(InvalidCapabilityCheck::TooMany);
        }

        let mut seen = HashSet::new();
        for check in &checks {
            check.validate()?;
            if !seen.insert((check.kind, &check.name, check.project_id)) {
                return Err(InvalidCapabilityCheck::Repeated(check.name.clone()));
            }
        }
        Ok(Self(checks))
    }
}

impl CapabilityCheck {
    fn validate(&self) -> Result<(), InvalidCapabilityCheck> {
        if !is_name(&self.name) || holds_credential(&self.name) {
            return Err(InvalidCapabilityCheck::Name);
        }

        let name = || self.name.clone();
        if !self.command.first().is_some_and(|it| is_program(it)) {
            return Err(InvalidCapabilityCheck::Command(name()));
        }
        if !TIMEOUT_SECONDS.contains(&self.timeout_seconds) {
            return Err(InvalidCapabilityCheck::Timeout(name()));
        }
        if !CACHE_SECONDS.contains(&self.cache_seconds) {
            return Err(InvalidCapabilityCheck::Cache(name()));
        }
        Ok(())
    }
}

/// The names that Sacrum's `Capabilities.normalize_name` leaves as they are.
fn is_name(name: &str) -> bool {
    let is_alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();

    name.len() <= MAX_NAME_LENGTH
        && name.bytes().next().is_some_and(is_alphanumeric)
        && name
            .bytes()
            .all(|byte| is_alphanumeric(byte) || b"._+-".contains(&byte))
}

fn holds_credential(name: &str) -> bool {
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let bytes = name.as_bytes();

    (0..bytes.len())
        .filter(|&start| start == 0 || !is_word(bytes[start - 1]))
        .any(|start| {
            CREDENTIAL_PREFIXES
                .iter()
                .filter_map(|prefix| name[start..].strip_prefix(prefix))
                .any(|secret| {
                    let length = secret
                        .bytes()
                        .take_while(|&byte| is_word(byte) || byte == b'-')
                        .count();
                    length >= MIN_CREDENTIAL_LENGTH
                })
        })
}

/// A relative path would run whatever the working directory holds.
fn is_program(program: &str) -> bool {
    let is_bare_name = !program.trim().is_empty() && !program.contains('/');
    is_bare_name || Path::new(program).is_absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str) -> CapabilityCheck {
        CapabilityCheck {
            kind: CheckedKind::Service,
            name: name.into(),
            command: vec!["redis-cli".into(), "ping".into()],
            project_id: None,
            timeout_seconds: default_timeout_seconds(),
            cache_seconds: default_cache_seconds(),
        }
    }

    fn rejection(change: impl FnOnce(&mut CapabilityCheck)) -> Option<InvalidCapabilityCheck> {
        let mut changed = check("redis");
        change(&mut changed);
        CapabilityChecks::try_from(vec![changed]).err()
    }

    #[test]
    fn names_are_those_sacrum_accepts() {
        for name in [
            "redis",
            "c++",
            "7zip",
            "my_db-2.x",
            "risk-assessment-service",
        ] {
            assert_eq!(rejection(|it| it.name = name.into()), None, "{name}");
        }

        let long = "a".repeat(65);
        for name in [
            "",
            "Redis",
            " redis",
            "-x",
            "/usr/bin/redis",
            "redis ping",
            "redis\n",
            "rédis",
            &long,
            "ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "my-sk-aaaaaaaaaaaaaaaaaaaa",
            "hf_aaaaaaaaaaaaaaaaaaaa",
        ] {
            assert_eq!(
                rejection(|it| it.name = name.into()),
                Some(InvalidCapabilityCheck::Name),
                "{name}"
            );
        }
    }

    #[test]
    fn commands_and_bounds_are_checked() {
        use InvalidCapabilityCheck::{Cache, Command, Timeout};

        for command in [vec![], vec![""], vec!["./check"], vec!["scripts/check"]] {
            let command: Vec<String> = command.into_iter().map(str::to_owned).collect();
            assert_eq!(
                rejection(|it| it.command = command),
                Some(Command("redis".into()))
            );
        }
        assert_eq!(rejection(|it| it.command = vec!["/opt/check".into()]), None);

        for (seconds, valid) in [(0, false), (1, true), (10, true), (11, false)] {
            let expected = (!valid).then(|| Timeout("redis".into()));
            assert_eq!(rejection(|it| it.timeout_seconds = seconds), expected);
        }
        for (seconds, valid) in [(19, false), (20, true), (300, true), (301, false)] {
            let expected = (!valid).then(|| Cache("redis".into()));
            assert_eq!(rejection(|it| it.cache_seconds = seconds), expected);
        }
    }

    #[test]
    fn a_capability_is_checked_once_per_project() {
        let in_project = CapabilityCheck {
            project_id: Some(ProjectId::new_v4()),
            ..check("redis")
        };
        let tool = CapabilityCheck {
            kind: CheckedKind::Tool,
            ..check("redis")
        };
        let distinct = vec![check("redis"), in_project.clone(), tool];
        assert!(CapabilityChecks::try_from(distinct).is_ok());

        let repeated = CapabilityChecks::try_from(vec![in_project.clone(), in_project]);
        assert_eq!(
            repeated,
            Err(InvalidCapabilityCheck::Repeated("redis".into()))
        );

        let many: Vec<_> = (0..33).map(|n| check(&format!("redis{n}"))).collect();
        assert_eq!(
            CapabilityChecks::try_from(many),
            Err(InvalidCapabilityCheck::TooMany)
        );
    }

    #[test]
    fn debug_output_has_no_command() {
        let mut secret = check("redis");
        secret.command.push("--pass=hunter2".into());

        let debug = format!("{:?}", CapabilityChecks::try_from(vec![secret]).unwrap());

        assert!(
            debug.contains("redis") && !debug.contains("hunter2"),
            "{debug}"
        );
    }

    #[test]
    fn the_config_file_is_read_and_written_with_its_defaults() {
        use crate::config::VertebraeConfigFile;

        let content = r#"
            [[capability_checks]]
            kind = "service"
            name = "redis"
            command = ["redis-cli", "ping"]
        "#;
        let config: VertebraeConfigFile = toml::from_str(content).unwrap();
        assert_eq!(config.capability_checks.0, [check("redis")]);

        let written = toml::to_string(&config).unwrap();
        let read: VertebraeConfigFile = toml::from_str(&written).unwrap();
        assert_eq!(read.capability_checks, config.capability_checks);

        let unchecked = toml::to_string(&VertebraeConfigFile::default()).unwrap();
        assert!(!unchecked.contains("capability_checks"));

        for invalid in [
            content.replace("redis\"", "/redis\""),
            content.replace("kind", "shell = true\nkind"),
            content.replace("service", "os"),
            content.repeat(2),
        ] {
            assert!(
                toml::from_str::<VertebraeConfigFile>(&invalid).is_err(),
                "{invalid}"
            );
        }
    }
}
