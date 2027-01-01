//! Headless integration tests for decoupled `chat-runtime` subscribers.
//!
//! Proves with zero React/Tauri mounted:
//! 1. Multi-turn gate chat against a live conversation actor (including gate
//!    rejection -> new `execution_id` refresh via `RefreshGate` and
//!    `SetRecordingWorktree` delivery), background title inference, worktree
//!    delta recording, and canonical catalog state updates.
//! 2. Stale gate submission is blocked once the workflow execution advances or
//!    Sacrum authorization cannot be confirmed, without clobbering active/refreshed
//!    gate state.
//! 3. Non-completed `FileChange` events are ignored by `WorktreeAssociationSubscriber`.
//! 4. Provider-emitted `LocalChatEvent::Title` resolves `backend_session_id` to
//!    `conversation_id` and respects `manual_title`.

#![allow(
    clippy::too_many_lines,
    clippy::unwrap_used,
    clippy::large_enum_variant
)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};
use tempfile::TempDir;

use vertebrae_chat_runtime::store::{ConversationRecord, LocalChatStore};
use vertebrae_chat_runtime::{
    CatalogEntityKind, CatalogSyncEngine, ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeEvent,
    ChatRuntimeSnapshot, ChatRuntimeSnapshotQuery, ConversationAssociation,
    CreateLocalChatSessionInput, GateAuthority, GateAuthorityCheck, GateBlockReason,
    GateSyncStatus, GateSyncSubscriber, HarnessCreateSessionInput, HeadlessSubscribers,
    InProcessChatRuntimeClient, InferLocalChatSessionTitleInput, InferLocalChatSessionTitleOutput,
    LocalChatEvent, LocalChatFileChange, LocalChatFileChangeEvent, LocalChatGateBinding,
    LocalChatGateRevision, LocalChatHarness, LocalChatHarnessInfo, LocalChatHarnessKind,
    LocalChatRuntime, LocalChatSessionError, LocalChatSessionInitEvent, LocalChatSessionManager,
    LocalChatSessionTitleEvent, LocalChatTextEvent, LocalChatTurnSettings,
    TitleInferenceSubscriber, TitleInferrer, TitlePromptContext, WorktreeAssociationSubscriber,
};

struct FakeHarness {
    kind: LocalChatHarnessKind,
    sessions: Mutex<HashMap<String, LocalChatRuntime>>,
}

impl FakeHarness {
    fn new(kind: LocalChatHarnessKind) -> Self {
        Self {
            kind,
            sessions: Mutex::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl LocalChatHarness for FakeHarness {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: format!("Fake {:?}", self.kind),
            available: true,
            unavailable_reason: None,
            default_model_id: None,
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
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if sessions.contains_key(&input.backend_session_id) {
            return Err(LocalChatSessionError::SessionExists(
                input.backend_session_id,
            ));
        }
        runtime
            .event_sink()
            .emit(LocalChatEvent::Init(LocalChatSessionInitEvent {
                backend_session_id: input.backend_session_id.clone(),
                harness: self.kind,
                provider_resume_id: input.provider_resume_id,
                model: "fake-model".into(),
                tools: Vec::new(),
                speed_tier_status: None,
            }));
        sessions.insert(input.backend_session_id, runtime);
        Ok(())
    }

    async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let runtime = sessions
            .get(backend_session_id)
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        runtime
            .event_sink()
            .emit(LocalChatEvent::Text(LocalChatTextEvent {
                backend_session_id: backend_session_id.to_owned(),
                harness: self.kind,
                turn_id: Some("turn-1".into()),
                thread_id: None,
                is_root: true,
                text: format!("echo:{content}"),
                is_partial: false,
                completion_status: None,
                parent_tool_use_id: None,
                item_id: None,
            }));
        Ok(())
    }

    async fn interrupt_turn(
        &self,
        _backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = sessions
            .remove(backend_session_id)
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.into()))?;
        Ok(())
    }

    async fn has_session(&self, backend_session_id: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(backend_session_id)
    }
}

#[derive(Debug, Clone)]
enum MockAuthorityMode {
    Waiting(LocalChatGateBinding),
    Advanced {
        current_execution_id: Option<String>,
        run_status: String,
    },
    Unreachable(String),
}

struct MockGateAuthority {
    mode: Mutex<MockAuthorityMode>,
}

impl MockGateAuthority {
    fn new(initial: LocalChatGateBinding) -> Self {
        Self {
            mode: Mutex::new(MockAuthorityMode::Waiting(initial)),
        }
    }

    fn set_mode(&self, mode: MockAuthorityMode) {
        *self.mode.lock().unwrap() = mode;
    }
}

#[async_trait]
impl GateAuthority for MockGateAuthority {
    async fn fetch_waiting_gate(
        &self,
        _project_id: &str,
        _task_run_id: &str,
        _step_id: Option<&str>,
    ) -> Result<Option<LocalChatGateBinding>, String> {
        match self.mode.lock().unwrap().clone() {
            MockAuthorityMode::Waiting(binding) => Ok(Some(binding)),
            MockAuthorityMode::Advanced { .. } => Ok(None),
            MockAuthorityMode::Unreachable(err) => Err(err),
        }
    }

    async fn verify_execution_waiting(
        &self,
        _project_id: &str,
        _task_run_id: &str,
        execution_id: &str,
    ) -> Result<GateAuthorityCheck, String> {
        match self.mode.lock().unwrap().clone() {
            MockAuthorityMode::Waiting(binding) => {
                if binding.execution_id == execution_id {
                    Ok(GateAuthorityCheck::Waiting(Box::new(binding)))
                } else {
                    Ok(GateAuthorityCheck::Advanced {
                        current_execution_id: Some(binding.execution_id),
                        run_status: "waiting_next_execution".to_owned(),
                    })
                }
            }
            MockAuthorityMode::Advanced {
                current_execution_id,
                run_status,
            } => Ok(GateAuthorityCheck::Advanced {
                current_execution_id,
                run_status,
            }),
            MockAuthorityMode::Unreachable(err) => Err(err),
        }
    }
}

struct StubTitleInferrer;

#[async_trait]
impl TitleInferrer for StubTitleInferrer {
    async fn infer_title(
        &self,
        input: InferLocalChatSessionTitleInput,
    ) -> Result<InferLocalChatSessionTitleOutput, String> {
        let first = input
            .initial_prompts
            .first()
            .cloned()
            .unwrap_or_else(|| "Gate review".to_owned());
        Ok(InferLocalChatSessionTitleOutput {
            title: Some(format!(
                "Gate: {}",
                first.chars().take(28).collect::<String>()
            )),
            confidence: 0.91,
            sufficient_signal: true,
        })
    }
}

fn gate_binding(execution_id: &str, attempt: u32) -> LocalChatGateBinding {
    LocalChatGateBinding {
        project_id: Some("proj-1".to_owned()),
        task_run_id: "run-1".to_owned(),
        step_id: None,
        step_name: "HumanApproval".to_owned(),
        execution_id: execution_id.to_owned(),
        artifact: "approval_decision".to_owned(),
        role: Some("reviewer".to_owned()),
        question: Some("Approve the deployment plan?".to_owned()),
        output_schema: Some(json!({ "type": "object" })),
        revision: if attempt > 1 {
            Some(LocalChatGateRevision {
                attempt,
                verdict: Some(json!({ "rejected": true, "reason": "Missing rollback steps" })),
            })
        } else {
            None
        },
        draftable: Some(true),
        draft: None,
    }
}

#[tokio::test]
async fn headless_multi_turn_gate_chat_refresh_title_worktree_deltas_and_catalog() {
    let dir = TempDir::new().unwrap();
    let worktree_path = dir.path().display().to_string();
    let store = Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).unwrap());
    let conv_id = "conv-gate-1";
    let backend_id = "backend-gate-1";

    // Seed conversation record in SQLite WAL store so annotations can attach.
    let mut record = ConversationRecord::new(conv_id, "claude", "2026-12-23T00:00:00Z");
    record.working_dir = Some(worktree_path.clone());
    store.upsert_conversation(&record).unwrap();

    let catalog = Arc::new(CatalogSyncEngine::new(Arc::clone(&store)));
    let harness = Arc::new(FakeHarness::new(LocalChatHarnessKind::Claude));
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(vec![harness]));
    let client = InProcessChatRuntimeClient::new(Arc::clone(&manager));

    let initial_gate = gate_binding("exec-1", 1);
    let authority = Arc::new(MockGateAuthority::new(initial_gate.clone()));
    let gate_sync = Arc::new(GateSyncSubscriber::new(
        authority.clone(),
        Some(Arc::clone(&catalog)),
    ));
    let title_sync = Arc::new(TitleInferenceSubscriber::new(
        Arc::new(StubTitleInferrer),
        Some(Arc::clone(&catalog)),
        Some(client.event_sink()),
    ));
    let worktree_sync = Arc::new(WorktreeAssociationSubscriber::new(
        Some(Arc::clone(&store)),
        Some(Arc::clone(&catalog)),
    ));
    let subscribers = HeadlessSubscribers::new(
        Arc::clone(&gate_sync),
        Arc::clone(&title_sync),
        Arc::clone(&worktree_sync),
    );

    // Attach subscribers to the runtime's internal event stream (zero React/Tauri).
    let mut external_rx = client.subscribe_events();
    let loop_handle = subscribers.spawn_event_loop(client.subscribe_events());

    // 1. Create a live conversation actor through ChatRuntimeCommand::CreateSession.
    client
        .send_command(ChatRuntimeCommand::CreateSession(
            CreateLocalChatSessionInput {
                backend_session_id: backend_id.to_owned(),
                chat_session_id: conv_id.to_owned(),
                harness: LocalChatHarnessKind::Claude,
                provider_id: None,
                project_id: Some("proj-1".to_owned()),
                working_dir: Some(worktree_path.clone()),
                recording_worktree: None,
                recording_branch: None,
                provider_resume_id: None,
                model_id: None,
                permission_mode: None,
                reasoning_effort: None,
                personality: None,
                speed_tier: None,
                initial_prompt: None,
                gate: Some(initial_gate.clone()),
                review: None,
                edit: false,
                discussion: false,
            },
        ))
        .await
        .expect("create live gate session");

    // Register gate chat & update association against the live runtime client.
    gate_sync.register_gate_chat(conv_id, Some(backend_id.to_owned()), initial_gate);
    worktree_sync
        .update_association(
            ConversationAssociation {
                conversation_id: conv_id.to_owned(),
                project_id: "proj-1".to_owned(),
                backend_session_id: Some(backend_id.to_owned()),
                ticket_id: Some("8c73251a".to_owned()),
                worktree_path: Some(worktree_path.clone()),
                intended_branch: Some("vertebrae-8c73251a".to_owned()),
            },
            Some(&client),
        )
        .await;

    // 2. Turn 1: send message to live actor + trigger background title inference.
    let turn1_prompt = "Review deployment plan and rollback steps";
    client
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id: backend_id.to_owned(),
            content: turn1_prompt.to_owned(),
            settings: LocalChatTurnSettings::default(),
        })
        .await
        .expect("send turn 1 message");

    // A gate kickoff must neither replace the gate label nor consume a
    // prompt slot before the first visible user message.
    let hidden = title_sync
        .on_user_prompt(TitlePromptContext {
            conversation_id: conv_id,
            backend_session_id: backend_id,
            project_id: "proj-1",
            harness: LocalChatHarnessKind::Claude,
            working_dir: Some(worktree_path.clone()),
            prompt: "  <vertebrae-hidden-turn>\nResolve the gate\n</vertebrae-hidden-turn>",
        })
        .await
        .unwrap();
    assert_eq!(hidden, None);
    assert_eq!(title_sync.title(conv_id), None);

    let inferred = title_sync
        .on_user_prompt(TitlePromptContext {
            conversation_id: conv_id,
            backend_session_id: backend_id,
            project_id: "proj-1",
            harness: LocalChatHarnessKind::Claude,
            working_dir: Some(worktree_path.clone()),
            prompt: turn1_prompt,
        })
        .await
        .unwrap();
    assert_eq!(
        inferred.as_deref(),
        Some("Gate: Review deployment plan and r")
    );

    // Verify Title event was broadcast on the runtime stream.
    let received_title_event = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let Ok(ChatRuntimeEvent::LocalChat(LocalChatEvent::Title(ev))) =
                external_rx.recv().await
            {
                return ev;
            }
        }
    })
    .await
    .expect("expected Title event on runtime stream");
    assert_eq!(received_title_event.backend_session_id, backend_id);

    // 3. Turn 1 edits files -> runtime emits FileChange -> worktree subscriber records delta.
    client
        .event_sink()
        .emit(LocalChatEvent::FileChange(LocalChatFileChangeEvent {
            backend_session_id: backend_id.to_owned(),
            harness: LocalChatHarnessKind::Claude,
            turn_id: Some("turn-1".to_owned()),
            thread_id: None,
            is_root: true,
            tool_id: "tool-edit-1".to_owned(),
            status: "completed".to_owned(),
            changes: vec![LocalChatFileChange {
                path: "deploy/rollback.md".to_owned(),
                kind: "modified".to_owned(),
                diff: Some("+Add rollback verification".to_owned()),
            }],
            parent_tool_use_id: None,
        }));

    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while worktree_sync.recorded_deltas(conv_id).is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the subscriber records the delta");
    let deltas = worktree_sync.recorded_deltas(conv_id);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].changed_files, vec!["deploy/rollback.md"]);

    // 4. Turn 2: Gate is rejected in Sacrum and loops back to a new execution_id (`exec-2`, attempt 2).
    let revised_gate = gate_binding("exec-2", 2);
    authority.set_mode(MockAuthorityMode::Waiting(revised_gate.clone()));
    let outcomes = gate_sync.sync_run("run-1", Some(&client)).await;
    assert_eq!(outcomes.len(), 1);
    assert_eq!(
        outcomes[0].status,
        GateSyncStatus::Refreshed {
            previous_execution_id: "exec-1".to_owned(),
            current_execution_id: "exec-2".to_owned(),
            attempt: 2,
        }
    );
    assert_eq!(gate_sync.binding(conv_id).unwrap().execution_id, "exec-2");

    // Verify RefreshGate and SetRecordingWorktree reached the live conversation actor.
    let ChatRuntimeSnapshot::Conversation(Some(snap)) = client
        .query_snapshot(ChatRuntimeSnapshotQuery::Conversation {
            backend_session_id: backend_id.to_owned(),
        })
        .await
        .expect("query live conversation snapshot")
    else {
        panic!("expected live conversation snapshot");
    };
    assert_eq!(
        snap.gate.as_ref().map(|g| g.execution_id.as_str()),
        Some("exec-2")
    );
    assert_eq!(snap.recording_worktree.as_deref(), Some(dir.path()));

    // Drive turn 2 on the live actor after gate refresh.
    client
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id: backend_id.to_owned(),
            content: "Added rollback verification steps".to_owned(),
            settings: LocalChatTurnSettings::default(),
        })
        .await
        .expect("send turn 2 message");

    // Stale submission against exec-1 must be rejected WITHOUT corrupting exec-2 state.
    let stale_err = gate_sync
        .authorize_gate_submission(conv_id, "exec-1")
        .await
        .expect_err("stale exec-1 submission must be rejected");
    assert_eq!(
        stale_err,
        GateBlockReason::ExecutionAdvanced {
            expected_execution_id: "exec-1".to_owned(),
            current_execution_id: Some("exec-2".to_owned()),
            run_status: "superseded".to_owned(),
        }
    );
    assert_eq!(
        gate_sync.status(conv_id),
        Some(GateSyncStatus::Refreshed {
            previous_execution_id: "exec-1".to_owned(),
            current_execution_id: "exec-2".to_owned(),
            attempt: 2,
        })
    );

    // Authorizing submission against the refreshed execution_id still succeeds.
    let authorized = gate_sync
        .authorize_gate_submission(conv_id, "exec-2")
        .await
        .expect("refreshed execution should be authorized");
    assert_eq!(authorized.execution_id, "exec-2");

    // 5. Verify canonical CatalogSyncEngine contract: exactly 1 Chat record keyed by conv_id.
    let project_records = catalog.list_project_records("proj-1");
    assert_eq!(project_records.len(), 1);
    let chat_record = &project_records[0];
    assert_eq!(chat_record.kind, CatalogEntityKind::Chat);
    assert_eq!(chat_record.entity_key, conv_id);
    let payload: Value = serde_json::from_str(&chat_record.payload_json).unwrap();
    assert_eq!(payload["conversation_id"], conv_id);
    assert_eq!(payload["gate"]["execution_id"], "exec-2");
    assert_eq!(payload["title"], "Gate: Review deployment plan and r");
    assert_eq!(payload["ticket_id"], "8c73251a");
    assert_eq!(payload["worktree_path"], worktree_path);
    assert_eq!(payload["worktree_delta_count"], 1);

    // Deleting the chat tombstones the single canonical record with zero orphans.
    catalog
        .delete_chat_with_threads("proj-1", conv_id, "2026-12-23T01:00:00Z")
        .unwrap();
    assert!(catalog.list_project_records("proj-1").is_empty());

    // Verify worktree delta annotation was persisted to SQLite WAL store.
    let annotations = store.list_annotations(conv_id).unwrap();
    assert_eq!(annotations.len(), 1);
    assert_eq!(annotations[0].kind, "worktree_delta");

    loop_handle.abort();
}

#[tokio::test]
async fn gate_chat_blocks_stale_submission_when_execution_advances_or_sacrum_unreachable() {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).unwrap());
    let catalog = Arc::new(CatalogSyncEngine::new(store));

    let initial_gate = gate_binding("exec-1", 1);
    let authority = Arc::new(MockGateAuthority::new(initial_gate.clone()));
    let gate_sync = GateSyncSubscriber::new(authority.clone(), Some(catalog));

    let conv_id = "conv-stale-gate";
    gate_sync.register_gate_chat(conv_id, None, initial_gate);

    // Case A: Workflow advances past exec-1 (no longer waiting at exec-1).
    authority.set_mode(MockAuthorityMode::Advanced {
        current_execution_id: Some("exec-next-step".to_owned()),
        run_status: "running".to_owned(),
    });

    let err = gate_sync
        .authorize_gate_submission(conv_id, "exec-1")
        .await
        .expect_err("stale gate submission must be blocked when execution advances");
    assert_eq!(
        err,
        GateBlockReason::ExecutionAdvanced {
            expected_execution_id: "exec-1".to_owned(),
            current_execution_id: Some("exec-next-step".to_owned()),
            run_status: "running".to_owned(),
        }
    );
    assert!(matches!(
        gate_sync.status(conv_id),
        Some(GateSyncStatus::Blocked {
            reason: GateBlockReason::ExecutionAdvanced { .. },
            ..
        })
    ));

    // Case B: Sacrum authorization cannot be confirmed (network/server unreachable).
    authority.set_mode(MockAuthorityMode::Unreachable(
        "connection refused".to_owned(),
    ));

    let err = gate_sync
        .authorize_gate_submission(conv_id, "exec-1")
        .await
        .expect_err("gate submission must be blocked when Sacrum is unreachable");
    assert_eq!(
        err,
        GateBlockReason::AuthorityUnreachable {
            error: "connection refused".to_owned(),
        }
    );
    assert!(matches!(
        gate_sync.status(conv_id),
        Some(GateSyncStatus::Blocked {
            reason: GateBlockReason::AuthorityUnreachable { .. },
            ..
        })
    ));
}

#[tokio::test]
async fn worktree_subscriber_only_records_completed_file_change_events() {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).unwrap());
    let conv_id = "conv-fc-1";
    let backend_id = "backend-fc-1";

    let record = ConversationRecord::new(conv_id, "claude", "2026-12-23T00:00:00Z");
    store.upsert_conversation(&record).unwrap();

    let catalog = Arc::new(CatalogSyncEngine::new(Arc::clone(&store)));
    let worktree_sync =
        WorktreeAssociationSubscriber::new(Some(Arc::clone(&store)), Some(Arc::clone(&catalog)));
    worktree_sync
        .update_association(
            ConversationAssociation {
                conversation_id: conv_id.to_owned(),
                project_id: "proj-1".to_owned(),
                backend_session_id: Some(backend_id.to_owned()),
                ticket_id: None,
                worktree_path: Some(dir.path().display().to_string()),
                intended_branch: None,
            },
            None,
        )
        .await;

    for (idx, status) in ["started", "failed", "declined", "cancelled", "completed"]
        .iter()
        .enumerate()
    {
        worktree_sync.handle_runtime_event(&ChatRuntimeEvent::LocalChat(
            LocalChatEvent::FileChange(LocalChatFileChangeEvent {
                backend_session_id: backend_id.to_owned(),
                harness: LocalChatHarnessKind::Claude,
                turn_id: Some("turn-1".to_owned()),
                thread_id: None,
                is_root: true,
                tool_id: format!("tool-{idx}-{status}"),
                status: (*status).to_owned(),
                changes: vec![LocalChatFileChange {
                    path: format!("src/{status}.rs"),
                    kind: "modified".to_owned(),
                    diff: None,
                }],
                parent_tool_use_id: None,
            }),
        ));
    }

    let deltas = worktree_sync.recorded_deltas(conv_id);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].tool_id, "tool-4-completed");
    assert_eq!(deltas[0].changed_files, vec!["src/completed.rs"]);

    let annotations = store.list_annotations(conv_id).unwrap();
    assert_eq!(annotations.len(), 1);
    assert_eq!(annotations[0].tool_id, "tool-4-completed");
}

#[test]
fn title_subscriber_maps_backend_session_id_and_respects_manual_title() {
    let title_sync = TitleInferenceSubscriber::new(Arc::new(StubTitleInferrer), None, None);
    let conv_id = "conv-title-1";
    let backend_id = "backend-title-1";
    title_sync.register_backend_session(backend_id, conv_id);

    // Provider-emitted Title event updates conv_id when unlocked.
    title_sync.handle_runtime_event(&ChatRuntimeEvent::LocalChat(LocalChatEvent::Title(
        LocalChatSessionTitleEvent {
            backend_session_id: backend_id.to_owned(),
            harness: LocalChatHarnessKind::Claude,
            title: "Provider Generated Title".to_owned(),
        },
    )));
    assert_eq!(
        title_sync.title(conv_id).as_deref(),
        Some("Provider Generated Title")
    );
    assert_eq!(title_sync.title(backend_id), None);

    // Once a manual title is set, subsequent provider Title events are ignored.
    title_sync.set_manual_title(conv_id, "User Manual Title".to_owned());
    title_sync.handle_runtime_event(&ChatRuntimeEvent::LocalChat(LocalChatEvent::Title(
        LocalChatSessionTitleEvent {
            backend_session_id: backend_id.to_owned(),
            harness: LocalChatHarnessKind::Claude,
            title: "Overwriting Provider Title".to_owned(),
        },
    )));
    assert_eq!(
        title_sync.title(conv_id).as_deref(),
        Some("User Manual Title")
    );
}
