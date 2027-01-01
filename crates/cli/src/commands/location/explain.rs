//! Why a project can or cannot run at each location.

use std::fmt::Write;

use clap::Args;
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::{
    CheckoutDiscovery, CheckoutFacts, CheckoutPolicy, CheckoutReadiness, GraphqlClient,
    LocationAvailability, ProjectAvailability,
};

use super::{Candidate, choose, service_error};

#[derive(Debug, Args)]
pub struct ExplainArgs {
    /// Project slug, name or ID (full UUID or 8-character short ID)
    pub project: String,
}

impl ExplainArgs {
    pub(super) async fn read(
        &self,
        services: &GraphqlClient,
    ) -> Result<ProjectAvailability, ServiceError> {
        let projects = services
            .project_availability()
            .await
            .map_err(service_error)?;
        choose("project", &self.project, &projects, |project| Candidate {
            ids: vec![*project.id.as_uuid()],
            names: vec![&project.slug, &project.name],
        })
        .cloned()
    }
}

pub(super) fn format_availability(project: &ProjectAvailability) -> String {
    let mut text = format!("{}  {}\n", project.name, project.id);

    let origin = project
        .origin
        .as_deref()
        .unwrap_or("none; no checkout is recognized by its Git remote");
    let _ = writeln!(text, "  {:10} {origin}", "origin");

    let automatic = if project.requires_checkout {
        "picks from the connected locations where the project is available"
    } else {
        "picks from all connected locations; this project does not require a checkout"
    };
    let _ = writeln!(text, "  {:10} {automatic}", "automatic");

    if project.locations.is_empty() {
        text.push_str("\nNo locations. Enroll a daemon to add one.");
    }
    for location in &project.locations {
        text.push('\n');
        describe_location(&mut text, location);
    }
    text.trim_end().to_string()
}

fn describe_location(text: &mut String, location: &LocationAvailability) {
    let available = match &location.checkout {
        Some(facts) if facts.available => "yes".to_string(),
        checkout => format!("no: {}", explain_checkout(checkout.as_ref())),
    };
    let connection = match (location.online, location.last_seen_at) {
        (true, _) => "online".to_string(),
        (false, None) => "offline".to_string(),
        (false, Some(seen)) => format!("offline, last seen {}", seen.format("%F %T UTC")),
    };

    let _ = writeln!(text, "{}  {}", location.name, location.id);
    let _ = writeln!(text, "  {:10} {available}", "available");
    let _ = writeln!(text, "  {:10} {connection}", "connection");
    if let Some(facts) = &location.checkout {
        let _ = writeln!(text, "  {:10} {}", "discovery", explain_discovery(facts));
        let _ = writeln!(text, "  {:10} {}", "policy", explain_policy(facts.policy));
        let _ = writeln!(
            text,
            "  {:10} {}",
            "checkout",
            explain_readiness(facts.readiness)
        );
    }
}

fn explain_discovery(facts: &CheckoutFacts) -> String {
    match (facts.discovery, facts.discovered_at) {
        (CheckoutDiscovery::Present, Some(at)) => {
            format!("found, last listed {}", at.format("%F %T UTC"))
        }
        (CheckoutDiscovery::Present, None) => "found".into(),
        (CheckoutDiscovery::Absent, _) => "not found there".into(),
        (CheckoutDiscovery::Unknown, _) => "unknown; no complete inventory received".into(),
    }
}

fn explain_policy(policy: CheckoutPolicy) -> &'static str {
    match policy {
        CheckoutPolicy::Undecided => "undecided",
        CheckoutPolicy::Allowed => "enabled",
        CheckoutPolicy::Denied => "disabled by you",
    }
}

fn explain_readiness(readiness: CheckoutReadiness) -> &'static str {
    match readiness {
        CheckoutReadiness::Unknown => "not reported yet",
        CheckoutReadiness::Stale => "last report is too old",
        CheckoutReadiness::NotReady => "not usable",
        CheckoutReadiness::Ready => "ready",
    }
}

/// The first thing to resolve before the project is available at a location.
pub(in crate::commands) fn explain_checkout(checkout: Option<&CheckoutFacts>) -> &'static str {
    let Some(facts) = checkout else {
        return "the project is not enabled there; see `vtb location enable`";
    };

    match (facts.policy, facts.readiness, facts.discovery) {
        (CheckoutPolicy::Denied, _, _) => "you disabled the project there",
        (CheckoutPolicy::Undecided, _, CheckoutDiscovery::Present) => {
            "has a checkout, but the project is not enabled there; see `vtb location enable`"
        }
        (CheckoutPolicy::Undecided, _, _) => {
            "the project is not enabled there; see `vtb location enable`"
        }
        (CheckoutPolicy::Allowed, _, CheckoutDiscovery::Absent) => {
            "no checkout of the project was found there"
        }
        (CheckoutPolicy::Allowed, CheckoutReadiness::Unknown, _) => {
            "has not reported its checkout yet"
        }
        (CheckoutPolicy::Allowed, CheckoutReadiness::Stale, _) => {
            "the last report of its checkout is too old"
        }
        (CheckoutPolicy::Allowed, CheckoutReadiness::NotReady, _) => {
            "its checkout is not usable; run `vtb checkout list` on that machine"
        }
        (CheckoutPolicy::Allowed, CheckoutReadiness::Ready, _) => {
            "its checkout changed while this was read; run the command again"
        }
    }
}
