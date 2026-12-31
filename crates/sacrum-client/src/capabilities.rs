//! What a location can run, and whether that meets a placement requirement.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The names a daemon reports, each with whether it is ready for use.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapabilityReport {
    #[serde(default)]
    pub tools: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub harnesses: BTreeMap<String, bool>,
}

impl CapabilityReport {
    /// Whether this machine meets one placement requirement, such as
    /// `os:macos`, `tool:xcode`, `provider:openai`, `harness:codex` or a plain
    /// name. This follows the matching Sacrum applies when it admits a task.
    pub fn satisfies(&self, requirement: &str, os: &str) -> bool {
        let requirement = requirement.trim().to_lowercase();
        let os = os.to_lowercase();
        let ready = |group: &BTreeMap<String, bool>, name: &str| group.get(name) == Some(&true);
        let has_tool = |name: &str| {
            let os_runs_it = name != "xcode" || matches!(os.as_str(), "macos" | "darwin");
            os_runs_it && ready(&self.tools, name)
        };

        match requirement.split_once(':') {
            Some(("os", name)) => name == os,
            Some(("tool", name)) => has_tool(name),
            Some(("provider", name)) => ready(&self.providers, name),
            Some(("harness", name)) => ready(&self.harnesses, name),
            Some(_) => false,
            None => {
                requirement == os
                    || has_tool(&requirement)
                    || ready(&self.providers, &requirement)
                    || ready(&self.harnesses, &requirement)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        for (requirement, on_macos, on_linux) in [
            ("os:macos", true, false),
            ("macos", true, false),
            ("os:linux", false, true),
            ("linux", false, true),
            (" Tool:Xcode ", true, false),
            ("xcode", true, false),
            ("tool:git", true, true),
            ("provider:openai", true, true),
            ("openai", true, true),
            ("harness:codex", true, true),
            ("codex", true, true),
            ("tool:docker", false, false),
            ("tool:openai", false, false),
            ("provider:anthropic", false, false),
            ("anthropic", false, false),
            ("provider:codex", false, false),
            ("region:eu", false, false),
            ("", false, false),
        ] {
            assert_eq!(
                (
                    report.satisfies(requirement, "macos"),
                    report.satisfies(requirement, "Linux")
                ),
                (on_macos, on_linux),
                "{requirement}"
            );
        }
    }
}
