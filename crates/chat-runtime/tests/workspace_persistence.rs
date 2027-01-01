use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;
use vertebrae_chat_runtime::store::{
    ChatWorkspaceScope, ClearChatDraftInput, ConversationRecord, LocalChatStore,
    PersistedProjectScope, PersistedWorkspacePane, SaveChatDraftInput, SaveChatWorkspaceInput,
    CURRENT_SCHEMA_VERSION,
};

fn scope(account: &str, workspace: &str) -> ChatWorkspaceScope {
    ChatWorkspaceScope {
        account_id: account.to_string(),
        workspace_id: workspace.to_string(),
    }
}

#[test]
fn fresh_launch_returns_none_while_intentionally_empty_layout_persists() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("local-chat.db");
    let store = LocalChatStore::open(&db).unwrap();
    let sc = scope("acct-1", "ws-1");

    assert_eq!(store.load_chat_workspace(&sc).unwrap(), None);
    assert!(store.load_chat_drafts(&sc).unwrap().is_empty());

    let outcome = store
        .save_chat_workspace(&SaveChatWorkspaceInput {
            account_id: sc.account_id.clone(),
            workspace_id: sc.workspace_id.clone(),
            order: vec![],
            active_id: None,
            panel_open: false,
            revision: 1,
            updated_at: "2026-12-27T06:00:00Z".to_string(),
        })
        .unwrap();
    assert!(outcome.applied);
    assert_eq!(outcome.revision, 1);

    let reopened = LocalChatStore::open(&db).unwrap();
    let loaded = reopened
        .load_chat_workspace(&sc)
        .unwrap()
        .expect("empty layout must persist");
    assert!(loaded.order.is_empty());
    assert_eq!(loaded.active_id, None);
    assert!(!loaded.panel_open);
    assert_eq!(loaded.revision, 1);
}

#[test]
fn workspace_order_selection_retarget_run_panes_and_flush_survive_reopen() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("local-chat.db");
    let sc = scope("acct-1", "ws-1");

    let run_pane = PersistedWorkspacePane::Run {
        id: "pane-run".to_string(),
        task_id: "task-1".to_string(),
        run_id: "run-1".to_string(),
        focus_thread_id: Some("thread-42".to_string()),
        scope: Some(PersistedProjectScope {
            connection_id: "acct-1".to_string(),
            project_id: "ws-1".to_string(),
        }),
    };

    {
        let store = LocalChatStore::open(&db).unwrap();
        store
            .save_chat_workspace(&SaveChatWorkspaceInput {
                account_id: sc.account_id.clone(),
                workspace_id: sc.workspace_id.clone(),
                order: vec![
                    PersistedWorkspacePane::Local {
                        id: "pane-a".to_string(),
                        session_id: "sess-a".to_string(),
                    },
                    run_pane.clone(),
                    PersistedWorkspacePane::Local {
                        id: "pane-b".to_string(),
                        session_id: "sess-b".to_string(),
                    },
                ],
                active_id: Some("pane-run".to_string()),
                panel_open: true,
                revision: 2,
                updated_at: "2026-12-27T06:01:00Z".to_string(),
            })
            .unwrap();

        // Reorder and retarget pane-a to sess-c.
        store
            .save_chat_workspace(&SaveChatWorkspaceInput {
                account_id: sc.account_id.clone(),
                workspace_id: sc.workspace_id.clone(),
                order: vec![
                    PersistedWorkspacePane::Local {
                        id: "pane-b".to_string(),
                        session_id: "sess-b".to_string(),
                    },
                    PersistedWorkspacePane::Local {
                        id: "pane-a".to_string(),
                        session_id: "sess-c".to_string(),
                    },
                    run_pane.clone(),
                ],
                active_id: Some("pane-a".to_string()),
                panel_open: true,
                revision: 3,
                updated_at: "2026-12-27T06:02:00Z".to_string(),
            })
            .unwrap();

        // Late out-of-order write at revision 2 must not overwrite revision 3.
        let stale = store
            .save_chat_workspace(&SaveChatWorkspaceInput {
                account_id: sc.account_id.clone(),
                workspace_id: sc.workspace_id.clone(),
                order: vec![],
                active_id: None,
                panel_open: false,
                revision: 2,
                updated_at: "2026-12-27T06:01:30Z".to_string(),
            })
            .unwrap();
        assert!(!stale.applied);
        assert_eq!(stale.revision, 3);

        store.flush_chat_persistence().unwrap();
    }

    let reopened = LocalChatStore::open(&db).unwrap();
    let loaded = reopened.load_chat_workspace(&sc).unwrap().unwrap();
    assert_eq!(loaded.revision, 3);
    assert_eq!(loaded.active_id.as_deref(), Some("pane-a"));
    assert!(loaded.panel_open);
    assert_eq!(
        loaded.order,
        vec![
            PersistedWorkspacePane::Local {
                id: "pane-b".to_string(),
                session_id: "sess-b".to_string(),
            },
            PersistedWorkspacePane::Local {
                id: "pane-a".to_string(),
                session_id: "sess-c".to_string(),
            },
            run_pane,
        ]
    );
}

#[test]
fn account_and_workspace_isolation_and_draft_tombstone_fence() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("local-chat.db");
    let store = LocalChatStore::open(&db).unwrap();

    let a1 = scope("acct-a", "ws-1");
    let a2 = scope("acct-a", "ws-2");
    let b1 = scope("acct-b", "ws-1");

    store
        .save_chat_draft(&SaveChatDraftInput {
            account_id: a1.account_id.clone(),
            workspace_id: a1.workspace_id.clone(),
            conversation_id: "conv-1".to_string(),
            text: "draft in a1".to_string(),
            attachments: vec![json!({
                "kind": "pending_comment",
                "scopeId": "conv-1:",
                "comment": { "kind": "text", "id": "c1", "body": "note" }
            })],
            revision: 2,
            updated_at: "2026-12-27T06:00:00Z".to_string(),
        })
        .unwrap();

    store
        .save_chat_draft(&SaveChatDraftInput {
            account_id: a2.account_id.clone(),
            workspace_id: a2.workspace_id.clone(),
            conversation_id: "conv-1".to_string(),
            text: "draft in a2".to_string(),
            attachments: vec![],
            revision: 1,
            updated_at: "2026-12-27T06:00:00Z".to_string(),
        })
        .unwrap();

    assert!(store.load_chat_drafts(&b1).unwrap().is_empty());
    assert_eq!(store.load_chat_drafts(&a1).unwrap()[0].text, "draft in a1");
    assert_eq!(store.load_chat_drafts(&a2).unwrap()[0].text, "draft in a2");

    // Clear draft in a1 with tombstone at revision 3.
    let cleared = store
        .clear_chat_draft(&ClearChatDraftInput {
            account_id: a1.account_id.clone(),
            workspace_id: a1.workspace_id.clone(),
            conversation_id: "conv-1".to_string(),
            revision: 3,
            updated_at: "2026-12-27T06:01:00Z".to_string(),
        })
        .unwrap();
    assert!(cleared.applied);
    assert!(store.load_chat_drafts(&a1).unwrap().is_empty());
    assert_eq!(
        store.load_chat_draft_revisions(&a1).unwrap().get("conv-1"),
        Some(&3)
    );

    // Late autosave at revision 2 cannot resurrect the cleared draft.
    let late = store
        .save_chat_draft(&SaveChatDraftInput {
            account_id: a1.account_id.clone(),
            workspace_id: a1.workspace_id.clone(),
            conversation_id: "conv-1".to_string(),
            text: "zombie".to_string(),
            attachments: vec![],
            revision: 2,
            updated_at: "2026-12-27T06:00:30Z".to_string(),
        })
        .unwrap();
    assert!(!late.applied);
    assert!(store.load_chat_drafts(&a1).unwrap().is_empty());
    assert_eq!(store.load_chat_drafts(&a2).unwrap()[0].text, "draft in a2");
}

#[test]
fn migration_v2_to_v3_preserves_existing_data_and_corrupt_attachments_degrade() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("local-chat.db");
    {
        let store = LocalChatStore::open(&db).unwrap();
        let row = ConversationRecord::new("conv-existing", "claude", "2026-12-27T05:00:00Z");
        store.upsert_conversation(&row).unwrap();
    }
    // Simulate a pre-v3 database by dropping the v3 tables and rolling back user_version.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "DROP TABLE IF EXISTS chat_workspace_panes;
             DROP TABLE IF EXISTS chat_workspace_state;
             DROP TABLE IF EXISTS chat_composer_drafts;
             ALTER TABLE review_discussions DROP COLUMN finding_id;
             DROP TABLE project_checkouts;
             DROP TABLE checkout_roots;
             DROP TABLE removed_projects;
             PRAGMA user_version = 2;",
        )
        .unwrap();
    }

    let store = LocalChatStore::open(&db).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert!(store.get_conversation("conv-existing").unwrap().is_some());

    // Inject corrupt attachments_json and verify draft text survives.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO chat_composer_drafts
                (account_id, workspace_id, conversation_id, text, attachments_json, revision, updated_at)
             VALUES ('acct', 'ws', 'conv-existing', 'keep my text', '{not valid json', 1, '2026-12-27T06:00:00Z')",
            [],
        )
        .unwrap();
    }

    let drafts = store.load_chat_drafts(&scope("acct", "ws")).unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].text, "keep my text");
    assert!(drafts[0].attachments.is_empty());
}

#[test]
fn fallback_selection_and_validation_rules() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("local-chat.db");
    let store = LocalChatStore::open(&db).unwrap();

    // Reject duplicate pane ids.
    let err = store.save_chat_workspace(&SaveChatWorkspaceInput {
        account_id: "acct".to_string(),
        workspace_id: "ws".to_string(),
        order: vec![
            PersistedWorkspacePane::Local {
                id: "dup".to_string(),
                session_id: "s1".to_string(),
            },
            PersistedWorkspacePane::Local {
                id: "dup".to_string(),
                session_id: "s2".to_string(),
            },
        ],
        active_id: Some("dup".to_string()),
        panel_open: true,
        revision: 1,
        updated_at: "2026-12-27T06:00:00Z".to_string(),
    });
    assert!(err.is_err());

    // Unknown active_id falls back to first pane.
    let saved = store
        .save_chat_workspace(&SaveChatWorkspaceInput {
            account_id: "acct".to_string(),
            workspace_id: "ws".to_string(),
            order: vec![PersistedWorkspacePane::Local {
                id: "first".to_string(),
                session_id: "s1".to_string(),
            }],
            active_id: Some("missing-pane".to_string()),
            panel_open: true,
            revision: 1,
            updated_at: "2026-12-27T06:00:00Z".to_string(),
        })
        .unwrap();
    assert!(saved.applied);
    let loaded = store
        .load_chat_workspace(&scope("acct", "ws"))
        .unwrap()
        .unwrap();
    assert_eq!(loaded.active_id.as_deref(), Some("first"));
}
