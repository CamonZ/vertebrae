//! Project initialization and selection, read back from Sacrum and a new
//! connection.

use std::path::PathBuf;

use cucumber::{then, when};
use vertebrae_core::TaskFilter;
use vertebrae_daemon::local_server::{
    CreateTaskRequest, InitializeProjectResultDto, LocalProjectSummary, LocalServerRequest,
    LocalServerResult, TicketNumberingDto,
};
use vertebrae_sacrum_client::ProjectResponse;

use crate::DaemonWorld;
use crate::steps::local_api::{connect, ok, project_id};
use crate::support::local_api::LocalApiError;

#[derive(Default)]
pub struct ProjectInitState {
    created: Option<InitializeProjectResultDto>,
    again: Option<InitializeProjectResultDto>,
    refused: Option<Refused>,
}

struct Refused {
    error: LocalApiError,
    projects_before: Vec<String>,
}

impl ProjectInitState {
    fn created(&self) -> &InitializeProjectResultDto {
        self.created.as_ref().expect("a project was initialized")
    }
}

/// Create a directory inside the daemon home, which is removed with it.
fn new_directory(world: &DaemonWorld) -> PathBuf {
    let directory = world
        .standalone_daemon()
        .home()
        .join("projects")
        .join(format!("daemon-acc-init-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&directory).expect("create project directory");
    directory
        .canonicalize()
        .expect("project directory has a canonical path")
}

async fn initialize(
    world: &mut DaemonWorld,
    path: String,
    name: Option<String>,
) -> Result<InitializeProjectResultDto, LocalApiError> {
    let request = LocalServerRequest::InitializeProject {
        path,
        name,
        numbering: TicketNumberingDto::default(),
    };
    let result = world.local_api.client().rpc(request).await?;
    let LocalServerResult::InitializeProject(project) = result else {
        panic!("InitializeProject did not return a project");
    };
    Ok(project)
}

async fn sacrum_projects(world: &DaemonWorld) -> Vec<ProjectResponse> {
    world
        .graphql()
        .list_projects()
        .await
        .expect("list projects in Sacrum")
}

async fn local_projects(world: &mut DaemonWorld) -> Vec<LocalProjectSummary> {
    let request = LocalServerRequest::ListProjects;
    let LocalServerResult::Projects(projects) = ok(world.local_api.client().rpc(request).await)
    else {
        panic!("ListProjects did not return projects");
    };
    projects
}

/// IDs of every project Sacrum or the daemon knows, in a stable order.
async fn known_projects(world: &mut DaemonWorld) -> Vec<String> {
    let mut ids: Vec<_> = sacrum_projects(world)
        .await
        .into_iter()
        .map(|project| format!("sacrum {}", project.id))
        .collect();
    let local = local_projects(world).await;
    ids.extend(local.into_iter().map(|p| format!("local {}", p.project_id)));
    ids.sort();
    ids
}

async fn selected(world: &mut DaemonWorld) -> LocalProjectSummary {
    let request = LocalServerRequest::GetCurrentProject;
    let LocalServerResult::CurrentProject(Some(project)) =
        ok(world.local_api.client().rpc(request).await)
    else {
        panic!("no project is selected");
    };
    project
}

async fn initialize_refused(world: &mut DaemonWorld, path: String, name: Option<String>) {
    let projects_before = known_projects(world).await;
    let error = initialize(world, path, name)
        .await
        .expect_err("a conflicting request initialized a project");
    world.project_init.refused = Some(Refused {
        error,
        projects_before,
    });
}

#[when("I initialize a new project directory")]
pub async fn initialize_new(world: &mut DaemonWorld) {
    let directory = new_directory(world);
    let path = directory.to_string_lossy().into_owned();
    let created = ok(initialize(world, path.clone(), None).await);
    world.created_project_ids.push(created.project_id.clone());
    // Without a name, the project takes the directory's.
    let folder = directory.file_name().and_then(|name| name.to_str());
    assert_eq!(Some(created.slug.as_str()), folder);
    assert_eq!(created.path, path);
    assert!(created.project_created);
    world.project_init.created = Some(created);
}

#[then("Sacrum holds the new project once and the daemon lists its directory")]
pub async fn project_is_stored(world: &mut DaemonWorld) {
    let created = world.project_init.created().clone();
    let mut stored = sacrum_projects(world).await;
    stored.retain(|project| project.slug == created.slug);
    assert_eq!(stored.len(), 1, "projects with slug {}", created.slug);
    assert_eq!(stored[0].id, created.project_id);
    assert_eq!(stored[0].name, created.project_name);

    let mut listed = local_projects(world).await;
    listed.retain(|project| project.project_id == created.project_id);
    assert_eq!(listed.len(), 1, "local entries for {}", created.slug);
    assert_eq!(listed[0].slug, created.slug);
    assert_eq!(listed[0].path, created.path);
}

#[then("the scenario project is still selected")]
pub async fn selection_unchanged(world: &mut DaemonWorld) {
    assert_eq!(selected(world).await.project_id, project_id(world));
}

#[when("I select the new project")]
pub async fn select_new(world: &mut DaemonWorld) {
    let project_id = world.project_init.created().project_id.clone();
    let request = LocalServerRequest::SetCurrentProject { project_id };
    ok(world.local_api.client().rpc(request).await);
}

#[then("a new connection reads the new project as the selected scope")]
pub async fn scope_on_new_connection(world: &mut DaemonWorld) {
    let created = world.project_init.created().clone();
    connect(world).await;

    let project = selected(world).await;
    assert_eq!(project.project_id, created.project_id);
    assert_eq!(project.slug, created.slug);
    assert_eq!(project.path, created.path);
    assert!(project.is_active);

    let client = world.local_api.client();
    let LocalServerResult::OptionalString(connection_id) = ok(client
        .rpc(LocalServerRequest::GetSacrumConnectionIdentity)
        .await)
    else {
        panic!("GetSacrumConnectionIdentity did not return an identity");
    };
    let LocalServerResult::ProjectScope(Some(scope)) =
        ok(client.rpc(LocalServerRequest::GetCurrentProjectScope).await)
    else {
        panic!("no project scope is selected");
    };
    assert_eq!(scope.project_id, created.project_id);
    assert_eq!(Some(scope.connection_id), connection_id);

    let LocalServerResult::SessionInfo(session) =
        ok(client.rpc(LocalServerRequest::SessionInfo).await)
    else {
        panic!("SessionInfo did not return a session");
    };
    assert_eq!(session.active_project_id, Some(created.project_id));
}

#[then("a task created through the local API belongs only to the new project")]
pub async fn task_is_scoped(world: &mut DaemonWorld) {
    let request = LocalServerRequest::CreateTask {
        request: CreateTaskRequest {
            title: format!("scoped-{}", uuid::Uuid::new_v4().simple()),
            ..Default::default()
        },
    };
    let LocalServerResult::TaskId(task_id) = ok(world.local_api.client().rpc(request).await) else {
        panic!("task creation did not return a task ID");
    };
    world.created_task_ids.push(task_id.clone());

    let new_project = world.project_init.created().project_id.clone();
    for (project, expected) in [(new_project, true), (project_id(world), false)] {
        let sacrum = crate::graphql_client_for(&world.sacrum_url, &world.sacrum_token, &project);
        let tasks = sacrum
            .list_tasks(&TaskFilter::default())
            .await
            .expect("list the project's tasks in Sacrum");
        let found = tasks.iter().any(|task| task.id.to_string() == task_id);
        assert_eq!(found, expected, "task {task_id} in project {project}");
    }
}

#[when("I initialize the same directory again")]
pub async fn initialize_again(world: &mut DaemonWorld) {
    let path = world.project_init.created().path.clone();
    world.project_init.again = Some(ok(initialize(world, path, None).await));
}

#[then("the existing project is reused")]
pub async fn project_reused(world: &mut DaemonWorld) {
    let created = world.project_init.created();
    let expected = InitializeProjectResultDto {
        project_created: false,
        ..created.clone()
    };
    assert_eq!(world.project_init.again.as_ref(), Some(&expected));
}

#[when("I initialize another directory under the same name")]
pub async fn initialize_taken_name(world: &mut DaemonWorld) {
    let path = new_directory(world).to_string_lossy().into_owned();
    let name = world.project_init.created().slug.clone();
    initialize_refused(world, path, Some(name)).await;
}

#[when("I initialize a directory that does not exist")]
pub async fn initialize_missing(world: &mut DaemonWorld) {
    let missing = new_directory(world).join("missing");
    initialize_refused(world, missing.to_string_lossy().into_owned(), None).await;
}

#[then("the request is refused and no project is added")]
pub async fn refused_without_effect(world: &mut DaemonWorld) {
    let refused = world.project_init.refused.take().expect("a refusal");
    match &refused.error {
        LocalApiError::Rpc { code, .. } => assert_eq!(code, "bad_request"),
        error => panic!("expected a refused request: {error}"),
    }
    assert_eq!(known_projects(world).await, refused.projects_before);
}
