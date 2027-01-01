//! Integration, crash/interruption, fixture, failure, and Hegel property tests
//! for the unified SQLite WAL local chat store and rollback-safe legacy importer.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::cognitive_complexity
)]

use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::Path;

use hegel::generators as gs;
use serde_json::json;
use tempfile::TempDir;

use vertebrae_chat_runtime::store::{
    import_legacy_data_dir, import_legacy_data_dir_with_hook, ConversationRecord,
    DispatchQueuedTurn, ImportStage, LegacyImportOptions, LocalChatStore, PendingPermissionRecord,
    StoreError, TransitionWithTranscript, TurnAttemptState, CURRENT_SCHEMA_VERSION,
};

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write fixture file");
}

fn populate_legacy_fixture(root: &Path) {
    write_file(
        &root.join("local-chat-session-index.json"),
        &serde_json::to_string_pretty(&json!({
            "version": 1,
            "sessions": [
                {
                    "id": "chat-claude-1",
                    "harness": "claude",
                    "model": "claude-sonnet-4-5",
                    "workingDir": "/tmp/repo/wt-1",
                    "projectPath": "/tmp/repo",
                    "providerResumeId": "claude-resume-abc",
                    "providerParentResumeId": "claude-parent-xyz",
                    "title": "Fix WAL store",
                    "lifecycle": "active",
                    "status": "idle",
                    "activityStatus": "idle",
                    "messageCount": 4,
                    "hasUserMessage": true,
                    "threadTotalTokens": 1200,
                    "association": { "taskId": "07a8cb67-e693-443d-9532-1c594e2f2392", "kind": "ticket" },
                    "createdAt": "2026-12-22T10:00:00Z",
                    "updatedAt": "2026-12-22T10:05:00Z"
                },
                {
                    "id": "chat-acp-1",
                    "harness": "acp",
                    "model": "acp-default",
                    "workingDir": "/tmp/repo/wt-2",
                    "projectPath": "/tmp/repo",
                    "providerResumeId": "acp-resume-123",
                    "title": "ACP Session",
                    "lifecycle": "active",
                    "status": "idle",
                    "activityStatus": "idle",
                    "messageCount": 2,
                    "hasUserMessage": true,
                    "createdAt": "2026-12-22T11:00:00Z",
                    "updatedAt": "2026-12-22T11:05:00Z"
                }
            ]
        }))
        .expect("serialize session index"),
    );

    write_file(
        &root.join("chat-catalog-default.json"),
        &serde_json::to_string_pretty(&json!({
            "version": 3,
            "projects": {
                "proj-1": {
                    "chat:chat-claude-1": {
                        "remote": {
                            "chatId": "chat-claude-1",
                            "payload": { "title": "Fix WAL store", "deleted": false }
                        }
                    }
                }
            }
        }))
        .expect("serialize catalog"),
    );

    write_file(
        &root.join("chat-catalog-accounts.json"),
        r#"{"default":{"accountId":"acct-1"}}"#,
    );
    write_file(
        &root.join("chat-catalog-ownership.json"),
        r#"{"chat-claude-1":"default"}"#,
    );

    write_file(
        &root.join("local-chat-queues/chat-acp-1.json"),
        &serde_json::to_string_pretty(&json!({
            "id": "chat-acp-1",
            "harness": "acp",
            "lifecycle": "active",
            "status": "idle",
            "messageCount": 2,
            "queuedMessages": ["first queued prompt", "second queued prompt"]
        }))
        .expect("serialize queue"),
    );

    write_file(
        &root.join("acp-transcripts/chat-acp-1.json"),
        &serde_json::to_string_pretty(&json!([
            { "role": "user", "text": "hello acp" },
            { "role": "assistant", "text": "hi from acp" }
        ]))
        .expect("serialize acp transcript"),
    );

    write_file(
        &root.join("local-chat-annotations/chat-claude-1.jsonl"),
        concat!(
            r#"{"sessionId":"chat-claude-1","toolId":"tool-1","kind":"file_edit","payload":{"path":"src/lib.rs"}}"#,
            "\n",
            r#"{"sessionId":"chat-claude-1","toolId":"","kind":"worktree_history","payload":{}}"#,
            "\n"
        ),
    );

    // Left behind by the retired per-turn file history, and not imported
    write_file(
        &root.join("local-chat-annotations/chat-claude-1.records/a1b2c3d4.header.json"),
        &serde_json::to_string_pretty(&json!({
            "session_id": "chat-claude-1",
            "tool_id": "wt-rec-1",
            "kind": "worktree_history",
            "subject": { "ref": "refs/vertebrae/chat-claude-1/1" },
            "payload": { "summary": "Captured worktree snapshot" }
        }))
        .expect("serialize worktree history header"),
    );

    write_file(
        &root.join("app-state.json"),
        r#"{"current_project_slug":"vertebrae"}"#,
    );
}

#[test]
fn wal_mode_permissions_and_versioned_migrations() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("local-chat.db");

    let store = LocalChatStore::open(&db_path).expect("open store");
    assert_eq!(
        store.schema_version().expect("version"),
        CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        store.journal_mode().expect("journal_mode").to_lowercase(),
        "wal"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for suffix in ["", "-wal", "-shm"] {
            let mut os = db_path.as_os_str().to_os_string();
            os.push(suffix);
            let p = std::path::PathBuf::from(os);
            assert!(p.exists(), "expected {} to exist", p.display());
            let mode = fs::metadata(&p).expect("metadata").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{} must have 0o600 permissions", p.display());
        }
    }

    // Verify pending permissions round-trip
    let now = "2026-12-23T00:00:00Z";
    store
        .upsert_conversation(&ConversationRecord::new("c1", "claude", now))
        .expect("upsert conv");
    store
        .upsert_pending_permission(&PendingPermissionRecord {
            permission_id: "perm-1".to_string(),
            conversation_id: "c1".to_string(),
            generation: 1,
            turn_id: Some("turn-1".to_string()),
            payload_json: json!({"tool":"bash"}),
            status: "pending".to_string(),
            created_at: now.to_string(),
            resolved_at: None,
        })
        .expect("upsert perm");
    assert_eq!(
        store
            .list_pending_permissions("c1")
            .expect("list perms")
            .len(),
        1
    );

    // Future schema version must be rejected with UnsupportedSchemaVersion
    drop(store);
    let raw_conn = rusqlite::Connection::open(&db_path).expect("raw open");
    raw_conn
        .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 10)
        .expect("bump user_version");
    drop(raw_conn);

    let err = LocalChatStore::open(&db_path)
        .err()
        .expect("must reject future version");
    assert!(
        matches!(err, StoreError::UnsupportedSchemaVersion { found, max_supported }
            if found == CURRENT_SCHEMA_VERSION + 10 && max_supported == CURRENT_SCHEMA_VERSION),
        "unexpected error: {err:?}"
    );
}

#[test]
fn migrated_fixture_survives_restart_and_preserves_legacy_files_untouched() {
    let dir = TempDir::new().expect("tempdir");
    populate_legacy_fixture(dir.path());

    let index_before =
        fs::read(dir.path().join("local-chat-session-index.json")).expect("read index");
    let catalog_before =
        fs::read(dir.path().join("chat-catalog-default.json")).expect("read catalog");

    let db_path = dir.path().join("local-chat.db");
    let store = LocalChatStore::open(&db_path).expect("open store");
    let report = import_legacy_data_dir(&store, &LegacyImportOptions::new(dir.path()))
        .expect("import legacy fixture");

    assert!(
        report.quarantined.is_empty(),
        "unexpected quarantine: {:?}",
        report.quarantined
    );
    assert!(Path::new(&report.snapshot_dir)
        .join("local-chat-session-index.json")
        .is_file());
    assert!(Path::new(&report.snapshot_dir)
        .join("chat-catalog-default.json")
        .is_file());

    // Legacy files must remain byte-for-byte untouched for rollback safety
    assert_eq!(
        fs::read(dir.path().join("local-chat-session-index.json")).expect("read index"),
        index_before
    );
    assert_eq!(
        fs::read(dir.path().join("chat-catalog-default.json")).expect("read catalog"),
        catalog_before
    );

    // Simulate process restart by dropping and reopening the SQLite WAL store
    drop(store);
    let reopened = LocalChatStore::open(&db_path).expect("reopen store");

    let claude = reopened
        .get_conversation("chat-claude-1")
        .expect("get claude")
        .expect("claude exists");
    assert_eq!(
        claude.provider_resume_id.as_deref(),
        Some("claude-resume-abc")
    );
    assert_eq!(
        claude.provider_parent_resume_id.as_deref(),
        Some("claude-parent-xyz")
    );
    assert_eq!(
        claude
            .association_json
            .as_ref()
            .and_then(|v| v.get("taskId"))
            .and_then(|v| v.as_str()),
        Some("07a8cb67-e693-443d-9532-1c594e2f2392")
    );

    let acp = reopened
        .get_conversation("chat-acp-1")
        .expect("get acp")
        .expect("acp exists");
    assert_eq!(acp.provider_resume_id.as_deref(), Some("acp-resume-123"));
    assert!(
        acp.has_user_message,
        "import_queues must preserve existing conversation metadata (has_user_message)"
    );
    assert!(
        acp.queue_paused,
        "ACP queue pause state must survive restart"
    );

    let queued = reopened
        .list_queued_messages("chat-acp-1")
        .expect("list queue");
    let contents: Vec<&str> = queued.iter().map(|q| q.content.as_str()).collect();
    assert_eq!(
        contents,
        vec!["first queued prompt", "second queued prompt"]
    );

    let transcript = reopened
        .list_acp_transcript("chat-acp-1")
        .expect("list transcript");
    assert_eq!(transcript.len(), 2);
    assert_eq!(transcript[0].payload_json["text"], "hello acp");
    assert_eq!(transcript[1].payload_json["text"], "hi from acp");

    let annotations = reopened
        .list_annotations("chat-claude-1")
        .expect("list annotations");
    let imported: Vec<_> = annotations
        .iter()
        .map(|annotation| (annotation.tool_id.as_str(), annotation.kind.as_str()))
        .collect();
    assert_eq!(imported, [("tool-1", "file_edit")]);

    assert_eq!(
        reopened
            .get_app_state("current_project_slug")
            .expect("app state"),
        Some(json!("vertebrae"))
    );
}

#[test]
fn crash_interruption_at_every_stage_boundary_is_idempotent_without_data_loss() {
    // Baseline clean run
    let baseline_dir = TempDir::new().expect("baseline dir");
    populate_legacy_fixture(baseline_dir.path());
    let baseline_store =
        LocalChatStore::open(baseline_dir.path().join("local-chat.db")).expect("open");
    let baseline_report = import_legacy_data_dir(
        &baseline_store,
        &LegacyImportOptions::new(baseline_dir.path()),
    )
    .expect("baseline import");

    // Interrupt at every single stage boundary, reopen, and re-run
    for abort_stage in ImportStage::ALL {
        let dir = TempDir::new().expect("stage dir");
        populate_legacy_fixture(dir.path());
        let db_path = dir.path().join("local-chat.db");

        let store = LocalChatStore::open(&db_path).expect("open");
        let interrupted = import_legacy_data_dir_with_hook(
            &store,
            &LegacyImportOptions::new(dir.path()),
            |stage| {
                if stage == abort_stage {
                    Err(StoreError::Interrupted { stage })
                } else {
                    Ok(())
                }
            },
        );
        assert!(
            matches!(interrupted, Err(StoreError::Interrupted { stage }) if stage == abort_stage),
            "expected interruption at {abort_stage:?}"
        );
        drop(store);

        // Reopen after crash and resume import
        let resumed = LocalChatStore::open(&db_path).expect("reopen");
        let report = import_legacy_data_dir(&resumed, &LegacyImportOptions::new(dir.path()))
            .expect("resumed import");
        assert_eq!(
            report.validation, baseline_report.validation,
            "resumed import after crash at {abort_stage:?} must match baseline"
        );

        // Running a second time after completion must also be 100% idempotent
        let rerun = import_legacy_data_dir(&resumed, &LegacyImportOptions::new(dir.path()))
            .expect("idempotent rerun");
        assert_eq!(rerun.validation, baseline_report.validation);
    }
}

#[test]
fn corrupt_queue_and_annotation_jsonl_line_are_quarantined_without_aborting_healthy_conversations()
{
    let dir = TempDir::new().expect("tempdir");
    populate_legacy_fixture(dir.path());

    // Add a corrupt queue file alongside the healthy queue
    write_file(
        &dir.path().join("local-chat-queues/corrupt-chat.json"),
        "{ this is not valid json",
    );

    // Add a corrupt JSONL line alongside a healthy line in annotations
    write_file(
        &dir.path()
            .join("local-chat-annotations/chat-claude-1.jsonl"),
        concat!(
            r#"{"sessionId":"chat-claude-1","toolId":"tool-1","kind":"file_edit","payload":{"path":"src/lib.rs"}}"#,
            "\n",
            "{broken jsonl line\n",
            r#"{"sessionId":"chat-claude-1","toolId":"tool-2","kind":"file_edit","payload":{"path":"src/main.rs"}}"#,
            "\n"
        ),
    );

    let store = LocalChatStore::open(dir.path().join("local-chat.db")).expect("open");
    let report = import_legacy_data_dir(&store, &LegacyImportOptions::new(dir.path()))
        .expect("import must not abort on corrupt records");

    // Healthy conversations, queues, and healthy annotation lines must all be imported
    assert_eq!(report.validation.conversation_count, 2);
    assert_eq!(report.validation.queued_message_count, 2);
    let annotations = store
        .list_annotations("chat-claude-1")
        .expect("list annotations");
    assert!(annotations.iter().any(|a| a.tool_id == "tool-1"));
    assert!(annotations.iter().any(|a| a.tool_id == "tool-2"));

    // Both corrupt records must be quarantined with actionable diagnostics
    assert_eq!(report.quarantined.len(), 2);
    assert!(
        report
            .quarantined
            .iter()
            .any(|q| q.source_file.contains("corrupt-chat.json")
                && q.error_message.contains("Corrupt legacy queue JSON")),
        "missing corrupt queue quarantine: {:?}",
        report.quarantined
    );
    assert!(
        report
            .quarantined
            .iter()
            .any(|q| q.source_file.contains("chat-claude-1.jsonl")
                && q.record_ref == "line:2"
                && q.error_message.contains("line 2")),
        "missing corrupt annotation JSONL quarantine: {:?}",
        report.quarantined
    );
}

#[test]
fn legacy_array_and_empty_session_index_are_supported() {
    // Legacy root JSON array format (IndexFile::Legacy(Vec<Value>))
    let legacy_dir = TempDir::new().expect("tempdir");
    write_file(
        &legacy_dir.path().join("local-chat-session-index.json"),
        &serde_json::to_string_pretty(&json!([
            {
                "id": "legacy-chat-1",
                "harness": "claude",
                "providerResumeId": "legacy-resume-1",
                "hasUserMessage": true
            }
        ]))
        .expect("serialize legacy array"),
    );
    let legacy_store = LocalChatStore::open(legacy_dir.path().join("local-chat.db")).expect("open");
    let report =
        import_legacy_data_dir(&legacy_store, &LegacyImportOptions::new(legacy_dir.path()))
            .expect("import legacy array");
    assert!(report.quarantined.is_empty());
    assert_eq!(report.validation.conversation_count, 1);
    let conv = legacy_store
        .get_conversation("legacy-chat-1")
        .expect("get")
        .expect("exists");
    assert_eq!(conv.provider_resume_id.as_deref(), Some("legacy-resume-1"));
    assert!(conv.has_user_message);

    // Empty/whitespace session index file must be treated as empty without quarantine
    let empty_dir = TempDir::new().expect("tempdir");
    write_file(
        &empty_dir.path().join("local-chat-session-index.json"),
        "   \n\t  ",
    );
    let empty_store = LocalChatStore::open(empty_dir.path().join("local-chat.db")).expect("open");
    let empty_report =
        import_legacy_data_dir(&empty_store, &LegacyImportOptions::new(empty_dir.path()))
            .expect("import empty index");
    assert!(empty_report.quarantined.is_empty());
    assert_eq!(empty_report.validation.conversation_count, 0);
}

#[hegel::test(test_cases = 40)]
fn hegel_multi_table_transactional_invariants(tc: hegel::TestCase) {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("local-chat.db");
    let store = LocalChatStore::open(&db_path).expect("open store");
    // Second independent reader connection to verify WAL snapshot isolation (no torn state)
    let reader = LocalChatStore::open(&db_path).expect("open reader");

    let now = "2026-12-23T00:00:00Z";
    store
        .upsert_conversation(&ConversationRecord::new("conv-1", "acp", now))
        .expect("upsert conv");

    let op_count = tc.draw(gs::integers::<usize>().min_value(1).max_value(25));
    let mut expected_queue: VecDeque<String> = VecDeque::new();
    let mut expected_attempts: Vec<(String, TurnAttemptState)> = Vec::new();
    let mut expected_transcript_len: usize = 0;
    let mut next_req_id: usize = 0;
    let mut queue_paused = false;

    for _ in 0..op_count {
        let action = tc.draw(gs::integers::<u8>().min_value(0).max_value(5));
        match action {
            0 => {
                // Enqueue a new message
                let req_id = format!("req-{next_req_id}");
                let content = format!("prompt-{next_req_id}");
                next_req_id += 1;
                store
                    .enqueue_message("conv-1", &req_id, &content, now)
                    .expect("enqueue");
                expected_queue.push_back(req_id);
            }
            1 => {
                // Atomically shift queue head + create dispatched attempt + append transcript
                let append_transcript = tc.draw(gs::booleans());
                let payload = json!({"kind": "dispatch", "idx": expected_transcript_len});
                let result = store
                    .dispatch_next_queued_turn(&DispatchQueuedTurn {
                        conversation_id: "conv-1",
                        generation: 1,
                        provider_turn_id: Some("pt-1"),
                        transcript_payload: append_transcript.then_some(&payload),
                        now,
                    })
                    .expect("dispatch");
                if queue_paused {
                    assert!(result.is_none(), "paused queue must not dispatch");
                } else {
                    match expected_queue.pop_front() {
                        Some(expected_req) => {
                            let (attempt, transcript) =
                                result.expect("expected dispatched attempt");
                            assert_eq!(attempt.request_id, expected_req);
                            assert_eq!(attempt.state, TurnAttemptState::Dispatched);
                            assert_eq!(transcript.is_some(), append_transcript);
                            expected_attempts.push((expected_req, TurnAttemptState::Dispatched));
                            if append_transcript {
                                expected_transcript_len += 1;
                            }
                        }
                        None => {
                            assert!(result.is_none(), "empty queue must not dispatch");
                        }
                    }
                }
            }
            2 | 3 => {
                // Atomically transition latest non-terminal attempt + append transcript
                if let Some((req_id, state)) = expected_attempts.last_mut() {
                    let next_state = match *state {
                        TurnAttemptState::Queued => TurnAttemptState::Dispatched,
                        TurnAttemptState::Dispatched => TurnAttemptState::Confirmed,
                        TurnAttemptState::Confirmed => {
                            if action == 2 {
                                TurnAttemptState::Completed
                            } else {
                                TurnAttemptState::Uncertain
                            }
                        }
                        TurnAttemptState::Completed | TurnAttemptState::Uncertain => continue,
                    };
                    let payload = json!({"kind": "transition", "state": next_state.as_str()});
                    let (updated, transcript) = store
                        .transition_attempt_and_append_transcript(&TransitionWithTranscript {
                            request_id: req_id,
                            next_state,
                            provider_turn_id: None,
                            error_message: None,
                            transcript_payload: Some(&payload),
                            now,
                        })
                        .expect("transition");
                    assert_eq!(updated.state, next_state);
                    assert!(transcript.is_some());
                    *state = next_state;
                    expected_transcript_len += 1;
                }
            }
            4 => {
                // Toggle queue_paused
                queue_paused = !queue_paused;
                store
                    .set_queue_paused("conv-1", queue_paused, now)
                    .expect("set queue paused");
            }
            5 => {
                // Retry duplicate request_id (either still queued or already dispatched)
                if let Some(queued_id) = expected_queue.front() {
                    let dup = store
                        .enqueue_message("conv-1", queued_id, "duplicate", now)
                        .expect("duplicate queued request_id must be idempotent");
                    assert_eq!(&dup.request_id, queued_id);
                } else if let Some((attempted_id, _)) = expected_attempts.last() {
                    let err = store
                        .enqueue_message("conv-1", attempted_id, "duplicate", now)
                        .expect_err("re-enqueuing already dispatched request_id must be rejected");
                    assert!(matches!(err, StoreError::InvalidInput(_)));
                }
            }
            _ => unreachable!(),
        }

        // Verify multi-table invariants through the independent WAL reader connection
        let queued = reader.list_queued_messages("conv-1").expect("read queue");
        let attempts = reader.list_turn_attempts("conv-1").expect("read attempts");
        let transcript = reader
            .list_acp_transcript("conv-1")
            .expect("read transcript");

        let queued_ids: Vec<String> = queued.iter().map(|q| q.request_id.clone()).collect();
        let expected_q_vec: Vec<String> = expected_queue.iter().cloned().collect();
        assert_eq!(
            queued_ids, expected_q_vec,
            "FIFO queue order invariant violated"
        );

        let attempt_ids: BTreeSet<&str> = attempts.iter().map(|a| a.request_id.as_str()).collect();
        for q in &queued {
            assert!(
                !attempt_ids.contains(q.request_id.as_str()),
                "torn state: request_id '{}' present in both queue and attempts",
                q.request_id
            );
        }

        assert_eq!(
            queued.len() + attempts.len(),
            next_req_id,
            "conservation invariant: queued + attempts must equal total enqueued"
        );
        assert_eq!(transcript.len(), expected_transcript_len);
        for (idx, entry) in transcript.iter().enumerate() {
            assert_eq!(
                entry.seq,
                i64::try_from(idx).expect("seq fits"),
                "transcript seq must be contiguous 0..N"
            );
        }
    }
}

#[test]
fn upgrade_completed_v1_import_restores_preferences_without_replaying_queue(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let db = dir.path().join("local-chat.db");
    let options = LegacyImportOptions::new(dir.path());
    let index = dir.path().join("local-chat-session-index.json");
    write_file(
        &index,
        r#"[{"id":"old","harness":"acp","selectedSpeedTier":"fast","queuedMessages":["first"]}]"#,
    );
    {
        let store = LocalChatStore::open(&db)?;
        import_legacy_data_dir(&store, &options)?;
    }
    {
        let conn = rusqlite::Connection::open(&db)?;
        conn.execute_batch(
            "ALTER TABLE review_discussions DROP COLUMN finding_id;
            ALTER TABLE conversations DROP COLUMN catalog_metadata_json;
            DELETE FROM migration_state WHERE stage='backfill_catalog_metadata';
            UPDATE conversations SET provider_resume_id='newer';
            DELETE FROM queued_messages;
            DROP TABLE project_checkouts;
            DROP TABLE checkout_roots;
            DROP TABLE removed_projects;
            PRAGMA user_version=1;",
        )?;
    }
    fs::remove_file(index)?;
    for _ in 0..2 {
        let store = LocalChatStore::open(&db)?;
        import_legacy_data_dir(&store, &options)?;
        let row = store.get_conversation("old")?.expect("existing row");
        assert_eq!(
            row.catalog_metadata_json,
            Some(json!({"selectedSpeedTier":"fast"}))
        );
        assert_eq!(row.provider_resume_id.as_deref(), Some("newer"));
        assert!(store.list_queued_messages("old")?.is_empty());
    }
    Ok(())
}

#[test]
fn catalog_checkout_preserves_resume_until_explicit_fresh_provider(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let db = dir.path().join("local-chat.db");
    let store = LocalChatStore::open(&db)?;
    let mut row = ConversationRecord::new("one", "claude", "now");
    row.provider_resume_id = Some("resume".into());
    store.upsert_conversation(&row)?;
    for fresh in [false, true] {
        let doc = json!({
            "version":3,
            "projects":{"p":{"chat:one":{"desired":{"metadata":{"harness":"claude","providerResumeId":null,"label":"One"}}}}},
            "sidecars":{"p/one":{"association":{"selectedWorktree":true,"worktreePath":"/wt","freshProvider":fresh}}}
        });
        store.save_catalog_document(&"a".repeat(64), &doc)?;
        let reopened = LocalChatStore::open(&db)?;
        let row = reopened.get_conversation("one")?.expect("row");
        assert_eq!(
            row.provider_resume_id.as_deref(),
            (!fresh).then_some("resume")
        );
        assert_eq!(
            row.association_json.expect("association")["worktreePath"],
            "/wt"
        );
        assert_eq!(row.catalog_metadata_json.expect("metadata")["label"], "One");
    }
    Ok(())
}

#[test]
fn moved_chat_drops_checkout_but_keeps_inferred_title_and_preferences(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let store = LocalChatStore::open(dir.path().join("local-chat.db"))?;
    let mut row = ConversationRecord::new("one", "claude", "now");
    row.title = Some("Inferred".into());
    row.catalog_metadata_json = Some(json!({"selectedModelId":"saved"}));
    row.association_json = Some(json!({"worktreePath":"/old"}));
    store.upsert_conversation(&row)?;
    store.save_catalog_document(&"a".repeat(64), &json!({
        "version":3,"projects":{"new":{"chat:one":{"desired":{"metadata":{"harness":"claude","title":null,"label":"New"}}}}},
        "sidecars":{"new/one":{"project_path":"/new","association":null}}
    }))?;
    let saved = store.get_conversation("one")?.unwrap();
    assert_eq!(saved.title.as_deref(), Some("Inferred"));
    assert_eq!(
        saved.catalog_metadata_json.unwrap()["selectedModelId"],
        "saved"
    );
    assert!(saved.association_json.is_none());
    Ok(())
}

#[test]
fn imported_turn_history_is_deleted_and_other_annotations_are_kept() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("local-chat.db");
    let store = LocalChatStore::open(&path).expect("open");
    rusqlite::Connection::open(&path)
        .expect("open beside the store")
        .execute_batch(
            "INSERT INTO conversations (id, harness, created_at, updated_at) VALUES ('c', 'claude', '', '');
             INSERT INTO annotations (conversation_id, tool_id, kind, payload_json, created_at) VALUES
                ('c', '', 'worktree_history', '{}', ''),
                ('c', '', 'worktree_origin', '{}', ''),
                ('c', '', 'worktree_retention', '{}', ''),
                ('c', 't', 'worktree_delta', '{}', ''),
                ('c', 't', 'later_kind', '{}', '');",
        )
        .expect("imported annotations");

    store.delete_retired_annotations().expect("delete");

    let kinds: Vec<_> = store
        .list_annotations("c")
        .expect("annotations")
        .into_iter()
        .map(|annotation| annotation.kind)
        .collect();
    assert_eq!(kinds, ["worktree_delta", "later_kind"]);
}
