//! Policies as text, such as `tool:rust >=1.85 <2 or service:docker`, which is
//! how Sacrum spells them in its decisions, and what Sacrum accepts in one.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use super::{
    CapabilityKind, PlacementAlternative, PlacementPolicy, PlacementRequirement, ResourceQuantity,
};
use crate::capabilities::normalize_name;
use crate::daemon_service::DaemonServiceError;
use crate::resources::PlacementRequest;

const LONGEST_NAME: usize = 64;
const MOST_REQUIREMENTS: usize = 32;
const MOST_ALTERNATIVES: usize = 8;

/// The largest whole number that every JSON reader keeps exact.
const LARGEST_AMOUNT: u64 = 9_007_199_254_740_991;

/// One to four numeric components, of which missing ones count as zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version([u64; 4]);

impl Version {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut components = [0; 4];
        let mut given = text.split('.');
        for component in &mut components {
            let Some(digits) = given.next() else { break };
            if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            *component = digits.parse().ok()?;
        }
        given.next().is_none().then_some(Self(components))
    }
}

fn invalid(field: &'static str, message: impl Into<String>) -> DaemonServiceError {
    DaemonServiceError::InvalidInput {
        field,
        message: message.into(),
    }
}

impl CapabilityKind {
    fn name(self) -> &'static str {
        match self {
            Self::Os => "os",
            Self::Tool => "tool",
            Self::Service => "service",
            Self::Provider => "provider",
            Self::Harness => "harness",
        }
    }

    fn has_versions(self) -> bool {
        matches!(self, Self::Tool | Self::Service)
    }

    fn parse(name: &str) -> Option<Self> {
        [
            Self::Os,
            Self::Tool,
            Self::Service,
            Self::Provider,
            Self::Harness,
        ]
        .into_iter()
        .find(|kind| kind.name() == name)
    }
}

impl fmt::Display for PlacementAlternative {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind.name(), self.name)?;
        if let Some(minimum) = &self.minimum_version {
            write!(f, " >={minimum}")?;
        }
        if let Some(below) = &self.below_version {
            write!(f, " <{below}")?;
        }
        Ok(())
    }
}

impl fmt::Display for PlacementRequirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, alternative) in self.any_of.iter().enumerate() {
            if index > 0 {
                f.write_str(" or ")?;
            }
            alternative.fmt(f)?;
        }
        Ok(())
    }
}

impl fmt::Display for ResourceQuantity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.name, self.amount)
    }
}

impl FromStr for PlacementRequirement {
    type Err = DaemonServiceError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let any_of = words
            .split(|word| word.eq_ignore_ascii_case("or"))
            .map(alternative)
            .collect::<Result<_, _>>()?;
        Self { any_of }.checked()
    }
}

fn alternative(words: &[&str]) -> Result<PlacementAlternative, DaemonServiceError> {
    let malformed = || {
        let text = words.join(" ");
        invalid(
            "requirement",
            format!(
                "'{text}' must look like os:linux or tool:rust >=1.85 <2, \
                 with `or` between alternatives"
            ),
        )
    };

    let (capability, range) = words.split_first().ok_or_else(malformed)?;
    let (kind, name) = capability.split_once(':').ok_or_else(malformed)?;
    let mut alternative = PlacementAlternative {
        kind: CapabilityKind::parse(&kind.to_lowercase()).ok_or_else(malformed)?,
        name: name.to_owned(),
        minimum_version: None,
        below_version: None,
    };

    for bound in range {
        let (slot, version) = if let Some(version) = bound.strip_prefix(">=") {
            (&mut alternative.minimum_version, version)
        } else if let Some(version) = bound.strip_prefix('<') {
            (&mut alternative.below_version, version)
        } else {
            return Err(malformed());
        };
        if slot.replace(version.to_owned()).is_some() {
            return Err(malformed());
        }
    }
    Ok(alternative)
}

impl FromStr for ResourceQuantity {
    type Err = DaemonServiceError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let malformed = || {
            invalid(
                "resource",
                "each must look like memory_mib:8192 or accelerator:cuda:1",
            )
        };

        let (name, amount) = text.rsplit_once(':').ok_or_else(malformed)?;
        let name = match name.split_once(':') {
            Some((prefix, kind)) => {
                let kind = checked_name(kind).map_err(|_| malformed())?;
                format!("{}:{kind}", prefix.trim())
            }
            None => name.trim().to_owned(),
        };

        let request = PlacementRequest::parse(&[format!("{name}:{}", amount.trim())]);
        let (name, amount) = request.resources.into_iter().next().ok_or_else(malformed)?;
        if amount > LARGEST_AMOUNT {
            return Err(malformed());
        }
        Ok(Self { name, amount })
    }
}

fn checked_name(name: &str) -> Result<String, DaemonServiceError> {
    let normalized = normalize_name(name);
    let allowed = |letter: char| letter.is_ascii_alphanumeric() || "._-+".contains(letter);

    if normalized.is_empty() {
        return Err(invalid("requirement", "a name is missing"));
    }
    if normalized.len() > LONGEST_NAME || !normalized.chars().all(allowed) {
        return Err(invalid(
            "requirement",
            format!(
                "a name must have at most {LONGEST_NAME} letters, digits, dots, \
                 dashes, underscores or plus signs"
            ),
        ));
    }
    Ok(normalized)
}

impl PlacementAlternative {
    fn checked(&self) -> Result<Self, DaemonServiceError> {
        let bound = |version: &Option<String>| -> Result<Option<Version>, DaemonServiceError> {
            let Some(text) = version else { return Ok(None) };
            Version::parse(text).map(Some).ok_or_else(|| {
                invalid(
                    "requirement",
                    format!("the version '{text}' must be one to four numbers, such as 1.85"),
                )
            })
        };

        let checked = Self {
            name: checked_name(&self.name)?,
            ..self.clone()
        };
        let range = (bound(&self.minimum_version)?, bound(&self.below_version)?);
        if range != (None, None) && !self.kind.has_versions() {
            return Err(invalid(
                "requirement",
                format!("{checked}: only tools and services have versions"),
            ));
        }
        if let (Some(minimum), Some(below)) = range
            && minimum.cmp(&below) != Ordering::Less
        {
            return Err(invalid(
                "requirement",
                format!("{checked}: no version is in this range"),
            ));
        }
        Ok(checked)
    }
}

impl PlacementRequirement {
    fn checked(&self) -> Result<Self, DaemonServiceError> {
        if !(1..=MOST_ALTERNATIVES).contains(&self.any_of.len()) {
            return Err(invalid(
                "requirement",
                format!("each needs 1 to {MOST_ALTERNATIVES} alternatives"),
            ));
        }
        let any_of = self
            .any_of
            .iter()
            .map(PlacementAlternative::checked)
            .collect::<Result<_, _>>()?;
        Ok(Self { any_of })
    }
}

impl PlacementPolicy {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The policy as Sacrum would store it, or what Sacrum would refuse.
    pub(crate) fn checked(&self) -> Result<Self, DaemonServiceError> {
        if self.requirements.len() > MOST_REQUIREMENTS {
            return Err(invalid(
                "requirement",
                format!("there can be at most {MOST_REQUIREMENTS}"),
            ));
        }
        let requirements = self
            .requirements
            .iter()
            .map(PlacementRequirement::checked)
            .collect::<Result<_, _>>()?;

        let resources = self
            .resources
            .iter()
            .map(|resource| resource.to_string().parse())
            .collect::<Result<Vec<ResourceQuantity>, _>>()?;
        let mut names = HashSet::new();
        if let Some(repeated) = resources.iter().find(|each| !names.insert(&each.name)) {
            return Err(invalid(
                "resource",
                format!("{} is there more than once", repeated.name),
            ));
        }

        let mut ids = HashSet::new();
        let mut repository_ids = self.repository_ids.clone();
        repository_ids.retain(|id| ids.insert(*id));

        Ok(Self {
            repository_ids,
            requirements,
            resources,
        })
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use serde_json::Value;

    use super::*;

    /// Builds the text and the value side by side, so that the expected result
    /// never depends on the parser or the formatter.
    fn draw_alternative(tc: &TestCase) -> (String, PlacementAlternative) {
        let (prefix, kind) = tc.draw(gs::sampled_from(vec![
            ("os", CapabilityKind::Os),
            ("tool", CapabilityKind::Tool),
            ("service", CapabilityKind::Service),
            ("provider", CapabilityKind::Provider),
            ("harness", CapabilityKind::Harness),
        ]));
        let name = tc.draw(gs::sampled_from(vec![
            "rust", "c++", "or", "node-20", "a.b_c",
        ]));
        let mut text = format!("{prefix}:{name}");
        let mut alternative = PlacementAlternative {
            kind,
            name: name.to_owned(),
            minimum_version: None,
            below_version: None,
        };

        if matches!(prefix, "tool" | "service") {
            let major = tc.draw(gs::integers::<u64>().max_value(99));
            if tc.draw(gs::booleans()) {
                text += &format!(" >={major}.5");
                alternative.minimum_version = Some(format!("{major}.5"));
            }
            if tc.draw(gs::booleans()) {
                text += &format!(" <{}", major + 1);
                alternative.below_version = Some((major + 1).to_string());
            }
        }
        (text, alternative)
    }

    #[hegel::test(test_cases = 300)]
    fn requirements_read_and_print_the_same_text(tc: TestCase) {
        let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
        let (texts, any_of): (Vec<String>, Vec<_>) =
            (0..count).map(|_| draw_alternative(&tc)).unzip();
        let text = texts.join(" or ");
        let requirement = PlacementRequirement { any_of };

        assert_eq!(requirement.to_string(), text);
        assert_eq!(text.parse::<PlacementRequirement>().unwrap(), requirement);
    }

    #[test]
    fn malformed_requirements_and_resources_are_refused() {
        for text in [
            "",
            "rust",
            "tool:",
            "disk:big",
            "tool:rust or",
            "or tool:rust",
            "tool:rust 1.85",
            "tool:rust >=1 >=2",
            "tool:rust >=one",
            "tool:rust >=1.2.3.4.5",
            "tool:rust >=1.",
            "tool:rust >=2 <2.0",
            "os:macos >=15",
            "tool:/usr/bin/rustc",
            "tool:a or tool:a or tool:a or tool:a or tool:a or tool:a or tool:a or tool:a or tool:a",
        ] {
            assert!(text.parse::<PlacementRequirement>().is_err(), "{text}");
        }
        for text in [
            "",
            "memory",
            "memory_mib:0",
            "memory_mib:-1",
            "cpu:4",
            "cpu_cores:1 2",
        ] {
            assert!(text.parse::<ResourceQuantity>().is_err(), "{text}");
        }

        let cuda: ResourceQuantity = " Accelerator:CUDA:2 ".parse().unwrap();
        assert_eq!(cuda.to_string(), "accelerator:cuda:2");
    }

    #[test]
    fn missing_version_components_count_as_zero() {
        let version = |text| Version::parse(text).unwrap();

        assert_eq!(version("2"), version("2.0.0"));
        assert!(version("1.100") > version("1.85.3"));
        assert!(version("1.85") < version("1.85.0.1"));
        for text in ["", "1..2", "v1", "1.2-beta", "1.2.3.4.5", "+1"] {
            assert!(Version::parse(text).is_none(), "{text}");
        }
    }

    /// Sacrum also refuses names that look like credentials, and repositories
    /// that are not declared.
    #[test]
    fn a_policy_is_checked_like_sacrum_checks_it() {
        let fixtures: Vec<Value> =
            serde_json::from_str(include_str!("../../fixtures/placement_policies.json")).unwrap();
        let mut left_to_sacrum = Vec::new();

        for fixture in &fixtures {
            let Some(policy) = policy(&fixture["input"]) else {
                continue;
            };
            let checked = policy.checked();
            if let Some(stored) = self::policy(&fixture["stored"]) {
                assert_eq!(checked.unwrap(), stored, "{}", fixture["name"]);
            } else if checked.is_ok() {
                left_to_sacrum.push(fixture["name"].as_str().unwrap());
            }
        }
        assert_eq!(
            left_to_sacrum,
            [
                "repository that is not declared here",
                "credential",
                "credential behind an uppercase prefix",
                "case-sensitive credential behind a padded prefix",
            ]
        );
    }

    fn policy(fixture: &Value) -> Option<PlacementPolicy> {
        if fixture["version"] != 1 {
            return None;
        }
        let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
        let text = |value: &Value| value.as_str().map(str::to_owned);

        let requirements = list(&fixture["requirements"])
            .iter()
            .map(|requirement| PlacementRequirement {
                any_of: list(&requirement["anyOf"])
                    .iter()
                    .map(|given| PlacementAlternative {
                        kind: serde_json::from_value(given["kind"].clone()).unwrap(),
                        name: text(&given["name"]).unwrap(),
                        minimum_version: text(&given["minimumVersion"]),
                        below_version: text(&given["belowVersion"]),
                    })
                    .collect(),
            })
            .collect();
        Some(PlacementPolicy {
            repository_ids: list(&fixture["repositoryIds"])
                .into_iter()
                .map(|id| serde_json::from_value(id).unwrap())
                .collect(),
            requirements,
            resources: list(&fixture["resources"])
                .iter()
                .map(|resource| ResourceQuantity {
                    name: text(&resource["name"]).unwrap(),
                    amount: resource["amount"].as_i64().unwrap().try_into().unwrap_or(0),
                })
                .collect(),
        })
    }
}
