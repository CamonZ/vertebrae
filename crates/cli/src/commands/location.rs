//! Which projects are available at which of the account's locations.
//!
//! Implements the `vtb location` command group.

use std::fmt::Write;

use clap::{Args, Subcommand};
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_core::ServiceError;
use vertebrae_project_registry::RepositoryOrigin;
use vertebrae_sacrum_client::{
    Availability, DaemonServiceError, EnrolledLocation, GraphqlClient, LocatedProject,
    ProjectLocations,
};

mod explain;

pub use explain::ExplainArgs;
pub(super) use explain::explain_checkout;

#[derive(Debug, Subcommand)]
pub enum LocationCommand {
    /// List your locations and the projects enabled at each
    List,
    /// Show why a project can or cannot run at each location; changes nothing
    Explain(ExplainArgs),
    /// Let a location run work for a project
    Enable(PairArgs),
    /// Stop sending a project's work to a location; its files stay there
    Disable(PairArgs),
    /// Authorize the Git remote that checkouts of a project are recognized by
    Origin(OriginArgs),
}

#[derive(Debug, Args)]
pub struct OriginArgs {
    /// Project slug, name or ID (full UUID or 8-character short ID)
    pub project: String,

    /// The URL of the remote; credentials in it are not sent
    #[arg(required_unless_present = "clear")]
    pub remote: Option<String>,

    /// Recognize no checkouts of the project any more
    #[arg(long, conflicts_with = "remote")]
    pub clear: bool,
}

#[derive(Debug, Args)]
pub struct PairArgs {
    /// Project slug, name or ID (full UUID or 8-character short ID)
    pub project: String,

    /// Location name or ID (location or daemon; full UUID or 8-character short ID)
    pub location: String,
}

enum Change {
    Membership {
        project: LocatedProject,
        location: EnrolledLocation,
        enabled: bool,
    },
    Origin {
        project: LocatedProject,
        origin: Option<String>,
    },
}

impl LocationCommand {
    pub async fn execute(&self, services: &GraphqlClient) -> Result<String, ServiceError> {
        let change = match self {
            Self::List => return Ok(format_locations(&list(services).await?)),
            Self::Explain(args) => {
                return Ok(explain::format_availability(&args.read(services).await?));
            }
            Self::Enable(pair) => pair.apply(services, true).await?,
            Self::Disable(pair) => pair.apply(services, false).await?,
            Self::Origin(args) => args.apply(services).await?,
        };

        Ok(match change {
            Change::Membership {
                project,
                location,
                enabled: true,
            } => format!(
                "Enabled {} at {}. See its state with `vtb location list`.",
                project.name, location.name
            ),
            Change::Membership {
                project,
                location,
                enabled: false,
            } => format!(
                "Disabled {} at {}. Its files there are unchanged.",
                project.name, location.name
            ),
            Change::Origin {
                project,
                origin: Some(origin),
            } => format!(
                "Checkouts of {origin} are now recognized as {}.",
                project.name
            ),
            Change::Origin {
                project,
                origin: None,
            } => format!("Checkouts of {} are no longer recognized.", project.name),
        })
    }

    pub async fn execute_json(&self, services: &GraphqlClient) -> Result<Value, ServiceError> {
        let change = match self {
            Self::List => return super::json_value(list(services).await?),
            Self::Explain(args) => return super::json_value(args.read(services).await?),
            Self::Enable(pair) => pair.apply(services, true).await?,
            Self::Disable(pair) => pair.apply(services, false).await?,
            Self::Origin(args) => args.apply(services).await?,
        };

        Ok(match change {
            Change::Membership {
                project,
                location,
                enabled,
            } => json!({
                "project_id": project.id,
                "location_id": location.id,
                "enabled": enabled,
            }),
            Change::Origin { project, origin } => json!({
                "project_id": project.id,
                "origin": origin,
            }),
        })
    }
}

impl PairArgs {
    async fn apply(&self, services: &GraphqlClient, enabled: bool) -> Result<Change, ServiceError> {
        let known = list(services).await?;
        let project = choose_project(&self.project, &known.projects)?;
        let location = choose_location(&self.location, &known.locations)?;

        services
            .set_project_location(project.id, location.id, enabled)
            .await
            .map_err(service_error)?;
        Ok(Change::Membership {
            project: project.clone(),
            location: location.clone(),
            enabled,
        })
    }
}

impl OriginArgs {
    async fn apply(&self, services: &GraphqlClient) -> Result<Change, ServiceError> {
        let origin = self
            .remote
            .as_deref()
            .map(|remote| {
                // The value may hold credentials, so it is not repeated.
                RepositoryOrigin::from_remote(remote).ok_or_else(|| {
                    ServiceError::validation_failed(
                        "the remote must be an HTTP(S), SSH or Git URL, or user@host:path",
                    )
                })
            })
            .transpose()?;
        let known = list(services).await?;
        let project = choose_project(&self.project, &known.projects)?;

        let authorized = services
            .set_project_origin(
                &project.id.to_string(),
                origin.as_ref().map(RepositoryOrigin::as_str),
            )
            .await?;
        Ok(Change::Origin {
            project: project.clone(),
            origin: authorized.origin,
        })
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

fn choose_project<'a>(
    query: &str,
    projects: &'a [LocatedProject],
) -> Result<&'a LocatedProject, ServiceError> {
    choose("project", query, projects, |project| Candidate {
        ids: vec![*project.id.as_uuid()],
        names: vec![&project.slug, &project.name],
    })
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
