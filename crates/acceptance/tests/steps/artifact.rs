use cucumber::{given, then, when};
use serde_json::Value;
use tokio::time::{Duration, Instant, sleep};
use tokio_postgres::NoTls;
use uuid::Uuid;

use crate::SmokeWorld;

const DEFAULT_LINK_METADATA: &str = r#"{"version":1,"content_kind":"result","format":"markdown","origin":"acceptance","presentation":"rendered","extensions":{"suite":"artifact-links"}}"#;
const ARTIFACT_SKILL: &str = include_str!("../../../../skills/artifact/SKILL.md");

fn remember_created_artifact(world: &mut SmokeWorld, alias: Option<&str>) {
    if world.last_exit_code != 0 {
        return;
    }
    let artifact_id = world.extract_artifact_id_from_output().unwrap_or_else(|| {
        panic!(
            "artifact creation returned no ID.\nstdout: '{}'\nstderr: '{}'",
            world.last_stdout, world.last_stderr
        )
    });
    world.track_artifact(artifact_id.clone());
    world
        .stored_ids
        .insert("artifact_id".to_string(), artifact_id.clone());
    if let Some(alias) = alias {
        world.stored_ids.insert(alias.to_string(), artifact_id);
    }
}

fn assert_ok(world: &SmokeWorld, context: &str) {
    assert_eq!(
        world.last_exit_code, 0,
        "{context} failed: {}{}",
        world.last_stdout, world.last_stderr
    );
}

fn last_json(world: &SmokeWorld, context: &str) -> Value {
    serde_json::from_str(&world.last_stdout).unwrap_or_else(|error| {
        panic!(
            "failed to parse {context} JSON: {error}\nstdout: '{}'\nstderr: '{}'",
            world.last_stdout, world.last_stderr
        )
    })
}

fn last_ok_json(world: &SmokeWorld, context: &str) -> Value {
    assert_ok(world, context);
    last_json(world, context)
}

fn artifact_ids(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("expected an artifact array, got {value}"))
        .iter()
        .filter_map(|a| a.get("id").and_then(Value::as_str))
        .collect()
}

fn documented_artifact_command(prefix: &str) -> String {
    let mut lines = ARTIFACT_SKILL
        .lines()
        .skip_while(|line| !line.trim_start().starts_with(prefix));
    let first = lines
        .next()
        .unwrap_or_else(|| panic!("artifact skill missing command: {prefix}"));
    let mut parts = Vec::new();
    let mut current = first.trim();
    loop {
        let continued = current.ends_with('\\');
        parts.push(current.trim_end_matches('\\').trim_end());
        if !continued {
            break;
        }
        current = lines
            .next()
            .unwrap_or_else(|| panic!("unterminated command: {first}"))
            .trim();
    }
    parts.join(" ")
}

fn assert_documented_artifact_command(prefix: &str, expected: &str) {
    assert_eq!(
        documented_artifact_command(prefix),
        expected,
        "artifact skill command drifted"
    );
}

async fn assert_subject_has_artifact(
    world: &SmokeWorld,
    subject_type: &str,
    subject_id: &str,
    artifact_id: &str,
) {
    let project_id = Uuid::parse_str(
        world
            .stored_ids
            .get("project_id")
            .expect("project ID required"),
    )
    .unwrap();
    let artifact_id = Uuid::parse_str(artifact_id).unwrap();
    let subject_id = Uuid::parse_str(subject_id).unwrap();
    let database_url = std::env::var("SACRUM_DATABASE_URL").expect("SACRUM_DATABASE_URL required");

    let (client, connection) = tokio_postgres::connect(&database_url, NoTls)
        .await
        .expect("connect Sacrum DB");
    tokio::spawn(async move {
        if let Err(error) = connection.await {
            eprintln!("Sacrum acceptance database connection failed: {error}");
        }
    });

    let link = client
        .query_opt(
            "SELECT 1 FROM artifact_links WHERE project_id = $1 AND artifact_id = $2 AND subject_type = $3 AND subject_id = $4",
            &[&project_id, &artifact_id, &subject_type, &subject_id],
        )
        .await
        .unwrap_or_else(|e| panic!("failed to query {subject_type} artifact link: {e}"));
    assert!(
        link.is_some(),
        "artifact {artifact_id} not attached to {subject_type} {subject_id}"
    );
}

#[when(expr = "I add artifact {string} with body {string}")]
async fn add_artifact(world: &mut SmokeWorld, filename: String, body: String) {
    world
        .run_vtb(&["artifact", "add", &filename, "--body", &body])
        .await;
    remember_created_artifact(world, None);
}

#[when(expr = "I add artifact {string} with body {string} as {string}")]
async fn add_artifact_as(world: &mut SmokeWorld, filename: String, body: String, alias: String) {
    world
        .run_vtb(&["artifact", "add", &filename, "--body", &body])
        .await;
    remember_created_artifact(world, Some(&alias));
}

#[when(expr = "I add artifact {string} from a body file containing {string}")]
async fn add_artifact_from_file(world: &mut SmokeWorld, filename: String, body: String) {
    let path = world.write_temp_file(&body).to_string_lossy().into_owned();
    world
        .run_vtb(&["artifact", "add", &filename, "--body-file", &path])
        .await;
    remember_created_artifact(world, None);
}

#[when(expr = "I add artifact {string} from stdin containing {string}")]
async fn add_artifact_from_stdin(world: &mut SmokeWorld, filename: String, body: String) {
    world
        .run_vtb_with_stdin(&["artifact", "add", &filename], &body)
        .await;
    remember_created_artifact(world, None);
}

#[when(expr = "I add artifact {string} with body {string} as JSON")]
async fn add_artifact_as_json(world: &mut SmokeWorld, filename: String, body: String) {
    world
        .run_vtb(&["--json", "artifact", "add", &filename, "--body", &body])
        .await;
    remember_created_artifact(world, None);
}

#[when(expr = "I add artifact {string} with body {string} attached to {string} {string}")]
async fn add_artifact_attached_to(
    world: &mut SmokeWorld,
    filename: String,
    body: String,
    subject_type: String,
    subject_ref: String,
) {
    let subject_id = world.resolve_vars(&subject_ref);
    world
        .run_vtb(&[
            "artifact",
            "add",
            &filename,
            "--body",
            &body,
            "--subject-type",
            &subject_type,
            "--subject-id",
            &subject_id,
        ])
        .await;
    remember_created_artifact(world, None);
}

#[when(
    expr = "I add artifact {string} with body {string}, logical name {string}, and inline metadata attached to {string} {string} as {string}"
)]
async fn add_artifact_with_inline_metadata(
    world: &mut SmokeWorld,
    filename: String,
    body: String,
    logical_name: String,
    subject_type: String,
    subject_ref: String,
    alias: String,
) {
    let subject_id = world.resolve_vars(&subject_ref);
    world
        .run_vtb(&[
            "--json",
            "artifact",
            "add",
            &filename,
            "--body",
            &body,
            "--subject-type",
            &subject_type,
            "--subject-id",
            &subject_id,
            "--logical-name",
            &logical_name,
            "--metadata",
            DEFAULT_LINK_METADATA,
        ])
        .await;
    remember_created_artifact(world, Some(&alias));
}

#[when(
    expr = "I add artifact {string} with body {string}, logical name {string}, and metadata from a file attached to {string} {string} as {string}"
)]
async fn add_artifact_with_metadata_file(
    world: &mut SmokeWorld,
    filename: String,
    body: String,
    logical_name: String,
    subject_type: String,
    subject_ref: String,
    alias: String,
) {
    let subject_id = world.resolve_vars(&subject_ref);
    let metadata_path = world
        .write_temp_file(DEFAULT_LINK_METADATA)
        .to_string_lossy()
        .into_owned();
    world
        .run_vtb(&[
            "artifact",
            "add",
            &filename,
            "--body",
            &body,
            "--subject-type",
            &subject_type,
            "--subject-id",
            &subject_id,
            "--logical-name",
            &logical_name,
            "--metadata-file",
            &metadata_path,
        ])
        .await;
    remember_created_artifact(world, Some(&alias));
}

#[when(expr = "I add artifact {string} with body {string} and invalid metadata")]
async fn add_artifact_with_invalid_metadata(
    world: &mut SmokeWorld,
    filename: String,
    body: String,
) {
    world
        .run_vtb(&[
            "artifact",
            "add",
            &filename,
            "--body",
            &body,
            "--metadata",
            "not-json",
        ])
        .await;
}

#[when(expr = "I create {int} numbered project artifacts")]
async fn create_numbered_project_artifacts(world: &mut SmokeWorld, count: usize) {
    for index in 0..count {
        let filename = format!("numbered-{index:03}.md");
        let body = format!("numbered body {index}");
        let logical_name = format!("numbered/{index:03}");
        world
            .run_vtb(&[
                "--json",
                "artifact",
                "add",
                &filename,
                "--body",
                &body,
                "--logical-name",
                &logical_name,
            ])
            .await;
        assert_ok(world, &format!("create {filename}"));
        remember_created_artifact(world, Some(&format!("numbered_artifact_{index}")));
    }
}

#[then(expr = "the JSON artifact listing contains all {int} numbered artifacts")]
async fn json_listing_contains_numbered_artifacts(world: &mut SmokeWorld, count: usize) {
    let value = last_json(world, "artifact list");
    let rows = value.as_array().expect("artifact list should be an array");
    assert_eq!(rows.len(), count);
    for index in 0..count {
        let id = &world.stored_ids[&format!("numbered_artifact_{index}")];
        let matching: Vec<_> = rows.iter().filter(|row| row["id"] == *id).collect();
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0]["filename"], format!("numbered-{index:03}.md"));
        assert_eq!(matching[0]["body"], format!("numbered body {index}"));
        assert_eq!(matching[0]["logical_name"], format!("numbered/{index:03}"));
    }
}

#[then(expr = "the human artifact listing contains all {int} numbered artifacts")]
async fn human_listing_contains_numbered_artifacts(world: &mut SmokeWorld, count: usize) {
    let rows: Vec<_> = world.last_stdout.lines().collect();
    assert_eq!(rows.len(), count);
    for index in 0..count {
        let id = &world.stored_ids[&format!("numbered_artifact_{index}")];
        let expected = format!("{id}  numbered-{index:03}.md  (numbered/{index:03})");
        assert_eq!(rows.iter().filter(|row| **row == expected).count(), 1);
    }
}

#[when("I list artifacts for humans")]
async fn list_artifacts_for_humans(world: &mut SmokeWorld) {
    world.run_vtb(&["artifact", "list"]).await;
}

#[when("I list artifacts with an invalid token")]
async fn list_artifacts_with_invalid_token(world: &mut SmokeWorld) {
    world
        .run_vtb_in(
            std::path::Path::new("."),
            &[("VTB_TOKEN", Some("invalid-acceptance-token"))],
            &["artifact", "list"],
        )
        .await;
}

#[when("I list artifacts as JSON")]
async fn list_artifacts_as_json(world: &mut SmokeWorld) {
    world.run_vtb(&["--json", "artifact", "list"]).await;
}

#[when(expr = "I show artifact {string} as JSON")]
async fn show_artifact_as_json(world: &mut SmokeWorld, artifact_ref: String) {
    let id = world.resolve_vars(&artifact_ref);
    world.run_vtb(&["--json", "artifact", "show", &id]).await;
}

#[when(expr = "I show artifact {string} for humans")]
async fn show_artifact_for_humans(world: &mut SmokeWorld, artifact_ref: String) {
    let id = world.resolve_vars(&artifact_ref);
    world.run_vtb(&["artifact", "show", &id]).await;
}

#[when(expr = "I look up artifact logical name {string} on {string} {string} as JSON")]
async fn lookup_artifact_as_json(
    world: &mut SmokeWorld,
    logical_name: String,
    subject_type: String,
    subject_ref: String,
) {
    let subject_id = world.resolve_vars(&subject_ref);
    world
        .run_vtb(&[
            "--json",
            "artifact",
            "lookup",
            &logical_name,
            "--subject-type",
            &subject_type,
            "--subject-id",
            &subject_id,
        ])
        .await;
}

#[when(expr = "I look up artifact logical name {string} on {string} {string} for humans")]
async fn lookup_artifact_for_humans(
    world: &mut SmokeWorld,
    logical_name: String,
    subject_type: String,
    subject_ref: String,
) {
    let subject_id = world.resolve_vars(&subject_ref);
    world
        .run_vtb(&[
            "artifact",
            "lookup",
            &logical_name,
            "--subject-type",
            &subject_type,
            "--subject-id",
            &subject_id,
        ])
        .await;
}

#[when(expr = "I update artifact {string} with filename {string} and body {string}")]
async fn update_artifact(
    world: &mut SmokeWorld,
    artifact_ref: String,
    filename: String,
    body: String,
) {
    let id = world.resolve_vars(&artifact_ref);
    world
        .run_vtb(&[
            "artifact",
            "update",
            &id,
            "--filename",
            &filename,
            "--body",
            &body,
        ])
        .await;
}

#[when(expr = "I update artifact {string} with body file containing {string}")]
async fn update_artifact_from_file(world: &mut SmokeWorld, artifact_ref: String, body: String) {
    let id = world.resolve_vars(&artifact_ref);
    let path = world.write_temp_file(&body).to_string_lossy().into_owned();
    world
        .run_vtb(&["artifact", "update", &id, "--body-file", &path])
        .await;
}

#[when(
    expr = "I update artifact {string} with filename {string} and body file containing {string}"
)]
async fn update_artifact_from_file_with_filename(
    world: &mut SmokeWorld,
    artifact_ref: String,
    filename: String,
    body: String,
) {
    let id = world.resolve_vars(&artifact_ref);
    let path = world.write_temp_file(&body).to_string_lossy().into_owned();
    world
        .run_vtb(&[
            "artifact",
            "update",
            &id,
            "--filename",
            &filename,
            "--body-file",
            &path,
        ])
        .await;
}

#[when(expr = "I update artifact {string} with body {string} as JSON")]
async fn update_artifact_as_json(world: &mut SmokeWorld, artifact_ref: String, body: String) {
    let id = world.resolve_vars(&artifact_ref);
    world
        .run_vtb(&["--json", "artifact", "update", &id, "--body", &body])
        .await;
}

#[when(expr = "I update artifact {string} with filename {string} and body {string} as JSON")]
async fn update_artifact_with_filename_as_json(
    world: &mut SmokeWorld,
    artifact_ref: String,
    filename: String,
    body: String,
) {
    let id = world.resolve_vars(&artifact_ref);
    world
        .run_vtb(&[
            "--json",
            "artifact",
            "update",
            &id,
            "--filename",
            &filename,
            "--body",
            &body,
        ])
        .await;
}

#[when(expr = "I update artifact {string} without changes")]
async fn update_artifact_without_changes(world: &mut SmokeWorld, artifact_ref: String) {
    let id = world.resolve_vars(&artifact_ref);
    world.run_vtb(&["artifact", "update", &id]).await;
}

#[when(
    expr = "I reattach artifact {string} to {string} {string} with logical name {string} without changing its body"
)]
async fn reattach_artifact_without_changing_body(
    world: &mut SmokeWorld,
    artifact_ref: String,
    subject_type: String,
    subject_ref: String,
    logical_name: String,
) {
    let id = world.resolve_vars(&artifact_ref);
    let subject_id = world.resolve_vars(&subject_ref);
    world
        .run_vtb(&[
            "--json",
            "artifact",
            "update",
            &id,
            "--subject-type",
            &subject_type,
            "--subject-id",
            &subject_id,
            "--logical-name",
            &logical_name,
        ])
        .await;
}

#[when(expr = "I execute the documented artifact attachment example for the task as {string}")]
async fn execute_documented_artifact_attachment_example(world: &mut SmokeWorld, alias: String) {
    assert_documented_artifact_command(
        "vtb artifact add task-output.md",
        "vtb artifact add task-output.md --body \"Result\" --subject-type task --subject-id <task-uuid> --logical-name result",
    );
    let task_id = world.task_id.as_ref().expect("task required").clone();
    world
        .run_vtb(&[
            "--json",
            "artifact",
            "add",
            "task-output.md",
            "--body",
            "Result",
            "--subject-type",
            "task",
            "--subject-id",
            &task_id,
            "--logical-name",
            "result",
        ])
        .await;
    remember_created_artifact(world, Some(&alias));
}

#[when("I execute the documented artifact lookup example for the task")]
async fn execute_documented_artifact_lookup_example(world: &mut SmokeWorld) {
    assert_documented_artifact_command(
        "vtb artifact lookup result",
        "vtb artifact lookup result --subject-type task --subject-id <task-uuid>",
    );
    let task_id = world.task_id.as_ref().expect("task required").clone();
    world
        .run_vtb(&[
            "--json",
            "artifact",
            "lookup",
            "result",
            "--subject-type",
            "task",
            "--subject-id",
            &task_id,
        ])
        .await;
}

#[when(expr = "I execute the documented metadata artifact example for the task as {string}")]
async fn execute_documented_metadata_artifact_example(world: &mut SmokeWorld, alias: String) {
    const DOCUMENTED_METADATA: &str = r#"{"version":1,"content_kind":"conversation","format":"jsonl","origin":"codex","presentation":"raw","extensions":{"provider":"openai"}}"#;
    assert_documented_artifact_command(
        "vtb artifact add conversation.jsonl",
        "vtb artifact add conversation.jsonl --body-file ./conversation.jsonl --subject-type task --subject-id <task-uuid> --logical-name conversation --metadata '{\"version\":1,\"content_kind\":\"conversation\",\"format\":\"jsonl\",\"origin\":\"codex\",\"presentation\":\"raw\",\"extensions\":{\"provider\":\"openai\"}}'",
    );
    let task_id = world.task_id.as_ref().expect("task required").clone();
    let body_path = world
        .write_temp_file("documented conversation payload\n")
        .to_string_lossy()
        .into_owned();
    world
        .run_vtb(&[
            "--json",
            "artifact",
            "add",
            "conversation.jsonl",
            "--body-file",
            &body_path,
            "--subject-type",
            "task",
            "--subject-id",
            &task_id,
            "--logical-name",
            "conversation",
            "--metadata",
            DOCUMENTED_METADATA,
        ])
        .await;
    remember_created_artifact(world, Some(&alias));
}

#[when(expr = "I execute the documented artifact update example for {string}")]
async fn execute_documented_artifact_update_example(world: &mut SmokeWorld, artifact_ref: String) {
    assert_documented_artifact_command(
        r"vtb artifact update <artifact-uuid> \",
        "vtb artifact update <artifact-uuid> --filename revised.md --body \"Revised content\"",
    );
    let id = world.resolve_vars(&artifact_ref);
    world
        .run_vtb(&[
            "--json",
            "artifact",
            "update",
            &id,
            "--filename",
            "revised.md",
            "--body",
            "Revised content",
        ])
        .await;
}

#[when(expr = "I delete artifact {string} with --force")]
async fn delete_artifact(world: &mut SmokeWorld, artifact_ref: String) {
    let id = world.resolve_vars(&artifact_ref);
    world.run_vtb(&["artifact", "delete", &id, "--force"]).await;
}

#[when(expr = "I delete artifact {string} with --force as JSON")]
async fn delete_artifact_as_json(world: &mut SmokeWorld, artifact_ref: String) {
    let id = world.resolve_vars(&artifact_ref);
    world
        .run_vtb(&["--json", "artifact", "delete", &id, "--force"])
        .await;
}

#[when(expr = "I run artifact command {string} with an invalid token")]
async fn run_artifact_command_with_invalid_token(world: &mut SmokeWorld, args: String) {
    let args = args.split_whitespace().collect::<Vec<_>>();
    world
        .run_vtb_in(
            std::path::Path::new("."),
            &[("VTB_TOKEN", Some("invalid-acceptance-token"))],
            &args,
        )
        .await;
}

#[given("I create an artifact task section fixture")]
async fn create_artifact_task_section_fixture(world: &mut SmokeWorld) {
    let task_id = world.task_id.as_ref().expect("no task fixture").clone();
    let client = world
        .graphql_client
        .as_ref()
        .expect("Sacrum client required");
    let section: Value = client
        .execute(
            r#"mutation ArtifactFixtureSection($task_id: Uuid4!) { createSection(taskId: $task_id, sectionType: "testing_criterion", content: "Artifact attachment section") { id } }"#,
            serde_json::json!({"task_id": task_id}),
            "createSection",
        )
        .await
        .expect("failed to create task section fixture");
    let section_id = section
        .get("id")
        .and_then(Value::as_str)
        .expect("section ID");
    world
        .stored_ids
        .insert("section_id".to_string(), section_id.to_string());
}

#[when("I store the TaskRun's latest step execution ID")]
async fn store_latest_task_run_step_execution_id(world: &mut SmokeWorld) {
    let task_run_id = world
        .stored_ids
        .get("task_run_id")
        .expect("no TaskRun ID stored")
        .clone();
    let client = world
        .graphql_client
        .as_ref()
        .expect("Sacrum client required");
    let deadline = Instant::now() + Duration::from_secs(30);
    let execution_id = loop {
        let run: Value = client
            .execute(
                r#"query ArtifactFixtureTaskRun($id: Uuid4!) { taskRun(id: $id) { latestStepExecutionId } }"#,
                serde_json::json!({"id": &task_run_id}),
                "taskRun",
            )
            .await
            .expect("failed to read TaskRun fixture");
        if let Some(execution_id) = run.get("latestStepExecutionId").and_then(Value::as_str) {
            break execution_id.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "TaskRun {task_run_id} did not create a step execution within 30s"
        );
        sleep(Duration::from_millis(100)).await;
    };
    world
        .stored_ids
        .insert("step_execution_id".to_string(), execution_id);
}

#[then(expr = "the artifact list should include {string} with filename {string} and body {string}")]
async fn artifact_list_should_include(
    world: &mut SmokeWorld,
    artifact_ref: String,
    expected_filename: String,
    expected_body: String,
) {
    let artifacts = last_ok_json(world, "artifact list");
    let artifact_id = world.resolve_vars(&artifact_ref);
    let artifact = artifacts
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == artifact_id))
        .unwrap_or_else(|| panic!("artifact '{artifact_id}' not in list: {artifacts}"));
    assert_eq!(artifact["filename"], expected_filename);
    assert_eq!(artifact["body"], expected_body);
}

#[then("every listed artifact should belong to the active project")]
async fn every_listed_artifact_belongs_to_active_project(world: &mut SmokeWorld) {
    let project_id = world
        .env
        .get("VTB_PROJECT_ID")
        .expect("VTB_PROJECT_ID required");
    let artifacts = last_json(world, "artifact list");
    let artifacts = artifacts
        .as_array()
        .expect("artifact list should be an array");
    assert!(!artifacts.is_empty());
    for artifact in artifacts {
        assert_eq!(artifact["project_id"].as_str(), Some(project_id.as_str()));
    }
}

#[then(expr = "the artifact JSON should have filename {string} and body {string}")]
async fn artifact_json_should_have_content(
    world: &mut SmokeWorld,
    expected_filename: String,
    expected_body: String,
) {
    let artifact = last_ok_json(world, "artifact show");
    assert_eq!(artifact["filename"], expected_filename);
    assert_eq!(artifact["body"], expected_body);
}

#[then(
    expr = "the artifact JSON should have logical name {string} and metadata content kind {string}"
)]
async fn artifact_json_should_have_link_context(
    world: &mut SmokeWorld,
    expected_logical_name: String,
    expected_content_kind: String,
) {
    let artifact = last_ok_json(world, "artifact lookup");
    assert_eq!(artifact["logical_name"], expected_logical_name);
    if expected_content_kind.is_empty() {
        assert!(artifact["metadata"].is_null());
    } else {
        assert_eq!(artifact["metadata"]["content_kind"], expected_content_kind);
    }
}

#[then(
    expr = "the artifact JSON operation should be {string} with logical name {string} and metadata content kind {string}"
)]
async fn artifact_json_operation_should_include_link_context(
    world: &mut SmokeWorld,
    expected_status: String,
    expected_logical_name: String,
    expected_content_kind: String,
) {
    let operation = last_ok_json(world, "artifact operation");
    assert_eq!(operation["status"], expected_status);
    let artifact = operation.get("artifact").expect("nested artifact");
    assert_eq!(artifact["logical_name"], expected_logical_name);
    assert_eq!(artifact["metadata"]["content_kind"], expected_content_kind);
}

#[then(expr = "artifact {string} should be attached to {string} {string}")]
async fn artifact_should_be_attached_to(
    world: &mut SmokeWorld,
    artifact_ref: String,
    subject_type: String,
    subject_ref: String,
) {
    assert_ok(world, "artifact creation");
    let artifact_id = world.resolve_vars(&artifact_ref);
    let subject_id = world.resolve_vars(&subject_ref);
    assert_subject_has_artifact(world, &subject_type, &subject_id, &artifact_id).await;
}

#[then(expr = "the human artifact list should say {string}")]
async fn human_artifact_list_should_say(world: &mut SmokeWorld, expected: String) {
    assert_ok(world, "artifact list");
    assert_eq!(world.last_stdout.trim(), expected);
}

#[then(expr = "the artifact JSON list should contain {int} entries")]
async fn artifact_json_list_should_contain(world: &mut SmokeWorld, expected: usize) {
    assert_eq!(
        artifact_ids(&last_ok_json(world, "artifact list")).len(),
        expected
    );
}

#[then(expr = "the artifact list should not contain filename {string}")]
async fn artifact_list_should_not_contain_filename(world: &mut SmokeWorld, filename: String) {
    let artifacts = last_ok_json(world, "artifact list");
    assert!(
        !artifacts
            .as_array()
            .expect("array")
            .iter()
            .any(|a| a["filename"] == filename)
    );
}

#[then(expr = "the artifact JSON status should be {string}")]
async fn artifact_json_status_should_be(world: &mut SmokeWorld, expected: String) {
    assert_eq!(
        last_ok_json(world, "artifact operation")["status"],
        expected
    );
}
