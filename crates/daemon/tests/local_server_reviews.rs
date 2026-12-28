//! Reviews of branches over the local server: the RPCs, the errors callers
//! tell apart, and the event pushed when a review changes.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use vertebrae_chat_runtime::PathAuthorizer;
use vertebrae_daemon::ProjectEntry;
use vertebrae_daemon::host::{LocalHost, WorkflowHostState};
use vertebrae_daemon::local_server::{
    LocalServer, LocalServerConfig, LocalServerState, export_typescript_bindings,
};
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
use wiremock::matchers::body_string_contains;
use wiremock::{Mock, MockServer, ResponseTemplate};

fn git(directory: &Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_PREFIX",
        "GIT_OBJECT_DIRECTORY",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(variable);
    }
    let status = command
        .arg("-C")
        .arg(directory)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

async fn serve(root: &Path) -> LocalServer {
    serve_with(root, None).await
}

async fn serve_with(root: &Path, sacrum: Option<GraphqlClient>) -> LocalServer {
    let app = root.join("app");
    std::fs::create_dir(&app).expect("app");
    git(&app, &["init", "-q", "-b", "main"]);
    git(&app, &["commit", "-q", "--allow-empty", "-m", "base"]);
    git(&app, &["branch", "feature"]);

    let data_dir = root.join("data");
    std::fs::create_dir(&data_dir).expect("data dir");
    let project = ProjectEntry {
        slug: "atlas".into(),
        project_id: "p1".into(),
        path: app.to_str().expect("UTF-8 path").into(),
    };
    let projects = Arc::new(move |id: &str| (id == project.project_id).then(|| project.clone()));
    let host = LocalHost::in_data_dir_with_projects(&data_dir, projects).expect("host");
    let (_, workflow) = watch::channel(WorkflowHostState::Unenrolled);
    let state = LocalServerState::new(
        LocalServerConfig::new().with_data_dir(&data_dir),
        Arc::new(host),
        workflow,
        PathAuthorizer::with_roots(Vec::new()),
    );
    let state = match sacrum {
        Some(client) => state.with_sacrum_client(Arc::new(client)).await,
        None => state,
    };
    LocalServer::bind(Arc::new(state)).await.expect("bind")
}

async fn rpc(server: &LocalServer, op: &str, params: Value) -> Value {
    reqwest::Client::new()
        .post(format!("{}/api/v1/rpc", server.http_url()))
        .bearer_auth(server.bearer_token())
        .json(&json!({ "op": op, "params": params }))
        .send()
        .await
        .expect("rpc")
        .json()
        .await
        .expect("json")
}

#[tokio::test]
async fn reviews_are_served_and_their_changes_pushed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("root");
    let server = serve(&root).await;

    let mut request = server.ws_url().into_client_request().expect("ws request");
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", server.bearer_token())
            .parse()
            .expect("header"),
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .expect("connect");
    let subscribe = json!({ "type": "subscribe", "topic": "realtime" }).to_string();
    socket
        .send(Message::text(subscribe))
        .await
        .expect("subscribe");
    let mut next = async |wanted: &str| loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), socket.next())
            .await
            .expect("a frame in time")
            .expect("open")
            .expect("frame");
        let frame: Value = serde_json::from_str(frame.to_text().expect("text")).expect("json");
        if frame["type"] == wanted {
            break frame;
        }
    };
    next("subscribed").await;

    let project = json!({ "project_id": "p1" });
    let branches = rpc(&server, "list_review_branches", project.clone()).await;
    let branches = &branches["data"]["value"];
    assert_eq!(branches["local"][0]["name"], "feature");
    assert_eq!(branches["fetched_at"], json!(null));
    let fetched = rpc(&server, "fetch_review_branches", project).await;
    assert_eq!(fetched["data"]["value"]["local"], branches["local"]);
    assert!(fetched["data"]["value"]["fetched_at"].is_string());
    let size = json!({ "project_id": "p1", "branch": "feature", "remote": null });
    let size = rpc(&server, "measure_review_branch", size).await;
    assert_eq!(
        size["data"]["value"],
        json!({ "files": 0, "chunks": 0, "uncommitted": 0 })
    );

    let opened = rpc(
        &server,
        "open_review",
        json!({ "project_id": "p1", "request": { "branch": "feature" } }),
    )
    .await;
    let opened = &opened["data"]["value"];
    let review_id = opened["review"]["id"].as_str().expect("id");
    let path = root.join("atlas-feature");
    assert_eq!(opened["worktree"]["path"], json!(path));
    let pushed = next("event").await;
    assert_eq!(
        pushed["event"],
        json!({
            "topic": "branch_review_changed",
            "payload": { "projectId": "p1", "reviewId": review_id, "change": "opened" }
        })
    );

    let listed = rpc(&server, "list_reviews", json!({ "project_id": "p1" })).await;
    assert_eq!(listed["data"]["value"], json!([opened]));
    let by_id = json!({ "review_id": review_id });
    let detail = rpc(&server, "get_review", by_id.clone()).await;
    assert_eq!(detail["data"]["value"]["review"], opened["review"]);
    assert_eq!(detail["data"]["value"]["chunks"], json!([]));

    assert_eq!(
        opened["story"],
        json!({ "status": { "kind": "none" }, "title": null, "stale": null })
    );
    assert_eq!(detail["data"]["value"]["story"], opened["story"]);
    assert_eq!(detail["data"]["value"]["told"], json!(null));
    let update = json!({ "review_id": review_id, "mode": "rewrite" });
    let nothing = rpc(&server, "update_branch_story", update).await;
    assert_eq!(nothing["error"]["code"], "invalid", "{nothing}");
    let stopped = rpc(&server, "stop_branch_story", by_id.clone()).await;
    assert_eq!(stopped["status"], "ok");

    std::fs::write(path.join("new.txt"), "new\n").expect("edit");
    let remove = |discard: bool| json!({ "review_id": review_id, "discard_uncommitted": discard });
    let refused = rpc(&server, "remove_review_worktree", remove(false)).await;
    assert_eq!(
        refused["data"]["value"],
        json!({ "kind": "refused", "reason": { "kind": "uncommitted_work", "paths": ["new.txt"], "total": 1 } })
    );
    let fingerprint = "0123456789abcdef";
    let mark = json!({ "review_id": review_id, "fingerprint": fingerprint, "reviewed": true });
    rpc(&server, "set_chunk_reviewed", mark).await;
    let detail = rpc(&server, "get_review", by_id.clone()).await;
    assert_eq!(detail["data"]["value"]["reviewed"], json!([fingerprint]));
    let revision = json!({ "revision_id": detail["data"]["value"]["review"]["revision"]["id"] });
    let read = rpc(&server, "get_review_changes", revision).await;
    assert_eq!(read["data"]["value"]["root"], json!(root.join("app")));
    assert!(read["data"]["value"]["changes"]["files"].is_array());

    let asked = json!({ "project_id": "p1", "branches": [{ "name": "feature", "pr_head": null }] });
    let standings = rpc(&server, "get_branch_standings", asked).await;
    let standing = &standings["data"]["value"][0];
    assert_eq!(standing["sync"], json!({ "state": "not_pushed" }));
    assert_eq!(standing["remote"], json!(null));
    let asked = json!({ "project_id": "p1", "branches": [{ "name": "feature", "remote": null, "pr": null }] });
    let prs = rpc(&server, "get_branch_prs", asked).await;
    assert_eq!(prs["data"]["value"]["root"], json!(root.join("app")));
    assert_eq!(
        prs["data"]["value"]["prs"][0]["status"],
        json!("not_applicable")
    );
    let by_head = json!({ "review_id": review_id, "pr_head": null });
    let fetched = rpc(&server, "fetch_review_branch", by_head.clone()).await;
    assert_eq!(&fetched["data"]["value"], standing);
    let update = rpc(&server, "update_review_branch", by_head).await;
    assert_eq!(
        update["data"]["value"],
        json!({ "kind": "refused", "reason": { "kind": "not_behind" } })
    );

    let reopen = json!({ "project_id": "p1", "request": { "branch": "feature" } });
    let current = rpc(&server, "open_review", reopen).await;
    let ask = json!({ "review_id": review_id, "question": "Why?", "anchor": {
        "revision_id": current["data"]["value"]["review"]["revision"]["id"],
        "path": "new.txt", "side": "RIGHT", "range": { "startLine": 1, "line": 1 },
        "code": "new", "chunk": fingerprint, "reason": null, "finding": null
    } });
    let started = rpc(&server, "start_review_discussion", ask).await;
    let started = &started["data"]["value"];
    let detail = rpc(&server, "get_review", by_id.clone()).await;
    assert_eq!(detail["data"]["value"]["discussions"], json!([started]));
    let id = &started["discussion"]["id"];
    let row = json!({
        "id": id, "label": "Discussion", "status": "open", "harness": "claude",
        "titleUserMessageCount": 0, "messageCount": 0, "lifecycle": "idle",
        "createdAt": "2026-12-27T00:00:00Z", "updatedAt": "2026-12-27T00:00:00Z"
    });
    let kept = json!({ "input": { "sessions": [row] } });
    let kept = rpc(&server, "save_local_chat_session_index", kept).await;
    assert_eq!(
        kept["error"]["message"],
        "A review's discussion is not kept with the chats"
    );
    let gone = json!({ "discussion_id": id });
    rpc(&server, "delete_review_discussion", gone).await;
    let detail = rpc(&server, "get_review", by_id.clone()).await;
    assert_eq!(detail["data"]["value"]["discussions"], json!([]));

    let revision = &current["data"]["value"]["review"]["revision"]["id"];
    let report = |key: &str, line: u32| {
        json!({ "review_id": review_id, "report": {
            "source": "s", "revision": revision, "complete": true,
            "findings": [{ "key": key, "kind": "design", "severity": "low", "title": "t",
                "problem": "p", "path": "new.txt", "lines": { "start": line, "end": line } }]
        } })
    };
    let bad = rpc(&server, "report_review_findings", report("bad", 9)).await;
    assert_eq!(bad["error"]["code"], "invalid");
    assert_eq!(
        bad["error"]["message"],
        "Finding \"bad\": lines 9–9 are outside new.txt, which has 1"
    );
    let reported = rpc(&server, "report_review_findings", report("one", 1)).await;
    assert_eq!(reported["data"]["value"]["created"], json!(["one"]));
    let finding = async || {
        let detail = rpc(&server, "get_review", by_id.clone()).await;
        detail["data"]["value"]["findings"][0].clone()
    };
    let one = finding().await;
    assert_eq!(one["placement"], json!({ "kind": "in_place", "line": 1 }));
    assert_eq!(one["finding"]["status"], json!({ "kind": "open" }));
    let named = json!({ "review_id": review_id, "finding_id": one["finding"]["id"] });
    let fix = rpc(&server, "fix_review_finding", named.clone()).await;
    let fix = &fix["data"]["value"];
    assert_eq!(fix["discussion"]["finding_id"], one["finding"]["id"]);
    assert_eq!(fix["edits"], json!([]));
    assert_eq!(finding().await["finding"]["status"]["kind"], "open");
    for op in ["get_review_edit_changes", "undo_review_edit"] {
        let none = rpc(&server, op, json!({ "edit_id": "none" })).await;
        assert_eq!(none["error"]["code"], "not_found", "{none}");
    }
    let mut dismiss = named.clone();
    dismiss["reason"] = json!("Meant.");
    rpc(&server, "dismiss_review_finding", dismiss).await;
    assert_eq!(
        finding().await["finding"]["status"],
        json!({ "kind": "dismissed", "by": "you", "reason": "Meant." })
    );
    rpc(&server, "reopen_review_finding", named).await;
    let fixed = json!({ "review_id": review_id, "source": "s", "key": "one" });
    rpc(&server, "resolve_review_finding", fixed).await;
    assert_eq!(
        finding().await["finding"]["status"],
        json!({ "kind": "fixed", "by": "s", "note": null })
    );

    let removed = rpc(&server, "remove_review_worktree", remove(true)).await;
    assert_eq!(removed["data"]["value"], json!({ "kind": "removed" }));

    rpc(&server, "delete_review", by_id.clone()).await;
    let gone = rpc(&server, "get_review", by_id).await;
    assert_eq!(gone["error"]["code"], "not_found");
    let invalid = rpc(
        &server,
        "open_review",
        json!({ "project_id": "p1", "request": { "branch": "a..b" } }),
    )
    .await;
    assert_eq!(invalid["error"]["code"], "invalid");

    server.shutdown().await;
}

#[tokio::test]
async fn a_review_is_served_with_the_ticket_checked_out_on_its_branch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("root");
    let ticket = "11111111-2222-4333-8444-555555555555";
    let sacrum = MockServer::start().await;
    Mock::given(body_string_contains("TaskCheckouts"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "data": { "tasks": [{
                "id": ticket, "key": "VTB-7", "level": "ticket", "archived": false,
                "worktree": root.join("atlas-feature"),
            }] } })),
        )
        .mount(&sacrum)
        .await;
    let client = GraphqlClient::new(SacrumConfig {
        base_url: sacrum.uri(),
        api_token: "token".into(),
        project_id: "p1".into(),
    });
    let server = serve_with(&root, Some(client)).await;
    let open = json!({ "project_id": "p1", "request": { "branch": "feature" } });
    let opened = rpc(&server, "open_review", open).await;
    let id = &opened["data"]["value"]["review"]["id"];

    let asked = json!({ "project_id": "p1", "review_ids": [id, "none"] });
    let tickets = rpc(&server, "get_review_tickets", asked).await;
    assert_eq!(
        tickets["data"]["value"],
        json!([{ "id": ticket, "key": "VTB-7" }, null])
    );
    let other = json!({ "project_id": "p2", "review_ids": [id] });
    let refused = rpc(&server, "get_review_tickets", other).await;
    assert_eq!(refused["error"]["code"], "bad_request", "{refused}");

    server.shutdown().await;
}

/// The review of `feature`, by a server of its own whose Sacrum answers the
/// queries named with the data given.
async fn intent_with(sacrum: &[(&str, Value)]) -> Value {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("root");
    let worktree = root.join("atlas-feature");
    let mock = MockServer::start().await;
    for (query, data) in sacrum {
        let mut data = data.clone();
        for task in data["tasks"].as_array_mut().into_iter().flatten() {
            task["worktree"] = json!(worktree);
        }
        Mock::given(body_string_contains(*query))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": data })))
            .mount(&mock)
            .await;
    }
    let client = GraphqlClient::new(SacrumConfig {
        base_url: mock.uri(),
        api_token: "token".into(),
        project_id: "p1".into(),
    });
    let server = serve_with(&root, Some(client)).await;
    let open = json!({ "project_id": "p1", "request": { "branch": "feature" } });
    let opened = rpc(&server, "open_review", open).await;
    // The repository has no GitHub remote, so its pull request is not read.
    let pr = json!({ "owner": "example", "repo": "app", "number": 7 });
    let asked = json!({ "review_id": opened["data"]["value"]["review"]["id"], "pr": pr });
    let intent = rpc(&server, "get_review_intent", asked).await;
    server.shutdown().await;

    intent["data"]["value"].clone()
}

#[tokio::test]
async fn a_review_says_what_its_ticket_is_for_else_leaves_it_to_the_commits() {
    let id = "11111111-2222-4333-8444-555555555555";
    let task = |key: Option<&str>| json!({ "tasks": [{ "id": id, "key": key, "level": "ticket", "archived": false }] });
    let text = |sections: Value| {
        json!({ "task": {
            "id": id, "title": "Spin the widgets", "level": "ticket", "sections": sections,
            "inserted_at": "2026-12-28T00:00:00Z", "updated_at": "2026-12-28T00:00:00Z",
        } })
    };
    let goal = json!([
        { "id": id, "section_type": "context", "content": "Else" },
        { "id": id, "section_type": "goal", "content": "Widgets spin.\n" },
    ]);

    let told = |key: Option<&str>, goal: &str| json!({ "kind": "ticket", "key": key, "title": "Spin the widgets", "goal": goal });
    let with_goal = [
        ("TaskCheckouts", task(Some("VTB-7"))),
        ("GetTask(", text(goal)),
    ];
    assert_eq!(
        intent_with(&with_goal).await,
        told(Some("VTB-7"), "Widgets spin.")
    );
    let bare = [
        // Nor has every project keys for its tickets.
        ("TaskCheckouts", task(None)),
        ("GetTask(", text(json!([]))),
    ];
    assert_eq!(intent_with(&bare).await, told(None, ""));

    let commits = json!({ "kind": "commits" });
    let none = [("TaskCheckouts", json!({ "tasks": [] }))];
    assert_eq!(intent_with(&none).await, commits);
    // Sacrum does not answer.
    assert_eq!(intent_with(&[]).await, commits);
}

#[test]
fn the_typescript_export_has_the_review_types() {
    let exported = export_typescript_bindings().expect("export");

    for name in [
        "BranchReview",
        "BranchSize",
        "ReviewBranch",
        "ReviewBranches",
        "BranchReviewDetail",
        "BranchReviewChanged",
        "ReviewChanges",
        "ReviewDiscussion",
        "ReviewDiscussionAnchor",
        "ReviewEdit",
        "ReviewEditStatus",
        "EditUndo",
        "ReviewReport",
        "ReviewTicket",
        "ReviewIntent",
        "Outline",
        "FindingInput",
        "PlacedFinding",
        "FindingPlacement",
        "ReportedFindings",
        "LocalChatReviewContext",
        "OpenReviewRequest",
        "WorktreeRemoval",
        "RemovalRefusal",
        "PrBranch",
        "BranchPrs",
        "BranchPr",
        "SyncBranch",
        "BranchStanding",
        "BranchSync",
        "BranchUpdate",
        "UpdateRefusal",
        "ReviewRecord",
        "ReviewMerge",
        "BranchMerge",
        "ReviewRevision",
        "ChangeChunk",
        "NewStory",
        "StoryMode",
        "StoryState",
        "StoryStatus",
        "ReviewStory",
        "Placement",
        "Staleness",
    ] {
        assert!(
            exported.contains(&format!("export type {name} =")),
            "{name}"
        );
    }
}
