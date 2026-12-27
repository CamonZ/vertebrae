//! Integration tests for comparison scoring, workspace/code-intelligence/file I/O,
//! and chat-association RPCs moved to `vertebrae_daemon::local_server`.

use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use vertebrae_chat_runtime::{LocalChatSessionManager, PathAuthorizer};
use vertebrae_code_scoring::Scores;
use vertebrae_daemon::host::{LocalHost, WorkflowHostState};
use vertebrae_daemon::local_server::{
    ComparisonScoreDto, ComparisonScoreEventDto, LocalServer, LocalServerConfig,
    LocalServerRequest, LocalServerResponse, LocalServerResult, LocalServerState, WsClientFrame,
    WsEventPayload, WsServerFrame, WsTopic, export_typescript_bindings,
};
use vertebrae_worktree_changes::{
    comparison::{ComparisonEndpoint, ComparisonRequest},
    files::FileBody,
    intelligence::{IntelligenceRequest, IntelligenceSnapshot},
    units::UnitScope,
};

async fn spawn_test_server(
    data_dir: &std::path::Path,
    workspace_dir: &std::path::Path,
) -> (LocalServer, Arc<LocalServerState>) {
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
    let local_host = Arc::new(LocalHost::with_manager(manager));
    let (_wf_tx, wf_rx) = watch::channel(WorkflowHostState::Unenrolled);
    let config = LocalServerConfig::new().with_data_dir(data_dir);
    let authorizer = PathAuthorizer::with_roots(vec![workspace_dir.to_path_buf()]);
    let state = Arc::new(LocalServerState::new(config, local_host, wf_rx, authorizer));
    let server = LocalServer::bind(Arc::clone(&state))
        .await
        .expect("bind local-server");
    (server, state)
}

async fn post_rpc(
    http: &reqwest::Client,
    server: &LocalServer,
    req: &LocalServerRequest,
) -> LocalServerResponse {
    let resp = http
        .post(format!("{}/api/v1/rpc", server.http_url()))
        .bearer_auth(server.bearer_token())
        .json(req)
        .send()
        .await
        .expect("POST /api/v1/rpc");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    resp.json().await.expect("decode LocalServerResponse")
}

fn init_git_repo(dir: &std::path::Path) -> String {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "Test User"]);
    run(&["config", "user.email", "test@example.com"]);
    fs::write(dir.join("hello.rs"), "pub fn greet() -> u32 { 1 }\n").expect("write hello.rs");
    run(&["add", "."]);
    run(&["commit", "-m", "initial"]);
    let head = run(&["rev-parse", "HEAD"]);
    fs::write(dir.join("hello.rs"), "pub fn greet() -> u32 { 2 }\n").expect("modify hello.rs");
    head
}

#[test]
fn specta_bindings_export_moved_command_types() {
    let ts = export_typescript_bindings().expect("export typescript bindings");
    for needle in [
        "ComparisonScoreEventDto",
        "ComparisonScoreDto",
        "SignalDto",
        "ScoreTarget",
        "CodeIntelligenceError",
        "get_local_file_roots",
        "worktree_file_exists",
        "load_worktree_changes",
        "load_change_sides",
        "walk_pieces",
        "compare_changed_symbols",
        "code_intelligence",
        "list_comparison_choices",
        "list_worktree_directory",
        "read_worktree_file",
        "read_worktree_baseline_file",
        "save_worktree_file",
        "start_comparison_scoring",
        "stop_comparison_scoring",
        "resolve_chat_checkout",
        "get_main_chat_worktree",
        "resolve_chat_association",
        "resolve_chat_association_entity",
    ] {
        assert!(
            ts.contains(needle),
            "missing '{needle}' in specta TS export"
        );
    }
}

#[tokio::test]
async fn workspace_diff_file_and_chat_association_rpcs_round_trip() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let repo_dir = tempfile::tempdir().expect("repo dir");
    let head = init_git_repo(repo_dir.path());
    let worktree_path = repo_dir.path().to_string_lossy().to_string();
    let (server, _state) = spawn_test_server(data_dir.path(), repo_dir.path()).await;
    let http = reqwest::Client::new();

    // get_local_file_roots
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetLocalFileRoots {
            project_root: worktree_path.clone(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::StringList(roots) => assert!(!roots.is_empty()),
            other => panic!("unexpected result: {other:?}"),
        },
        LocalServerResponse::Error { error } => panic!("unexpected error: {error:?}"),
    }

    // worktree_file_exists
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::WorktreeFileExists {
            worktree_path: worktree_path.clone(),
            path: "hello.rs".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::Bool(true)));
        }
        other => panic!("unexpected response: {other:?}"),
    }

    // list_worktree_directory
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ListWorktreeDirectory {
            worktree_path: worktree_path.clone(),
            path: String::new(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::DirectoryListing(listing) => {
                assert!(listing.entries.iter().any(|e| e.name == "hello.rs"));
            }
            other => panic!("unexpected result: {other:?}"),
        },
        other => panic!("unexpected response: {other:?}"),
    }

    // read_worktree_file + save_worktree_file
    let revision = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ReadWorktreeFile {
            worktree_path: worktree_path.clone(),
            path: "hello.rs".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::FileBody(FileBody::Text { contents, revision }) => {
                assert!(contents.contains("-> u32 { 2 }"));
                revision
            }
            other => panic!("unexpected result: {other:?}"),
        },
        other => panic!("unexpected response: {other:?}"),
    };

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveWorktreeFile {
            worktree_path: worktree_path.clone(),
            path: "hello.rs".to_string(),
            contents: "pub fn greet() -> u32 { 3 }\n".to_string(),
            expected_revision: revision,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(
                *data,
                LocalServerResult::SaveOutcome(
                    vertebrae_worktree_changes::files::SaveOutcome::Saved { .. }
                )
            ));
        }
        other => panic!("unexpected response: {other:?}"),
    }

    // read_worktree_baseline_file
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ReadWorktreeBaselineFile {
            worktree_path: worktree_path.clone(),
            path: "hello.rs".to_string(),
            commit: head.clone(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::FileBody(FileBody::Text { contents, .. }) => {
                assert!(contents.contains("-> u32 { 1 }"));
            }
            other => panic!("unexpected result: {other:?}"),
        },
        other => panic!("unexpected response: {other:?}"),
    }

    // list_comparison_choices
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ListComparisonChoices {
            worktree_path: worktree_path.clone(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::ComparisonChoices(choices) => assert!(!choices.is_empty()),
            other => panic!("unexpected result: {other:?}"),
        },
        other => panic!("unexpected response: {other:?}"),
    }

    // load_worktree_changes + load_change_sides + walk_pieces + compare_changed_symbols
    let snapshot = match post_rpc(
        &http,
        &server,
        &LocalServerRequest::LoadWorktreeChanges {
            worktree_path: worktree_path.clone(),
            request: ComparisonRequest {
                base: Some(ComparisonEndpoint::Head),
                target: ComparisonEndpoint::WorkingTree,
                merge_base: false,
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::WorktreeChanges(changes) => {
                assert!(changes.files.iter().any(|f| f.path == "hello.rs"));
                changes.comparison
            }
            other => panic!("unexpected result: {other:?}"),
        },
        other => panic!("unexpected response: {other:?}"),
    };

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::LoadChangeSides {
            worktree_path: worktree_path.clone(),
            comparison: snapshot.clone(),
            path: "hello.rs".to_string(),
            old_path: None,
            semantic: true,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::ChangeSides(_)));
        }
        other => panic!("unexpected response: {other:?}"),
    }

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::WalkPieces { files: Vec::new() },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::WalkPieces(pieces) => assert!(pieces.is_empty()),
            other => panic!("unexpected result: {other:?}"),
        },
        other => panic!("unexpected response: {other:?}"),
    }

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CompareChangedSymbols {
            worktree_path: worktree_path.clone(),
            comparison: snapshot,
            paths: Vec::new(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::ChangedSymbols(_)));
        }
        other => panic!("unexpected response: {other:?}"),
    }

    // code_intelligence
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CodeIntelligence {
            worktree_path: worktree_path.clone(),
            snapshot: IntelligenceSnapshot::WorkingTree,
            request: IntelligenceRequest::Definitions {
                path: "hello.rs".to_string(),
            },
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::IntelligenceAnswer(_)));
        }
        other => panic!("unexpected response: {other:?}"),
    }

    // chat association: resolve_chat_checkout + get_main_chat_worktree
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ResolveChatCheckout {
            project_root: Some(worktree_path.clone()),
            worktree_path: Some(worktree_path.clone()),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::ChatCheckoutStatus(_)));
        }
        other => panic!("unexpected response: {other:?}"),
    }

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetMainChatWorktree {
            project_root: worktree_path,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(*data, LocalServerResult::MainChatWorktree(_)));
        }
        other => panic!("unexpected response: {other:?}"),
    }
}

#[tokio::test]
async fn comparison_scoring_streams_over_ws_and_cancels_cleanly() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, state) = spawn_test_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    // Connect WebSocket and subscribe to Realtime (which carries ComparisonScore events).
    let (mut ws, _) = tokio_tungstenite::connect_async(server.ws_url())
        .await
        .expect("connect ws");
    let auth = serde_json::to_string(&WsClientFrame::Auth {
        token: server.bearer_token().to_string(),
    })
    .expect("serialize auth");
    ws.send(Message::Text(auth.into()))
        .await
        .expect("send auth");
    let auth_reply: WsServerFrame = serde_json::from_str(
        ws.next()
            .await
            .expect("auth msg")
            .expect("ws ok")
            .to_text()
            .expect("text"),
    )
    .expect("decode auth");
    assert!(matches!(auth_reply, WsServerFrame::AuthOk { .. }));

    let sub = serde_json::to_string(&WsClientFrame::Subscribe {
        topic: WsTopic::Realtime,
    })
    .expect("serialize sub");
    ws.send(Message::Text(sub.into())).await.expect("send sub");
    let sub_reply: WsServerFrame = serde_json::from_str(
        ws.next()
            .await
            .expect("sub msg")
            .expect("ws ok")
            .to_text()
            .expect("text"),
    )
    .expect("decode sub");
    assert!(matches!(
        sub_reply,
        WsServerFrame::Subscribed {
            topic: WsTopic::Realtime
        }
    ));

    // Stream a ComparisonScore event and verify receipt over WS.
    let expected = ComparisonScoreEventDto {
        job_id: "job-1".to_string(),
        score: ComparisonScoreDto {
            path: "src/lib.rs".to_string(),
            scope: UnitScope::File,
            line: 1,
            end_line: 10,
            signals: Vec::new(),
            scores: Scores {
                gguf_sha256: "abc".to_string(),
                heads: Default::default(),
                ui_hidden_probes: Vec::new(),
            },
        },
    };
    state.publish_review_event(WsEventPayload::ComparisonScore(expected.clone()));

    let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("timed out waiting for comparison score event")
        .expect("stream ended")
        .expect("ws frame");
    let frame: WsServerFrame = serde_json::from_str(msg.to_text().expect("text")).expect("parse");
    match frame {
        WsServerFrame::Event {
            event: WsEventPayload::ComparisonScore(got),
        } => {
            assert_eq!(got.job_id, "job-1");
            assert_eq!(got.score.path, "src/lib.rs");
            assert_eq!(got.score.line, 1);
            assert_eq!(got.score.end_line, 10);
        }
        other => panic!("unexpected ws frame: {other:?}"),
    }

    // Verify StopComparisonScoring cancels only the targeted job.
    let target_token = state.comparison_scoring_jobs.register("job-cancel");
    let other_token = state.comparison_scoring_jobs.register("job-keep");

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::StopComparisonScoring {
            id: "job-cancel".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => assert!(matches!(*data, LocalServerResult::Unit)),
        other => panic!("unexpected response: {other:?}"),
    }
    assert!(target_token.is_cancelled());
    assert!(!other_token.is_cancelled());
    state.comparison_scoring_jobs.finish("job-cancel");
    state.comparison_scoring_jobs.finish("job-keep");
}
