use super::*;
use vertebrae_sacrum_client::{GraphqlClient, ProjectResponse, VertebraeConfigFile};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct BackendProject {
    pub slug: String,
    pub key_prefix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct ProjectNumbering {
    pub key_prefix: Option<String>,
    pub ticket_count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, specta::Type)]
pub struct TicketNumbering {
    pub key_prefix: Option<String>,
    pub number_existing: bool,
}

impl TicketNumbering {
    pub(crate) fn prefix(&self) -> Option<&str> {
        self.key_prefix
            .as_deref()
            .map(str::trim)
            .filter(|prefix| !prefix.is_empty())
    }

    fn prefix_for_existing(&self, project: &ProjectResponse) -> Option<&str> {
        self.prefix()
            .filter(|_| self.number_existing && project.key_prefix.is_none())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_backend_projects() -> Result<Vec<BackendProject>, CommandError> {
    Ok(list_projects(&configured_client()?)
        .await?
        .into_iter()
        .map(|project| BackendProject {
            slug: project.slug,
            key_prefix: project.key_prefix,
        })
        .collect())
}

#[tauri::command]
#[specta::specta]
pub async fn get_project_numbering(project_id: String) -> Result<ProjectNumbering, CommandError> {
    let client = configured_client()?;
    let project = list_projects(&client)
        .await?
        .into_iter()
        .find(|project| project.id == project_id)
        .ok_or_else(|| CommandError {
            message: "Your backend no longer has this project.".to_string(),
        })?;

    let ticket_count = client
        .count_project_tasks(&project.id)
        .await
        .map_err(|error| CommandError {
            message: format!("Failed to count the project's tickets: {error}"),
        })?;

    Ok(ProjectNumbering {
        key_prefix: project.key_prefix,
        ticket_count: u32::try_from(ticket_count).unwrap_or(u32::MAX),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn set_project_key_prefix(
    project_id: String,
    key_prefix: Option<String>,
) -> Result<(), CommandError> {
    let prefix = key_prefix
        .as_deref()
        .map(str::trim)
        .filter(|prefix| !prefix.is_empty());
    set_key_prefix(&configured_client()?, &project_id, prefix).await?;

    Ok(())
}

fn configured_client() -> Result<GraphqlClient, CommandError> {
    let config = vertebrae_sacrum_client::load_config_file().map_err(|error| CommandError {
        message: format!("Failed to load config file: {error}"),
    })?;

    setup_client(&config)
}

async fn list_projects(client: &GraphqlClient) -> Result<Vec<ProjectResponse>, CommandError> {
    client.list_projects().await.map_err(|error| CommandError {
        message: format!("Failed to list projects from backend: {error}"),
    })
}

pub(crate) fn prefix_command_error(
    error: vertebrae_core::ServiceError,
    context: &str,
) -> CommandError {
    if matches!(
        error,
        vertebrae_core::ServiceError::InvalidKeyPrefix { .. }
            | vertebrae_core::ServiceError::KeyPrefixImmutable { .. }
    ) {
        return CommandError::from(error);
    }
    CommandError {
        message: format!("{context}: {error}"),
    }
}

async fn set_key_prefix(
    client: &GraphqlClient,
    project_id: &str,
    prefix: Option<&str>,
) -> Result<ProjectResponse, CommandError> {
    client
        .set_project_key_prefix(project_id, prefix)
        .await
        .map_err(|error| prefix_command_error(error, "Failed to set the ticket prefix"))
}

pub(crate) fn setup_client(config: &VertebraeConfigFile) -> Result<GraphqlClient, CommandError> {
    let token = config
        .sacrum
        .token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| CommandError {
            message: "No API token found. Save backend settings before initializing a project."
                .to_string(),
        })?;
    validate_sacrum_token(token)?;

    Ok(GraphqlClient::new(
        vertebrae_sacrum_client::SacrumConfig::new(
            configured_sacrum_url(config),
            token.to_string(),
            "temp".to_string(),
        ),
    ))
}

pub(crate) async fn number_existing_project(
    client: &GraphqlClient,
    project: ProjectResponse,
    numbering: &TicketNumbering,
) -> Result<ProjectResponse, CommandError> {
    let Some(prefix) = numbering.prefix_for_existing(&project) else {
        return Ok(project);
    };

    set_key_prefix(client, &project.id, Some(prefix)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators as gs;

    #[hegel::test(test_cases = 100)]
    fn an_existing_project_is_numbered_only_on_request_and_only_once(tc: hegel::TestCase) {
        let current = tc.draw(gs::sampled_from(vec![None, Some("OLD")]));
        let requested = tc.draw(gs::sampled_from(vec![
            None,
            Some(""),
            Some("  "),
            Some("NEW"),
            Some(" NEW "),
        ]));
        let number_existing = tc.draw(gs::booleans());

        let project = ProjectResponse {
            id: "id".to_string(),
            name: "Alpha".to_string(),
            slug: "alpha".to_string(),
            description: None,
            key_prefix: current.map(str::to_string),
        };
        let numbering = TicketNumbering {
            key_prefix: requested.map(str::to_string),
            number_existing,
        };

        let asks_for_new = requested.is_some_and(|prefix| prefix.trim() == "NEW");
        let expected = (asks_for_new && number_existing && current.is_none()).then_some("NEW");

        assert_eq!(numbering.prefix_for_existing(&project), expected);
    }
}
