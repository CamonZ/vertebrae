use super::*;
use vertebrae_core::Artifact;
use vertebrae_sacrum_client::GraphqlClient;

/// List artifact files in the active project.
#[tauri::command]
#[specta::specta]
pub async fn list_project_artifacts(
    state: State<'_, AppState>,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<Artifact>, CommandError> {
    let service = state.read_services(scope.as_ref()).await?;

    service.list_artifacts().await.map_err(Into::into)
}

/// A diagram kind a chat fence can be promoted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChatDiagram {
    Statechart,
    Flow,
}

impl ChatDiagram {
    fn noun(self) -> &'static str {
        match self {
            Self::Statechart => "Statecharts",
            Self::Flow => "Flows",
        }
    }

    /// Filename and presentation metadata for `body`. A flow spec is JSON when
    /// it starts with `{` (the same rule the GUI parser uses), YAML otherwise.
    fn presentation(self, body: &str) -> (&'static str, vertebrae_core::ArtifactLinkMetadata) {
        use vertebrae_core::ArtifactLinkMetadata;
        match self {
            Self::Statechart => (
                "diagram.statechart.json",
                ArtifactLinkMetadata::new("statechart", "json", "chat", "rendered")
                    .with_extension("statechart_format", json!("xstate-v5")),
            ),
            Self::Flow => {
                let (filename, format) = if body.trim_start().starts_with('{') {
                    ("diagram.flow.json", "json")
                } else {
                    ("diagram.flow.yaml", "yaml")
                };
                (
                    filename,
                    ArtifactLinkMetadata::new("flow", format, "chat", "rendered")
                        .with_extension("flow_format", json!("flow-v1")),
                )
            }
        }
    }
}

/// Promote a chat statechart fence to an artifact attached to its ticket.
#[tauri::command]
#[specta::specta]
pub async fn save_statechart_artifact(
    state: State<'_, AppState>,
    body: String,
    ticket_id: String,
    scope: crate::events::ProjectScope,
) -> Result<Artifact, CommandError> {
    save_chat_diagram(state, ChatDiagram::Statechart, body, ticket_id, scope).await
}

/// Promote a chat flow fence (JSON or YAML spec) to an artifact attached to
/// its ticket.
#[tauri::command]
#[specta::specta]
pub async fn save_flow_artifact(
    state: State<'_, AppState>,
    body: String,
    ticket_id: String,
    scope: crate::events::ProjectScope,
) -> Result<Artifact, CommandError> {
    save_chat_diagram(state, ChatDiagram::Flow, body, ticket_id, scope).await
}

async fn save_chat_diagram(
    state: State<'_, AppState>,
    kind: ChatDiagram,
    body: String,
    ticket_id: String,
    scope: crate::events::ProjectScope,
) -> Result<Artifact, CommandError> {
    use vertebrae_core::CreateArtifactInput;

    let service = state.read_services(Some(&scope)).await?;
    require_active_ticket(&service, &scope.project_id, &ticket_id, kind.noun()).await?;
    let (filename, metadata) = kind.presentation(&body);
    let input = CreateArtifactInput::new(filename, body)
        .with_subject("task", ticket_id)
        .with_metadata(metadata);

    service.create_artifact(input).await.map_err(Into::into)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtifactAttachment {
    Project,
    Task { task_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct NewArtifact {
    pub filename: String,
    pub body: String,
    pub attachment: ArtifactAttachment,
    pub metadata: vertebrae_core::ArtifactLinkMetadata,
}

#[tauri::command]
#[specta::specta]
pub async fn create_artifact(
    state: State<'_, AppState>,
    artifact: NewArtifact,
    scope: crate::events::ProjectScope,
) -> Result<Artifact, CommandError> {
    use vertebrae_core::CreateArtifactInput;

    let NewArtifact {
        filename,
        body,
        attachment,
        metadata,
    } = artifact;
    let filename = valid_filename(&filename)?;
    let service = state.read_services(Some(&scope)).await?;

    let (subject_type, subject_id) = match attachment {
        ArtifactAttachment::Project => ("project", scope.project_id.clone()),
        ArtifactAttachment::Task { task_id } => {
            require_active_task(&service, &scope.project_id, &task_id, "Artifacts").await?;
            ("task", task_id)
        }
    };

    let input = CreateArtifactInput::new(filename, body)
        .with_subject(subject_type, subject_id)
        .with_metadata(metadata);

    service.create_artifact(input).await.map_err(Into::into)
}

#[tauri::command]
#[specta::specta]
pub async fn update_artifact(
    state: State<'_, AppState>,
    artifact_id: String,
    body: String,
    scope: crate::events::ProjectScope,
) -> Result<Artifact, CommandError> {
    use vertebrae_core::UpdateArtifactInput;

    let id = crate::commands::parse_id(&artifact_id)?;
    let service = state.read_services(Some(&scope)).await?;
    let input = UpdateArtifactInput::new().with_body(body);

    service.update_artifact(id, input).await.map_err(Into::into)
}

fn valid_filename(filename: &str) -> Result<&str, CommandError> {
    let filename = filename.trim();
    let invalid = |message: &str| CommandError {
        message: message.to_owned(),
    };

    if filename.is_empty() {
        return Err(invalid("Name the artifact before saving it."));
    }
    if filename.contains('\0') {
        return Err(invalid("An artifact name cannot contain a NUL character."));
    }

    Ok(filename)
}

pub(crate) async fn require_active_task(
    service: &GraphqlClient,
    project_id: &str,
    task_id: &str,
    what: &str,
) -> Result<vertebrae_core::Task, CommandError> {
    let task = service
        .get_task_without_lookups(crate::commands::parse_id(task_id)?)
        .await?;
    if task
        .project_id
        .is_some_and(|id| id.to_string() != project_id)
    {
        return Err(CommandError {
            message: format!("{what} must be saved to a task in the active project."),
        });
    }
    Ok(task)
}

pub(crate) async fn require_active_ticket(
    service: &GraphqlClient,
    project_id: &str,
    ticket_id: &str,
    what: &str,
) -> Result<vertebrae_core::Task, CommandError> {
    let ticket = require_active_task(service, project_id, ticket_id, what).await?;
    if ticket.level != vertebrae_core::Level::Ticket {
        return Err(CommandError {
            message: format!("{what} must be saved to a ticket in the active project."),
        });
    }
    Ok(ticket)
}

/// List artifact files attached to one task.
#[tauri::command]
#[specta::specta]
pub async fn list_task_artifacts(
    state: State<'_, AppState>,
    task_id: String,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<Artifact>, CommandError> {
    let service = state.read_services(scope.as_ref()).await?;

    service
        .list_task_artifacts(crate::commands::parse_id(&task_id)?)
        .await
        .map_err(Into::into)
}

/// Read-only presentation projections for artifact entity links. Root artifact
/// reads have no attachment metadata, and Project.artifacts omits task links.
#[tauri::command]
#[specta::specta]
pub async fn list_artifact_presentations(
    state: State<'_, AppState>,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<Artifact>, CommandError> {
    artifact_presentations(&state, scope.as_ref(), None).await
}

/// Resolve a project or task attachment by ID in the active project.
/// Returns no artifact when the ID is missing from both associations.
#[tauri::command]
#[specta::specta]
pub async fn find_artifact_presentation(
    state: State<'_, AppState>,
    artifact_id: String,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Option<Artifact>, CommandError> {
    let artifacts = artifact_presentations(&state, scope.as_ref(), Some(&artifact_id)).await?;
    Ok(artifacts.into_iter().next())
}

async fn artifact_presentations(
    state: &AppState,
    scope: Option<&crate::events::ProjectScope>,
    artifact_id: Option<&str>,
) -> Result<Vec<Artifact>, CommandError> {
    use std::collections::HashSet;

    // Capture one client/project before the await. The frontend independently
    // retires this result when its initiating project generation changes.
    let client = state.read_client(scope).await?;
    let project_id = client.project_id();
    let artifacts = client
        .artifact_presentations()
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })?;
    let mut seen = HashSet::new();
    let artifact_id: Option<vertebrae_core::ArtifactId> =
        artifact_id.map(crate::commands::parse_id).transpose()?;
    let project_id = crate::commands::parse_id(project_id)?;

    Ok(artifacts
        .into_iter()
        .filter(|artifact| artifact_id.is_none_or(|id| artifact.id == id))
        .filter(|artifact| seen.insert(artifact.id))
        .map(|mut artifact| {
            // Membership was established by the two project-scoped associations.
            artifact.project_id = Some(project_id);
            artifact
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::{assert_no_project_error, build_app_without_services};
    use tauri::Manager;
    use vertebrae_core::CreateArtifactInput;

    async fn create_artifacts(
        app: &tauri::App<tauri::test::MockRuntime>,
        count: usize,
        task_id: Option<&str>,
    ) {
        let artifact_service = {
            let app_state = app.state::<AppState>();
            let services = app_state.services.read().await;
            services.as_ref().expect("services initialized").clone()
        };

        for index in 0..count {
            let mut input = CreateArtifactInput::new(format!("artifact-{index}.txt"), "body");
            if let Some(task_id) = task_id {
                input = input.with_subject("task", task_id);
            }
            artifact_service
                .create_artifact(input)
                .await
                .expect("create artifact");
        }
    }

    #[tokio::test]
    async fn saving_statechart_requires_a_selected_project() {
        let app = build_app_without_services();
        assert_no_project_error(
            save_statechart_artifact(
                app.state(),
                "{}".into(),
                "ticket-id".into(),
                crate::commands::test_support::test_scope(),
            )
            .await,
        );
    }

    #[tokio::test]
    async fn saving_statechart_preserves_body_and_presentation_attachment() {
        let app = crate::commands::test_support::build_app_with_services();
        let ticket_id = crate::commands::create_task(
            app.state(),
            crate::commands::test_support::test_scope(),
            "Chart ticket".into(),
            None,
            Some("ticket".into()),
            None,
        )
        .await
        .expect("create ticket");
        let body = "{\"id\":\"b8ab54e6-b71a-5e19-8f48-55cfb576b558\",\"initial\":\"Work\",\"states\":{\"Work\":{}}}";

        let artifact = save_statechart_artifact(
            app.state(),
            body.into(),
            ticket_id.clone(),
            crate::commands::test_support::test_scope(),
        )
        .await
        .expect("save chart");

        let attached = list_task_artifacts(app.state(), ticket_id, None)
            .await
            .expect("ticket artifacts");
        assert_eq!(attached.len(), 1);
        assert_eq!(attached[0].id, artifact.id);
        assert_eq!(artifact.body, body);
        assert_eq!(artifact.filename, "diagram.statechart.json");
        let metadata = artifact.metadata.expect("attachment metadata");
        assert_eq!(metadata.content_kind, "statechart");
        assert_eq!(metadata.format, "json");
        assert_eq!(metadata.presentation, "rendered");
        assert_eq!(metadata.extensions["statechart_format"], "xstate-v5");
    }

    #[tokio::test]
    async fn saving_statechart_rejects_missing_or_non_ticket_subjects() {
        let app = crate::commands::test_support::build_app_with_services();
        let task_id = crate::commands::create_task(
            app.state(),
            crate::commands::test_support::test_scope(),
            "Not a ticket".into(),
            None,
            Some("task".into()),
            None,
        )
        .await
        .unwrap();
        for id in [task_id, "missing-ticket".into(), "".into()] {
            assert!(save_statechart_artifact(
                app.state(),
                "{}".into(),
                id,
                crate::commands::test_support::test_scope()
            )
            .await
            .is_err());
        }
        assert!(list_project_artifacts(app.state(), None)
            .await
            .unwrap()
            .is_empty());
    }

    async fn app_with_ticket() -> (tauri::App<tauri::test::MockRuntime>, String) {
        let app = crate::commands::test_support::build_app_with_services();
        let ticket_id = crate::commands::create_task(
            app.state(),
            crate::commands::test_support::test_scope(),
            "Flow ticket".into(),
            None,
            Some("ticket".into()),
            None,
        )
        .await
        .expect("create ticket");
        (app, ticket_id)
    }

    #[tokio::test]
    async fn saving_flow_requires_a_selected_project() {
        let app = build_app_without_services();
        assert_no_project_error(
            save_flow_artifact(
                app.state(),
                "version: 1".into(),
                "ticket-id".into(),
                crate::commands::test_support::test_scope(),
            )
            .await,
        );
    }

    #[tokio::test]
    async fn saving_flow_attaches_the_spec_with_its_detected_format() {
        let (app, ticket_id) = app_with_ticket().await;
        let cases = [
            ("version: 1\nparts: []\n", "diagram.flow.yaml", "yaml"),
            (
                "  {\"version\":1,\"parts\":[]}",
                "diagram.flow.json",
                "json",
            ),
        ];
        for (body, filename, format) in cases {
            let artifact = save_flow_artifact(
                app.state(),
                body.into(),
                ticket_id.clone(),
                crate::commands::test_support::test_scope(),
            )
            .await
            .expect("save flow");
            assert_eq!(artifact.body, body);
            assert_eq!(artifact.filename, filename);
            let metadata = artifact.metadata.expect("attachment metadata");
            assert_eq!(metadata.content_kind, "flow");
            assert_eq!(metadata.format, format);
            assert_eq!(metadata.presentation, "rendered");
            assert_eq!(metadata.extensions["flow_format"], "flow-v1");
        }
        let attached = list_task_artifacts(app.state(), ticket_id, None)
            .await
            .expect("ticket artifacts");
        assert_eq!(attached.len(), 2);
    }

    #[tokio::test]
    async fn saving_flow_rejects_non_ticket_subjects() {
        let (app, _) = app_with_ticket().await;
        let task_id = crate::commands::create_task(
            app.state(),
            crate::commands::test_support::test_scope(),
            "Not a ticket".into(),
            None,
            Some("task".into()),
            None,
        )
        .await
        .unwrap();
        for id in [task_id, "missing-ticket".into()] {
            assert!(save_flow_artifact(
                app.state(),
                "version: 1".into(),
                id,
                crate::commands::test_support::test_scope()
            )
            .await
            .is_err());
        }
        assert!(list_project_artifacts(app.state(), None)
            .await
            .unwrap()
            .is_empty());
    }

    fn new_artifact(
        filename: &str,
        body: &str,
        attachment: ArtifactAttachment,
        format: &str,
    ) -> NewArtifact {
        NewArtifact {
            filename: filename.into(),
            body: body.into(),
            attachment,
            metadata: vertebrae_core::ArtifactLinkMetadata::new(
                "document", format, "gui", "rendered",
            ),
        }
    }

    async fn task_in_project(app: &tauri::App<tauri::test::MockRuntime>, level: &str) -> String {
        crate::commands::create_task(
            app.state(),
            crate::commands::test_support::test_scope(),
            format!("{level} with artifacts"),
            None,
            Some(level.into()),
            None,
        )
        .await
        .expect("create task")
    }

    #[tokio::test]
    async fn created_artifacts_attach_to_the_project_or_a_task() {
        let app = crate::commands::test_support::build_app_with_services();
        let scope = crate::commands::test_support::test_scope;
        let task_id = task_in_project(&app, "task").await;

        let notes = create_artifact(
            app.state(),
            new_artifact(
                " notes/plan.md ",
                "# Plan",
                ArtifactAttachment::Project,
                "markdown",
            ),
            scope(),
        )
        .await
        .expect("create project artifact");
        let report = create_artifact(
            app.state(),
            new_artifact(
                "report.html",
                "<p>Report</p>",
                ArtifactAttachment::Task {
                    task_id: task_id.clone(),
                },
                "html",
            ),
            scope(),
        )
        .await
        .expect("create task artifact");

        let project = list_project_artifacts(app.state(), None).await.unwrap();
        let attached = list_task_artifacts(app.state(), task_id, None)
            .await
            .unwrap();

        assert_eq!(notes.filename, "notes/plan.md");
        assert!(project.iter().any(|artifact| artifact.id == notes.id));
        assert_eq!(attached.len(), 1);
        assert_eq!(attached[0].id, report.id);
        assert_eq!(attached[0].body, "<p>Report</p>");

        let metadata = attached[0].metadata.as_ref().expect("attachment metadata");
        assert_eq!(metadata.content_kind, "document");
        assert_eq!(metadata.format, "html");
        assert_eq!(metadata.origin, "gui");
    }

    #[tokio::test]
    async fn creating_rejects_blank_names_and_unknown_tasks() {
        let app = crate::commands::test_support::build_app_with_services();
        let scope = crate::commands::test_support::test_scope;

        let blank = create_artifact(
            app.state(),
            new_artifact("  ", "body", ArtifactAttachment::Project, "markdown"),
            scope(),
        )
        .await;
        let unknown = create_artifact(
            app.state(),
            new_artifact(
                "notes.md",
                "body",
                ArtifactAttachment::Task {
                    task_id: "missing-task".into(),
                },
                "markdown",
            ),
            scope(),
        )
        .await;

        assert_eq!(
            blank.unwrap_err().message,
            "Name the artifact before saving it."
        );
        assert!(unknown.is_err());
        assert!(list_project_artifacts(app.state(), None)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn updating_replaces_the_body_and_keeps_the_attachment() {
        let app = crate::commands::test_support::build_app_with_services();
        let scope = crate::commands::test_support::test_scope;
        let ticket_id = task_in_project(&app, "ticket").await;

        let created = create_artifact(
            app.state(),
            new_artifact(
                "data.json",
                "{}",
                ArtifactAttachment::Task {
                    task_id: ticket_id.clone(),
                },
                "json",
            ),
            scope(),
        )
        .await
        .unwrap();
        let updated = update_artifact(
            app.state(),
            created.id.to_string(),
            "{\"a\": 1}".into(),
            scope(),
        )
        .await
        .expect("update artifact");

        let attached = list_task_artifacts(app.state(), ticket_id, None)
            .await
            .unwrap();

        assert_eq!(updated.id, created.id);
        assert_eq!(updated.filename, "data.json");
        assert_eq!(attached[0].body, "{\"a\": 1}");
        assert_eq!(attached[0].metadata.as_ref().unwrap().format, "json");
    }

    #[tokio::test]
    async fn writing_artifacts_requires_a_selected_project() {
        let app = build_app_without_services();
        let scope = crate::commands::test_support::test_scope;

        assert_no_project_error(
            create_artifact(
                app.state(),
                new_artifact("notes.md", "body", ArtifactAttachment::Project, "markdown"),
                scope(),
            )
            .await,
        );
        assert_no_project_error(
            update_artifact(
                app.state(),
                vertebrae_core::fixture_id("artifact"),
                "body".into(),
                scope(),
            )
            .await,
        );
    }

    #[tokio::test]
    async fn project_artifacts_require_a_selected_project() {
        let app = build_app_without_services();
        assert_no_project_error(list_project_artifacts(app.state(), None).await);
    }

    #[tokio::test]
    async fn presentations_require_a_selected_project() {
        let app = build_app_without_services();
        let state = app.state();

        let result = list_artifact_presentations(state, None).await;
        let lookup = find_artifact_presentation(app.state(), "missing".into(), None).await;

        assert_no_project_error(result);
        assert_no_project_error(lookup);
    }

    #[tokio::test]
    async fn presentations_resolve_project_and_archived_task_attachments_in_one_scope() {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let project_id = "33333333-3333-4333-8333-333333333333";
        let project_artifact_id = "11111111-1111-4111-8111-111111111111";
        let task_artifact_id = "22222222-2222-4222-8222-222222222222";
        let item = |id: &str, body: &str| {
            let metadata = json!({
                "version": 1,
                "content_kind": "statechart",
                "format": "json",
                "origin": "test",
                "presentation": "rendered",
                "extensions": {}
            });

            json!({
                "id": id,
                "filename": "chart.json",
                "body": body,
                "metadata": metadata
            })
        };

        let project_artifact = item(project_artifact_id, "project");
        let later_task_artifact = item(task_artifact_id, "later task");
        let ignored_task_artifact = item(project_artifact_id, "ignored task");
        let first_task_artifact = item(task_artifact_id, "first task");
        let project = json!({ "artifacts": [project_artifact] });
        let later_task = json!({
            "id": vertebrae_core::fixture_id("z"),
            "artifacts": [later_task_artifact, ignored_task_artifact]
        });
        let first_task =
            json!({ "id": vertebrae_core::fixture_id("a"), "artifacts": [first_task_artifact] });
        let response = json!({
            "data": { "project": project, "tasks": [later_task, first_task] }
        });
        let response_template = ResponseTemplate::new(200).set_body_json(response);

        let post = method("POST");
        let graphql = path("/graphql");
        let archived_tasks = body_string_contains("include_archived: true");
        let operation = body_string_contains("ArtifactPresentations");

        Mock::given(post)
            .and(graphql)
            .and(archived_tasks)
            .and(operation)
            .respond_with(response_template)
            .expect(4)
            .mount(&server)
            .await;

        let app = build_app_without_services();
        let state = app.state::<AppState>();
        let endpoint = server.uri();
        let config = vertebrae_sacrum_client::SacrumConfig::new(
            endpoint,
            "test-token".into(),
            project_id.into(),
        );
        let client = vertebrae_sacrum_client::GraphqlClient::new(config);
        let shared_client = std::sync::Arc::new(client);

        *state.sacrum_client.write().await = Some(shared_client);

        let result = list_artifact_presentations(app.state(), None)
            .await
            .unwrap();
        let correct_project = result.iter().all(|artifact| {
            artifact.project_id.map(|id| id.to_string()).as_deref() == Some(project_id)
        });
        let task_metadata = result[1].metadata.as_ref().unwrap();

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].body, "project");
        assert_eq!(result[1].body, "first task");
        assert!(correct_project);
        assert_eq!(task_metadata.content_kind, "statechart");

        for expected in &result {
            let found =
                find_artifact_presentation(app.state(), expected.id.clone().to_string(), None)
                    .await
                    .unwrap()
                    .expect("artifact in active project");
            assert_eq!(found.body, expected.body);
            assert_eq!(found.project_id, expected.project_id);
            assert_eq!(
                found.metadata.unwrap().content_kind,
                expected.metadata.as_ref().unwrap().content_kind
            );
        }
        let missing = find_artifact_presentation(
            app.state(),
            "44444444-4444-4444-8444-444444444444".into(),
            None,
        )
        .await
        .unwrap();
        assert!(missing.is_none());

        let requests = server.received_requests().await.unwrap();
        let expected_variables = json!({ "project_id": project_id });
        for request in requests {
            let request: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(request["variables"], expected_variables);
        }
        server.verify().await;
    }

    #[tokio::test]
    async fn presentations_surface_backend_failures_without_success_shaped_empty_data() {
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let post = wiremock::matchers::method("POST");
        let response = ResponseTemplate::new(500);

        Mock::given(post)
            .respond_with(response)
            .mount(&server)
            .await;

        let app = build_app_without_services();
        let state = app.state::<AppState>();
        let endpoint = server.uri();
        let config = vertebrae_sacrum_client::SacrumConfig::new(
            endpoint,
            "test-token".into(),
            "33333333-3333-4333-8333-333333333333".into(),
        );
        let client = vertebrae_sacrum_client::GraphqlClient::new(config);
        let shared_client = std::sync::Arc::new(client);

        *state.sacrum_client.write().await = Some(shared_client);

        let result = list_artifact_presentations(state, None).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn task_artifacts_require_a_selected_project() {
        let app = build_app_without_services();
        assert_no_project_error(
            list_task_artifacts(app.state(), vertebrae_core::fixture_id("task-id"), None).await,
        );
    }

    #[tokio::test]
    async fn project_artifact_list_returns_all_items_beyond_1000() {
        let app = crate::commands::test_support::build_app_with_services();
        create_artifacts(&app, 1_001, None).await;

        let artifacts = list_project_artifacts(app.state(), None)
            .await
            .expect("list project artifacts");

        assert_eq!(artifacts.len(), 1_001);
        assert_eq!(artifacts.first().unwrap().filename, "artifact-0.txt");
        assert_eq!(artifacts.last().unwrap().filename, "artifact-1000.txt");
    }

    #[tokio::test]
    async fn task_artifact_list_returns_all_items_beyond_1000() {
        let app = crate::commands::test_support::build_app_with_services();
        create_artifacts(&app, 1_001, Some(&vertebrae_core::fixture_id("task-id"))).await;

        let artifacts =
            list_task_artifacts(app.state(), vertebrae_core::fixture_id("task-id"), None)
                .await
                .expect("list task artifacts");

        assert_eq!(artifacts.len(), 1_001);
        assert_eq!(artifacts.first().unwrap().filename, "artifact-0.txt");
        assert_eq!(artifacts.last().unwrap().filename, "artifact-1000.txt");
    }

    #[tokio::test]
    async fn require_active_task_accepts_epic_ticket_and_task_in_active_project() {
        let app = crate::commands::test_support::build_app_with_services();
        let state = app.state::<AppState>();
        let service = state.services.read().await.clone().unwrap();
        let project_id = state
            .sacrum_client
            .read()
            .await
            .as_ref()
            .unwrap()
            .project_id()
            .to_owned();

        for level in [
            vertebrae_core::Level::Epic,
            vertebrae_core::Level::Ticket,
            vertebrae_core::Level::Task,
        ] {
            let mut options = vertebrae_core::CreateTaskOptions::new(format!("Item {level:?}"));
            options.level = Some(level.clone());
            let created = service.create_task(options).await.unwrap();

            let resolved =
                require_active_task(&service, &project_id, &created.to_string(), "Code scores")
                    .await
                    .unwrap();
            assert_eq!(resolved.id, created);
            assert_eq!(resolved.level, level);
        }
    }
}
