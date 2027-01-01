//! `vtb::reviews`, called by scripts on the real worker.

use serde_json::{Value, json};
use vertebrae_core::models::ExecuteConfig;

use super::*;
use crate::actors::step_executor::StepResult;
use crate::script_worker::{ScriptScope, ScriptWorker, test_support};

impl World {
    /// `feature` checked out, with uncommitted work on it.
    fn with_worktree() -> (Self, PathBuf) {
        let world = Self::new();
        let path = world.root().join("work");
        git(
            &world.app(),
            &["worktree", "add", "-q", path.to_str().unwrap(), "feature"],
        );
        write(&path, "a.rs", "fn a() -> u32 {\n    2\n}\n");
        (world, path)
    }

    async fn script_in(&self, project: &str, directory: &Path, script: &str) -> Value {
        run(Some(Arc::clone(&self.service)), project, directory, script).await
    }
}

/// What `script` returns, or the error it could catch.
async fn run(
    reviews: Option<Arc<ReviewService>>,
    project: &str,
    directory: &Path,
    script: &str,
) -> Value {
    let config = ExecuteConfig {
        version: 1,
        script: format!(
            "let value = (); try {{ value = {{ {script} }}; }} catch (error) {{ value = error; }} value"
        ),
        context: Some(json!({
            "task": {}, "execution": {}, "inputs": {},
            "steps": {}, "workflow": {}, "artifacts": {}
        })),
        output_schema: json!({}),
    };
    let scope = ScriptScope {
        project_id: project.into(),
        working_dir: directory.to_owned(),
        ..test_support::scope()
    };
    let settled = ScriptWorker::new(reviews, Default::default())
        .admit(config, scope, |_| {})
        .unwrap()
        .settle()
        .await;

    match settled {
        StepResult::Completed {
            output: Some(output),
            ..
        } => serde_json::from_str(&output).unwrap(),
        other => panic!("{script}: {other:?}"),
    }
}

const REPORT: &str = r#"
    let review = vtb::reviews::open(#{});
    let finding = |key, line| #{
        key: key, kind: "behaviour", severity: "high", title: key, problem: "It breaks.",
        path: "a.rs", lines: #{ start: line, end: line },
    };
    let result = vtb::reviews::report(#{
        review: review.id, source: "check", revision: review.revision, complete: true,
        findings: [finding.call("one", 2), KEYS],
    });
    #{ review: review, result: result }
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_step_opens_a_review_and_its_findings_reach_open_pages() {
    let (mut world, path) = World::with_worktree();
    let both = REPORT.replace("KEYS", r#"finding.call("two", 1)"#);

    let first = world.script_in(PROJECT, &path, &both).await;
    let review = &first["review"];
    assert_eq!(review["branch"], "feature");
    assert_eq!(review["worktree"], path.to_str().unwrap());
    assert_eq!(review["base"], "refs/heads/main");
    assert_eq!(
        review["story"],
        json!({ "status": "none", "stale": { "new": 0, "changed": 0, "gone": 0 } })
    );
    assert_eq!(first["result"]["created"], json!(["one", "two"]));

    // What an open page is told, and what it then reads.
    let id = review["id"].as_str().unwrap().to_owned();
    let told = world.announced();
    assert_eq!(told.last().unwrap().change, BranchReviewChange::Updated);
    assert_eq!(told.last().unwrap().review_id, id);
    let shown = world.service.get(id.clone()).await.unwrap().findings;
    assert_eq!(shown.len(), 2);
    let execution = test_support::scope().execution_id.to_string();
    assert_eq!(shown[0].finding.run.as_ref(), Some(&execution));

    let again = world.script_in(PROJECT, &path, &both).await;
    assert_eq!(again["review"]["id"], first["review"]["id"]);
    assert_eq!(again["result"]["created"], json!([]));
    assert_eq!(again["result"]["updated"], json!(["one", "two"]));

    let dropped = world
        .script_in(PROJECT, &path, &REPORT.replace("KEYS", ""))
        .await;
    assert_eq!(dropped["result"]["withdrawn"], json!(["two"]));

    let read = |options: &str| format!("vtb::reviews::findings(#{{ review: {id:?}, {options} }})");
    let withdrawn = world
        .script_in(
            PROJECT,
            &path,
            &read(r#"source: "check", status: "withdrawn""#),
        )
        .await;
    assert_eq!(withdrawn.as_array().unwrap().len(), 1);
    assert_eq!(withdrawn[0]["key"], "two");
    let resolve = format!(
        r#"vtb::reviews::resolve(#{{ review: {id:?}, source: "check", key: "one", note: "Done." }})"#
    );
    assert_eq!(world.script_in(PROJECT, &path, &resolve).await, Value::Null);
    let fixed = world
        .script_in(PROJECT, &path, &read(r#"status: "fixed""#))
        .await;
    let one = &fixed[0];
    assert_eq!(
        (&one["key"], &one["closed_by"], &one["note"]),
        (&json!("one"), &json!("check"), &json!("Done."))
    );
    assert_eq!(
        (&one["placement"], &one["line"]),
        (&json!("in_place"), &json!(2))
    );
    let others = world
        .script_in(PROJECT, &path, &read(r#"source: "other""#))
        .await;
    assert_eq!(others, json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_lands_after_the_branch_moved() {
    let (world, path) = World::with_worktree();
    let opened = world
        .script_in(PROJECT, &path, "vtb::reviews::open(#{ worktree: \".\" })")
        .await;
    write(&path, "a.rs", "// new\nfn a() -> u32 {\n    2\n}\n");
    let moved = world
        .script_in(
            PROJECT,
            &path,
            r#"vtb::reviews::open(#{ branch: "feature" })"#,
        )
        .await;
    assert_eq!(moved["id"], opened["id"]);
    assert_ne!(moved["revision"], opened["revision"]);

    let late = REPORT
        .replace("KEYS", "")
        .replace("review.revision", &opened["revision"].to_string());
    let landed = world.script_in(PROJECT, &path, &late).await;
    assert_eq!(landed["result"]["created"], json!(["one"]));
    let script = format!("vtb::reviews::findings(#{{ review: {} }})", opened["id"]);
    let found = world.script_in(PROJECT, &path, &script).await;
    assert_eq!(
        (&found[0]["lines"]["start"], &found[0]["line"]),
        (&json!(2), &json!(3))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_asks_for_a_story() {
    let (mut world, path) = World::with_worktree();
    let opened = world
        .script_in(PROJECT, &path, "vtb::reviews::open(#{ story: true })")
        .await;
    assert_ne!(opened["story"]["status"], "none");
    let id = opened["id"].as_str().unwrap().to_owned();
    let ready = async |world: &mut World| {
        while world.service.get(id.clone()).await.unwrap().story.status != StoryStatus::Ready {
            world.change().await;
        }
    };
    ready(&mut world).await;
    let title = world.service.get(id.clone()).await.unwrap().story.title;

    let rewrite = format!(r#"vtb::reviews::update_story(#{{ review: {id:?}, mode: "rewrite" }})"#);
    assert_eq!(world.script_in(PROJECT, &path, &rewrite).await, Value::Null);
    ready(&mut world).await;
    assert_ne!(
        world.service.get(id.clone()).await.unwrap().story.title,
        title
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_say_what_is_wrong_and_name_the_finding() {
    let (world, path) = World::with_worktree();
    let review = world.open("feature").await.unwrap().review;
    let (id, revision) = (review.id, review.revision.id);
    let report = |findings: &str| {
        format!(
            r#"vtb::reviews::report(#{{ review: {id:?}, source: "s", revision: {revision:?}, findings: [{findings}] }})"#
        )
    };
    let finding = |more: &str| {
        format!(
            r#"#{{ key: "k", kind: "other", severity: "low", title: "t", problem: "p", {more} }}"#
        )
    };
    let whole = finding("");

    for (script, kind, says) in [
        (
            "vtb::reviews::open(1)".to_owned(),
            "invalid",
            "must be a map",
        ),
        (
            "vtb::reviews::open(#{ brnch: 1 })".to_owned(),
            "invalid",
            "brnch",
        ),
        (
            r#"vtb::reviews::open(#{ branch: "feature", worktree: "." })"#.to_owned(),
            "invalid",
            "not both",
        ),
        (
            r#"vtb::reviews::open(#{ worktree: ".." })"#.to_owned(),
            "invalid",
            "No branch of this project",
        ),
        (
            r#"vtb::reviews::open(#{ worktree: "gone" })"#.to_owned(),
            "unavailable",
            "is gone",
        ),
        (
            r#"vtb::reviews::open(#{ branch: "nowhere" })"#.to_owned(),
            "not_found",
            "nowhere",
        ),
        (
            report(&whole.replace(r#"key: "k", "#, "")),
            "invalid",
            "Finding 1",
        ),
        (report(&finding("colour: 1")), "invalid", "Finding \"k\""),
        (
            report(&whole.replace("other", "bug")),
            "invalid",
            "Finding \"k\"",
        ),
        (
            report(&format!("{whole}, {whole}")),
            "invalid",
            "Finding \"k\"",
        ),
        (
            report(&finding(r#"path: "a.rs", lines: #{ start: 1, end: 9 }"#)),
            "invalid",
            "Finding \"k\"",
        ),
        (report("|| 1"), "invalid", "Finding 1"),
        (
            report("").replace(&revision, "gone"),
            "not_found",
            "No revision gone",
        ),
        (
            report("").replace(&id, "gone"),
            "not_found",
            "No review gone",
        ),
        (
            report("").replace("findings: []", ""),
            "invalid",
            "findings is required",
        ),
        (
            format!(r#"vtb::reviews::resolve(#{{ review: {id:?}, source: "s", key: "k" }})"#),
            "not_found",
            "\"k\"",
        ),
        (
            format!(r#"vtb::reviews::findings(#{{ review: {id:?}, status: "shut" }})"#),
            "invalid",
            "shut",
        ),
        (
            format!(r#"vtb::reviews::update_story(#{{ review: {id:?}, mode: "new" }})"#),
            "invalid",
            "new",
        ),
    ] {
        let error = world.script_in(PROJECT, &path, &script).await;
        assert_eq!(error["kind"], kind, "{script}: {error}");
        assert!(error["message"].as_str().unwrap().contains(says), "{error}");
        assert!(script.contains(error["function"].as_str().unwrap()));
    }
    assert_eq!(world.service.get(id.clone()).await.unwrap().findings, []);

    // Another project's step does not see it, whatever it calls.
    for script in [
        report(""),
        format!("vtb::reviews::findings(#{{ review: {id:?} }})"),
        format!(r#"vtb::reviews::resolve(#{{ review: {id:?}, source: "s", key: "k" }})"#),
        format!(r#"vtb::reviews::update_story(#{{ review: {id:?}, mode: "fit" }})"#),
    ] {
        let error = world.script_in("p2", &path, &script).await;
        assert_eq!(error["message"], format!("No review {id}"), "{error}");
    }

    let without = run(None, PROJECT, &path, "vtb::reviews::open(#{})").await;
    assert_eq!(without["kind"], "unavailable");
}

#[tokio::test]
async fn a_project_kept_in_a_linked_worktree_reviews_that_worktrees_branch() {
    let (world, path) = World::with_worktree();
    let project = ProjectEntry {
        path: path.to_str().unwrap().into(),
        ..project_at(&world.root())
    };
    let service = ReviewService::new(
        world.service.store.clone(),
        Arc::new(move |_| Some(project.clone())),
        merges::no_prs(),
        Sessions {
            end: Arc::new(|_| Box::pin(async {})),
            ask: stories::ask(&world.model),
            turns: world.turns.clone(),
        },
        broadcast::channel(EVENT_CAPACITY).0,
    );

    for (directory, branch) in [(path.clone(), "feature"), (world.app(), "main")] {
        assert_eq!(service.branch_at(PROJECT, directory).await.unwrap(), branch);
    }
    git(&path, &["checkout", "-q", "--detach"]);
    let detached = service.branch_at(PROJECT, path).await;
    assert_eq!(detached.unwrap_err().code(), "invalid");
}
