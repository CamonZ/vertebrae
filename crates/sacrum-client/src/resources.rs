//! How much of a machine a task asks for, and how much its owner gives.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::capabilities::normalize_name;

/// Whole cores, MiB or devices by resource name, such as `memory_mib` or
/// `accelerator:cuda`. Requests, budgets and reservations all use this shape.
pub type ResourceAmounts = BTreeMap<String, u64>;

pub const CPU_CORES: &str = "cpu_cores";
pub const MEMORY_MIB: &str = "memory_mib";
pub const DISK_MIB: &str = "disk_mib";

pub fn accelerator(kind: &str) -> String {
    format!("accelerator:{kind}")
}

/// A task's placement requirements, divided as Sacrum divides them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacementRequest {
    pub resources: ResourceAmounts,
    /// What the machine must offer, for `CapabilityReport::satisfies`.
    pub capabilities: Vec<String>,
    /// Malformed or repeated resource requests, which no machine meets.
    pub invalid: Vec<String>,
}

impl PlacementRequest {
    pub fn parse(requirements: &[String]) -> Self {
        let mut request = Self::default();
        let mut requested: BTreeMap<String, Vec<(&String, u64)>> = BTreeMap::new();

        for requirement in requirements {
            match Requirement::parse(requirement) {
                Requirement::Capability => request.capabilities.push(requirement.clone()),
                Requirement::Invalid => request.invalid.push(requirement.clone()),
                Requirement::Resource(name, amount) => {
                    requested
                        .entry(name)
                        .or_default()
                        .push((requirement, amount));
                }
            }
        }

        for (name, amounts) in requested {
            if let [(_, amount)] = amounts[..] {
                request.resources.insert(name, amount);
            } else {
                let repeated = amounts
                    .into_iter()
                    .map(|(requirement, _)| requirement.clone());
                request.invalid.extend(repeated);
            }
        }
        request
    }
}

enum Requirement {
    Capability,
    Resource(String, u64),
    Invalid,
}

impl Requirement {
    fn parse(requirement: &str) -> Self {
        let requirement = normalize_name(requirement);
        let parts: Vec<&str> = requirement.split(':').collect();

        let (name, amount) = match parts[..] {
            ["accelerator", kind, amount] if !kind.is_empty() => (accelerator(kind), amount),
            [name @ (CPU_CORES | MEMORY_MIB | DISK_MIB), amount] => (name.to_owned(), amount),
            ["accelerator" | CPU_CORES | MEMORY_MIB | DISK_MIB, ..] => return Self::Invalid,
            _ => return Self::Capability,
        };
        match amount.parse() {
            Ok(amount) if amount > 0 => Self::Resource(name, amount),
            Ok(_) | Err(_) => Self::Invalid,
        }
    }
}

/// `[resource_limits]` in `config.toml`: the most that Sacrum's work may
/// reserve on this machine. Whatever is absent is limited only by the machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResourceLimits {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_cores: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_mib: Option<u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub accelerators: BTreeMap<String, u64>,
}

impl ResourceLimits {
    pub(crate) fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// Lowers each amount to its limit.
    pub fn apply(&self, amounts: &mut ResourceAmounts) {
        let quantities = [
            (CPU_CORES, self.cpu_cores),
            (MEMORY_MIB, self.memory_mib),
            (DISK_MIB, self.disk_mib),
        ];
        let quantities = quantities
            .into_iter()
            .filter_map(|(name, limit)| Some((name.to_owned(), limit?)));
        let accelerators = self
            .accelerators
            .iter()
            .map(|(kind, limit)| (accelerator(&normalize_name(kind)), *limit));

        for (name, limit) in quantities.chain(accelerators) {
            if let Some(amount) = amounts.get_mut(&name) {
                *amount = limit.min(*amount);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn parse(requirements: &[&str]) -> PlacementRequest {
        let requirements: Vec<_> = requirements.iter().map(ToString::to_string).collect();
        PlacementRequest::parse(&requirements)
    }

    /// The cases follow `Sacrum.Tasks.Resources.split/1`.
    #[test]
    fn requests_are_divided_like_sacrum_divides_them() {
        let request = parse(&[
            " CPU_Cores:4",
            "memory_mib:8192",
            "disk_mib:+20",
            "accelerator:CUDA:1",
            "tool:git",
            "macos",
            "region:eu",
        ]);

        let expected = [
            ("accelerator:cuda", 1),
            (CPU_CORES, 4),
            (DISK_MIB, 20),
            (MEMORY_MIB, 8192),
        ];
        assert_eq!(
            request.resources,
            expected
                .map(|(name, amount)| (name.to_owned(), amount))
                .into()
        );
        assert_eq!(request.capabilities, ["tool:git", "macos", "region:eu"]);
        assert!(request.invalid.is_empty());

        for malformed in [
            "cpu_cores",
            "cpu_cores:",
            "cpu_cores:0",
            "cpu_cores:-1",
            "cpu_cores:1.5",
            "memory_mib:8 gb",
            "memory_mib:1:2",
            "accelerator",
            "accelerator:cuda",
            "accelerator::1",
            "accelerator:a:b:1",
        ] {
            let request = parse(&[malformed, "tool:git"]);
            assert_eq!(request.invalid, [malformed]);
            assert_eq!(request.capabilities, ["tool:git"]);
            assert!(request.resources.is_empty());
        }
    }

    /// Each requirement is built from a known meaning, so the expected result
    /// never depends on the parser.
    #[hegel::test(test_cases = 300)]
    fn every_requirement_ends_up_in_one_place(tc: TestCase) {
        const NAMES: [&str; 4] = [CPU_CORES, MEMORY_MIB, DISK_MIB, "accelerator:cuda"];
        let mut requirements = Vec::new();
        let mut amounts: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        let mut capabilities = Vec::new();

        for _ in 0..tc.draw(gs::integers::<usize>().max_value(6)) {
            if tc.draw(gs::booleans()) {
                let name = tc.draw(gs::sampled_from(NAMES.to_vec()));
                let amount = tc.draw(gs::integers::<u64>().min_value(1));
                let spelled = if tc.draw(gs::booleans()) {
                    format!(" {}:{amount}\n", name.to_uppercase())
                } else {
                    format!("{name}:{amount}")
                };
                amounts.entry(name).or_default().push(amount);
                requirements.push(spelled);
            } else {
                let name = tc.draw(gs::sampled_from(vec!["git", "os:linux", "cpu:4", "x:y:1"]));
                capabilities.push(name.to_owned());
                requirements.push(name.to_owned());
            }
        }

        let request = PlacementRequest::parse(&requirements);

        let single: ResourceAmounts = amounts
            .iter()
            .filter(|(_, given)| given.len() == 1)
            .map(|(name, given)| ((*name).to_owned(), given[0]))
            .collect();
        let repeated: usize = amounts.values().map(Vec::len).filter(|len| *len > 1).sum();
        assert_eq!(request.resources, single);
        assert_eq!(request.capabilities, capabilities);
        assert_eq!(request.invalid.len(), repeated);
    }

    #[test]
    fn limits_only_lower_what_the_machine_has() {
        let limits: ResourceLimits =
            toml::from_str("cpu_cores = 0\nmemory_mib = 900\n[accelerators]\nCUDA = 1\nrocm = 4")
                .unwrap();
        let mut amounts = ResourceAmounts::from([
            (CPU_CORES.into(), 8),
            (MEMORY_MIB.into(), 500),
            (DISK_MIB.into(), 70),
            (accelerator("cuda"), 2),
        ]);

        limits.apply(&mut amounts);

        assert_eq!(
            amounts.into_values().collect::<Vec<_>>(),
            [1, 0, 70, 500],
            "accelerator, cores, disk, memory"
        );
        assert!(toml::from_str::<ResourceLimits>("memory = 900").is_err());
        assert!(toml::from_str::<ResourceLimits>("memory_mib = -1").is_err());
    }
}
