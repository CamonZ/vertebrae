//! Integration tests and `everystate conform` JSONL trace emitters for:
//! 1. `StreamCursor.tla`: slow-consumer overflow + reconnect across epoch change.
//! 2. `CatalogSync.tla`: cross-project move + cascading review-thread tombstones.

#![allow(clippy::expect_used, clippy::too_many_lines)]

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use vertebrae_chat_runtime::actor::{ConversationPhase, ConversationSnapshot};
use vertebrae_chat_runtime::catalog_sync::{
    CatalogEntityKind, CatalogRecord, CatalogSyncEngine, OutboxDeliveryOutcome,
};
use vertebrae_chat_runtime::harness::LocalChatHarnessKind;
use vertebrae_chat_runtime::store::LocalChatStore;
use vertebrae_chat_runtime::stream::{
    ClientStreamReconciler, ConversationStreamHub, ReconcilerAction, ResnapshotReason, StreamFrame,
};

fn write_trace(env_var: &str, lines: &[serde_json::Value]) {
    if let Ok(path) = std::env::var(env_var) {
        let path = PathBuf::from(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create trace dir");
        }
        let mut file = File::create(&path).expect("create trace file");
        for line in lines {
            writeln!(file, "{}", serde_json::to_string(line).expect("json")).expect("write line");
        }
    }
}

fn dummy_snapshot() -> ConversationSnapshot {
    ConversationSnapshot {
        conversation_id: "conv-1".into(),
        session_id: "conv-1".into(),
        harness_kind: LocalChatHarnessKind::Claude,
        phase: ConversationPhase::Active,
        generation: 1,
        turn_in_flight: false,
        gate: None,
        recording_worktree: None,
        pending_permission_count: 0,
    }
}

#[tokio::test]
async fn stream_cursor_overflow_and_epoch_change_trace() {
    let hub: ConversationStreamHub<String> = ConversationStreamHub::new(1);
    let mut sub = hub.subscribe("conv-1", 1);
    let mut reconciler: ClientStreamReconciler<ConversationSnapshot, String> =
        ClientStreamReconciler::new();

    let mut trace = Vec::new();
    let push_state = |trace: &mut Vec<serde_json::Value>,
                      hub: &ConversationStreamHub<String>,
                      rec: &ClientStreamReconciler<ConversationSnapshot, String>,
                      overflowed: bool,
                      needs_resnapshot: bool| {
        let host = hub.cursor("conv-1");
        let client = rec.cursor();
        trace.push(json!({
            "state": {
                "hostEpoch": host.epoch,
                "hostSeq": host.seq,
                "clientEpoch": client.epoch,
                "clientSeq": client.seq,
                "snapshotApplied": client.snapshot_applied,
                "bufferOverflowed": overflowed,
                "needsResnapshot": needs_resnapshot,
                "dupApplied": false,
                "gapDetected": false,
            }
        }));
    };

    // Init
    push_state(&mut trace, &hub, &reconciler, false, false);

    // Client takes initial snapshot at (1, 0)
    reconciler.handle_frame(StreamFrame::Snapshot {
        epoch: 1,
        seq: 0,
        state: dummy_snapshot(),
    });
    push_state(&mut trace, &hub, &reconciler, false, false);

    // Host publishes 1, client applies in-order
    hub.publish("conv-1", "m1".into());
    push_state(&mut trace, &hub, &reconciler, false, false);

    let frame = sub.recv().await.expect("delta 1");
    let action = reconciler.handle_frame(frame);
    assert!(matches!(
        action,
        ReconcilerAction::DeltaApplied {
            epoch: 1,
            seq: 1,
            ..
        }
    ));
    push_state(&mut trace, &hub, &reconciler, false, false);

    // Slow consumer: host publishes 2 (fills 1-slot buffer) and 3 (overflows `sub` on `hub`!).
    hub.publish("conv-1", "m2".into());
    push_state(&mut trace, &hub, &reconciler, false, false);
    hub.publish("conv-1", "m3".into());
    push_state(&mut trace, &hub, &reconciler, false, false);

    let overflow_frame = sub.recv().await.expect("overflow");
    assert_eq!(
        reconciler.handle_frame(overflow_frame),
        ReconcilerAction::ResnapshotRequired(ResnapshotReason::BufferOverflow)
    );
    push_state(&mut trace, &hub, &reconciler, true, true);

    // Client resnapshots at (1, 3)
    let cur = hub.cursor("conv-1");
    reconciler.handle_frame(StreamFrame::Snapshot {
        epoch: cur.epoch,
        seq: cur.seq,
        state: dummy_snapshot(),
    });
    push_state(&mut trace, &hub, &reconciler, false, false);

    // Host bumps epoch to 2 (restart)
    let new_epoch = hub.bump_epoch();
    assert_eq!(new_epoch, 2);
    push_state(&mut trace, &hub, &reconciler, false, false);

    // Client receives delta from epoch 2 -> EpochChanged -> resnapshot
    hub.publish("conv-1", "e2-m1".into());
    push_state(&mut trace, &hub, &reconciler, false, false);

    let res = reconciler.handle_frame(StreamFrame::Delta {
        epoch: 2,
        seq: 1,
        event: "e2-m1".into(),
    });
    assert_eq!(
        res,
        ReconcilerAction::ResnapshotRequired(ResnapshotReason::EpochChanged)
    );
    push_state(&mut trace, &hub, &reconciler, false, true);

    // Client resnapshots at (2, 1)
    reconciler.handle_frame(StreamFrame::Snapshot {
        epoch: 2,
        seq: 1,
        state: dummy_snapshot(),
    });
    push_state(&mut trace, &hub, &reconciler, false, false);

    write_trace("VTB_STREAM_CURSOR_TRACE", &trace);
}

#[test]
fn catalog_sync_relocation_and_cascading_tombstone_trace() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).expect("sqlite"));
    let engine = CatalogSyncEngine::new(Arc::clone(&store));

    let mut trace = Vec::new();
    let push_state = |trace: &mut Vec<serde_json::Value>,
                      engine: &CatalogSyncEngine,
                      ever_deleted: bool,
                      outbox_pending: bool| {
        let chat = engine.get_record("chat-1").expect("chat-1");
        let thread = engine.get_record("thread-1").expect("thread-1");
        trace.push(json!({
            "state": {
                "chatProject": chat.project_id,
                "chatDeleted": chat.deleted,
                "chatEverDeleted": ever_deleted,
                "chatRev": chat.revision,
                "threadProject": thread.project_id,
                "threadDeleted": thread.deleted,
                "threadRev": thread.revision,
                "outboxPending": outbox_pending,
            }
        }));
    };

    // Initial state: chat-1 and thread-1 in proj-a at rev 1, outbox clean
    engine
        .upsert_local(
            "acct-1",
            CatalogRecord {
                entity_key: "chat-1".into(),
                kind: CatalogEntityKind::Chat,
                project_id: "proj-a".into(),
                parent_chat_id: None,
                revision: 1,
                deleted: false,
                payload_json: "{}".into(),
                updated_at: "2026-12-23T00:00:00Z".into(),
            },
        )
        .unwrap();
    engine
        .upsert_local(
            "acct-1",
            CatalogRecord {
                entity_key: "thread-1".into(),
                kind: CatalogEntityKind::ReviewThread,
                project_id: "proj-a".into(),
                parent_chat_id: Some("chat-1".into()),
                revision: 1,
                deleted: false,
                payload_json: "{}".into(),
                updated_at: "2026-12-23T00:00:00Z".into(),
            },
        )
        .unwrap();
    engine
        .deliver_outbox("acct-1", |_| OutboxDeliveryOutcome::Accepted {
            revision: 1,
        })
        .unwrap();
    push_state(&mut trace, &engine, false, false);

    // Cross-project move: proj-a -> proj-b
    engine
        .relocate_chat(
            "acct-1",
            "chat-1",
            "proj-a",
            "proj-b",
            "2026-12-23T00:01:00Z",
        )
        .unwrap();
    push_state(&mut trace, &engine, false, true);

    // Deliver outbox
    engine
        .deliver_outbox("acct-1", |_| OutboxDeliveryOutcome::Accepted {
            revision: 2,
        })
        .unwrap();
    push_state(&mut trace, &engine, false, false);

    // Delete parent chat -> cascading review-thread tombstone
    engine
        .delete_chat_with_threads("acct-1", "chat-1", "2026-12-23T00:02:00Z")
        .unwrap();
    push_state(&mut trace, &engine, true, true);

    // Remote CDC resurrection attempt -> tombstone monotonicity preserves deleted=true
    engine
        .apply_remote_cdc(
            "acct-1",
            CatalogRecord {
                entity_key: "chat-1".into(),
                kind: CatalogEntityKind::Chat,
                project_id: "proj-b".into(),
                parent_chat_id: None,
                revision: 3,
                deleted: false,
                payload_json: "{}".into(),
                updated_at: "2026-12-23T00:03:00Z".into(),
            },
        )
        .unwrap();
    assert!(engine.get_record("chat-1").unwrap().deleted);
    assert!(engine.get_record("thread-1").unwrap().deleted);
    push_state(&mut trace, &engine, true, true);

    // Deliver tombstone outbox
    engine
        .deliver_outbox("acct-1", |_| OutboxDeliveryOutcome::Accepted {
            revision: 3,
        })
        .unwrap();
    push_state(&mut trace, &engine, true, false);

    write_trace("VTB_CATALOG_SYNC_TRACE", &trace);
}
