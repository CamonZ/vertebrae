//! Sanitized daemon telemetry sent to Sacrum over the daemon channel.
//!
//! This module deliberately exposes only stable, user-visible metadata. In
//! particular, reports never contain credentials, executable paths, startup
//! diagnostics, project identifiers, or capacity information.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use vertebrae_core::StepHarness;

use crate::capabilities::DaemonCapabilities;

pub const REPORT_VERSION: u8 = 1;

/// Application heartbeat interval. Phoenix protocol heartbeats are separate
/// and do not update Sacrum's daemon liveness metrics.
pub const HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CapabilityReport {
    pub tools: BTreeMap<String, bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<String, bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub harnesses: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DaemonReport {
    pub version: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    pub capabilities: CapabilityReport,
}

impl CapabilityReport {
    /// Whether this machine meets one placement requirement, such as
    /// `os:macos`, `tool:xcode`, `provider:openai`, `harness:codex` or a plain
    /// name. This follows the matching Sacrum applies when it admits a task.
    pub fn satisfies(&self, requirement: &str, os: &str) -> bool {
        let requirement = requirement.trim().to_lowercase();
        let ready = |group: &BTreeMap<String, bool>, name: &str| group.get(name) == Some(&true);

        match requirement.split_once(':') {
            Some(("os", name)) => name == os,
            Some(("tool", name)) => ready(&self.tools, name),
            Some(("provider", name)) => ready(&self.providers, name),
            Some(("harness", name)) => ready(&self.harnesses, name),
            Some(_) => false,
            None => {
                requirement == os
                    || [&self.tools, &self.providers, &self.harnesses]
                        .into_iter()
                        .any(|group| ready(group, &requirement))
            }
        }
    }
}

impl DaemonReport {
    /// Build a report, checking tools and provider executables as it does so.
    /// Only names and readiness are included, never paths or diagnostics.
    pub fn from_capabilities(
        daemon_id: &str,
        capabilities: &DaemonCapabilities,
        started_at: DateTime<Utc>,
    ) -> Self {
        Self {
            version: REPORT_VERSION,
            daemon_id: non_empty(daemon_id).map(str::to_owned),
            daemon_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            os: Some(capabilities.platform.os().to_owned()),
            architecture: Some(std::env::consts::ARCH.to_owned()),
            host: host_name(),
            started_at: Some(started_at.to_rfc3339()),
            capabilities: capability_report(capabilities),
        }
    }

    pub fn payload(&self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(self)
    }

    /// Sacrum accepts an empty heartbeat as a liveness-only update.
    pub fn heartbeat_payload() -> Value {
        serde_json::json!({})
    }
}

pub(crate) fn capability_report(capabilities: &DaemonCapabilities) -> CapabilityReport {
    let mut providers = BTreeMap::new();
    let mut harnesses = BTreeMap::new();

    for (harness, provider_name, harness_name) in [
        (StepHarness::Claude, "anthropic", "claude_code"),
        (StepHarness::Codex, "openai", "codex"),
    ] {
        if !capabilities.harnesses.contains_key(&harness)
            && capabilities.provider_binaries.get(harness).is_none()
        {
            continue;
        }
        let available = capabilities.check_harness(harness).is_ok();
        providers.insert(provider_name.to_owned(), available);
        harnesses.insert(harness_name.to_owned(), available);
    }
    if capabilities.typesafe_configured() {
        providers.insert("typesafe".into(), true);
        harnesses.insert("typesafe".into(), true);
    }
    // Custom providers are advertised by ID only; endpoints and credentials
    // never leave the daemon.
    for (id, profile) in &capabilities.provider_profiles {
        let available = capabilities.custom_provider_available(id, profile);
        providers.insert(id.to_string(), available);
        if profile.harness == StepHarness::Acp {
            let ready = harnesses.entry("acp".into()).or_insert(false);
            *ready |= available;
        }
    }

    CapabilityReport {
        tools: capabilities.platform.tools(&capabilities.shell_path),
        providers,
        harnesses,
    }
}

fn host_name() -> Option<String> {
    ["HOSTNAME", "COMPUTERNAME"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok())
        .and_then(|value| sanitize_string(&value))
}

fn non_empty(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn sanitize_string(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().any(char::is_control) {
        return None;
    }
    Some(value.chars().take(256).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{DaemonCapabilities, HarnessCapability};
    use crate::helpers::{ProviderBinaries, ProviderDiscoveryDiagnostics};
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn capabilities(anthropic: Option<&str>, openai: Option<&str>) -> DaemonCapabilities {
        DaemonCapabilities {
            platform: crate::HostPlatform::current(),
            harnesses: HashMap::from([
                (
                    StepHarness::Claude,
                    HarnessCapability {
                        executable: anthropic.map(PathBuf::from),
                        discovery_diagnostic: None,
                    },
                ),
                (
                    StepHarness::Codex,
                    HarnessCapability {
                        executable: openai.map(PathBuf::from),
                        discovery_diagnostic: None,
                    },
                ),
            ]),
            provider_binaries: ProviderBinaries {
                anthropic: anthropic.map(PathBuf::from),
                openai: openai.map(PathBuf::from),
            },
            shell_path: "/secret/shell/path".into(),
            installed_skills_roots: vec![PathBuf::from("/secret/skills")],
            installed_skills_diagnostic: Some("secret diagnostic".into()),
            claude_plugin_dir: vertebrae_installer::ClaudePluginDirResolution {
                plugin_root: Some(PathBuf::from("/secret/plugin")),
                warning: Some("secret warning".into()),
            },
            typesafe_api_key: None,
            typesafe_api_key_secret: None,
            typesafe_base_url: None,
            typesafe_url: None,
            provider_config_path: None,
            provider_profiles: Default::default(),
        }
    }

    fn report(capabilities: &DaemonCapabilities) -> DaemonReport {
        DaemonReport::from_capabilities(
            "33333333-3333-3333-3333-333333333333",
            capabilities,
            DateTime::from_timestamp(1_789_725_600, 0).unwrap(),
        )
    }

    /// An executable every Unix test host has.
    const PRESENT: &str = "/bin/sh";

    #[test]
    fn report_wire_format_holds_only_names_and_readiness() {
        let mut caps = capabilities(Some(PRESENT), None);
        caps.platform = crate::HostPlatform::Other { os: "linux".into() };
        caps.typesafe_api_key = Some("secret key".into());
        caps.typesafe_url = Some("https://secret.example".into());

        let mut payload = report(&caps).payload().unwrap();
        payload.as_object_mut().unwrap().remove("host");

        assert_eq!(
            payload,
            serde_json::json!({
                "version": 1,
                "daemon_id": "33333333-3333-3333-3333-333333333333",
                "daemon_version": env!("CARGO_PKG_VERSION"),
                "os": "linux",
                "architecture": std::env::consts::ARCH,
                "started_at": "2026-09-18T10:00:00+00:00",
                "capabilities": {
                    "tools": {"git": false},
                    "providers": {"anthropic": true, "openai": false, "typesafe": true},
                    "harnesses": {"claude_code": true, "codex": false, "typesafe": true},
                },
            })
        );
    }

    #[test]
    fn report_advertises_custom_provider_ids_without_secrets() {
        let mut caps = capabilities(Some(PRESENT), None);
        for (id, harness, api_key) in [
            ("openrouter", StepHarness::Claude, Some("provider-secret")),
            ("local", StepHarness::Codex, Some("provider-secret")),
            ("lost-key", StepHarness::Claude, None),
        ] {
            caps.provider_profiles.insert(
                vertebrae_core::ProviderId::new(id).unwrap(),
                vertebrae_core::ProviderProfile {
                    base_url: Some("https://secret-endpoint.example".into()),
                    api_key: api_key.map(str::to_owned),
                    api_key_env: Some("VTB_TEST_UNSET_PROVIDER_KEY".into()),
                    models: vec!["model-a".into()],
                    ..vertebrae_core::ProviderProfile::new(harness)
                },
            );
        }

        let payload = report(&caps).payload().unwrap();

        let providers = &payload["capabilities"]["providers"];
        assert_eq!(providers["openrouter"], true);
        assert_eq!(providers["local"], false);
        assert_eq!(providers["lost-key"], false);
        for private in ["provider-secret", "secret-endpoint", "VTB_TEST"] {
            assert!(!payload.to_string().contains(private), "{private}");
        }
    }

    #[test]
    fn provider_is_unavailable_once_its_executable_is_gone() {
        let temp = tempfile::tempdir().unwrap();
        let cli = vertebrae_test_executables::fake_executable(temp.path(), "claude", "").unwrap();
        let caps = capabilities(cli.to_str(), None);
        assert!(report(&caps).capabilities.providers["anthropic"]);

        std::fs::remove_file(cli).unwrap();

        let lost = report(&caps).capabilities;
        assert!(!lost.providers["anthropic"]);
        assert!(!lost.harnesses["claude_code"]);
    }

    /// The cases mirror `LocationAdmission.matches?` in Sacrum.
    #[test]
    fn requirements_match_like_sacrum_admission() {
        let ready = |names: &[&str]| -> BTreeMap<String, bool> {
            names
                .iter()
                .map(|name| ((*name).to_owned(), true))
                .collect()
        };
        let mut report = CapabilityReport {
            tools: ready(&["git", "xcode"]),
            providers: ready(&["openai"]),
            harnesses: ready(&["codex"]),
        };
        report.providers.insert("anthropic".into(), false);

        for (requirement, expected) in [
            ("os:macos", true),
            ("macos", true),
            (" Tool:Xcode ", true),
            ("xcode", true),
            ("provider:openai", true),
            ("openai", true),
            ("harness:codex", true),
            ("codex", true),
            ("os:linux", false),
            ("linux", false),
            ("tool:docker", false),
            ("tool:openai", false),
            ("provider:anthropic", false),
            ("anthropic", false),
            ("region:eu", false),
            ("", false),
        ] {
            assert_eq!(
                report.satisfies(requirement, "macos"),
                expected,
                "{requirement:?}"
            );
        }
    }

    #[test]
    fn heartbeat_payload_is_empty() {
        assert_eq!(DaemonReport::heartbeat_payload(), serde_json::json!({}));
    }

    #[test]
    fn control_characters_are_not_published_as_hostnames() {
        assert_eq!(sanitize_string("host\nname"), None);
        assert_eq!(sanitize_string(" host "), Some("host".into()));
    }

    #[allow(dead_code)]
    fn _diagnostics_remain_unpublished(_: ProviderDiscoveryDiagnostics) {}
}
