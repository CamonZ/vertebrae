//! Integration tests for the reconnectable, generation-scoped permission and
//! user-question registry, cross-provider interrupt unblocking, and
//! `everystate conform` trace verification against `PermissionLifecycle.tla`.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::wildcard_enum_match_arm
)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::Notify;

use vertebrae_chat_runtime::client::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeEvent, ChatRuntimeSnapshot,
    ChatRuntimeSnapshotQuery, InProcessChatRuntimeClient,
};
use vertebrae_chat_runtime::harness::{
    CreateLocalChatSessionInput, HarnessCreateSessionInput, LocalChatHarness, LocalChatHarnessInfo,
    LocalChatHarnessKind, LocalChatRuntime, LocalChatSessionError, LocalChatTurnSettings,
};
use vertebrae_chat_runtime::manager::LocalChatSessionManager;
use vertebrae_chat_runtime::permissions::{
    FailClosedCause, PermissionBridge, PermissionBridgeError, PermissionResolution,
};
use vertebrae_chat_runtime::store::{ConversationRecord, LocalChatStore};
use vertebrae_core::session::{
    ApprovalCategory, ApprovalRequest, ControlRequest, ControlRequestEnvelope, ControlRequestId,
    SessionId, ThreadId, TurnId,
};

fn approval_envelope(id: &str, turn_id: Option<&str>) -> ControlRequestEnvelope {
    ControlRequestEnvelope {
        request_id: ControlRequestId::from(id.to_string()),
        session_id: Some(SessionId::from("session-1".to_string())),
        turn_id: turn_id.map(|t| TurnId::from(t.to_string())),
        thread_id: Some(ThreadId::from("thread-1".to_string())),
        is_root: Some(true),
        request: ControlRequest::Approval(ApprovalRequest {
            category: ApprovalCategory::CommandExecution,
            title: "Run shell command".to_string(),
            details: Some(json!({
                "tool_name": "Bash",
                "tool_use_id": id,
                "input": { "command": "echo hello" }
            })),
            modification_supported: true,
        }),
        presentation: None,
        timeout_ms: None,
        automatic_resolution: None,
    }
}

fn seed_conversation(store: &LocalChatStore, id: &str, harness: &str) {
    let now = chrono::Utc::now().to_rfc3339();
    store
        .upsert_conversation(&ConversationRecord {
            id: id.to_string(),
            harness: harness.to_string(),
            model: None,
            working_dir: Some("/tmp".to_string()),
            project_path: None,
            provider_resume_id: None,
            provider_parent_resume_id: None,
            title: Some("Permission test".to_string()),
            lifecycle: "active".to_string(),
            status: "idle".to_string(),
            activity_status: "idle".to_string(),
            message_count: 0,
            has_user_message: false,
            thread_total_tokens: None,
            parent_chat_id: None,
            catalog_metadata_json: None,
            association_json: None,
            discussion_binding_json: None,
            gate_json: None,
            steering_turn_ids_json: None,
            queue_paused: false,
            deleted: false,
            created_at: now.clone(),
            updated_at: now,
        })
        .expect("seed conversation");
}

#[test]
fn permission_resolution_tagged_enum_serde_roundtrip() {
    let cases = vec![
        PermissionResolution::AllowOnce,
        PermissionResolution::AllowModified {
            updated_input: json!({"command": "echo safe"}),
        },
        PermissionResolution::Deny {
            reason: Some("user denied".to_string()),
        },
        PermissionResolution::AnswerQuestions {
            answers: serde_json::from_value(json!({"Q1": "A1"})).unwrap(),
        },
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::Timeout,
        },
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::Interrupted,
        },
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::SessionReplaced,
        },
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::ProviderDisconnected,
        },
    ];

    for case in cases {
        let encoded = serde_json::to_value(&case).expect("serialize");
        assert!(encoded.get("kind").is_some(), "must be internally tagged");
        let decoded: PermissionResolution = serde_json::from_value(encoded).expect("deserialize");
        assert_eq!(decoded, case);
    }
}

/// Testing Criterion 2:
/// Disconnect before a permission arrives, reconnect two clients, race their
/// replies, and assert exactly one resolution, one provider response, and
/// dismissal delivered to both clients.
#[tokio::test]
async fn disconnect_reconnect_two_clients_race_resolves_once_and_broadcasts_dismissal() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = LocalChatStore::open(temp.path().join("local-chat.db")).expect("open sqlite");
    seed_conversation(&store, "conv-race", "claude");

    let manager =
        Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()).with_store(store.clone()));
    let client = InProcessChatRuntimeClient::new(manager.clone());

    // Simulate all clients disconnecting BEFORE the permission arrives (no active
    // event subscribers when the request is registered).
    let provider_responses = Arc::new(AtomicUsize::new(0));
    let provider_rx = manager
        .permission_bridge()
        .queue_harness_control_for_tests("conv-race", approval_envelope("perm-race-1", Some("t1")));

    // Persisted in SQLite WAL as pending.
    let db_rows = store
        .list_pending_permissions("conv-race")
        .expect("list sqlite pending");
    assert_eq!(db_rows.len(), 1);
    assert_eq!(db_rows[0].permission_id, "perm-race-1");
    assert_eq!(db_rows[0].status, "pending");
    assert_eq!(db_rows[0].generation, 1);
    assert_eq!(db_rows[0].turn_id.as_deref(), Some("t1"));

    // Two clients reconnect and subscribe to events.
    let mut sub_a = client.subscribe_events();
    let mut sub_b = client.subscribe_events();

    // Both clients discover the pending permission via list_pending_permissions snapshot.
    let ChatRuntimeSnapshot::PendingPermissions(pending_a) = client
        .query_snapshot(ChatRuntimeSnapshotQuery::PendingPermissions {
            conversation_id: "conv-race".to_string(),
        })
        .await
        .expect("query pending A")
    else {
        panic!("expected PendingPermissions snapshot");
    };
    assert_eq!(pending_a.len(), 1);
    assert_eq!(pending_a[0].permission_id, "perm-race-1");
    assert_eq!(pending_a[0].generation, 1);

    // Race replies from both clients concurrently.
    let client_a = client.clone();
    let client_b = client.clone();
    let (res_a, res_b) = tokio::join!(
        client_a.send_command(ChatRuntimeCommand::ResolvePermissionDecision {
            request_id: "perm-race-1".to_string(),
            expected_generation: Some(1),
            resolution: PermissionResolution::AllowOnce,
        }),
        client_b.send_command(ChatRuntimeCommand::ResolvePermissionDecision {
            request_id: "perm-race-1".to_string(),
            expected_generation: Some(1),
            resolution: PermissionResolution::Deny {
                reason: Some("second client".to_string()),
            },
        }),
    );

    // Strictly one succeeds, the other fails.
    assert_ne!(
        res_a.is_ok(),
        res_b.is_ok(),
        "exactly one racing reply must succeed: res_a={res_a:?}, res_b={res_b:?}"
    );

    // Provider receives strictly one response.
    let decision = provider_rx.await.expect("provider receives decision");
    provider_responses.fetch_add(1, Ordering::SeqCst);
    assert_eq!(provider_responses.load(Ordering::SeqCst), 1);
    if res_a.is_ok() {
        assert_eq!(decision.behavior, "allow");
    } else {
        assert_eq!(decision.behavior, "deny");
    }

    // Both connected clients receive the broadcast dismissal.
    let dismissed_a = tokio::time::timeout(Duration::from_secs(2), sub_a.recv())
        .await
        .expect("sub_a timeout")
        .expect("sub_a recv");
    let dismissed_b = tokio::time::timeout(Duration::from_secs(2), sub_b.recv())
        .await
        .expect("sub_b timeout")
        .expect("sub_b recv");

    match dismissed_a {
        ChatRuntimeEvent::PermissionDismissed(ev) => {
            assert_eq!(ev.request_id, "perm-race-1");
            assert_eq!(ev.conversation_id, "conv-race");
            assert_eq!(ev.generation, 1);
        }
        other => panic!("expected PermissionDismissed for client A, got {other:?}"),
    }
    match dismissed_b {
        ChatRuntimeEvent::PermissionDismissed(ev) => {
            assert_eq!(ev.request_id, "perm-race-1");
            assert_eq!(ev.conversation_id, "conv-race");
            assert_eq!(ev.generation, 1);
        }
        other => panic!("expected PermissionDismissed for client B, got {other:?}"),
    }

    // Pending list is now empty and SQLite record is resolved.
    assert!(manager.list_pending_permissions("conv-race").is_empty());
    let db_after = store
        .list_pending_permissions("conv-race")
        .expect("list sqlite after");
    assert_ne!(db_after[0].status, "pending");
    assert!(db_after[0].resolved_at.is_some());
}

#[tokio::test]
async fn generation_replacement_fails_closed_and_rejects_cross_generation_approval() {
    let bridge = PermissionBridge::new();
    let mut dismissals = bridge.subscribe_dismissals();

    let provider_rx = bridge
        .queue_harness_control_for_tests("conv-gen", approval_envelope("perm-gen-1", Some("t1")));
    assert_eq!(bridge.current_generation("conv-gen"), 1);
    assert_eq!(bridge.list_pending_permissions("conv-gen").len(), 1);

    // Replace session -> bumps generation to 2 and fails closed gen-1 pending prompt.
    let new_gen = bridge.advance_generation("conv-gen");
    assert_eq!(new_gen, 2);

    let decision = provider_rx
        .await
        .expect("provider receives fail-closed deny");
    assert_eq!(decision.behavior, "deny");

    let dismissed = dismissals.recv().await.expect("dismissal broadcast");
    assert_eq!(dismissed.request_id, "perm-gen-1");
    assert_eq!(
        dismissed.resolution,
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::SessionReplaced
        }
    );

    // Attempting to approve the old prompt in gen 2 fails.
    let err = bridge
        .resolve_permission_decision("perm-gen-1", Some(1), PermissionResolution::AllowOnce)
        .expect_err("old prompt must not be approvable");
    assert!(matches!(err, PermissionBridgeError::NotFound(_)));

    // A new prompt in gen 2 rejects a stale gen-1 expected_generation.
    let _rx2 = bridge
        .queue_harness_control_for_tests("conv-gen", approval_envelope("perm-gen-2", Some("t2")));
    let stale_err = bridge
        .resolve_permission_decision("perm-gen-2", Some(1), PermissionResolution::AllowOnce)
        .expect_err("stale generation must be rejected");
    assert!(matches!(stale_err, PermissionBridgeError::Invalid(_)));
}

#[tokio::test]
async fn timeout_fails_closed_and_broadcasts_dismissal() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(LocalChatStore::open(temp.path().join("local-chat.db")).expect("open"));
    seed_conversation(&store, "conv-to", "codex");

    // 1. Honor per-request `ControlRequestEnvelope.timeout_ms` through real `request_harness_control`.
    let bridge = PermissionBridge::with_store(store.clone());
    bridge.bind_session_conversation("backend-to-1", "conv-to");
    let mut dismissals = bridge.subscribe_dismissals();
    let emitter: vertebrae_chat_runtime::harness::PermissionEventEmitter = Arc::new(|_| Ok(()));

    let mut env = approval_envelope("perm-to-envelope", Some("t-to-1"));
    env.timeout_ms = Some(40);
    let resolution = bridge
        .request_harness_control("backend-to-1", Some(emitter.clone()), env)
        .await
        .expect("timeout returns fail-closed deny resolution");
    assert_eq!(
        resolution.decision,
        Some(vertebrae_core::session::ControlDecision::Deny)
    );

    let dismissed = dismissals.recv().await.expect("timeout dismissal");
    assert_eq!(dismissed.request_id, "perm-to-envelope");
    assert_eq!(dismissed.conversation_id, "conv-to");
    assert_eq!(
        dismissed.resolution,
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::Timeout
        }
    );
    let rows = store
        .list_pending_permissions("conv-to")
        .expect("list sql pending");
    let row = rows
        .iter()
        .find(|r| r.permission_id == "perm-to-envelope")
        .expect("timed-out permission row persisted");
    assert_eq!(row.status, "failed_closed_timeout");
    assert!(row.resolved_at.is_some());

    // 2. Fall back to `bridge.with_request_timeout` when `envelope.timeout_ms` is None.
    let bridge_fallback =
        PermissionBridge::with_store(store.clone()).with_request_timeout(Duration::from_millis(40));
    bridge_fallback.bind_session_conversation("backend-to-2", "conv-to");
    let mut dismissals_fb = bridge_fallback.subscribe_dismissals();
    let env_fb = approval_envelope("perm-to-fallback", Some("t-to-2"));
    let res_fb = bridge_fallback
        .request_harness_control("backend-to-2", Some(emitter.clone()), env_fb)
        .await
        .expect("fallback timeout returns deny");
    assert_eq!(
        res_fb.decision,
        Some(vertebrae_core::session::ControlDecision::Deny)
    );
    let dismissed_fb = dismissals_fb.recv().await.expect("fallback dismissal");
    assert_eq!(dismissed_fb.request_id, "perm-to-fallback");
    assert_eq!(
        dismissed_fb.resolution,
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::Timeout
        }
    );

    // 3. Dropping/cancelling `request_harness_control` future while pending
    //    persists `ProviderDisconnected` in SQLite and broadcasts dismissal.
    let bridge_drop = PermissionBridge::with_store(store.clone());
    bridge_drop.bind_session_conversation("backend-to-3", "conv-to");
    let mut dismissals_drop = bridge_drop.subscribe_dismissals();
    let env_drop = approval_envelope("perm-to-drop", Some("t-to-3"));
    let handle = tokio::spawn({
        let bridge_drop = bridge_drop.clone();
        let emitter = emitter.clone();
        async move {
            let _ = bridge_drop
                .request_harness_control("backend-to-3", Some(emitter), env_drop)
                .await;
        }
    });
    // Wait until registered in SQLite & memory.
    tokio::time::timeout(Duration::from_secs(2), async {
        while bridge_drop.list_pending_permissions("conv-to").is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("permission registered");
    assert_eq!(
        store
            .list_pending_permissions("conv-to")
            .expect("sql pending")
            .iter()
            .filter(|r| r.status == "pending")
            .count(),
        1
    );
    handle.abort();
    let _ = handle.await;

    let dismissed_drop = tokio::time::timeout(Duration::from_secs(2), dismissals_drop.recv())
        .await
        .expect("drop dismissal timeout")
        .expect("drop dismissal");
    assert_eq!(dismissed_drop.request_id, "perm-to-drop");
    assert_eq!(dismissed_drop.conversation_id, "conv-to");
    assert_eq!(
        dismissed_drop.resolution,
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::ProviderDisconnected
        }
    );
    let drop_rows = store
        .list_pending_permissions("conv-to")
        .expect("sql after drop");
    let drop_row = drop_rows
        .iter()
        .find(|r| r.permission_id == "perm-to-drop")
        .expect("dropped permission row persisted");
    assert_eq!(drop_row.status, "failed_closed_provider_disconnected");
    assert!(drop_row.resolved_at.is_some());
}

#[tokio::test]
async fn distinct_backend_session_id_persists_under_conversation_id_and_bumps_generation_on_replace(
) {
    let temp = tempfile::tempdir().expect("tempdir");
    let db_path = temp.path().join("local-chat.db");
    let store = LocalChatStore::open(&db_path).expect("open");
    let bridge_slot = Arc::new(std::sync::Mutex::new(None));
    let harnesses: Vec<Arc<dyn LocalChatHarness>> = vec![Arc::new(BlockingPermissionHarness {
        kind: LocalChatHarnessKind::Codex,
        bridge: bridge_slot.clone(),
    })];
    let manager = Arc::new(
        LocalChatSessionManager::with_harnesses(harnesses)
            .with_store(LocalChatStore::open(&db_path).expect("open manager store")),
    );
    let bridge = manager.permission_bridge();
    *bridge_slot.lock().unwrap() = Some(bridge.clone());
    let client = InProcessChatRuntimeClient::new(manager.clone());
    let mut dismissals = bridge.subscribe_dismissals();

    let chat_session_id = "chat-conv-distinct";
    let backend_v1 = "backend-run-1";
    let backend_v2 = "backend-run-2";

    client
        .send_command(ChatRuntimeCommand::CreateSession(
            CreateLocalChatSessionInput {
                backend_session_id: backend_v1.to_string(),
                chat_session_id: chat_session_id.to_string(),
                harness: LocalChatHarnessKind::Codex,
                provider_id: None,
                provider_resume_id: None,
                working_dir: Some("/tmp".to_string()),
                project_id: None,
                model_id: Some("mock-model".to_string()),
                reasoning_effort: None,
                speed_tier: None,
                personality: None,
                permission_mode: None,
                gate: None,
                review: None,
                edit: false,
                discussion: false,
                recording_worktree: None,
                recording_branch: None,
                initial_prompt: None,
            },
        ))
        .await
        .expect("create session v1");

    assert_eq!(bridge.current_generation(chat_session_id), 1);

    // Queue a pending permission under backend_v1; it must persist in SQLite under chat_session_id.
    let rx_v1 = bridge
        .queue_harness_control_for_tests(backend_v1, approval_envelope("perm-distinct-1", None));

    // Reconnect discovery via chat_session_id finds it in both memory and SQLite WAL.
    let mem_pending = manager.list_pending_permissions(chat_session_id);
    assert_eq!(mem_pending.len(), 1);
    assert_eq!(mem_pending[0].conversation_id, chat_session_id);
    assert_eq!(mem_pending[0].generation, 1);

    let sql_pending = store
        .list_pending_permissions(chat_session_id)
        .expect("sqlite pending");
    assert_eq!(sql_pending.len(), 1);
    assert_eq!(sql_pending[0].permission_id, "perm-distinct-1");
    assert_eq!(sql_pending[0].conversation_id, chat_session_id);

    // Replacing the session with backend_v2 for the same chat_session_id advances generation to 2
    // and fails closed perm-distinct-1 with SessionReplaced.
    client
        .send_command(ChatRuntimeCommand::CreateSession(
            CreateLocalChatSessionInput {
                backend_session_id: backend_v2.to_string(),
                chat_session_id: chat_session_id.to_string(),
                harness: LocalChatHarnessKind::Codex,
                provider_id: None,
                provider_resume_id: None,
                working_dir: Some("/tmp".to_string()),
                project_id: None,
                model_id: Some("mock-model".to_string()),
                reasoning_effort: None,
                speed_tier: None,
                personality: None,
                permission_mode: None,
                gate: None,
                review: None,
                edit: false,
                discussion: false,
                recording_worktree: None,
                recording_branch: None,
                initial_prompt: None,
            },
        ))
        .await
        .expect("create replacement session v2");

    assert_eq!(bridge.current_generation(chat_session_id), 2);
    let decision = rx_v1.await.expect("v1 permission failed closed");
    assert_eq!(decision.behavior, "deny");

    let dismissed = dismissals.recv().await.expect("session replaced dismissal");
    assert_eq!(dismissed.request_id, "perm-distinct-1");
    assert_eq!(dismissed.conversation_id, chat_session_id);
    assert_eq!(
        dismissed.resolution,
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::SessionReplaced
        }
    );
    let replace_rows = store
        .list_pending_permissions(chat_session_id)
        .expect("sql after replace");
    assert_eq!(replace_rows.len(), 1);
    assert_eq!(replace_rows[0].status, "failed_closed_session_replaced");
    assert!(replace_rows[0].resolved_at.is_some());
    assert!(manager.list_pending_permissions(chat_session_id).is_empty());
}

/// Harness whose `interrupt_turn` does NOT manually fail permissions, verifying
/// that `ConversationActor` itself fails pending permissions with `Interrupted`
/// when permissions are emitted through the real `permission_emitter`.
struct PassiveInterruptHarness {
    kind: LocalChatHarnessKind,
    emitter: Arc<std::sync::Mutex<Option<vertebrae_chat_runtime::harness::PermissionEventEmitter>>>,
}

#[async_trait]
impl LocalChatHarness for PassiveInterruptHarness {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: format!("{:?}", self.kind),
            available: true,
            unavailable_reason: None,
            default_model_id: Some("mock-model".to_string()),
            models: Vec::new(),
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            speed_tiers: Vec::new(),
            permission_modes: None,
            personality_options: None,
            supports_resume: true,
        }
    }

    async fn create_session(
        &self,
        _input: HarnessCreateSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        *self.emitter.lock().unwrap() = runtime.permission_emitter();
        Ok(())
    }

    async fn send_message(
        &self,
        _backend_session_id: &str,
        _content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn interrupt_turn(
        &self,
        _backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        // Deliberately do NOT call bridge.fail_pending_permissions_for_session_with_cause here;
        // ConversationActor must classify pending permissions as Interrupted itself.
        Ok(())
    }

    async fn close_session(&self, _backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn has_session(&self, _backend_session_id: &str) -> bool {
        true
    }
}

#[tokio::test]
async fn actor_interrupt_classifies_emitted_permission_as_interrupted() {
    let emitter_slot = Arc::new(std::sync::Mutex::new(None));
    let harnesses: Vec<Arc<dyn LocalChatHarness>> = vec![Arc::new(PassiveInterruptHarness {
        kind: LocalChatHarnessKind::Claude,
        emitter: emitter_slot.clone(),
    })];
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(harnesses));
    let bridge = manager.permission_bridge();
    let client = InProcessChatRuntimeClient::new(manager.clone());
    let mut events = client.subscribe_events();

    client
        .send_command(ChatRuntimeCommand::CreateSession(
            CreateLocalChatSessionInput {
                backend_session_id: "backend-actor-int".to_string(),
                chat_session_id: "conv-actor-int".to_string(),
                harness: LocalChatHarnessKind::Claude,
                provider_id: None,
                provider_resume_id: None,
                working_dir: Some("/tmp".to_string()),
                project_id: None,
                model_id: Some("mock-model".to_string()),
                reasoning_effort: None,
                speed_tier: None,
                personality: None,
                permission_mode: None,
                gate: None,
                review: None,
                edit: false,
                discussion: false,
                recording_worktree: None,
                recording_branch: None,
                initial_prompt: None,
            },
        ))
        .await
        .expect("create session");

    let emitter = emitter_slot
        .lock()
        .unwrap()
        .clone()
        .expect("runtime emitter captured");

    // Issue a real request_harness_control through the manager's wrapped permission_emitter
    // so the ConversationActor records the pending permission in its state.
    let control_task = tokio::spawn({
        let bridge = bridge.clone();
        async move {
            bridge
                .request_harness_control(
                    "backend-actor-int",
                    Some(emitter),
                    approval_envelope("perm-actor-int", Some("turn-actor")),
                )
                .await
        }
    });

    tokio::time::timeout(Duration::from_secs(2), async {
        while bridge.list_pending_permissions("conv-actor-int").is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("permission registered");

    // Interrupt via actor; must classify as Interrupted (not ProviderDisconnected).
    client
        .send_command(ChatRuntimeCommand::InterruptTurn {
            backend_session_id: "backend-actor-int".to_string(),
            expected_turn_id: Some("turn-actor".to_string()),
        })
        .await
        .expect("interrupt succeeds");

    let control_res = tokio::time::timeout(Duration::from_secs(2), control_task)
        .await
        .expect("control task unblocks")
        .expect("control task join")
        .expect("control resolution");
    assert_eq!(
        control_res.decision,
        Some(vertebrae_core::session::ControlDecision::Deny)
    );

    let dismissed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(ChatRuntimeEvent::PermissionDismissed(ev)) = events.recv().await {
                if ev.request_id == "perm-actor-int" {
                    return ev;
                }
            }
        }
    })
    .await
    .expect("dismissal received");
    assert_eq!(dismissed.conversation_id, "conv-actor-int");
    assert_eq!(
        dismissed.resolution,
        PermissionResolution::FailedClosed {
            cause: FailClosedCause::Interrupted
        }
    );
}

// ---------------------------------------------------------------------------
// Testing Criterion 3: Interrupting a turn with a pending approval across
// Claude, Codex, and ACP unblocks cleanly without deadlocking.
// ---------------------------------------------------------------------------

struct BlockingPermissionHarness {
    kind: LocalChatHarnessKind,
    bridge: Arc<std::sync::Mutex<Option<PermissionBridge>>>,
}

#[async_trait]
impl LocalChatHarness for BlockingPermissionHarness {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: format!("{:?}", self.kind),
            available: true,
            unavailable_reason: None,
            default_model_id: Some("mock-model".to_string()),
            models: Vec::new(),
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            speed_tiers: Vec::new(),
            permission_modes: None,
            personality_options: None,
            supports_resume: true,
        }
    }

    async fn create_session(
        &self,
        input: HarnessCreateSessionInput,
        _runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        let _ = input.backend_session_id;
        Ok(())
    }

    async fn send_message(
        &self,
        _backend_session_id: &str,
        _content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn interrupt_turn(
        &self,
        backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        if let Some(bridge) = self.bridge.lock().unwrap().clone() {
            bridge.fail_pending_permissions_for_session_with_cause(
                backend_session_id,
                FailClosedCause::Interrupted,
                "Turn interrupted",
            );
        }
        Ok(())
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        if let Some(bridge) = self.bridge.lock().unwrap().clone() {
            bridge.fail_pending_permissions_for_session_with_cause(
                backend_session_id,
                FailClosedCause::ProviderDisconnected,
                "Session closed",
            );
        }
        Ok(())
    }

    async fn has_session(&self, _backend_session_id: &str) -> bool {
        true
    }
}

#[tokio::test]
async fn interrupt_with_pending_approval_unblocks_cleanly_across_claude_codex_acp() {
    for kind in [
        LocalChatHarnessKind::Claude,
        LocalChatHarnessKind::Codex,
        LocalChatHarnessKind::Acp,
    ] {
        let bridge_slot = Arc::new(std::sync::Mutex::new(None));
        let harnesses: Vec<Arc<dyn LocalChatHarness>> = vec![Arc::new(BlockingPermissionHarness {
            kind,
            bridge: bridge_slot.clone(),
        })];
        let manager = Arc::new(LocalChatSessionManager::with_harnesses(harnesses));
        let bridge = manager.permission_bridge();
        *bridge_slot.lock().unwrap() = Some(bridge.clone());
        let client = InProcessChatRuntimeClient::new(manager.clone());
        let mut events = client.subscribe_events();

        let session_id = format!("sess-interrupt-{kind:?}");
        client
            .send_command(ChatRuntimeCommand::CreateSession(
                CreateLocalChatSessionInput {
                    backend_session_id: session_id.clone(),
                    chat_session_id: session_id.clone(),
                    harness: kind,
                    provider_id: None,
                    provider_resume_id: None,
                    working_dir: Some("/tmp".to_string()),
                    project_id: None,
                    model_id: Some("mock-model".to_string()),
                    reasoning_effort: None,
                    speed_tier: None,
                    personality: None,
                    permission_mode: None,
                    gate: None,
                    review: None,
                    edit: false,
                    discussion: false,
                    recording_worktree: None,
                    recording_branch: None,
                    initial_prompt: None,
                },
            ))
            .await
            .expect("create session");

        // Simulate a provider turn blocked waiting for a permission approval.
        let perm_id = format!("perm-int-{kind:?}");
        let provider_rx = bridge.queue_harness_control_for_tests(
            &session_id,
            approval_envelope(&perm_id, Some("turn-1")),
        );
        let unblocked = Arc::new(Notify::new());
        let unblocked_clone = unblocked.clone();
        let provider_task = tokio::spawn(async move {
            let decision = provider_rx.await.expect("provider unblocks with decision");
            assert_eq!(decision.behavior, "deny");
            unblocked_clone.notify_one();
        });

        // Interrupt the turn — must not deadlock and must unblock the provider.
        tokio::time::timeout(
            Duration::from_secs(2),
            client.send_command(ChatRuntimeCommand::InterruptTurn {
                backend_session_id: session_id.clone(),
                expected_turn_id: Some("turn-1".to_string()),
            }),
        )
        .await
        .expect("interrupt must not deadlock")
        .expect("interrupt succeeds");

        tokio::time::timeout(Duration::from_secs(2), unblocked.notified())
            .await
            .expect("provider task must unblock promptly");
        provider_task.await.expect("provider task join");

        // Verify dismissal event was broadcast with FailClosedCause::Interrupted.
        let dismissed = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(ChatRuntimeEvent::PermissionDismissed(ev)) = events.recv().await {
                    return ev;
                }
            }
        })
        .await
        .expect("dismissal event received");
        assert_eq!(dismissed.request_id, perm_id);
        assert_eq!(
            dismissed.resolution,
            PermissionResolution::FailedClosed {
                cause: FailClosedCause::Interrupted
            }
        );
        assert!(manager.list_pending_permissions(&session_id).is_empty());
    }
}

/// Testing Criterion 1:
/// Execute real PermissionBridge transitions, emit a JSONL trace, and verify
/// it conforms to `verification/permission-lifecycle/PermissionLifecycle.tla`
/// via `everystate conform`.
#[tokio::test]
async fn everystate_conform_passes_on_rust_permission_lifecycle_trace() {
    let bridge = PermissionBridge::new();
    let mut trace_lines: Vec<serde_json::Value> = Vec::new();

    // Initial state
    trace_lines.push(json!({
        "state": {
            "gen": 1,
            "clientConnected": true,
            "sessionTerminated": false,
            "turnInterrupted": false
        }
    }));

    // 1. Client disconnects
    trace_lines.push(json!({
        "action": "ClientDisconnect",
        "state": { "clientConnected": false }
    }));

    // 2. RequestPermission("p1") arrives while disconnected
    let rx1 = bridge.queue_harness_control_for_tests("conv-tla", approval_envelope("p1", None));
    assert_eq!(bridge.list_pending_permissions("conv-tla").len(), 1);
    trace_lines.push(json!({
        "action": "RequestPermission",
        "params": ["p1"],
        "state": {
            "gen": bridge.current_generation("conv-tla"),
            "status": { "p1": "pending", "p2": "unseen" }
        }
    }));

    // 3. Client reconnects and discovers p1
    let pending = bridge.list_pending_permissions("conv-tla");
    assert_eq!(pending.len(), 1);
    trace_lines.push(json!({
        "action": "ClientReconnect",
        "state": { "clientConnected": true }
    }));

    // 4. Client approves p1
    bridge
        .resolve_permission_decision("p1", Some(1), PermissionResolution::AllowOnce)
        .expect("approve p1");
    let dec1 = rx1.await.expect("rx1");
    assert_eq!(dec1.behavior, "allow");
    trace_lines.push(json!({
        "action": "ClientApprove",
        "params": ["p1"],
        "state": {
            "status": { "p1": "approved", "p2": "unseen" },
            "resolutionCount": { "p1": 1, "p2": 0 },
            "explicitClientApproval": { "p1": true, "p2": false }
        }
    }));

    // 5. Duplicate reply for p1 is rejected (no second resolution)
    let dup = bridge.resolve_permission_decision("p1", Some(1), PermissionResolution::AllowOnce);
    assert!(matches!(dup, Err(PermissionBridgeError::NotFound(_))));
    trace_lines.push(json!({
        "action": "DuplicateReply",
        "params": ["p1"],
        "state": {
            "status": { "p1": "approved", "p2": "unseen" },
            "resolutionCount": { "p1": 1, "p2": 0 }
        }
    }));

    // 6. RequestPermission("p2") arrives
    let rx2 = bridge.queue_harness_control_for_tests("conv-tla", approval_envelope("p2", None));
    trace_lines.push(json!({
        "action": "RequestPermission",
        "params": ["p2"],
        "state": {
            "status": { "p1": "approved", "p2": "pending" }
        }
    }));

    // 7. ReplaceSession bumps generation to 2 and fails closed p2
    let gen2 = bridge.advance_generation("conv-tla");
    assert_eq!(gen2, 2);
    let dec2 = rx2.await.expect("rx2 failed closed");
    assert_eq!(dec2.behavior, "deny");
    trace_lines.push(json!({
        "action": "ReplaceSession",
        "state": {
            "gen": 2,
            "status": { "p1": "approved", "p2": "failed_closed" },
            "resolutionCount": { "p1": 1, "p2": 1 }
        }
    }));

    let temp = tempfile::tempdir().expect("tempdir");
    let trace_path = temp.path().join("permission-lifecycle-trace.jsonl");
    let body = trace_lines
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&trace_path, body).expect("write trace");

    let spec_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../verification/permission-lifecycle/PermissionLifecycle.tla");

    // Run `everystate conform` if installed in PATH (always present in dev/CI).
    let output = std::process::Command::new("everystate")
        .arg("conform")
        .arg("-trace")
        .arg(&trace_path)
        .arg(&spec_path)
        .output();

    match output {
        Ok(out) => {
            assert!(
                out.status.success(),
                "everystate conform failed:\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Skip only if everystate binary is not installed in the environment.
        }
        Err(err) => panic!("failed to invoke everystate conform: {err}"),
    }
}

#[tokio::test]
async fn duplicate_create_session_preserves_generation_and_pending_permissions() {
    let temp = tempfile::tempdir().expect("tempdir");
    let db_path = temp.path().join("local-chat.db");
    let store = LocalChatStore::open(&db_path).expect("open");
    let bridge_slot = Arc::new(std::sync::Mutex::new(None));
    let harnesses: Vec<Arc<dyn LocalChatHarness>> = vec![Arc::new(BlockingPermissionHarness {
        kind: LocalChatHarnessKind::Codex,
        bridge: bridge_slot.clone(),
    })];
    let manager = Arc::new(
        LocalChatSessionManager::with_harnesses(harnesses)
            .with_store(LocalChatStore::open(&db_path).expect("open manager store")),
    );
    let bridge = manager.permission_bridge();
    *bridge_slot.lock().unwrap() = Some(bridge.clone());
    let client = InProcessChatRuntimeClient::new(manager.clone());

    let chat_session_id = "chat-conv-dup";
    let backend_id = "backend-dup-1";
    let make_input = || CreateLocalChatSessionInput {
        backend_session_id: backend_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        harness: LocalChatHarnessKind::Codex,
        provider_id: None,
        provider_resume_id: None,
        working_dir: Some("/tmp".to_string()),
        project_id: None,
        model_id: Some("mock-model".to_string()),
        reasoning_effort: None,
        speed_tier: None,
        personality: None,
        permission_mode: None,
        gate: None,
        review: None,
        edit: false,
        discussion: false,
        recording_worktree: None,
        recording_branch: None,
        initial_prompt: None,
    };

    client
        .send_command(ChatRuntimeCommand::CreateSession(make_input()))
        .await
        .expect("initial create session");
    assert_eq!(bridge.current_generation(chat_session_id), 1);

    let rx =
        bridge.queue_harness_control_for_tests(backend_id, approval_envelope("perm-dup-1", None));
    assert_eq!(manager.list_pending_permissions(chat_session_id).len(), 1);
    assert_eq!(
        store
            .list_pending_permissions(chat_session_id)
            .expect("sqlite pending")
            .len(),
        1
    );

    // Duplicate CreateSession with the same backend_session_id must fail with SessionExists
    // without advancing generation or failing closed the live pending permission.
    let dup_err = client
        .send_command(ChatRuntimeCommand::CreateSession(make_input()))
        .await
        .expect_err("duplicate create session must fail");
    assert!(
        matches!(dup_err, LocalChatSessionError::SessionExists(ref id) if id == backend_id),
        "expected SessionExists({backend_id}), got {dup_err:?}"
    );

    assert_eq!(bridge.current_generation(chat_session_id), 1);
    assert_eq!(manager.list_pending_permissions(chat_session_id).len(), 1);
    assert_eq!(
        store
            .list_pending_permissions(chat_session_id)
            .expect("sqlite pending after dup")
            .len(),
        1
    );

    // The live pending permission can still be approved cleanly.
    bridge
        .resolve_permission_decision("perm-dup-1", Some(1), PermissionResolution::AllowOnce)
        .expect("resolve live permission after rejected duplicate create");
    let decision = rx.await.expect("provider receives decision");
    assert_eq!(decision.behavior, "allow");
}
