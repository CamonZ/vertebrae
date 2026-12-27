//! Integration tests for typed `local_chat`, intelligence, catalog,
//! review-catalog RPCs, typed WebSocket event projections, and specta
//! TypeScript exports on `local-server`.

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;
use vertebrae_chat_intelligence::attention::TurnAttentionInput;
use vertebrae_chat_runtime::account_catalog::{
    LocalChatSessionIndexEntry, SaveLocalChatSessionIndexInput,
};
use vertebrae_chat_runtime::annotations::LocalChatAnnotation;
use vertebrae_chat_runtime::events::LocalChatEvent;
use vertebrae_chat_runtime::permissions::LocalPermissionDecision;
use vertebrae_chat_runtime::turn_delivery::QueueAction;
use vertebrae_chat_runtime::{
    ChatRuntimeCommand, ChatRuntimeCommandOutput, ChatRuntimeEvent, ChatRuntimeSnapshot,
    ChatRuntimeSnapshotQuery, PathAuthorizer,
};
use vertebrae_daemon::host::{LocalHost, WorkflowHostState};
use vertebrae_daemon::local_server::{
    LocalServer, LocalServerConfig, LocalServerRequest, LocalServerResponse, LocalServerResult,
    LocalServerState, ReviewThreadCatalogRecoveredDto, ReviewThreadChangedDto, WsClientFrame,
    WsEventPayload, WsServerFrame, WsTopic, export_typescript_bindings,
};
use vertebrae_sacrum_realtime::RealtimeUpdate;
use vertebrae_sacrum_realtime::client::ConnectionState;
use vertebrae_sacrum_realtime::projections::ProjectedEvent;
use vertebrae_sacrum_realtime::types::{CatalogChange, CatalogEvent};

async fn spawn_chat_server(
    data_dir: &std::path::Path,
    workspace_dir: &std::path::Path,
) -> (LocalServer, Arc<LocalServerState>, Arc<LocalHost>) {
    let local_host = Arc::new(LocalHost::in_data_dir(data_dir).expect("boot local host"));
    let (_wf_tx, wf_rx) = watch::channel(WorkflowHostState::Unenrolled);
    let config = LocalServerConfig::new().with_data_dir(data_dir);
    let authorizer = PathAuthorizer::with_roots(vec![workspace_dir.to_path_buf()]);
    let state = Arc::new(LocalServerState::new(
        config,
        Arc::clone(&local_host),
        wf_rx,
        authorizer,
    ));
    let server = LocalServer::bind(Arc::clone(&state))
        .await
        .expect("bind local-server");
    (server, state, local_host)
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

fn acp_index_entry(id: &str, queued_messages: Option<Vec<String>>) -> LocalChatSessionIndexEntry {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "label": "ACP",
        "harness": "acp",
        "titleUserMessageCount": 0,
        "messageCount": 1,
        "createdAt": "2026-12-26T12:00:00Z",
        "updatedAt": "2026-12-26T12:00:00Z",
        "projectPath": "/tmp/project",
        "providerResumeId": "resume-1",
        "status": "open",
        "lifecycle": "idle",
        "queuedMessages": queued_messages,
    }))
    .expect("construct LocalChatSessionIndexEntry")
}

#[tokio::test]
async fn chat_and_catalog_rpcs_reject_unauthenticated_requests() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, _state, _host) = spawn_chat_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    for req in [
        LocalServerRequest::GetSupportedLocalChatHarnesses,
        LocalServerRequest::LoadLocalChatSessionIndex,
        LocalServerRequest::RecoverLocalChatSessionIndex,
        LocalServerRequest::LoadLocalChatQueues,
        LocalServerRequest::LoadLocalChatAnnotations {
            session_id: "sess-1".to_string(),
        },
        LocalServerRequest::ExportLocalChatCatalogDiagnostic,
        LocalServerRequest::ListReviewThreads {
            project_id: "proj-1".to_string(),
        },
        LocalServerRequest::AnalyzeToolActivities { calls: Vec::new() },
    ] {
        let resp = http
            .post(format!("{}/api/v1/rpc", server.http_url()))
            .json(&req)
            .send()
            .await
            .expect("POST unauthenticated");
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    }

    server.shutdown().await;
}

#[tokio::test]
async fn typed_chat_index_queue_annotation_and_runtime_rpcs_round_trip() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, _state, local_host) = spawn_chat_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    // GetSupportedLocalChatHarnesses
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetSupportedLocalChatHarnesses,
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(
                *data,
                LocalServerResult::LocalChatHarnessCatalog(_)
            ));
        }
        other => panic!("expected LocalChatHarnessCatalog, got {other:?}"),
    }

    // Typed ChatQuerySnapshot
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ChatQuerySnapshot {
            query: ChatRuntimeSnapshotQuery::ActiveConversations,
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::ChatSnapshot(ChatRuntimeSnapshot::ActiveConversations(sessions)) => {
                assert!(sessions.is_empty());
            }
            other => panic!("expected ActiveConversations snapshot, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Typed ChatCommand
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::ChatCommand {
            command: Box::new(ChatRuntimeCommand::ReleaseStandby {
                chat_session_id: "standby-1".to_string(),
            }),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => {
            assert!(matches!(
                *data,
                LocalServerResult::ChatOutput(ChatRuntimeCommandOutput::Unit)
            ));
        }
        other => panic!("expected ChatOutput::Unit, got {other:?}"),
    }

    // Session index save -> load -> recover -> delete
    let entry = acp_index_entry("chat-idx-1", None);
    let resp = post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveLocalChatSessionIndex {
            input: SaveLocalChatSessionIndexInput {
                sessions: vec![entry],
                deleted_ids: Vec::new(),
                changed_ids: None,
            },
        },
    )
    .await;
    assert!(matches!(resp, LocalServerResponse::Ok { .. }));

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::LoadLocalChatSessionIndex,
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatSessionIndex(entries) => {
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].id, "chat-idx-1");
            }
            other => panic!("expected LocalChatSessionIndex, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::RecoverLocalChatSessionIndex,
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatSessionIndex(entries) => {
                assert_eq!(entries.len(), 1);
            }
            other => panic!("expected LocalChatSessionIndex, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    let _ = post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveLocalChatSessionIndex {
            input: SaveLocalChatSessionIndexInput {
                sessions: Vec::new(),
                deleted_ids: vec!["chat-idx-1".to_string()],
                changed_ids: None,
            },
        },
    )
    .await;
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::LoadLocalChatSessionIndex,
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatSessionIndex(entries) => assert!(entries.is_empty()),
            other => panic!("expected empty index, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Queue save -> load -> reject invalid -> drain
    let queued = acp_index_entry("chat-q-1", Some(vec!["first".to_string()]));
    let resp = post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveLocalChatQueue {
            session_id: "chat-q-1".to_string(),
            session: Some(Box::new(queued)),
        },
    )
    .await;
    assert!(matches!(resp, LocalServerResponse::Ok { .. }));

    match post_rpc(&http, &server, &LocalServerRequest::LoadLocalChatQueues).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatSessionIndex(entries) => {
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].id, "chat-q-1");
            }
            other => panic!("expected queue entries, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    let bad_q = post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveLocalChatQueue {
            session_id: "../invalid".to_string(),
            session: None,
        },
    )
    .await;
    assert!(matches!(bad_q, LocalServerResponse::Error { .. }));

    let _ = post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveLocalChatQueue {
            session_id: "chat-q-1".to_string(),
            session: None,
        },
    )
    .await;
    match post_rpc(&http, &server, &LocalServerRequest::LoadLocalChatQueues).await {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatSessionIndex(entries) => assert!(entries.is_empty()),
            other => panic!("expected drained queue, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Annotations append -> load -> delete
    local_host
        .manager()
        .annotation_store()
        .expect("annotation store")
        .append(LocalChatAnnotation {
            session_id: "sess-ann-1".to_string(),
            tool_id: "tool-1".to_string(),
            subject: None,
            kind: "worktree_delta".to_string(),
            payload: serde_json::json!({ "files": ["src/lib.rs"] }),
            recorded_at: "2026-12-26T12:00:00Z".to_string(),
        })
        .expect("append annotation");

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::LoadLocalChatAnnotations {
            session_id: "sess-ann-1".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatAnnotations(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].tool_id, "tool-1");
            }
            other => panic!("expected LocalChatAnnotations, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    let _ = post_rpc(
        &http,
        &server,
        &LocalServerRequest::DeleteLocalChatAnnotations {
            session_id: "sess-ann-1".to_string(),
        },
    )
    .await;
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::LoadLocalChatAnnotations {
            session_id: "sess-ann-1".to_string(),
        },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatAnnotations(items) => assert!(items.is_empty()),
            other => panic!("expected empty annotations, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    // Permission validation rejects non-object updated_input on allow.
    let bad_perm = post_rpc(
        &http,
        &server,
        &LocalServerRequest::ResolvePermissionRequest {
            request_id: "req-1".to_string(),
            decision: LocalPermissionDecision {
                behavior: "allow".to_string(),
                message: None,
                updated_input: Some(serde_json::json!([1, 2, 3])),
            },
        },
    )
    .await;
    match bad_perm {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "bad_request"),
        other => panic!("expected bad_request, got {other:?}"),
    }

    // Delivery queue RPC & session commands error cleanly for missing sessions.
    let missing_q = post_rpc(
        &http,
        &server,
        &LocalServerRequest::LocalChatDeliveryQueue {
            backend_session_id: "missing-sess".to_string(),
            action: QueueAction::Inspect,
        },
    )
    .await;
    assert!(matches!(missing_q, LocalServerResponse::Error { .. }));

    // Intelligence RPCs
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::AnalyzeToolActivities { calls: Vec::new() },
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::ToolActivityAnalyses(items) => assert!(items.is_empty()),
            other => panic!("expected ToolActivityAnalyses, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    let bad_attention = post_rpc(
        &http,
        &server,
        &LocalServerRequest::ClassifyChatTurnAttention {
            input: TurnAttentionInput {
                project_path: None,
                session_id: "sess-1".to_string(),
                turn_key: "".to_string(),
                message: "hello".to_string(),
                allow_inference: false,
            },
        },
    )
    .await;
    match bad_attention {
        LocalServerResponse::Error { error } => assert_eq!(error.code, "bad_request"),
        other => panic!("expected bad_request, got {other:?}"),
    }

    server.shutdown().await;
}

#[tokio::test]
async fn websocket_delivers_typed_chat_realtime_and_review_events() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, state, local_host) = spawn_chat_server(data_dir.path(), workspace.path()).await;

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
    let _ = ws.next().await.expect("auth ok").expect("ok");

    for topic in [WsTopic::Realtime, WsTopic::Chat] {
        let sub =
            serde_json::to_string(&WsClientFrame::Subscribe { topic }).expect("serialize sub");
        ws.send(Message::Text(sub.into())).await.expect("send sub");
        let reply = ws.next().await.expect("sub reply").expect("ok");
        let frame: WsServerFrame =
            serde_json::from_str(reply.to_text().expect("text")).expect("parse");
        assert!(matches!(frame, WsServerFrame::Subscribed { topic: t } if t == topic));
    }

    // 1. RealtimeUpdate::StateChanged
    let _ = state.realtime_tx.send(RealtimeUpdate::StateChanged {
        generation: 11,
        state: ConnectionState::Connected,
    });
    let frame: WsServerFrame = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("timeout")
            .expect("open")
            .expect("msg")
            .to_text()
            .expect("text"),
    )
    .expect("parse");
    assert!(matches!(
        frame,
        WsServerFrame::Event {
            event: WsEventPayload::Realtime(RealtimeUpdate::StateChanged {
                generation: 11,
                state: ConnectionState::Connected,
            })
        }
    ));

    // 2. RealtimeUpdate::Projected
    let _ = state.realtime_tx.send(RealtimeUpdate::Projected {
        generation: 12,
        event: ProjectedEvent {
            event_name: std::borrow::Cow::Borrowed("task-changed"),
            body: r#"{"id":"t1"}"#.to_string(),
        },
    });
    let frame: WsServerFrame = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("timeout")
            .expect("open")
            .expect("msg")
            .to_text()
            .expect("text"),
    )
    .expect("parse");
    assert!(matches!(
        frame,
        WsServerFrame::Event {
            event: WsEventPayload::Realtime(RealtimeUpdate::Projected { generation: 12, .. })
        }
    ));

    // 3. RealtimeUpdate::Catalog
    let _ = state.realtime_tx.send(RealtimeUpdate::Catalog {
        generation: 13,
        connection_id: "conn-1".to_string(),
        event: CatalogEvent::Chat(CatalogChange {
            project_id: "proj-1".to_string(),
            installation_id: "inst-1".to_string(),
            chat_id: "chat-1".to_string(),
            revision: 3,
            payload: serde_json::json!({ "title": "hi" }),
        }),
    });
    let frame: WsServerFrame = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("timeout")
            .expect("open")
            .expect("msg")
            .to_text()
            .expect("text"),
    )
    .expect("parse");
    assert!(matches!(
        frame,
        WsServerFrame::Event {
            event: WsEventPayload::Realtime(RealtimeUpdate::Catalog {
                generation: 13,
                event: CatalogEvent::Chat(_),
                ..
            })
        }
    ));

    // 4. ReviewThreadChanged & ReviewThreadCatalogRecovered
    let thread_id = Uuid::new_v4();
    state.publish_review_event(WsEventPayload::ReviewThreadChanged(
        ReviewThreadChangedDto {
            project_id: "proj-1".to_string(),
            thread_id,
            thread: None,
        },
    ));
    let frame: WsServerFrame = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("timeout")
            .expect("open")
            .expect("msg")
            .to_text()
            .expect("text"),
    )
    .expect("parse");
    assert!(matches!(
        frame,
        WsServerFrame::Event {
            event: WsEventPayload::ReviewThreadChanged(dto)
        } if dto.thread_id == thread_id && dto.project_id == "proj-1"
    ));

    state.publish_review_event(WsEventPayload::ReviewThreadCatalogRecovered(
        ReviewThreadCatalogRecoveredDto {
            project_id: "proj-1".to_string(),
        },
    ));
    let frame: WsServerFrame = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("timeout")
            .expect("open")
            .expect("msg")
            .to_text()
            .expect("text"),
    )
    .expect("parse");
    assert!(matches!(
        frame,
        WsServerFrame::Event {
            event: WsEventPayload::ReviewThreadCatalogRecovered(dto)
        } if dto.project_id == "proj-1"
    ));

    // 5. Typed ChatRuntimeEvent::LocalChat(LocalChatEvent::Annotation(...))
    local_host
        .manager()
        .annotation_store()
        .expect("annotation store")
        .append(LocalChatAnnotation {
            session_id: "sess-ws-typed".to_string(),
            tool_id: "tool-ws-typed".to_string(),
            subject: None,
            kind: "worktree_delta".to_string(),
            payload: serde_json::json!({ "files": ["a.rs"] }),
            recorded_at: "2026-12-26T12:00:00Z".to_string(),
        })
        .expect("append annotation");
    let frame: WsServerFrame = serde_json::from_str(
        tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("timeout")
            .expect("open")
            .expect("msg")
            .to_text()
            .expect("text"),
    )
    .expect("parse");
    assert!(matches!(
        frame,
        WsServerFrame::Event {
            event: WsEventPayload::Chat(chat_evt)
        } if matches!(*chat_evt, ChatRuntimeEvent::LocalChat(LocalChatEvent::Annotation(_)))
    ));

    server.shutdown().await;
}

#[test]
fn exports_concrete_chat_and_realtime_typescript_bindings() {
    let ts = export_typescript_bindings().expect("specta TypeScript export");
    for expected in [
        "export type ChatRuntimeCommand",
        "export type ChatRuntimeSnapshotQuery",
        "export type ChatRuntimeCommandOutput",
        "export type ChatRuntimeSnapshot",
        "export type ChatRuntimeEvent",
        "export type LocalChatEvent",
        "export type LocalChatSessionInitEvent",
        "export type LocalChatSessionTitleEvent",
        "export type LocalChatSteeringInputEvent",
        "export type LocalChatTurnStartedEvent",
        "export type LocalChatTextEvent",
        "export type LocalChatToolCallEvent",
        "export type LocalChatToolResultEvent",
        "export type LocalChatFileChangeEvent",
        "export type LocalChatSessionUsageEvent",
        "export type LocalChatSessionEndEvent",
        "export type LocalChatSessionErrorEvent",
        "export type LocalChatSessionWarningEvent",
        "export type LocalChatCompactionEvent",
        "export type LocalChatBackgroundWorkEvent",
        "export type LocalChatBackgroundRosterEvent",
        "export type LocalChatAnnotationEvent",
        "export type PermissionRequestEvent",
        "export type PermissionDismissedEvent",
        "export type RealtimeUpdate",
        "export type ConnectionState",
        "export type ProjectedEvent",
        "export type CatalogEvent",
        "export type CatalogChange",
        "export type ReviewThreadChange",
        "export type ReviewThreadChangedDto",
        "export type ReviewThreadCatalogRecoveredDto",
        "export type ReviewThreadCatalogRecoveryNeededDto",
        "export type LocalChatSessionIndexEntry",
        "export type SaveLocalChatSessionIndexInput",
        "export type LocalChatProjectHistory",
        "export type ReviewThread",
        "export type ReviewThreadUpdate",
        "export type ReviewAnchorError",
        "export type TurnAttention",
        "export type TurnAttentionInput",
        "export type ActivityInput",
        "export type ActivityAnalysis",
        "export type HistoryRead",
        "export type RecoveredAcpMessage",
    ] {
        assert!(
            ts.contains(expected),
            "exported TypeScript missing `{expected}`"
        );
    }

    // Ensure WsEventPayload and chat/realtime RPC envelopes reference concrete types,
    // never generic JsonValue/any envelopes.
    let ws_line = ts
        .lines()
        .find(|line| line.starts_with("export type WsEventPayload"))
        .expect("WsEventPayload definition");
    assert!(ws_line.contains("ChatRuntimeEvent"), "{ws_line}");
    assert!(ws_line.contains("RealtimeUpdate"), "{ws_line}");
    assert!(ws_line.contains("ReviewThreadChangedDto"), "{ws_line}");
    assert!(!ws_line.contains("JsonValue"), "{ws_line}");
    assert!(!ws_line.contains("any"), "{ws_line}");

    assert!(ts.contains("{ op: \"chat_command\"; params: { command: ChatRuntimeCommand } }"));
    assert!(
        ts.contains("{ op: \"chat_query_snapshot\"; params: { query: ChatRuntimeSnapshotQuery } }")
    );
    assert!(ts.contains("{ kind: \"chat_output\"; value: ChatRuntimeCommandOutput }"));
    assert!(ts.contains("{ kind: \"chat_snapshot\"; value: ChatRuntimeSnapshot }"));
}

#[tokio::test]
async fn review_anchor_error_preserves_snake_case_wire_code() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, _state, _host) = spawn_chat_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::CheckReviewAnchorWorktree {
            worktree: workspace.path().to_string_lossy().into_owned(),
        },
    )
    .await
    {
        LocalServerResponse::Error { error } => {
            assert_eq!(error.code, "not_repository");
            assert_eq!(error.message, "not_repository");
        }
        other => panic!("expected not_repository error, got {other:?}"),
    }

    server.shutdown().await;
}

#[tokio::test]
async fn load_acp_transcript_falls_back_to_legacy_json_file() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, _state, _host) = spawn_chat_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    let session_id = format!("legacy-fallback-{}", Uuid::new_v4());
    let expected = vec![serde_json::json!({
        "kind": "user",
        "text": "hello from legacy json",
        "timestamp": "2026-12-26T12:00:00Z"
    })];
    vertebrae_chat_runtime::acp_transcript::save(session_id.clone(), expected.clone())
        .await
        .expect("write legacy transcript");

    let result = post_rpc(
        &http,
        &server,
        &LocalServerRequest::LoadAcpTranscript {
            session_id: session_id.clone(),
        },
    )
    .await;

    // Clean up legacy file even if assertions fail.
    let _ = vertebrae_chat_runtime::acp_transcript::save(session_id, Vec::new()).await;

    // The GUI consumes this same response through its real RPC decoder.
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/acp-transcript.json")).expect("RPC fixture");
    assert_eq!(
        serde_json::to_value(&result).expect("RPC response"),
        fixture
    );

    match result {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::ChatSnapshot(ChatRuntimeSnapshot::AcpTranscript(entries)) => {
                assert_eq!(entries, expected);
            }
            other => panic!("expected AcpTranscript snapshot, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }

    server.shutdown().await;
}

#[tokio::test]
async fn session_index_resets_inactive_activity_sweeps_orphans_and_recovers_catalog() {
    use vertebrae_chat_runtime::account_catalog::LocalChatActivityStatus;
    use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, state, host) = spawn_chat_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    // Seed an orphan annotation file and a persisted index row marked "working"
    // plus an unknown-harness forward-compat row.
    let annotations_dir = data_dir.path().join("local-chat-annotations");
    std::fs::create_dir_all(&annotations_dir).expect("create annotations dir");
    let orphan_file = annotations_dir.join("orphan-chat.jsonl");
    let kept_file = annotations_dir.join("chat-working.jsonl");
    let future_file = annotations_dir.join("future-chat.jsonl");
    std::fs::write(&orphan_file, "").expect("write orphan annotation");
    std::fs::write(&kept_file, "").expect("write kept annotation");
    std::fs::write(&future_file, "").expect("write future annotation");

    let index_path = data_dir.path().join("local-chat-session-index.json");
    let seeded = serde_json::json!({
        "version": 1,
        "sessions": [
            {
                "id": "chat-working",
                "label": "Working Chat",
                "harness": "acp",
                "titleUserMessageCount": 0,
                "messageCount": 1,
                "createdAt": "2026-12-26T12:00:00Z",
                "updatedAt": "2026-12-26T12:00:00Z",
                "projectPath": "/tmp/project",
                "providerResumeId": "resume-1",
                "status": "open",
                "lifecycle": "idle",
                "activityStatus": "working"
            },
            {
                "id": "future-chat",
                "harness": "next_gen",
                "opaque": true
            }
        ]
    });
    let store = host.manager().local_store().expect("host SQLite store");
    store
        .save_catalog_document("sessions", &seeded)
        .expect("seed session index");

    // 1. Offline LoadLocalChatSessionIndex resets inactive activityStatus and sweeps orphans.
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::LoadLocalChatSessionIndex,
    )
    .await
    {
        LocalServerResponse::Ok { data } => match *data {
            LocalServerResult::LocalChatSessionIndex(entries) => {
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].id, "chat-working");
                assert_eq!(entries[0].activity_status, LocalChatActivityStatus::Idle);
            }
            other => panic!("expected LocalChatSessionIndex, got {other:?}"),
        },
        other => panic!("expected Ok, got {other:?}"),
    }
    assert!(!orphan_file.exists(), "orphan annotation should be swept");
    assert!(kept_file.exists(), "known session annotation must remain");
    assert!(
        future_file.exists(),
        "unknown-harness session annotation must remain"
    );

    // 2. Offline SaveLocalChatSessionIndex preserves unknown-harness row and sweeps deleted session annotation.
    let kept_file_2 = annotations_dir.join("chat-kept.jsonl");
    std::fs::write(&kept_file_2, "").expect("write kept2 annotation");
    let resp = post_rpc(
        &http,
        &server,
        &LocalServerRequest::SaveLocalChatSessionIndex {
            input: SaveLocalChatSessionIndexInput {
                sessions: vec![acp_index_entry("chat-kept", None)],
                deleted_ids: vec!["chat-working".to_string()],
                changed_ids: None,
            },
        },
    )
    .await;
    assert!(matches!(resp, LocalServerResponse::Ok { .. }));
    assert!(
        !kept_file.exists(),
        "deleted session annotation should be swept"
    );
    assert!(kept_file_2.exists());
    assert!(future_file.exists());
    assert!(!index_path.exists(), "session index must remain in SQLite");
    let persisted = store
        .catalog_document("sessions")
        .expect("read index")
        .expect("saved sessions");
    assert!(
        persisted["sessions"]
            .as_array()
            .expect("sessions array")
            .iter()
            .any(|row| row["id"] == "future-chat" && row["harness"] == "next_gen"),
        "unknown-harness row must round-trip"
    );

    // 3. RecoverLocalChatSessionIndex invokes account_catalog::synchronize(SyncRequest::Recover)
    // when a Sacrum client is configured.
    let mock_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "listCatalog": {
                    "chats": [],
                    "reviewThreads": []
                }
            }
        })))
        .mount(&mock_server)
        .await;
    let client = Arc::new(GraphqlClient::new(SacrumConfig::new(
        mock_server.uri(),
        "test-token".to_string(),
        "proj-1".to_string(),
    )));
    *state.sacrum_client.write().await = Some(client);

    let _ = post_rpc(
        &http,
        &server,
        &LocalServerRequest::RecoverLocalChatSessionIndex,
    )
    .await;
    let received = mock_server
        .received_requests()
        .await
        .expect("received requests");
    assert!(
        !received.is_empty(),
        "RecoverLocalChatSessionIndex must invoke Sacrum catalog recovery"
    );

    server.shutdown().await;
}

#[tokio::test]
async fn account_realtime_status_is_independent_of_workflow_enrollment() {
    let dir = tempfile::tempdir().unwrap();
    let (server, state, _host) = spawn_chat_server(dir.path(), dir.path()).await;
    let http = reqwest::Client::new();
    let observations = Default::default();
    for (phase, expected) in [
        (ConnectionState::Connected, true),
        (ConnectionState::Reconnecting, false),
    ] {
        state
            .process_realtime(
                RealtimeUpdate::StateChanged {
                    generation: 1,
                    state: phase,
                },
                &observations,
            )
            .await;
        let response = post_rpc(&http, &server, &LocalServerRequest::RealtimeStatus).await;
        let LocalServerResponse::Ok { data } = response else {
            panic!("status request failed")
        };
        let LocalServerResult::RealtimeStatus(status) = *data else {
            panic!("wrong status response")
        };
        assert_eq!(status.connected, expected);
        assert!(status.daemon_id.is_none());
    }
    server.shutdown().await;
}

#[tokio::test]
async fn github_error_and_review_story_progress_round_trip() {
    use vertebrae_chat_runtime::{RunActivity, RunProgress};
    use vertebrae_daemon::local_server::protocol::ReviewStoryProgressDto;
    use vertebrae_review_engine::review_story::ReviewStoryPhase;

    let data_dir = tempfile::tempdir().expect("data dir");
    let workspace = tempfile::tempdir().expect("workspace");
    let (server, state, _local_host) = spawn_chat_server(data_dir.path(), workspace.path()).await;
    let http = reqwest::Client::new();

    // 1. Migrated GitHub RPC error encodes GithubFailure with camelCase keys.
    match post_rpc(
        &http,
        &server,
        &LocalServerRequest::GetGithubPr {
            worktree_path: workspace.path().display().to_string(),
            branch: "main".to_string(),
            repo: None,
            pr_number: 0,
        },
    )
    .await
    {
        LocalServerResponse::Error { error } => {
            assert_eq!(error.code, "github_failure");
            let body: serde_json::Value =
                serde_json::from_str(&error.message).expect("parse GithubFailure JSON");
            assert_eq!(body["kind"], "other");
            assert_eq!(
                body["message"],
                "Pull request number must be greater than zero"
            );
            assert!(
                body.get("retryAfterSecs").is_some(),
                "expected camelCase retryAfterSecs key in {body}"
            );
            assert!(body["retryAfterSecs"].is_null());
            assert!(
                body.get("retry_after_secs").is_none(),
                "unexpected snake_case retry_after_secs key in {body}"
            );
        }
        other => panic!("expected github_failure error, got {other:?}"),
    }

    // 2. ReviewStoryProgress publishes over WebSocket to WsTopic::Realtime.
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
    let _ = ws.next().await.expect("auth ok").expect("ok");

    let sub = serde_json::to_string(&WsClientFrame::Subscribe {
        topic: WsTopic::Realtime,
    })
    .expect("serialize sub");
    ws.send(Message::Text(sub.into())).await.expect("send sub");
    let reply = ws.next().await.expect("sub reply").expect("ok");
    let frame: WsServerFrame = serde_json::from_str(reply.to_text().expect("text")).expect("parse");
    assert!(matches!(
        frame,
        WsServerFrame::Subscribed {
            topic: WsTopic::Realtime
        }
    ));

    state.publish_review_event(WsEventPayload::ReviewStoryProgress(
        ReviewStoryProgressDto {
            request_id: "story-req-1".to_string(),
            phase: ReviewStoryPhase::Reading { done: 1, parts: 3 },
            progress: RunProgress {
                tools: 2,
                activity: RunActivity::Starting,
            },
        },
    ));
    let raw = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("timeout")
        .expect("ws frame")
        .expect("ws ok");
    let json: serde_json::Value =
        serde_json::from_str(raw.to_text().expect("text")).expect("parse frame JSON");
    assert_eq!(json["type"], "event");
    assert_eq!(json["event"]["topic"], "review_story_progress");
    assert_eq!(json["event"]["payload"]["requestId"], "story-req-1");
    assert_eq!(json["event"]["payload"]["phase"]["kind"], "reading");
    assert_eq!(json["event"]["payload"]["progress"]["tools"], 2);

    server.shutdown().await;
}
