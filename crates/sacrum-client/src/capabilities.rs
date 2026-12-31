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

/// One placement requirement, read as Sacrum reads it: `os:<name>`,
/// `tool:<name>`, `provider:<name>`, `harness:<name>` or a plain name.
enum PlacementRequirement {
    Os(String),
    Tool(String),
    Provider(String),
    Harness(String),
    Any(String),
}

impl PlacementRequirement {
    /// `None` for a blank name or an unknown prefix, which no machine meets.
    fn parse(requirement: &str) -> Option<Self> {
        let requirement = normalize_name(requirement);
        let (kind, name) = match requirement.split_once(':') {
            Some((kind, name)) => (Some(kind), name),
            None => (None, requirement.as_str()),
        };
        if name.is_empty() {
            return None;
        }

        let name = name.to_owned();
        match kind {
            Some("os") => Some(Self::Os(name)),
            Some("tool") => Some(Self::Tool(name)),
            Some("provider") => Some(Self::Provider(name)),
            Some("harness") => Some(Self::Harness(name)),
            Some(_) => None,
            None if name == "xcode" => Some(Self::Tool(name)),
            None => Some(Self::Any(name)),
        }
    }
}

/// Trims and lowercases a name exactly as Sacrum does. Unlike
/// `str::to_lowercase`, this ignores context, so a final `Σ` becomes `σ`.
pub(crate) fn normalize_name(name: &str) -> String {
    name.trim().chars().flat_map(char::to_lowercase).collect()
}

impl CapabilityReport {
    /// Whether this machine meets one placement requirement, whatever the
    /// letter case of `requirement` and `os`. Reported names must already be
    /// trimmed and lowercase, as daemons send them and Sacrum stores them.
    ///
    /// This follows the matching Sacrum applies when it admits a task.
    pub fn satisfies(&self, requirement: &str, os: &str) -> bool {
        let Some(requirement) = PlacementRequirement::parse(requirement) else {
            return false;
        };

        let os = normalize_name(os);
        let ready = |group: &BTreeMap<String, bool>, name: &str| group.get(name) == Some(&true);
        let has_tool = |name: &str| {
            let os_runs_it = name != "xcode" || matches!(os.as_str(), "macos" | "darwin");
            os_runs_it && ready(&self.tools, name)
        };

        match requirement {
            PlacementRequirement::Os(name) => name == os,
            PlacementRequirement::Tool(name) => has_tool(&name),
            PlacementRequirement::Provider(name) => ready(&self.providers, &name),
            PlacementRequirement::Harness(name) => ready(&self.harnesses, &name),
            PlacementRequirement::Any(name) => {
                name == os
                    || has_tool(&name)
                    || ready(&self.providers, &name)
                    || ready(&self.harnesses, &name)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use serde_json::Value;

    use super::*;

    /// A copy of Sacrum's `test/support/fixtures/capability_names.json`, which
    /// its admission tests run too.
    const SACRUM_FIXTURE: &str = include_str!("../fixtures/capability_names.json");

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
            (":macos", false, false),
            ("os:", false, false),
            ("", false, false),
        ] {
            assert_eq!(
                (
                    report.satisfies(requirement, "MacOS"),
                    report.satisfies(requirement, "Linux")
                ),
                (on_macos, on_linux),
                "{requirement}"
            );
        }
    }

    #[test]
    fn plain_xcode_only_means_the_tool() {
        let xcode = || BTreeMap::from([("xcode".to_owned(), true)]);
        let report = CapabilityReport {
            tools: BTreeMap::new(),
            providers: xcode(),
            harnesses: xcode(),
        };

        assert!(!report.satisfies("xcode", "macos"));
        assert!(report.satisfies("provider:xcode", "macos"));
    }

    #[test]
    fn an_unknown_os_meets_no_requirement() {
        let report = CapabilityReport::default();

        for requirement in ["", " ", "os:", "os:macos"] {
            assert!(!report.satisfies(requirement, " "), "{requirement:?}");
        }
    }

    #[test]
    fn requirements_match_the_shared_sacrum_fixture() {
        #[derive(Deserialize)]
        struct Case {
            name: String,
            reported: Value,
            /// `None` when Sacrum rejects the whole report.
            normalized: Option<Value>,
            requirements: BTreeMap<String, bool>,
        }

        let cases: Vec<Case> = serde_json::from_str(SACRUM_FIXTURE).unwrap();
        let accepted: Vec<_> = cases
            .iter()
            .filter_map(|case| Some((case, case.normalized.as_ref()?)))
            .collect();
        assert!(!accepted.is_empty());

        let report = |value: &Value| CapabilityReport::deserialize(value).unwrap();
        let normalize = |group: BTreeMap<String, bool>| -> BTreeMap<String, bool> {
            group
                .into_iter()
                .map(|(name, ready)| (normalize_name(&name), ready))
                .collect()
        };

        for (case, normalized) in accepted {
            let reported = report(&case.reported);
            let stored = report(normalized);
            assert_eq!(
                CapabilityReport {
                    tools: normalize(reported.tools),
                    providers: normalize(reported.providers),
                    harnesses: normalize(reported.harnesses),
                },
                stored,
                "{}",
                case.name
            );

            for (requirement, met) in &case.requirements {
                for os in ["macos", "MacOS", " MACOS\n"] {
                    assert_eq!(
                        stored.satisfies(requirement, os),
                        *met,
                        "{}: {requirement:?} on {os:?}",
                        case.name
                    );
                }
            }
        }
    }

    /// Lowercase and uppercase spellings, written out so that the property
    /// does not rely on the case mapping it checks. Names repeat across groups.
    const NAMES: [(&str, &str); 8] = [
        ("macos", "MACOS"),
        ("darwin", "DARWIN"),
        ("linux", "LINUX"),
        ("xcode", "XCODE"),
        ("git", "GIT"),
        ("é-tool", "É-TOOL"),
        ("λόγοσ", "ΛΌΓΟΣ"),
        ("a:b", "A:B"),
    ];
    const KINDS: [(&str, &str); 4] = [
        ("os", "OS"),
        ("tool", "TOOL"),
        ("provider", "PROVIDER"),
        ("harness", "HARNESS"),
    ];
    const UNSUPPORTED: [(&str, &str); 4] = [
        ("region", "REGION"),
        ("tools", "TOOLS"),
        ("cpu_cores", "CPU_CORES"),
        ("", ""),
    ];

    fn spell(tc: &TestCase, (lower, upper): (&str, &str)) -> String {
        lower
            .chars()
            .zip(upper.chars())
            .map(|(lower, upper)| {
                if tc.draw(gs::booleans()) {
                    upper
                } else {
                    lower
                }
            })
            .collect()
    }

    fn pad(tc: &TestCase, text: &str) -> String {
        let padding = || gs::sampled_from(vec!["", " ", "\t", "\n", "\u{a0}"]);
        format!("{}{text}{}", tc.draw(padding()), tc.draw(padding()))
    }

    /// The oracle lists what the machine offers as `(kind, name)` facts, and a
    /// requirement is met when it names one of them.
    #[hegel::test(test_cases = 1000)]
    fn only_an_offered_capability_meets_a_requirement(tc: TestCase) {
        let index = |max: usize| gs::integers::<usize>().max_value(max);
        let os = NAMES[tc.draw(index(2))];
        let mut offered = vec![("os", os.0)];

        let mut group = |kind: &'static str| -> BTreeMap<String, bool> {
            let mut reported = BTreeMap::new();
            for (name, _) in NAMES {
                let readiness = [None, Some(false), Some(true)][tc.draw(index(2))];
                let Some(ready) = readiness else { continue };

                reported.insert(name.to_owned(), ready);
                let needs_mac = kind == "tool" && name == "xcode";
                if ready && !(needs_mac && os.0 == "linux") {
                    offered.push((kind, name));
                }
            }
            reported
        };
        let report = CapabilityReport {
            tools: group("tool"),
            providers: group("provider"),
            harnesses: group("harness"),
        };

        let name = NAMES[tc.draw(index(NAMES.len() - 1))];
        let spelled_name = spell(&tc, name);
        let (requirement, expected) = match tc.draw(index(8)) {
            // A plain name with a colon would read as a prefix.
            0..=2 if name.0 != "a:b" => {
                let expected = offered.iter().any(|(kind, offered_name)| {
                    *offered_name == name.0 && (name.0 != "xcode" || *kind == "tool")
                });
                (spelled_name, expected)
            }
            0..=6 => {
                let kind = KINDS[tc.draw(index(KINDS.len() - 1))];
                let requirement = format!("{}:{spelled_name}", spell(&tc, kind));
                (requirement, offered.contains(&(kind.0, name.0)))
            }
            7 => {
                let kind = UNSUPPORTED[tc.draw(index(UNSUPPORTED.len() - 1))];
                (format!("{}:{spelled_name}", spell(&tc, kind)), false)
            }
            _ => {
                let kind = KINDS[tc.draw(index(KINDS.len() - 1))];
                (format!("{}:", spell(&tc, kind)), false)
            }
        };

        let requirement = pad(&tc, &requirement);
        let spelled_os = spell(&tc, os);
        let os = pad(&tc, &spelled_os);
        assert_eq!(
            report.satisfies(&requirement, &os),
            expected,
            "{requirement:?} on {os:?}"
        );
    }
}
