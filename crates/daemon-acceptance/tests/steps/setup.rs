use cucumber::given;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

use crate::DaemonWorld;

#[given("a configured daemon test environment")]
pub async fn configured_daemon_environment(world: &mut DaemonWorld) {
    configured_daemon_for(world, "/app").await;
}

/// Create the scenario project at `project_path` and start its daemon.
pub async fn configured_daemon_for(world: &mut DaemonWorld, project_path: &str) {
    let (daemon_id, enrollment_token, project_id) = create_project_and_daemon(world).await;
    world
        .start_standalone_daemon_with_projects(
            &daemon_id,
            &enrollment_token,
            &[(&project_id, project_path)],
        )
        .await;
    world.wait_for_daemon_online(&daemon_id).await;
}

/// Create a project for this scenario and return its ID.
pub async fn create_project(world: &mut DaemonWorld) -> String {
    assert!(
        !world.sacrum_token.is_empty(),
        "VTB_TOKEN must be set for daemon acceptance tests"
    );

    let slug = format!("daemon-acc-{}", uuid::Uuid::new_v4());
    let name = slug.clone();

    // CREATE_PROJECT belongs to no project, so it needs a project-less client.
    let bootstrap_client = GraphqlClient::new(SacrumConfig::new(
        world.sacrum_url.clone(),
        world.sacrum_token.clone(),
        String::new(),
    ));

    let project: vertebrae_sacrum_client::ProjectResponse = bootstrap_client
        .execute(
            vertebrae_sacrum_client::queries::projects::CREATE_PROJECT,
            serde_json::json!({
                "name": name,
                "slug": slug,
                "codexInstalled": true,
                "claudeInstalled": true,
            }),
            "createProject",
        )
        .await
        .expect("failed to create sacrum project");

    world.created_project_ids.push(project.id.clone());
    project.id
}

/// Create the scenario project and a pending daemon enrollment.
/// Returns `(daemon_id, bootstrap_token, project_id)`.
pub async fn create_project_and_daemon(world: &mut DaemonWorld) -> (String, String, String) {
    let project_id = create_project(world).await;
    world.project_id = Some(project_id.clone());

    world.graphql_client = Some(crate::graphql_client_for(
        &world.sacrum_url,
        &world.sacrum_token,
        &project_id,
    ));

    world.env.insert("VTB_URL".into(), world.sacrum_url.clone());
    world
        .env
        .insert("VTB_TOKEN".into(), world.sacrum_token.clone());
    world
        .env
        .insert("VTB_PROJECT_ID".into(), project_id.clone());

    let (daemon_id, enrollment_token) = create_daemon(world).await;
    world.daemon_id = Some(daemon_id.clone());
    (daemon_id, enrollment_token, project_id)
}

/// Create a pending daemon enrollment. Returns `(daemon_id, bootstrap_token)`.
pub async fn create_daemon(world: &mut DaemonWorld) -> (String, String) {
    let name = format!("daemon-acc-{}", uuid::Uuid::new_v4());
    let bootstrap = world
        .graphql()
        .create_daemon(Some(&name))
        .await
        .expect("failed to create daemon enrollment");
    world.created_daemon_ids.push(bootstrap.daemon.id.clone());
    (bootstrap.daemon.id, bootstrap.enrollment_token)
}
