//! `vtb::workspaces`: a worktree for the executing task, for scripts that ask
//! for one. [`Workspaces`] makes and removes it; this module reads options,
//! keeps to the execution's project and assigns the worktree in Sacrum.

use std::path::{Path, PathBuf};

use rhai::{Dynamic, Map, Module};
use vertebrae_core::models::Task;
use vertebrae_core::service::UpdateTaskOptions;
use vertebrae_core::{ServiceError, TaskId};

use super::task_writes::require_task;
use super::{map_argument, set_host_fn, uuid_argument};
use crate::script_worker::{HostContext, HostError, HostErrorKind};
use crate::workspaces::{WorkspaceError, Workspaces, is_same};

pub(super) const NAMESPACE: &str = "vtb::workspaces";

type Function = fn(&HostContext, &Workspaces, Map) -> Result<Dynamic, HostError>;

pub(super) fn module(host: &HostContext, workspaces: &Workspaces) -> Module {
    let mut module = Module::new();
    let functions: [(&str, Function); 2] = [("prepare", prepare), ("remove", remove)];

    for (name, function) in functions {
        let workspaces = workspaces.clone();
        set_host_fn(&mut module, host, NAMESPACE, name, move |host, options| {
            function(
                host,
                &workspaces,
                map_argument(options, "Workspace options")?,
            )
        });
    }

    module
}

impl From<WorkspaceError> for HostError {
    fn from(error: WorkspaceError) -> Self {
        let kind = match &error {
            WorkspaceError::NoRepository(_) => HostErrorKind::NotFound,
            WorkspaceError::Refused(_) => HostErrorKind::Invalid,
            WorkspaceError::Unavailable(_) => HostErrorKind::Unavailable,
        };

        Self::new(kind, error.to_string())
    }
}

fn prepare(
    host: &HostContext,
    workspaces: &Workspaces,
    mut options: Map,
) -> Result<Dynamic, HostError> {
    let owner = options
        .remove("task")
        .map(|id| uuid_argument(id, "task"))
        .transpose()?
        .unwrap_or_else(|| host.task_id());
    refuse_unknown(&options)?;

    let task = executing_task(host)?;
    let mut assigned = Vec::from_iter(assigned_worktree(host, &task));
    if owner != task.id {
        let owner = require_task(host, owner, ServiceError::task_not_found)?;
        assigned.extend(assigned_worktree(host, &owner));
    }

    let workspace = host.race(|_, _| async {
        let prepared = workspaces.prepare(host.project_root(), owner, assigned);
        prepared.await.map_err(HostError::from)
    })?;
    let path = text(&workspace.path)?;
    if task.worktree.as_deref() != Some(path) {
        assign(host, task.id, Some(path.to_owned()))?;
    }

    Ok(Map::from([
        ("path".into(), path.into()),
        ("branch".into(), workspace.branch.into()),
        ("base".into(), workspace.base.into()),
    ])
    .into())
}

fn remove(host: &HostContext, workspaces: &Workspaces, options: Map) -> Result<Dynamic, HostError> {
    refuse_unknown(&options)?;
    let task = executing_task(host)?;

    let path = host.race(|_, _| async {
        let removed = workspaces.remove(host.project_root(), task.id);
        removed.await.map_err(HostError::from)
    })?;
    // It still exists when it is not the workspace but someone else's.
    let was_assigned = assigned_worktree(host, &task).is_some_and(|one| is_same(&one, &path));
    if was_assigned && !path.exists() {
        assign(host, task.id, None)?;
    }

    Ok(Dynamic::UNIT)
}

fn executing_task(host: &HostContext) -> Result<Task, HostError> {
    require_task(host, host.task_id(), ServiceError::task_not_found)
}

fn assigned_worktree(host: &HostContext, task: &Task) -> Option<PathBuf> {
    let worktree = task.worktree.as_deref().filter(|path| !path.is_empty())?;

    Some(host.project_root().join(worktree))
}

fn assign(host: &HostContext, task: TaskId, worktree: Option<String>) -> Result<(), HostError> {
    let options = UpdateTaskOptions {
        worktree: Some(worktree),
        ..UpdateTaskOptions::default()
    };

    host.call(|services, _| services.update_task(task, options))
}

fn text(path: &Path) -> Result<&str, HostError> {
    path.to_str()
        .ok_or_else(|| HostError::invalid(format!("{} is not UTF-8", path.display())))
}

fn refuse_unknown(options: &Map) -> Result<(), HostError> {
    match options.keys().next() {
        Some(name) => Err(HostError::invalid(format!(
            "Unknown workspace option {:?}",
            name.as_str()
        ))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::{Value, json};
    use vertebrae_core::models::ExecuteConfig;
    use wiremock::{MockServer, Request, Respond, ResponseTemplate};

    use super::super::test_support::{self, OTHER_PROJECT, PROJECT, sacrum_requests};
    use super::*;
    use crate::script_worker::{ScriptScope, ScriptWorker};

    const TICKET: &str = "c0000000-0000-4000-8000-000000000001";
    const ONE: &str = "c1111111-0000-4000-8000-000000000002";
    const TWO: &str = "c2222222-0000-4000-8000-000000000003";
    const FOREIGN: &str = "c3333333-0000-4000-8000-000000000004";

    /// Keeps the worktree each task is given.
    struct Sacrum(Mutex<Vec<Value>>);

    impl Respond for Sacrum {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: Value = request.body_json().unwrap();
            if body["query"]
                .as_str()
                .unwrap()
                .contains("create_session_log")
            {
                let log = json!({ "create_session_log": { "id": TICKET } });
                return ResponseTemplate::new(200).set_body_json(json!({ "data": log }));
            }
            let vars = &body["variables"];
            let mut tasks = self.0.lock().unwrap();
            let task = tasks
                .iter_mut()
                .find(|task| task["id"] == vars["id"])
                .unwrap();

            let data = if body["query"].as_str().unwrap().contains("UpdateTask(") {
                task["worktree"] = vars["worktree"].clone();
                json!({ "update_task": { "id": vars["id"] } })
            } else {
                json!({ "task": task })
            };
            ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
        }
    }

    async fn sacrum() -> MockServer {
        let task = |id: &str, project: &str, parent: Option<&str>| {
            json!({
                "id": id, "project_id": project, "parent_id": parent, "title": id,
                "level": "task", "tags": [], "archived": false, "worktree": null,
                "inserted_at": "2026-10-01T10:00:00Z", "sections": [], "code_refs": [],
            })
        };
        let tasks = vec![
            task(TICKET, PROJECT, None),
            task(ONE, PROJECT, Some(TICKET)),
            task(TWO, PROJECT, Some(TICKET)),
            task(FOREIGN, OTHER_PROJECT, None),
        ];

        test_support::sacrum(Sacrum(Mutex::new(tasks))).await
    }

    fn git(directory: &Path, args: &[&str]) -> String {
        let mut command = std::process::Command::new("git");
        for variable in crate::git::REPOSITORY_VARIABLES {
            command.env_remove(variable);
        }
        let output = command
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(directory)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");

        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// A clone named `app`, and the tip of its remote.
    fn clone_in(directory: &Path) -> (PathBuf, String) {
        git(directory, &["init", "-q", "-b", "main", "remote"]);
        let remote = directory.join("remote");
        git(&remote, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(directory, &["clone", "-q", "remote", "app"]);
        git(&remote, &["commit", "-q", "--allow-empty", "-m", "newer"]);

        let app = directory.join("app").canonicalize().unwrap();
        (app, git(&remote, &["rev-parse", "main"]))
    }

    /// What `script` returns for a step of `task`, or the error it caught.
    async fn run(server: &MockServer, project_root: &Path, task: &str, script: &str) -> Value {
        let script = format!(
            "let value = (); try {{ value = {{ {script} }}; }} catch (error) {{ value = error; }} value"
        );
        let config = ExecuteConfig {
            version: 1,
            script: script.clone(),
            context: Some(json!({
                "task": { "id": task }, "execution": {}, "inputs": {},
                "steps": {}, "workflow": {}, "artifacts": {}
            })),
            output_schema: json!({}),
        };
        let scope = ScriptScope {
            project_root: project_root.to_owned(),
            working_dir: project_root.to_owned(),
            ..test_support::scope_for(server, task)
        };
        let attempt = ScriptWorker::default()
            .admit(config, scope, |_| {})
            .unwrap();

        test_support::completed(attempt.settle().await, &script)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_step_prepares_keeps_and_removes_its_workspace() {
        let directory = tempfile::tempdir().unwrap();
        let (app, tip) = clone_in(directory.path());
        let server = sacrum().await;
        let prepare = r#"
            let made = vtb::workspaces::prepare(#{});
            #{ made: made, worktree: vtb::tasks::get(task.id).worktree }
        "#;

        let first = run(&server, &app, TICKET, prepare).await;
        let path = app.with_file_name("app-c0000000");
        assert_eq!(
            first["made"],
            json!({ "path": path, "branch": "app-c0000000", "base": tip })
        );
        assert_eq!(first["worktree"], json!(path));

        let remote = directory.path().join("remote");
        git(&remote, &["commit", "-q", "--allow-empty", "-m", "later"]);
        assert_eq!(run(&server, &app, TICKET, prepare).await, first);
        assert_eq!(sacrum_requests(&server, "UpdateTask(").await.len(), 1);

        let remove = "vtb::workspaces::remove(#{}); vtb::tasks::get(task.id).worktree";
        for _ in 0..2 {
            assert_eq!(run(&server, &app, TICKET, remove).await, Value::Null);
            assert!(!path.exists());
        }
        assert_eq!(sacrum_requests(&server, "UpdateTask(").await.len(), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn subtasks_share_the_workspace_of_their_parent() {
        let directory = tempfile::tempdir().unwrap();
        let (app, _) = clone_in(directory.path());
        let server = sacrum().await;
        let shared = "vtb::workspaces::prepare(#{ task: vtb::tasks::parent(task.id).id })";

        let (one, two) = tokio::join!(
            run(&server, &app, ONE, shared),
            run(&server, &app, TWO, shared)
        );
        assert_eq!(one["branch"], "app-c0000000");
        assert_eq!(one, two);
        assert_eq!(
            run(&server, &app, TICKET, "vtb::workspaces::prepare(#{})").await,
            one
        );

        // A subtask's own is another one, which does not replace the shared.
        let own = run(&server, &app, ONE, "vtb::workspaces::prepare(#{})").await;
        assert_eq!(own["kind"], "invalid", "{own}");
        // It does not remove what it shares either.
        let removed = run(&server, &app, ONE, "vtb::workspaces::remove(#{})").await;
        assert_eq!(removed, Value::Null);
        assert!(Path::new(one["path"].as_str().unwrap()).exists());

        let assigned = sacrum_requests(&server, "UpdateTask(").await;
        assert_eq!(assigned.len(), 3);
        assert!(assigned.iter().all(|task| task["worktree"] == one["path"]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_project_without_a_repository_runs_steps_and_is_told_so() {
        let plain = tempfile::tempdir().unwrap();
        let server = sacrum().await;

        let ran = r#"vtb::cmd::run("echo", ["works"], #{}).stdout"#;
        assert_eq!(run(&server, plain.path(), TICKET, ran).await, "works\n");

        for (call, kind) in [
            ("prepare(#{})", "not_found"),
            ("remove(#{})", "not_found"),
            ("prepare(#{ branch: \"x\" })", "invalid"),
            ("remove(#{ task: task.id })", "invalid"),
            ("prepare(#{ task: \"c0000000\" })", "invalid"),
            (&format!("prepare(#{{ task: {FOREIGN:?} }})"), "not_found"),
        ] {
            let script = format!("vtb::workspaces::{call}");
            let error = run(&server, plain.path(), TICKET, &script).await;
            assert_eq!(error["kind"], kind, "{call}: {error}");
        }
        assert!(sacrum_requests(&server, "UpdateTask(").await.is_empty());
        assert!(plain.path().read_dir().unwrap().next().is_none());
    }
}
