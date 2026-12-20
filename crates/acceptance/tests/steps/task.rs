use cucumber::when;

use crate::SmokeWorld;

fn push_flag(args: &mut Vec<String>, flag: &str, value: String) {
    args.push(flag.to_string());
    args.push(value);
}

pub async fn do_create_task(world: &mut SmokeWorld, step: &cucumber::gherkin::Step) {
    let table = step.table.as_ref().expect("expected a data table");
    let mut args = vec!["add".to_string()];
    let mut title = String::new();

    for row in &table.rows {
        let value = world.resolve_vars(row[1].as_str());
        match row[0].as_str() {
            "title" => title = value,
            "level" => push_flag(&mut args, "--level", value),
            "description" => push_flag(&mut args, "--description", value),
            "priority" => push_flag(&mut args, "--priority", value),
            "parent" => push_flag(&mut args, "--parent", value),
            "depends_on" => push_flag(&mut args, "--depends-on", value),
            "tags" => {
                for tag in value.split(", ") {
                    push_flag(&mut args, "--tag", tag.trim().to_string());
                }
            }
            other => panic!("unsupported table key in create task: '{other}'"),
        }
    }

    args.insert(1, title);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    world.run_vtb(&refs).await;

    if world.last_exit_code == 0 {
        let id = world.extract_task_id_from_output().unwrap_or_else(|| {
            panic!(
                "task creation returned no ID.\nstdout: '{}'\nstderr: '{}'",
                world.last_stdout, world.last_stderr
            )
        });
        world.track_task(id);
    }
}

#[when("I create a task with:")]
async fn create_task_with_table(world: &mut SmokeWorld, step: &cucumber::gherkin::Step) {
    do_create_task(world, step).await;
}

#[when("I update the task with:")]
async fn update_task_with_table(world: &mut SmokeWorld, step: &cucumber::gherkin::Step) {
    let task_id = world.task_id.as_ref().expect("no task ID stored").clone();
    do_update_task(world, &task_id, step).await;
}

#[when(expr = "I update task {string} with:")]
async fn update_task_by_ref_with_table(
    world: &mut SmokeWorld,
    task_ref: String,
    step: &cucumber::gherkin::Step,
) {
    let task_id = world.resolve_vars(&task_ref);
    do_update_task(world, &task_id, step).await;
}

async fn do_update_task(world: &mut SmokeWorld, task_id: &str, step: &cucumber::gherkin::Step) {
    let table = step.table.as_ref().expect("expected a data table");
    let mut args = vec!["update".to_string(), task_id.to_string()];

    for row in &table.rows {
        let value = world.resolve_vars(row[1].as_str());
        match row[0].as_str() {
            "title" => push_flag(&mut args, "--title", value),
            "description" => push_flag(&mut args, "--description", value),
            "priority" => push_flag(&mut args, "--priority", value),
            "remove_tag" => push_flag(&mut args, "--remove-tag", value),
            "parent" => push_flag(&mut args, "--parent", value),
            "worktree" => push_flag(&mut args, "--worktree", value),
            "add_tags" => {
                for tag in value.split(", ") {
                    push_flag(&mut args, "--add-tag", tag.trim().to_string());
                }
            }
            other => panic!("unsupported table key in update task: '{other}'"),
        }
    }

    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    world.run_vtb(&refs).await;
}

async fn run_delete(world: &mut SmokeWorld, task_id: &str, cascade: bool) {
    if cascade {
        world
            .run_vtb(&["delete", task_id, "--cascade", "--force"])
            .await;
    } else {
        world.run_vtb(&["delete", task_id, "--force"]).await;
    }
    if world.last_exit_code == 0 {
        world.created_task_ids.retain(|id| id != task_id);
    }
}

#[when("I delete the task")]
#[when("I delete the task with --force")]
async fn delete_task(world: &mut SmokeWorld) {
    let task_id = world.task_id.as_ref().expect("no task ID stored").clone();
    run_delete(world, &task_id, false).await;
}

#[when(expr = "I delete task {string} with --cascade --force")]
async fn delete_task_cascade_force(world: &mut SmokeWorld, task_ref: String) {
    let task_id = world.resolve_vars(&task_ref);
    run_delete(world, &task_id, true).await;
}

#[when(expr = "I delete task {string} with --force")]
async fn delete_task_by_ref_force(world: &mut SmokeWorld, task_ref: String) {
    let task_id = world.resolve_vars(&task_ref);
    run_delete(world, &task_id, false).await;
}

#[when("I show the task")]
async fn show_current_task(world: &mut SmokeWorld) {
    let task_id = world.task_id.as_ref().expect("no task ID stored").clone();
    world.run_vtb(&["show", &task_id]).await;
}

#[when(expr = "I show the task {string}")]
async fn show_task_by_ref(world: &mut SmokeWorld, task_ref: String) {
    let task_id = world.resolve_vars(&task_ref);
    world.run_vtb(&["show", &task_id]).await;
}

#[when("I list tasks")]
async fn list_all_tasks(world: &mut SmokeWorld) {
    world.run_vtb(&["list"]).await;
}

#[when("I list tasks with:")]
async fn list_tasks_with_table(world: &mut SmokeWorld, step: &cucumber::gherkin::Step) {
    let table = step.table.as_ref().expect("expected a data table");
    let mut args = vec!["list".to_string()];

    for row in &table.rows {
        let value = world.resolve_vars(row[1].as_str());
        match row[0].as_str() {
            "level" => push_flag(&mut args, "--level", value),
            "priority" => push_flag(&mut args, "--priority", value),
            "tag" => push_flag(&mut args, "--tag", value),
            "parent" => push_flag(&mut args, "--parent", value),
            "search" => push_flag(&mut args, "--search", value),
            "step" => push_flag(&mut args, "--step", value),
            "workflow" => push_flag(&mut args, "--workflow", value),
            "root" if value == "true" => args.push("--root".to_string()),
            "include_archived" if value == "true" => args.push("--include-archived".to_string()),
            "root" | "include_archived" => {}
            other => panic!("unsupported table key in list tasks: '{other}'"),
        }
    }

    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    world.run_vtb(&refs).await;
}
