//! Integration tests for `ChatIntelligenceSubscriber` wired to
//! `crates/chat-runtime`'s event stream and `LocalChatStore` without Tauri/GUI.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{broadcast, Notify};
use vertebrae_chat_intelligence::association::{
    AssociationInput, AssociationResult, AssociationSelection,
};
use vertebrae_chat_intelligence::attention::{self, Judgement, TurnAttention};
use vertebrae_chat_intelligence::state_machine::{ClassifierPhase, CommitSource};
use vertebrae_chat_intelligence::subscriber::{
    ChatIntelligenceSubscriber, IntelligenceBackend, IntelligenceConfig, ManualAssociationOverride,
};
use vertebrae_chat_intelligence::tool_activity::{digest, Classification};
use vertebrae_chat_intelligence::IntelligenceError;
use vertebrae_chat_runtime::{
    store::LocalChatStore, ChatRuntimeEvent, LocalChatEvent, LocalChatHarnessKind,
    LocalChatSessionEndEvent, LocalChatTextEvent, LocalChatToolCallEvent,
    LocalChatTurnStartedEvent,
};

/// Waits until every classification task has ended. Each one holds the
/// subscriber, so nothing can be written once the test holds the only reference.
async fn tasks_ended(subscriber: &Arc<ChatIntelligenceSubscriber>) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while Arc::strong_count(subscriber) > 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("a classification task outlived its session");
}

struct FakeBackend {
    gate: Option<Arc<Notify>>,
    in_flight: AtomicUsize,
    max_observed_in_flight: AtomicUsize,
}

impl FakeBackend {
    fn immediate() -> Self {
        Self {
            gate: None,
            in_flight: AtomicUsize::new(0),
            max_observed_in_flight: AtomicUsize::new(0),
        }
    }

    fn gated(gate: Arc<Notify>) -> Self {
        Self {
            gate: Some(gate),
            in_flight: AtomicUsize::new(0),
            max_observed_in_flight: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl IntelligenceBackend for FakeBackend {
    async fn classify_attention(
        &self,
        turn_key: &str,
        message: &str,
        _persisted: &[Classification],
    ) -> Result<Judgement, IntelligenceError> {
        let current = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_observed_in_flight
            .fetch_max(current, Ordering::SeqCst);
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        self.in_flight.fetch_sub(1, Ordering::SeqCst);

        let needs_user = message.trim_end().ends_with('?');
        let attention = if needs_user {
            TurnAttention::NeedsYou
        } else {
            TurnAttention::YourTurn
        };
        Ok(Judgement {
            attention,
            store: Some(Classification {
                tool_id: attention::turn_id(turn_key),
                input_hash: digest(message.as_bytes()),
                classifier_fingerprint: "test-fp".to_owned(),
                labels: if needs_user {
                    vec![attention::NEEDS_USER_LABEL.to_owned()]
                } else {
                    vec![]
                },
            }),
        })
    }

    async fn classify_tool_operations(
        &self,
        commands: Vec<String>,
        _persisted: &[Classification],
    ) -> Result<(Vec<Vec<String>>, Vec<Classification>), IntelligenceError> {
        let mut labels_out = Vec::with_capacity(commands.len());
        let mut additions = Vec::with_capacity(commands.len());
        for cmd in commands {
            let hash = digest(cmd.as_bytes());
            let labels = vec!["checks".to_owned()];
            labels_out.push(labels.clone());
            additions.push(Classification {
                tool_id: hash.clone(),
                input_hash: hash,
                classifier_fingerprint: "test-fp".to_owned(),
                labels,
            });
        }
        Ok((labels_out, additions))
    }

    async fn resolve_association(
        &self,
        _input: AssociationInput,
    ) -> Result<AssociationResult, IntelligenceError> {
        Ok(AssociationResult {
            selection: AssociationSelection::Keep,
            worktree: None,
            worktrees: vec![],
            create_worktree: false,
            create_ticket: false,
            diagnostic: None,
        })
    }
}

fn turn_started(session_id: &str, turn_id: &str) -> ChatRuntimeEvent {
    ChatRuntimeEvent::LocalChat(LocalChatEvent::TurnStarted(LocalChatTurnStartedEvent {
        backend_session_id: session_id.to_owned(),
        harness: LocalChatHarnessKind::Claude,
        turn_id: turn_id.to_owned(),
        thread_id: None,
        is_root: true,
    }))
}

fn text_event(session_id: &str, turn_id: &str, text: &str) -> ChatRuntimeEvent {
    ChatRuntimeEvent::LocalChat(LocalChatEvent::Text(LocalChatTextEvent {
        backend_session_id: session_id.to_owned(),
        harness: LocalChatHarnessKind::Claude,
        turn_id: Some(turn_id.to_owned()),
        thread_id: None,
        is_root: true,
        text: text.to_owned(),
        is_partial: false,
        completion_status: None,
        parent_tool_use_id: None,
        item_id: None,
    }))
}

fn tool_call(session_id: &str, turn_id: &str, cmd: &str) -> ChatRuntimeEvent {
    ChatRuntimeEvent::LocalChat(LocalChatEvent::ToolCall(LocalChatToolCallEvent {
        backend_session_id: session_id.to_owned(),
        harness: LocalChatHarnessKind::Claude,
        turn_id: Some(turn_id.to_owned()),
        thread_id: None,
        is_root: true,
        tool_id: format!("tool-{turn_id}"),
        tool_name: "Bash".to_owned(),
        summary: None,
        input: serde_json::json!({ "command": cmd }).to_string(),
        parent_tool_use_id: None,
    }))
}

fn turn_end(session_id: &str, turn_id: &str, result: &str) -> ChatRuntimeEvent {
    ChatRuntimeEvent::LocalChat(LocalChatEvent::End(LocalChatSessionEndEvent {
        backend_session_id: session_id.to_owned(),
        harness: LocalChatHarnessKind::Claude,
        turn_id: turn_id.to_owned(),
        thread_id: None,
        is_root: true,
        duration_ms: 10,
        cost_usd: 0.0,
        num_turns: 1,
        result: result.to_owned(),
        is_error: false,
        context_tokens: 100,
        context_window: 1000,
        item_id: None,
        completion_status: None,
    }))
}

#[tokio::test]
async fn daemon_subscriber_persists_attention_and_tool_classifications_without_gui() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).expect("store"));
    let backend = Arc::new(FakeBackend::immediate());
    let subscriber = Arc::new(ChatIntelligenceSubscriber::new(
        Arc::clone(&store),
        backend,
        IntelligenceConfig {
            max_in_flight: 2,
            debounce: Duration::ZERO,
            max_persisted_classifications: 128,
        },
    ));

    let (tx, rx) = broadcast::channel(64);
    let handle = subscriber.spawn_event_loop(rx);

    let _ = tx.send(turn_started("sess-1", "turn-1"));
    let _ = tx.send(tool_call("sess-1", "turn-1", "forge test"));
    let _ = tx.send(text_event("sess-1", "turn-1", "Should I deploy now?"));
    let _ = tx.send(turn_end("sess-1", "turn-1", "Should I deploy now?"));

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if subscriber
                .session_state("sess-1")
                .is_some_and(|s| s.phase == ClassifierPhase::Committed)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("subscriber should commit turn classification");

    let persisted = subscriber.persisted_classifications("sess-1");
    assert_eq!(persisted.len(), 2);
    assert!(persisted
        .iter()
        .any(|c| c.tool_id == attention::turn_id("turn-1") && c.labels == vec!["needs_user"]));
    assert!(persisted
        .iter()
        .any(|c| c.input_hash == digest(b"forge test") && c.labels == vec!["checks"]));

    drop(tx);
    let _ = handle.await;
}

#[tokio::test]
async fn slow_turn_is_rejected_after_manual_override_and_after_session_close() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).expect("store"));
    let gate = Arc::new(Notify::new());
    let backend = Arc::new(FakeBackend::gated(Arc::clone(&gate)));
    let subscriber = Arc::new(ChatIntelligenceSubscriber::new(
        Arc::clone(&store),
        Arc::clone(&backend) as Arc<dyn IntelligenceBackend>,
        IntelligenceConfig {
            max_in_flight: 1,
            debounce: Duration::ZERO,
            max_persisted_classifications: 128,
        },
    ));

    // Session A: manual override races slow turn 1.
    subscriber.handle_runtime_event(&turn_started("sess-a", "turn-1"));
    subscriber.handle_runtime_event(&text_event("sess-a", "turn-1", "Need input?"));
    subscriber.handle_runtime_event(&turn_end("sess-a", "turn-1", "Need input?"));

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if subscriber
                .session_state("sess-a")
                .is_some_and(|s| s.phase == ClassifierPhase::Inferring)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("sess-a should enter Inferring");

    subscriber.record_manual_override(
        "sess-a",
        ManualAssociationOverride {
            entity_id: Some("ticket-123".to_owned()),
            worktree_path: Some("/tmp/wt".to_owned()),
        },
    );
    gate.notify_waiters();

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if subscriber
                .session_state("sess-a")
                .is_some_and(|s| s.phase == ClassifierPhase::Superseded)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("slow inference should be superseded by manual override");

    assert_eq!(
        subscriber.session_state("sess-a").unwrap().committed_source,
        CommitSource::Manual
    );
    assert!(
        subscriber.persisted_classifications("sess-a").is_empty(),
        "superseded turn must not write classifications"
    );
    assert_eq!(
        subscriber.persisted_association("sess-a"),
        Some(ManualAssociationOverride {
            entity_id: Some("ticket-123".to_owned()),
            worktree_path: Some("/tmp/wt".to_owned()),
        })
    );

    // Session B: session closes while turn 1 is in flight -> zero writes.
    subscriber.handle_runtime_event(&turn_started("sess-b", "turn-1"));
    subscriber.handle_runtime_event(&text_event("sess-b", "turn-1", "Question?"));
    subscriber.handle_runtime_event(&turn_end("sess-b", "turn-1", "Question?"));

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if subscriber
                .session_state("sess-b")
                .is_some_and(|s| s.phase == ClassifierPhase::Inferring)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("sess-b should enter Inferring");

    subscriber.close_session("sess-b");
    gate.notify_waiters();
    tasks_ended(&subscriber).await;

    let state_b = subscriber.session_state("sess-b").unwrap();
    assert!(state_b.closed);
    assert_eq!(state_b.phase, ClassifierPhase::Cancelled);
    assert_eq!(state_b.writes_after_close, 0);
    assert!(subscriber.persisted_classifications("sess-b").is_empty());
    assert!(backend.max_observed_in_flight.load(Ordering::SeqCst) <= 1);
}

#[tokio::test]
async fn turn_2_during_debounce_supersedes_stale_turn_1_payload_and_commits_turn_2() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).expect("store"));
    let backend = Arc::new(FakeBackend::immediate());
    let subscriber = Arc::new(ChatIntelligenceSubscriber::new(
        Arc::clone(&store),
        backend,
        IntelligenceConfig {
            max_in_flight: 2,
            debounce: Duration::from_millis(80),
            max_persisted_classifications: 128,
        },
    ));

    // Turn 1 ends and enters Debouncing (would classify as NeedsYou).
    subscriber.handle_runtime_event(&turn_started("sess-debounce", "turn-1"));
    subscriber.handle_runtime_event(&text_event("sess-debounce", "turn-1", "Should I deploy?"));
    subscriber.handle_runtime_event(&turn_end("sess-debounce", "turn-1", "Should I deploy?"));
    assert_eq!(
        subscriber.session_state("sess-debounce").unwrap().phase,
        ClassifierPhase::Debouncing
    );

    // Before Turn 1's debounce fires, Turn 2 starts and ends (classifies as YourTurn).
    subscriber.handle_runtime_event(&turn_started("sess-debounce", "turn-2"));
    subscriber.handle_runtime_event(&text_event("sess-debounce", "turn-2", "Done."));
    subscriber.handle_runtime_event(&turn_end("sess-debounce", "turn-2", "Done."));

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if subscriber
                .session_state("sess-debounce")
                .is_some_and(|s| s.phase == ClassifierPhase::Committed && s.committed_turn_seq == 2)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Turn 2 should commit after debounce");

    let persisted = subscriber.persisted_classifications("sess-debounce");
    assert_eq!(persisted.len(), 1, "only Turn 2 should be persisted");
    assert_eq!(persisted[0].tool_id, attention::turn_id("turn-2"));
    assert_eq!(persisted[0].input_hash, digest(b"Done."));
    assert!(
        persisted[0].labels.is_empty(),
        "Turn 2 ('Done.') must not receive Turn 1's 'needs_user' label"
    );
}

#[tokio::test]
async fn turn_2_while_turn_1_is_inferring_supersedes_turn_1_and_resumes_turn_2() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(LocalChatStore::open(dir.path().join("local-chat.db")).expect("store"));
    let turn1_gate = Arc::new(Notify::new());
    let turn1_entered = Arc::new(Notify::new());

    struct Turn1GatedBackend {
        turn1_entered: Arc<Notify>,
        turn1_gate: Arc<Notify>,
    }

    #[async_trait]
    impl IntelligenceBackend for Turn1GatedBackend {
        async fn classify_attention(
            &self,
            turn_key: &str,
            message: &str,
            _persisted: &[Classification],
        ) -> Result<Judgement, IntelligenceError> {
            if turn_key == "turn-1" {
                self.turn1_entered.notify_one();
                self.turn1_gate.notified().await;
            }
            let needs_user = message.trim_end().ends_with('?');
            Ok(Judgement {
                attention: if needs_user {
                    TurnAttention::NeedsYou
                } else {
                    TurnAttention::YourTurn
                },
                store: Some(Classification {
                    tool_id: attention::turn_id(turn_key),
                    input_hash: digest(message.as_bytes()),
                    classifier_fingerprint: "test-fp".to_owned(),
                    labels: if needs_user {
                        vec![attention::NEEDS_USER_LABEL.to_owned()]
                    } else {
                        vec![]
                    },
                }),
            })
        }

        async fn classify_tool_operations(
            &self,
            _commands: Vec<String>,
            _persisted: &[Classification],
        ) -> Result<(Vec<Vec<String>>, Vec<Classification>), IntelligenceError> {
            Ok((vec![], vec![]))
        }

        async fn resolve_association(
            &self,
            _input: AssociationInput,
        ) -> Result<AssociationResult, IntelligenceError> {
            Ok(AssociationResult {
                selection: AssociationSelection::Keep,
                worktree: None,
                worktrees: vec![],
                create_worktree: false,
                create_ticket: false,
                diagnostic: None,
            })
        }
    }

    let backend = Arc::new(Turn1GatedBackend {
        turn1_entered: Arc::clone(&turn1_entered),
        turn1_gate: Arc::clone(&turn1_gate),
    });
    let subscriber = Arc::new(ChatIntelligenceSubscriber::new(
        Arc::clone(&store),
        backend,
        IntelligenceConfig {
            max_in_flight: 2,
            debounce: Duration::ZERO,
            max_persisted_classifications: 128,
        },
    ));

    // Turn 1 starts inferring and blocks on turn1_gate.
    subscriber.handle_runtime_event(&turn_started("sess-infer", "turn-1"));
    subscriber.handle_runtime_event(&text_event("sess-infer", "turn-1", "Should I deploy?"));
    subscriber.handle_runtime_event(&turn_end("sess-infer", "turn-1", "Should I deploy?"));
    tokio::time::timeout(Duration::from_secs(2), turn1_entered.notified())
        .await
        .expect("Turn 1 should enter inference");
    assert_eq!(
        subscriber.session_state("sess-infer").unwrap().phase,
        ClassifierPhase::Inferring
    );

    // Turn 2 arrives and completes while Turn 1 is still Inferring.
    subscriber.handle_runtime_event(&turn_started("sess-infer", "turn-2"));
    subscriber.handle_runtime_event(&text_event("sess-infer", "turn-2", "All checks passed."));
    subscriber.handle_runtime_event(&turn_end("sess-infer", "turn-2", "All checks passed."));
    assert_eq!(
        subscriber.session_state("sess-infer").unwrap().phase,
        ClassifierPhase::Inferring
    );

    // Release Turn 1: Turn 1 must be Superseded without writing, and Turn 2
    // must resume via ResumePendingDebounce and commit.
    turn1_gate.notify_one();

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if subscriber
                .session_state("sess-infer")
                .is_some_and(|s| s.phase == ClassifierPhase::Committed && s.committed_turn_seq == 2)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Turn 2 should resume and commit after Turn 1 is superseded");

    let persisted = subscriber.persisted_classifications("sess-infer");
    assert_eq!(persisted.len(), 1, "Turn 1 must not write when superseded");
    assert_eq!(persisted[0].tool_id, attention::turn_id("turn-2"));
    assert_eq!(persisted[0].input_hash, digest(b"All checks passed."));

    // Also verify close_session aborts an in-flight Turn 1 even after Turn 2 arrived.
    let close_entered = Arc::new(Notify::new());
    let close_gate = Arc::new(Notify::new());
    let close_backend = Arc::new(Turn1GatedBackend {
        turn1_entered: Arc::clone(&close_entered),
        turn1_gate: Arc::clone(&close_gate),
    });
    let close_sub = Arc::new(ChatIntelligenceSubscriber::new(
        Arc::clone(&store),
        close_backend,
        IntelligenceConfig {
            max_in_flight: 2,
            debounce: Duration::ZERO,
            max_persisted_classifications: 128,
        },
    ));
    close_sub.handle_runtime_event(&turn_started("sess-close-race", "turn-1"));
    close_sub.handle_runtime_event(&text_event("sess-close-race", "turn-1", "Deploy?"));
    close_sub.handle_runtime_event(&turn_end("sess-close-race", "turn-1", "Deploy?"));
    tokio::time::timeout(Duration::from_secs(2), close_entered.notified())
        .await
        .expect("Turn 1 should enter inference");
    close_sub.handle_runtime_event(&turn_started("sess-close-race", "turn-2"));
    close_sub.handle_runtime_event(&text_event("sess-close-race", "turn-2", "Done."));
    close_sub.handle_runtime_event(&turn_end("sess-close-race", "turn-2", "Done."));
    close_sub.close_session("sess-close-race");
    close_gate.notify_waiters();
    tasks_ended(&close_sub).await;

    let close_state = close_sub.session_state("sess-close-race").unwrap();
    assert!(close_state.closed);
    assert_eq!(close_state.phase, ClassifierPhase::Cancelled);
    assert_eq!(close_state.writes_after_close, 0);
    assert!(close_sub
        .persisted_classifications("sess-close-race")
        .is_empty());
}
