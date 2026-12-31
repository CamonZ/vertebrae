//! Which projects are available at which of the account's locations.
//!
//! Implements the `vtb location` command group.

use std::fmt::Write;

use clap::{Args, Subcommand};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::{
    Availability, DaemonServiceError, EnrolledLocation, GraphqlClient, LocatedProject,
    ProjectLocations,
};

#[derive(Debug, Subcommand)]
pub enum LocationCommand {
    /// List your locations and the projects enabled at each
    List,
    /// Let a location run work for a project
    Enable(PairArgs),
    /// Stop sending a project's work to a location; its files stay there
    Disable(PairArgs),
}

#[derive(Debug, Args)]
pub struct PairArgs {
    /// Project slug, name or ID (full UUID or 8-character short ID)
    pub project: String,

    /// Location name or ID (location or daemon; full UUID or 8-character short ID)
    pub location: String,
}

struct Change {
    project: LocatedProject,
    location: EnrolledLocation,
    enabled: bool,
}

impl LocationCommand {
    pub async fn execute(&self, services: &GraphqlClient) -> Result<String, ServiceError> {
        let Some(change) = self.change(services).await? else {
            return Ok(format_locations(&list(services).await?));
        };

        let project = &change.project.name;
        let location = &change.location.name;
        Ok(if change.enabled {
            format!("Enabled {project} at {location}. See its state with `vtb location list`.")
        } else {
            format!("Disabled {project} at {location}. Its files there are unchanged.")
        })
    }

    pub async fn execute_json(&self, services: &GraphqlClient) -> Result<Value, ServiceError> {
        let Some(change) = self.change(services).await? else {
            return super::json_value(list(services).await?);
        };

        Ok(json!({
            "project_id": change.project.id,
            "location_id": change.location.id,
            "enabled": change.enabled,
        }))
    }

    /// Apply the change this command asks for, if it asks for one.
    async fn change(&self, services: &GraphqlClient) -> Result<Option<Change>, ServiceError> {
        let (pair, enabled) = match self {
            Self::List => return Ok(None),
            Self::Enable(pair) => (pair, true),
            Self::Disable(pair) => (pair, false),
        };

        let known = list(services).await?;
        let project = choose("project", &pair.project, &known.projects, |project| {
            Candidate {
                ids: vec![*project.id.as_uuid()],
                names: vec![&project.slug, &project.name],
            }
        })?;
        let location = choose_location(&pair.location, &known.locations)?;

        services
            .set_project_location(project.id, location.id, enabled)
            .await
            .map_err(service_error)?;
        Ok(Some(Change {
            project: project.clone(),
            location: location.clone(),
            enabled,
        }))
    }
}

/// The enrolled location that `query` names.
pub(super) async fn find_location(
    query: &str,
    services: &GraphqlClient,
) -> Result<EnrolledLocation, ServiceError> {
    let known = list(services).await?;
    choose_location(query, &known.locations).cloned()
}

fn choose_location<'a>(
    query: &str,
    locations: &'a [EnrolledLocation],
) -> Result<&'a EnrolledLocation, ServiceError> {
    choose("location", query, locations, |location| Candidate {
        ids: vec![location.id, location.daemon_id],
        names: vec![&location.name],
    })
}

async fn list(services: &GraphqlClient) -> Result<ProjectLocations, ServiceError> {
    services
        .list_project_locations()
        .await
        .map_err(service_error)
}

pub(super) fn service_error(error: DaemonServiceError) -> ServiceError {
    match error {
        DaemonServiceError::AmbiguousTransport(cause) => ServiceError::network_error(format!(
            "no answer from Sacrum, so the change may or may not be saved; \
             it is safe to run the command again ({cause})"
        )),
        DaemonServiceError::Unavailable(cause) => ServiceError::network_error(cause.to_string()),
        DaemonServiceError::Refused(_)
        | DaemonServiceError::LocationsUnsupported
        | DaemonServiceError::InvalidName(_)
        | DaemonServiceError::MalformedResponse(_)
        | DaemonServiceError::InvalidInput { .. } => {
            ServiceError::validation_failed(error.to_string())
        }
    }
}

struct Candidate<'a> {
    ids: Vec<Uuid>,
    names: Vec<&'a String>,
}

impl Candidate<'_> {
    fn answers_to(&self, query: &str) -> bool {
        let is_id = self.ids.iter().any(|id| {
            let id = id.to_string();
            id == query || (super::is_short_id(query) && id.starts_with(query))
        });
        is_id || self.names.iter().any(|name| name.to_lowercase() == query)
    }
}

/// The one item that `query` names. Guessing between several could change the
/// wrong one.
fn choose<'a, T>(
    kind: &str,
    query: &str,
    items: &'a [T],
    candidate: impl Fn(&'a T) -> Candidate<'a>,
) -> Result<&'a T, ServiceError> {
    let wanted = query.trim().to_lowercase();
    let matching: Vec<&T> = items
        .iter()
        .filter(|item| candidate(item).answers_to(&wanted))
        .collect();
    let describe_all = |items: &[&'a T]| {
        let described: Vec<String> = items
            .iter()
            .map(|item| describe(&candidate(item)))
            .collect();
        described.join(", ")
    };

    match matching.as_slice() {
        [only] => Ok(only),
        [] if items.is_empty() => Err(ServiceError::validation_failed(format!(
            "no {kind} '{query}': this account has none"
        ))),
        [] => Err(ServiceError::validation_failed(format!(
            "no {kind} '{query}'; choose one of: {}",
            describe_all(&items.iter().collect::<Vec<_>>())
        ))),
        several => Err(ServiceError::validation_failed(format!(
            "'{query}' names more than one {kind}; use an ID: {}",
            describe_all(several)
        ))),
    }
}

fn describe(candidate: &Candidate<'_>) -> String {
    format!("{} ({})", candidate.names[0], candidate.ids[0])
}

fn format_locations(known: &ProjectLocations) -> String {
    if known.locations.is_empty() {
        return "No locations. Enroll a daemon to add one.".to_string();
    }

    let mut text = String::new();
    for location in &known.locations {
        let _ = writeln!(text, "{}  {}", location.name, location.id);

        let enabled: Vec<(&LocatedProject, Availability)> = known
            .projects
            .iter()
            .filter_map(|project| {
                let entry = project
                    .locations
                    .iter()
                    .find(|entry| entry.location_id == location.id)?;
                Some((project, entry.state))
            })
            .collect();
        if enabled.is_empty() {
            text.push_str("  no projects enabled\n");
        }

        let width = enabled
            .iter()
            .map(|(project, _)| project.slug.chars().count())
            .max()
            .unwrap_or(0);
        for (project, state) in enabled {
            let _ = writeln!(text, "  {:width$}  {}", project.slug, explain(state));
        }
        text.push('\n');
    }
    text.trim_end().to_string()
}

fn explain(state: Availability) -> &'static str {
    match state {
        Availability::Requested => "requested     waiting for the location to come online",
        Availability::Provisioning => "provisioning  waiting for the location to check its files",
        Availability::Ready => "ready",
        Availability::Offline => "offline       was set up, but the location is not connected",
        Availability::Failed => {
            "failed        no usable checkout; run `vtb init` in one on that machine"
        }
    }
}
