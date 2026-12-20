use cucumber::then;
use regex::Regex;
use serde_json::Value;

use crate::SmokeWorld;

fn current_task_id(world: &SmokeWorld) -> String {
    world.task_id.as_ref().expect("no task ID stored").clone()
}

async fn run_task_json(world: &mut SmokeWorld, cmd: &str, task_id: &str) -> Value {
    world
        .run_vtb_json(&[cmd, task_id])
        .await
        .unwrap_or_else(|| {
            panic!(
                "failed to run '{cmd}' as JSON: {}{}",
                world.last_stdout, world.last_stderr
            )
        })
}

async fn current_task_sections(world: &mut SmokeWorld) -> (Value, Vec<Value>) {
    let task_id = current_task_id(world);
    let json = run_task_json(world, "sections", &task_id).await;
    let sections = json["sections"].as_array().cloned().unwrap_or_default();
    (json, sections)
}

async fn current_task_refs(world: &mut SmokeWorld) -> (Value, Vec<Value>) {
    let task_id = current_task_id(world);
    let json = run_task_json(world, "refs", &task_id).await;
    let refs = json["refs"].as_array().cloned().unwrap_or_default();
    (json, refs)
}

fn assert_output_contains(world: &SmokeWorld, expected: &str, label: &str) {
    let expected = world.resolve_vars(expected);
    assert!(
        world.combined_output().contains(&expected),
        "expected {label} to contain '{expected}', got:\nstdout: '{}'\nstderr: '{}'",
        world.last_stdout,
        world.last_stderr
    );
}

fn assert_output_not_contains(world: &SmokeWorld, unexpected: &str, label: &str) {
    let unexpected = world.resolve_vars(unexpected);
    assert!(
        !world.combined_output().contains(&unexpected),
        "expected {label} NOT to contain '{unexpected}', got:\nstdout: '{}'\nstderr: '{}'",
        world.last_stdout,
        world.last_stderr
    );
}

#[then(expr = "the output should contain {string}")]
async fn output_should_contain(world: &mut SmokeWorld, expected: String) {
    assert_output_contains(world, &expected, "output");
}

#[then(expr = "the output should not contain {string}")]
async fn output_should_not_contain(world: &mut SmokeWorld, expected: String) {
    assert_output_not_contains(world, &expected, "output");
}

#[then(expr = "the output should match {string}")]
async fn output_should_match(world: &mut SmokeWorld, pattern: String) {
    let pattern = world.resolve_vars(&pattern);
    let re = Regex::new(&pattern).unwrap_or_else(|e| panic!("invalid regex '{pattern}': {e}"));
    assert!(
        re.is_match(&world.combined_output()),
        "expected output to match '{pattern}', got:\nstdout: '{}'\nstderr: '{}'",
        world.last_stdout,
        world.last_stderr
    );
}

#[then("the command should succeed")]
async fn command_should_succeed(world: &mut SmokeWorld) {
    assert_eq!(
        world.last_exit_code, 0,
        "expected exit 0, got {}.\nstdout: '{}'\nstderr: '{}'",
        world.last_exit_code, world.last_stdout, world.last_stderr
    );
}

#[then("the command should fail")]
async fn command_should_fail(world: &mut SmokeWorld) {
    assert_ne!(
        world.last_exit_code, 0,
        "expected failure, got exit 0.\nstdout: '{}'\nstderr: '{}'",
        world.last_stdout, world.last_stderr
    );
}

#[then(expr = "the command should fail with {string}")]
async fn command_should_fail_with(world: &mut SmokeWorld, expected: String) {
    command_should_fail(world).await;
    assert_output_contains(world, &expected, "error output");
}

#[then(expr = "the error should not contain {string}")]
async fn error_should_not_contain(world: &mut SmokeWorld, unexpected: String) {
    assert_output_not_contains(world, &unexpected, "error");
}

#[then(expr = "the error should contain {string}")]
async fn error_should_contain(world: &mut SmokeWorld, expected: String) {
    assert_output_contains(world, &expected, "error");
}

#[then(expr = "the hint should contain {string}")]
async fn hint_should_contain(world: &mut SmokeWorld, expected: String) {
    assert_output_contains(world, &expected, "hint");
}

#[then(expr = "the task {word} should be {string}")]
async fn task_field_should_be(world: &mut SmokeWorld, field: String, expected: String) {
    let expected = world.resolve_vars(&expected);
    let task_id = current_task_id(world);
    let json = run_task_json(world, "show", &task_id).await;

    let actual = match field.as_str() {
        "title" | "level" | "priority" | "description" | "worktree" => {
            json[&field].as_str().unwrap_or("").to_string()
        }
        "archived" => json["archived"].as_bool().unwrap_or(false).to_string(),
        other => panic!("unsupported task field for assertion: '{other}'"),
    };

    assert_eq!(actual, expected, "task {field} mismatch\nJSON: {json}");
}

#[then(expr = "the task {word} should be empty")]
async fn task_field_should_be_empty(world: &mut SmokeWorld, field: String) {
    let task_id = current_task_id(world);
    let json = run_task_json(world, "show", &task_id).await;

    match field.as_str() {
        "description" | "worktree" => {
            let val = &json[&field];
            assert!(
                val.is_null() || val.as_str() == Some(""),
                "expected {field} empty, got: {val}"
            );
        }
        "parent_id" => assert!(
            json["parent_id"].is_null(),
            "expected parent_id null, got: {}",
            json["parent_id"]
        ),
        other => panic!("unsupported task field for empty assertion: '{other}'"),
    }
}

#[then(expr = "the task should exist with title {string}")]
async fn task_exists_with_title(world: &mut SmokeWorld, expected_title: String) {
    let task_id = current_task_id(world);
    let json = run_task_json(world, "show", &task_id).await;
    assert_eq!(json["title"].as_str().unwrap_or(""), expected_title);
}

#[then("the task should no longer exist")]
async fn task_does_not_exist(world: &mut SmokeWorld) {
    let task_id = current_task_id(world);
    world.run_vtb(&["show", &task_id]).await;
    assert_ne!(
        world.last_exit_code, 0,
        "expected task '{task_id}' to not exist"
    );
}

#[then(expr = "task {string} should no longer exist")]
async fn task_ref_should_not_exist(world: &mut SmokeWorld, task_ref: String) {
    let task_id = world.resolve_vars(&task_ref);
    world.run_vtb(&["show", &task_id]).await;
    assert_ne!(
        world.last_exit_code, 0,
        "expected task '{task_id}' to not exist"
    );
}

#[then(expr = "task {string} should still exist")]
async fn task_ref_should_still_exist(world: &mut SmokeWorld, task_ref: String) {
    let task_id = world.resolve_vars(&task_ref);
    world.run_vtb(&["show", &task_id]).await;
    assert_eq!(
        world.last_exit_code, 0,
        "expected task '{task_id}' to exist: {}{}",
        world.last_stdout, world.last_stderr
    );
}

#[then(expr = "task {string} should have no parent")]
async fn task_ref_should_have_no_parent(world: &mut SmokeWorld, task_ref: String) {
    let task_id = world.resolve_vars(&task_ref);
    let json = run_task_json(world, "show", &task_id).await;
    assert!(
        json["parent_id"].is_null(),
        "expected no parent, got {}",
        json["parent_id"]
    );
}

#[then(expr = "the task parent_id should match {string}")]
async fn task_parent_id_should_match(world: &mut SmokeWorld, expected_ref: String) {
    let expected = world.resolve_vars(&expected_ref);
    let task_id = current_task_id(world);
    let json = run_task_json(world, "show", &task_id).await;
    let actual = json["parent_id"].as_str().unwrap_or("");
    assert!(
        actual.starts_with(&expected),
        "expected parent_id starting with '{expected}', got '{actual}'"
    );
}

#[then(expr = "the task should have tags {string}")]
async fn task_should_have_tags(world: &mut SmokeWorld, expected_tags_str: String) {
    let task_id = current_task_id(world);
    let json = run_task_json(world, "show", &task_id).await;
    let mut expected: Vec<String> = expected_tags_str
        .split(", ")
        .map(|s| s.trim().to_string())
        .collect();
    expected.sort();
    let mut actual: Vec<String> = json["tags"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    actual.sort();
    assert_eq!(actual, expected);
}

#[then(expr = "the task should not have tag {string}")]
async fn task_should_not_have_tag(world: &mut SmokeWorld, tag: String) {
    let task_id = current_task_id(world);
    let json = run_task_json(world, "show", &task_id).await;
    let has_tag = json["tags"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(tag.as_str())));
    assert!(
        !has_tag,
        "expected task NOT to have tag '{tag}', JSON: {json}"
    );
}

#[then(expr = "the task should be blocked by {string}")]
async fn task_should_be_blocked_by(world: &mut SmokeWorld, blocker_ref: String) {
    let expected = world.resolve_vars(&blocker_ref);
    let task_id = current_task_id(world);
    let json = run_task_json(world, "show", &task_id).await;
    let found = json["blocked_by"].as_array().is_some_and(|a| {
        a.iter()
            .any(|v| v["id"].as_str().is_some_and(|id| id.starts_with(&expected)))
    });
    assert!(
        found,
        "expected task '{task_id}' to be blocked by '{expected}', JSON: {json}"
    );
}

#[then(expr = "the task should have {int} {word} sections")]
async fn task_should_have_n_sections(
    world: &mut SmokeWorld,
    expected_count: usize,
    section_type_str: String,
) {
    let (json, sections) = current_task_sections(world).await;
    let actual = sections
        .iter()
        .filter(|s| s["type"].as_str() == Some(&section_type_str))
        .count();
    assert_eq!(
        actual, expected_count,
        "expected {expected_count} {section_type_str} sections\nJSON: {json}"
    );
}

#[then(expr = "the section {string} content should be {string}")]
async fn section_content_should_be(
    world: &mut SmokeWorld,
    section_type_str: String,
    expected_content: String,
) {
    let expected = world.resolve_vars(&expected_content);
    let (_, sections) = current_task_sections(world).await;
    let section = sections
        .iter()
        .find(|s| s["type"].as_str() == Some(&section_type_str))
        .unwrap_or_else(|| panic!("no {section_type_str} section found"));
    assert_eq!(section["content"].as_str().unwrap_or(""), expected);
}

#[then(expr = "the task should have a {word} section with content {string}")]
async fn task_should_have_section_with_content(
    world: &mut SmokeWorld,
    section_type_str: String,
    expected_content: String,
) {
    let (_, sections) = current_task_sections(world).await;
    let section = sections
        .iter()
        .find(|s| s["type"].as_str() == Some(&section_type_str))
        .unwrap_or_else(|| panic!("no {section_type_str} section found"));
    assert_eq!(section["content"].as_str().unwrap_or(""), expected_content);
}

#[then(expr = "the task should have a {word} section")]
async fn task_should_have_section_of_type(world: &mut SmokeWorld, section_type_str: String) {
    let (json, sections) = current_task_sections(world).await;
    assert!(
        sections
            .iter()
            .any(|s| s["type"].as_str() == Some(&section_type_str)),
        "expected at least one {section_type_str} section\nJSON: {json}"
    );
}

#[then(expr = "checklist item {int} should not be done")]
async fn checklist_item_should_not_be_done(world: &mut SmokeWorld, index: usize) {
    let (_, sections) = current_task_sections(world).await;
    let mut items: Vec<&Value> = sections
        .iter()
        .filter(|s| s["type"].as_str() == Some("checklist_item"))
        .collect();
    items.sort_by_key(|s| s["order"].as_u64().unwrap_or(u64::MAX));
    let item = items
        .get(index - 1)
        .unwrap_or_else(|| panic!("checklist item {index} not found"));
    assert!(
        !item["done"].as_bool().unwrap_or(false),
        "expected checklist item {index} not done"
    );
}

#[then(expr = "the ref should have path {string} and line_start {int}")]
async fn ref_should_have_path_and_line_start(
    world: &mut SmokeWorld,
    expected_path: String,
    expected_line: i32,
) {
    let (json, refs) = current_task_refs(world).await;
    assert!(
        refs.iter()
            .any(|r| r["path"].as_str() == Some(&expected_path)
                && r["line_start"].as_i64() == Some(expected_line as i64)),
        "ref not found in {json}"
    );
}

#[then(expr = "the ref should have path {string} and line_start {int} and line_end {int}")]
async fn ref_should_have_path_and_line_range(
    world: &mut SmokeWorld,
    expected_path: String,
    expected_start: i32,
    expected_end: i32,
) {
    let (json, refs) = current_task_refs(world).await;
    assert!(
        refs.iter().any(|r| {
            r["path"].as_str() == Some(&expected_path)
                && r["line_start"].as_i64() == Some(expected_start as i64)
                && r["line_end"].as_i64() == Some(expected_end as i64)
        }),
        "ref range not found in {json}"
    );
}

#[then(expr = "the ref should have description {string}")]
async fn ref_should_have_description(world: &mut SmokeWorld, expected_desc: String) {
    let (json, refs) = current_task_refs(world).await;
    assert!(
        refs.iter()
            .any(|r| r["description"].as_str() == Some(&expected_desc)),
        "desc not found in {json}"
    );
}

#[then(expr = "the task should have {int} refs")]
async fn task_should_have_n_refs(world: &mut SmokeWorld, expected_count: usize) {
    let (json, refs) = current_task_refs(world).await;
    assert_eq!(refs.len(), expected_count, "refs: {json}");
}

#[then(expr = "the refs should appear in order: {string}, {string}, {string}")]
async fn refs_should_appear_in_order(
    world: &mut SmokeWorld,
    first: String,
    second: String,
    third: String,
) {
    let (_, refs) = current_task_refs(world).await;
    let actual: Vec<String> = refs
        .iter()
        .map(|r| {
            let path = r["path"].as_str().unwrap_or("");
            match (r["line_start"].as_u64(), r["line_end"].as_u64()) {
                (Some(s), Some(e)) => format!("{path}:L{s}-{e}"),
                (Some(l), None) => format!("{path}:L{l}"),
                _ => path.to_string(),
            }
        })
        .collect();
    assert_eq!(actual, vec![first, second, third]);
}
