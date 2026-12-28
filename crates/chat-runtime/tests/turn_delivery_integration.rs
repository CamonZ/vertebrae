#![allow(
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::cognitive_complexity
)]

//! Integration, Hegel property, TLA+ trace conformance, and headless
//! multi-adapter tests for the Turn Attempt Ledger, FIFO queue runner, and
//! incremental ACP transcript persistence.

use std::collections::BTreeMap;
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use hegel::generators as gs;
use serde_json::json;
use tempfile::tempdir;

use vertebrae_chat_runtime::acp_transcript;
use vertebrae_chat_runtime::events::{
    LocalChatEvent, LocalChatEventSink, LocalChatSessionEndEvent, LocalChatTextEvent,
    LocalChatTurnStartedEvent,
};
use vertebrae_chat_runtime::harness::HarnessCreateSessionInput;
use vertebrae_chat_runtime::store::{ConversationRecord, LocalChatStore};
use vertebrae_chat_runtime::{
    turn_delivery_step, CreateLocalChatSessionInput, LocalChatHarness, LocalChatHarnessInfo,
    LocalChatHarnessKind, LocalChatRuntime, LocalChatSessionError, LocalChatSessionManager,
    LocalChatTurnSettings, TurnAttemptState, TurnCompletionOutcome, TurnDeliveryCoordinator,
    TurnDeliveryEffect, TurnDeliveryEvent, TurnDeliveryState,
};

struct HeadlessTestAdapter {
    kind: LocalChatHarnessKind,
    sent_prompts: Arc<Mutex<Vec<String>>>,
    runtime: Mutex<Option<LocalChatRuntime>>,
}

impl HeadlessTestAdapter {
    fn new(kind: LocalChatHarnessKind) -> Self {
        Self {
            kind,
            sent_prompts: Arc::new(Mutex::new(Vec::new())),
            runtime: Mutex::new(None),
        }
    }

    fn emit(&self, event: LocalChatEvent) {
        if let Some(rt) = self.runtime.lock().expect("lock").as_ref() {
            rt.event_sink().emit(event);
        }
    }
}

#[async_trait]
impl LocalChatHarness for HeadlessTestAdapter {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: format!("Test {:?}", self.kind),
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
        _input: HarnessCreateSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        *self.runtime.lock().expect("lock") = Some(runtime);
        Ok(())
    }

    async fn send_message(
        &self,
        _backend_session_id: &str,
        content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        self.sent_prompts
            .lock()
            .expect("lock")
            .push(content.to_string());
        Ok(())
    }

    async fn interrupt_turn(
        &self,
        _backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn close_session(&self, _backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        *self.runtime.lock().expect("lock") = None;
        Ok(())
    }

    async fn has_session(&self, _backend_session_id: &str) -> bool {
        self.runtime.lock().expect("lock").is_some()
    }
}

fn setup_store(conversation_id: &str, harness: &str) -> (tempfile::TempDir, LocalChatStore) {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("local-chat.db");
    let store = LocalChatStore::open(&db_path).expect("open store");
    store
        .upsert_conversation(&ConversationRecord::new(
            conversation_id,
            harness,
            "2026-12-23T00:00:00Z",
        ))
        .expect("upsert conversation");
    (dir, store)
}

#[tokio::test]
async fn headless_mid_turn_queue_single_delivery_across_claude_codex_and_acp() {
    for kind in [
        LocalChatHarnessKind::Claude,
        LocalChatHarnessKind::Codex,
        LocalChatHarnessKind::Acp,
    ] {
        let harness_name = match kind {
            LocalChatHarnessKind::Claude => "claude",
            LocalChatHarnessKind::Codex => "codex",
            LocalChatHarnessKind::Acp => "acp",
        };
        let conv_id = format!("conv-{harness_name}");
        let backend_id = format!("backend-{harness_name}");
        let (_dir, store) = setup_store(&conv_id, harness_name);

        let adapter = Arc::new(HeadlessTestAdapter::new(kind));
        let manager = LocalChatSessionManager::with_harnesses(vec![
            Arc::clone(&adapter) as Arc<dyn LocalChatHarness>
        ])
        .with_store(store.clone());

        // Create session with zero React subscriber (inert event sink).
        manager
            .create_session_with_runtime_sinks(
                CreateLocalChatSessionInput {
                    discussion: false,
                    backend_session_id: backend_id.clone(),
                    chat_session_id: conv_id.clone(),
                    project_id: None,
                    harness: kind,
                    provider_id: None,
                    working_dir: None,
                    recording_worktree: None,
                    recording_branch: None,
                    initial_prompt: None,
                    model_id: None,
                    reasoning_effort: None,
                    speed_tier: None,
                    permission_mode: None,
                    personality: None,
                    provider_resume_id: None,
                    gate: None,
                    review: None,
                    edit: false,
                },
                LocalChatEventSink::inert(),
                Arc::new(|_| Ok(())),
            )
            .await
            .expect("create session");

        // 1. Submit initial turn -> atomically committed & dispatched once.
        let acc1 = manager
            .submit_turn(
                &backend_id,
                "req-1",
                "first prompt",
                LocalChatTurnSettings::default(),
            )
            .await
            .expect("submit req-1");
        assert!(!acc1.deduplicated);
        assert_eq!(
            acc1.state,
            TurnAttemptState::Dispatched {
                request_id: "req-1".into(),
                generation: 1
            }
        );

        // 2. Duplicate retry of req-1 -> deduplicated, zero re-dispatch.
        let acc1_dup = manager
            .submit_turn(
                &backend_id,
                "req-1",
                "first prompt",
                LocalChatTurnSettings::default(),
            )
            .await
            .expect("retry req-1");
        assert!(acc1_dup.deduplicated);

        // 3. Queue follow-up mid-turn + a discarded item to prove no ghost in ACP transcript.
        let acc2 = manager
            .submit_turn(
                &backend_id,
                "req-2",
                "follow-up prompt",
                LocalChatTurnSettings::default(),
            )
            .await
            .expect("queue req-2");
        assert!(!acc2.deduplicated);
        assert_eq!(
            acc2.state,
            TurnAttemptState::Queued {
                request_id: "req-2".into()
            }
        );

        let _acc3 = manager
            .submit_turn(
                &backend_id,
                "req-3-ghost",
                "discarded prompt",
                LocalChatTurnSettings::default(),
            )
            .await
            .expect("queue req-3-ghost");
        manager
            .discard_queued_turn(&backend_id, "req-3-ghost")
            .await
            .expect("discard req-3-ghost");

        // 4. Adapter emits TurnStarted + streaming output + End (and duplicate End).
        adapter.emit(LocalChatEvent::TurnStarted(LocalChatTurnStartedEvent {
            backend_session_id: backend_id.clone(),
            harness: kind,
            turn_id: format!("{harness_name}-turn-1"),
            thread_id: None,
            is_root: true,
        }));
        adapter.emit(LocalChatEvent::Text(LocalChatTextEvent {
            backend_session_id: backend_id.clone(),
            harness: kind,
            turn_id: Some(format!("{harness_name}-turn-1")),
            thread_id: None,
            is_root: true,
            text: "assistant reply 1".into(),
            is_partial: false,
            completion_status: Some("completed".into()),
            parent_tool_use_id: None,
            item_id: None,
        }));
        let end_event = LocalChatEvent::End(LocalChatSessionEndEvent {
            backend_session_id: backend_id.clone(),
            harness: kind,
            turn_id: format!("{harness_name}-turn-1"),
            thread_id: None,
            is_root: true,
            item_id: None,
            result: "assistant reply 1".into(),
            is_error: false,
            completion_status: Some("completed".into()),
            duration_ms: 10,
            cost_usd: 0.0,
            num_turns: 1,
            context_tokens: 0,
            context_window: 0,
        });
        adapter.emit(end_event.clone());
        // Duplicate terminal event must NOT double-drain.
        adapter.emit(end_event);

        // Wait briefly for the actor to drain req-2 automatically in Rust.
        for _ in 0..50 {
            if adapter.sent_prompts.lock().expect("lock").len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        // Complete req-2 as well.
        adapter.emit(LocalChatEvent::Text(LocalChatTextEvent {
            backend_session_id: backend_id.clone(),
            harness: kind,
            turn_id: Some(format!("{harness_name}-turn-2")),
            thread_id: None,
            is_root: true,
            text: "assistant reply 2".into(),
            is_partial: false,
            completion_status: Some("completed".into()),
            parent_tool_use_id: None,
            item_id: None,
        }));
        adapter.emit(LocalChatEvent::End(LocalChatSessionEndEvent {
            backend_session_id: backend_id.clone(),
            harness: kind,
            turn_id: format!("{harness_name}-turn-2"),
            thread_id: None,
            is_root: true,
            item_id: None,
            result: "assistant reply 2".into(),
            is_error: false,
            completion_status: Some("completed".into()),
            duration_ms: 10,
            cost_usd: 0.0,
            num_turns: 2,
            context_tokens: 0,
            context_window: 0,
        }));

        // Verify exact single delivery in FIFO order with zero React subscriber.
        assert_eq!(
            *adapter.sent_prompts.lock().expect("lock"),
            vec!["first prompt".to_string(), "follow-up prompt".to_string()],
            "adapter {harness_name} must deliver each queued prompt once in FIFO order"
        );

        // Verify ACP transcript persisted incrementally in SQLite WAL without discarded ghosts.
        if kind == LocalChatHarnessKind::Acp {
            let entries = acp_transcript::load_entries(&store, &conv_id).expect("load acp");
            assert!(
                entries.len() >= 2,
                "expected incremental ACP transcript entries, got {}",
                entries.len()
            );
            assert!(!entries
                .iter()
                .any(|v| v.to_string().contains("discarded prompt")));
        }

        manager.close_session(&backend_id).await.expect("close");
    }
}

#[test]
fn coordinator_open_hydrates_sqlite_and_marks_dispatched_uncertain_on_restart() {
    let (_dir, store) = setup_store("conv-hydrate", "codex");
    {
        let mut coord = TurnDeliveryCoordinator::new("conv-hydrate", store.clone(), 1);
        let (acc1, _) = coord
            .submit("req-1", "in-flight before restart", "2026-12-23T00:00:01Z")
            .expect("submit req-1");
        assert!(matches!(acc1.state, TurnAttemptState::Dispatched { .. }));

        let (acc2, _) = coord
            .submit("req-2", "queued before restart", "2026-12-23T00:00:02Z")
            .expect("submit req-2");
        assert!(matches!(acc2.state, TurnAttemptState::Queued { .. }));

        let (_acc3, _) = coord
            .submit("req-3-discard", "discarded", "2026-12-23T00:00:03Z")
            .expect("submit req-3-discard");
        coord
            .handle_event(
                TurnDeliveryEvent::DiscardQueued {
                    request_id: "req-3-discard".into(),
                },
                "2026-12-23T00:00:04Z",
            )
            .expect("discard req-3-discard");
    }

    // Reopen coordinator against the same SQLite store (simulating process restart).
    let mut reopened =
        TurnDeliveryCoordinator::open("conv-hydrate", store, 1, "2026-12-23T00:01:00Z")
            .expect("open hydrated coordinator");

    // In-flight Dispatched attempt must be marked Uncertain and queue paused.
    assert!(reopened.state().queue_paused);
    assert!(matches!(
        reopened.state().ledger.get("req-1"),
        Some(TurnAttemptState::Uncertain { .. })
    ));
    assert_eq!(reopened.state().queue.len(), 1);
    assert_eq!(reopened.state().queue[0].request_id, "req-2");

    // Retrying req-1 after restart must deduplicate and never re-dispatch.
    let (retry_acc, retry_eff) = reopened
        .submit("req-1", "in-flight before restart", "2026-12-23T00:01:01Z")
        .expect("retry req-1");
    assert!(retry_acc.deduplicated);
    assert!(matches!(
        retry_acc.state,
        TurnAttemptState::Uncertain { .. }
    ));
    assert!(!retry_eff
        .iter()
        .any(|e| matches!(e, TurnDeliveryEffect::DispatchToProvider { .. })));

    // Discarded queued item must also be recorded in turn_attempts (no ledger drift).
    let (discard_retry, _) = reopened
        .submit("req-3-discard", "discarded", "2026-12-23T00:01:02Z")
        .expect("retry discarded");
    assert!(discard_retry.deduplicated);
    assert!(matches!(
        discard_retry.state,
        TurnAttemptState::Completed {
            outcome: TurnCompletionOutcome::Interrupted,
            ..
        }
    ));
}

#[test]
fn uncertain_reconciled_as_succeeded_preserves_succeeded_after_restart() {
    let (_dir, store) = setup_store("conv-reconcile-ok", "codex");
    {
        let mut coord = TurnDeliveryCoordinator::new("conv-reconcile-ok", store.clone(), 1);
        coord
            .submit("req-1", "in-flight", "2026-12-23T00:00:01Z")
            .expect("submit req-1");
        coord
            .handle_event(
                TurnDeliveryEvent::ProviderCrashed {
                    generation: 1,
                    reason: "connection dropped".into(),
                },
                "2026-12-23T00:00:02Z",
            )
            .expect("crash");
        coord
            .handle_event(
                TurnDeliveryEvent::ReconcileUncertain {
                    request_id: "req-1".into(),
                    confirmed_provider_turn_id: None,
                    outcome: Some(TurnCompletionOutcome::Succeeded),
                },
                "2026-12-23T00:00:03Z",
            )
            .expect("reconcile succeeded");
    }

    let reopened =
        TurnDeliveryCoordinator::open("conv-reconcile-ok", store, 2, "2026-12-23T00:01:00Z")
            .expect("reopen after reconcile");
    assert!(matches!(
        reopened.state().ledger.get("req-1"),
        Some(TurnAttemptState::Completed {
            outcome: TurnCompletionOutcome::Succeeded,
            ..
        })
    ));
}

#[test]
fn crash_while_dispatched_pauses_as_uncertain_and_never_auto_retries() {
    let (_dir, store) = setup_store("conv-crash", "codex");
    let mut coord = TurnDeliveryCoordinator::new("conv-crash", store, 1);

    coord
        .submit("req-1", "edit file", "2026-12-23T00:00:01Z")
        .expect("submit");
    coord
        .submit("req-2", "follow-up", "2026-12-23T00:00:02Z")
        .expect("queue");

    let crash_effects = coord
        .handle_event(
            TurnDeliveryEvent::ProviderCrashed {
                generation: 1,
                reason: "EOF before turn/start ack".into(),
            },
            "2026-12-23T00:00:03Z",
        )
        .expect("crash");

    assert!(crash_effects
        .iter()
        .any(|e| matches!(e, TurnDeliveryEffect::PersistUncertain { request_id, .. } if request_id == "req-1")));
    assert!(!crash_effects
        .iter()
        .any(|e| matches!(e, TurnDeliveryEffect::DispatchToProvider { .. })));
    assert!(coord.state().queue_paused);
    assert!(coord.state().has_uncertain_attempt());

    // Even if ResumeQueue is called before reconciling Uncertain, req-2 must not dispatch.
    let resume_before_reconcile = coord
        .handle_event(TurnDeliveryEvent::ResumeQueue, "2026-12-23T00:00:04Z")
        .expect("resume");
    assert!(!resume_before_reconcile
        .iter()
        .any(|e| matches!(e, TurnDeliveryEffect::DispatchToProvider { .. })));

    // Reconcile req-1 as completed via thread/read, then resume queue -> req-2 dispatches once.
    coord
        .handle_event(
            TurnDeliveryEvent::ReconcileUncertain {
                request_id: "req-1".into(),
                confirmed_provider_turn_id: None,
                outcome: Some(TurnCompletionOutcome::Succeeded),
            },
            "2026-12-23T00:00:05Z",
        )
        .expect("reconcile");
    let resume_after = coord
        .handle_event(TurnDeliveryEvent::ResumeQueue, "2026-12-23T00:00:06Z")
        .expect("resume after reconcile");
    assert!(resume_after
        .iter()
        .any(|e| matches!(e, TurnDeliveryEffect::DispatchToProvider { request_id, generation: 2, .. } if request_id == "req-2")));
}

#[test]
fn everystate_conform_jsonl_trace_for_retries_crashes_and_double_turn_ended() {
    let requests = ["r1", "r2", "r3"];
    let mut state = TurnDeliveryState::new(1);
    let mut dispatch_count: BTreeMap<&str, u64> = requests.iter().map(|&r| (r, 0)).collect();

    let snapshot = |s: &TurnDeliveryState, dc: &BTreeMap<&str, u64>| {
        let mut ledger_map = serde_json::Map::new();
        for &r in &requests {
            let status = match s.ledger.get(r) {
                None => "unseen",
                Some(TurnAttemptState::Queued { .. }) => "queued",
                Some(TurnAttemptState::Dispatched { .. }) => "dispatched",
                Some(TurnAttemptState::Confirmed { .. }) => "confirmed",
                Some(TurnAttemptState::Completed { .. }) => "completed",
                Some(TurnAttemptState::Uncertain { .. }) => "uncertain",
            };
            ledger_map.insert(r.to_string(), json!(status));
        }
        let mut dc_map = serde_json::Map::new();
        for (&r, &c) in dc {
            dc_map.insert(r.to_string(), json!(c));
        }
        let queue_vec: Vec<&str> = s.queue.iter().map(|q| q.request_id.as_str()).collect();
        let active_str = s.active_request_id().unwrap_or("none");
        json!({
            "state": {
                "gen": s.generation,
                "queuePaused": s.queue_paused,
                "queue": queue_vec,
                "active": active_str,
                "ledger": ledger_map,
                "dispatchCount": dc_map,
                "dispatchedOrder": s.dispatched_order,
            }
        })
    };

    let mut lines = vec![snapshot(&state, &dispatch_count).to_string()];

    let events = vec![
        TurnDeliveryEvent::Submit {
            request_id: "r1".into(),
            prompt: "p1".into(),
        },
        // Retry r1
        TurnDeliveryEvent::Submit {
            request_id: "r1".into(),
            prompt: "p1".into(),
        },
        // Queue r2 and r3 mid-turn
        TurnDeliveryEvent::Submit {
            request_id: "r2".into(),
            prompt: "p2".into(),
        },
        TurnDeliveryEvent::Submit {
            request_id: "r3".into(),
            prompt: "p3".into(),
        },
        // Crash while r1 is dispatched -> uncertain
        TurnDeliveryEvent::ProviderCrashed {
            generation: 1,
            reason: "crash".into(),
        },
        // Reconcile r1 and resume queue -> dispatches r2
        TurnDeliveryEvent::ReconcileUncertain {
            request_id: "r1".into(),
            confirmed_provider_turn_id: None,
            outcome: Some(TurnCompletionOutcome::Succeeded),
        },
        TurnDeliveryEvent::ResumeQueue,
        // Confirm r2, end r2 -> dispatches r3
        TurnDeliveryEvent::ProviderConfirmed {
            request_id: "r2".into(),
            generation: 2,
            provider_turn_id: "pt-2".into(),
        },
        TurnDeliveryEvent::TurnEnded {
            request_id: "r2".into(),
            generation: 2,
            outcome: TurnCompletionOutcome::Succeeded,
        },
        // Double turnEnded for r2 -> no-op
        TurnDeliveryEvent::TurnEnded {
            request_id: "r2".into(),
            generation: 2,
            outcome: TurnCompletionOutcome::Succeeded,
        },
        // End r3
        TurnDeliveryEvent::TurnEnded {
            request_id: "r3".into(),
            generation: 2,
            outcome: TurnCompletionOutcome::Succeeded,
        },
    ];

    for event in events {
        let effects = turn_delivery_step(&mut state, event);
        for effect in &effects {
            if let TurnDeliveryEffect::DispatchToProvider { request_id, .. } = effect {
                if let Some(count) = dispatch_count.get_mut(request_id.as_str()) {
                    *count += 1;
                }
            }
        }
        lines.push(snapshot(&state, &dispatch_count).to_string());
    }

    conform(&lines);
}

fn conform(lines: &[String]) {
    let dir = tempdir().expect("tempdir");
    let trace_path = dir.path().join("trace.jsonl");
    std::fs::write(&trace_path, lines.join("\n") + "\n").expect("write trace");

    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root");
    let tla_dir = repo_root.join("verification/turn-delivery");

    let conform_args = [
        "conform",
        "-config",
        "TurnDelivery.cfg",
        "TurnDelivery.tla",
        trace_path.to_str().expect("trace path"),
    ];
    let run = |checker: &str| {
        Command::new(checker)
            .current_dir(&tla_dir)
            .args(conform_args)
            .output()
    };
    let output = match run("everystate") {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let install = Command::new(repo_root.join("scripts/install-everystate.sh"))
                .output()
                .expect("run install-everystate.sh");
            assert!(
                install.status.success(),
                "install everystate failed: {}",
                String::from_utf8_lossy(&install.stderr)
            );
            run(String::from_utf8_lossy(&install.stdout).trim())
        }
        output => output,
    }
    .expect("run everystate conform");

    assert!(
        output.status.success(),
        "everystate conform failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn hegel_turn_delivery_invariants_match_session_reducer_model() {
    hegel::hegel(|tc| {
        let ops = tc.draw(gs::vecs(gs::integers::<u8>().min_value(0).max_value(13)).max_size(40));
        let (_dir, store) = setup_store("conv-hegel", "claude");
        let mut coord = TurnDeliveryCoordinator::new("conv-hegel", store.clone(), 1);
        let mut dispatch_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut submit_order: Vec<String> = Vec::new();
        let mut discarded: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut next_req_id: u64 = 1;
        let mut step_idx: u64 = 0;

        for op in ops {
            step_idx += 1;
            let now = format!("2026-12-23T00:00:{:02}Z", step_idx % 60);

            if op == 13 {
                // Simulate crash/restart hydration against SQLite WAL.
                coord = TurnDeliveryCoordinator::open("conv-hegel", store.clone(), 1, &now)
                    .expect("reopen coordinator");
                continue;
            }

            let state = coord.state().clone();
            let effects = match op {
                0 => {
                    // Fresh submit (RootTurn start / queue)
                    let id = format!("r-{next_req_id}");
                    next_req_id += 1;
                    submit_order.push(id.clone());
                    let (_acc, eff) = coord.submit(id, "msg", &now).expect("submit");
                    eff
                }
                1 => {
                    // Retry an existing request_id (must deduplicate)
                    let Some(id) = submit_order.first().cloned() else {
                        continue;
                    };
                    let (acc, eff) = coord.submit(id, "msg", &now).expect("retry");
                    assert!(acc.deduplicated);
                    eff
                }
                2 => {
                    // Confirm active (RootTurn bind provider turn id)
                    let id = state.active_request_id().unwrap_or("none").to_string();
                    coord
                        .handle_event(
                            TurnDeliveryEvent::ProviderConfirmed {
                                request_id: id,
                                generation: state.generation,
                                provider_turn_id: format!("pt-{step_idx}"),
                            },
                            &now,
                        )
                        .expect("confirm")
                }
                3 => {
                    // End active Succeeded (RootTurn settle)
                    let id = state.active_request_id().unwrap_or("none").to_string();
                    coord
                        .handle_event(
                            TurnDeliveryEvent::TurnEnded {
                                request_id: id,
                                generation: state.generation,
                                outcome: TurnCompletionOutcome::Succeeded,
                            },
                            &now,
                        )
                        .expect("end succeeded")
                }
                4 => {
                    // End active Failed (RootTurn settle failed -> pauses queue)
                    let id = state.active_request_id().unwrap_or("none").to_string();
                    coord
                        .handle_event(
                            TurnDeliveryEvent::TurnEnded {
                                request_id: id,
                                generation: state.generation,
                                outcome: TurnCompletionOutcome::Failed,
                            },
                            &now,
                        )
                        .expect("end failed")
                }
                5 => {
                    // End active Interrupted (RootTurn stop -> pauses queue)
                    let id = state.active_request_id().unwrap_or("none").to_string();
                    coord
                        .handle_event(
                            TurnDeliveryEvent::TurnEnded {
                                request_id: id,
                                generation: state.generation,
                                outcome: TurnCompletionOutcome::Interrupted,
                            },
                            &now,
                        )
                        .expect("end interrupted")
                }
                6 => {
                    // Stale-generation TurnEnded (must be ignored)
                    let id = state.active_request_id().unwrap_or("none").to_string();
                    let stale_gen = state.generation.saturating_sub(1);
                    let eff = coord
                        .handle_event(
                            TurnDeliveryEvent::TurnEnded {
                                request_id: id,
                                generation: stale_gen,
                                outcome: TurnCompletionOutcome::Succeeded,
                            },
                            &now,
                        )
                        .expect("stale end");
                    assert!(eff.is_empty(), "stale generation event must be ignored");
                    eff
                }
                7 => {
                    // Provider crash (unconfirmed -> Uncertain, confirmed -> Failed)
                    coord
                        .handle_event(
                            TurnDeliveryEvent::ProviderCrashed {
                                generation: state.generation,
                                reason: "boom".into(),
                            },
                            &now,
                        )
                        .expect("crash")
                }
                8 => {
                    // Reconcile uncertain with outcome
                    let uncertain_id = state
                        .ledger
                        .iter()
                        .find_map(|(k, v)| {
                            matches!(v, TurnAttemptState::Uncertain { .. }).then(|| k.clone())
                        })
                        .unwrap_or_else(|| "none".into());
                    coord
                        .handle_event(
                            TurnDeliveryEvent::ReconcileUncertain {
                                request_id: uncertain_id,
                                confirmed_provider_turn_id: None,
                                outcome: Some(TurnCompletionOutcome::Succeeded),
                            },
                            &now,
                        )
                        .expect("reconcile outcome")
                }
                9 => {
                    // Reconcile uncertain with confirmed_provider_turn_id (RootTurn restore)
                    let uncertain_id = state
                        .ledger
                        .iter()
                        .find_map(|(k, v)| {
                            matches!(v, TurnAttemptState::Uncertain { .. }).then(|| k.clone())
                        })
                        .unwrap_or_else(|| "none".into());
                    coord
                        .handle_event(
                            TurnDeliveryEvent::ReconcileUncertain {
                                request_id: uncertain_id,
                                confirmed_provider_turn_id: Some(format!("reconciled-{step_idx}")),
                                outcome: None,
                            },
                            &now,
                        )
                        .expect("reconcile confirmed")
                }
                10 => {
                    // Discard first queued item if any
                    let Some(q) = state.queue.front().cloned() else {
                        continue;
                    };
                    discarded.insert(q.request_id.clone());
                    coord
                        .handle_event(
                            TurnDeliveryEvent::DiscardQueued {
                                request_id: q.request_id,
                            },
                            &now,
                        )
                        .expect("discard")
                }
                11 => coord
                    .handle_event(TurnDeliveryEvent::PauseQueue, &now)
                    .expect("pause"),
                _ => coord
                    .handle_event(TurnDeliveryEvent::ResumeQueue, &now)
                    .expect("resume"),
            };

            for effect in effects {
                if let TurnDeliveryEffect::DispatchToProvider { request_id, .. } = effect {
                    *dispatch_counts.entry(request_id).or_insert(0) += 1;
                }
            }

            let cur = coord.state();
            // Invariant 1: DispatchedAtMostOnce
            for (req, &count) in &dispatch_counts {
                assert!(count <= 1, "request {req} dispatched {count} times");
            }
            // Invariant 2: NoSilentDrop — every Queued ledger entry is in `cur.queue`
            for (req, attempt) in &cur.ledger {
                if matches!(attempt, TurnAttemptState::Queued { .. }) {
                    assert!(
                        cur.queue.iter().any(|q| &q.request_id == req),
                        "queued request {req} missing from queue"
                    );
                }
            }
            // Invariant 3: Strict FIFO order over non-discarded submissions
            let expected_eligible: Vec<String> = submit_order
                .iter()
                .filter(|id| !discarded.contains(*id))
                .cloned()
                .collect();
            assert_eq!(
                &expected_eligible[..cur.dispatched_order.len()],
                cur.dispatched_order.as_slice()
            );
            // Invariant 4 (RootTurn parity): active attempt, if any, is Dispatched or Confirmed
            if let Some(active) = &cur.active {
                assert!(matches!(
                    active,
                    TurnAttemptState::Dispatched { .. } | TurnAttemptState::Confirmed { .. }
                ));
            }
        }
    });
}

#[test]
fn ensure_conversation_allows_turn_submission_without_prior_upsert() {
    let dir = tempdir().expect("tempdir");
    let store = LocalChatStore::open(dir.path().join("local-chat.db")).expect("open store");
    store
        .ensure_conversation("conv-new", "claude", "2026-12-23T00:00:00Z")
        .expect("ensure conversation");
    // Calling ensure_conversation a second time is idempotent.
    store
        .ensure_conversation("conv-new", "claude", "2026-12-23T00:01:00Z")
        .expect("ensure conversation idempotent");

    let mut coord = TurnDeliveryCoordinator::new("conv-new", store, 1);
    let (accepted, effects) = coord
        .submit("req-turn-2", "Explain more", "2026-12-23T00:02:00Z")
        .expect("submit turn 2 succeeds without foreign key error");
    assert_eq!(accepted.request_id, "req-turn-2");
    assert!(!accepted.deduplicated);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        TurnDeliveryEffect::DispatchToProvider { request_id, .. } if request_id == "req-turn-2"
    )));
}

use vertebrae_chat_runtime::{
    turn_delivery::{QueueAction, QueueView},
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput, InProcessChatRuntimeClient,
};

async fn queue(client: &InProcessChatRuntimeClient, action: QueueAction) -> QueueView {
    let out = client
        .send_command(ChatRuntimeCommand::Queue {
            backend_session_id: "backend".into(),
            action,
        })
        .await
        .expect("queue command");
    let ChatRuntimeCommandOutput::Queue(view) = out else {
        panic!("expected queue")
    };
    view
}

async fn send(client: &InProcessChatRuntimeClient, text: &str) -> bool {
    let out = client
        .send_command(ChatRuntimeCommand::SendMessage {
            backend_session_id: "backend".into(),
            content: text.into(),
            settings: LocalChatTurnSettings::default(),
        })
        .await
        .expect("send");
    let ChatRuntimeCommandOutput::Bool(sent) = out else {
        panic!("expected disposition")
    };
    sent
}

async fn open_client(
    store: LocalChatStore,
) -> (InProcessChatRuntimeClient, Arc<HeadlessTestAdapter>) {
    let kind = LocalChatHarnessKind::Acp;
    let backend_id = String::from("backend");
    let conv_id = String::from("chat");
    let adapter = Arc::new(HeadlessTestAdapter::new(kind));
    let manager = LocalChatSessionManager::with_harnesses(vec![
        Arc::clone(&adapter) as Arc<dyn LocalChatHarness>
    ])
    .with_store(store);
    let client = InProcessChatRuntimeClient::new(Arc::new(manager));
    client
        .send_command(ChatRuntimeCommand::CreateSession(
            CreateLocalChatSessionInput {
                discussion: false,
                backend_session_id: backend_id.clone(),
                chat_session_id: conv_id.clone(),
                project_id: None,
                harness: kind,
                provider_id: None,
                working_dir: None,
                recording_worktree: None,
                recording_branch: None,
                initial_prompt: None,
                model_id: None,
                reasoning_effort: None,
                speed_tier: None,
                permission_mode: None,
                personality: None,
                provider_resume_id: None,
                gate: None,
                review: None,
                edit: false,
            },
        ))
        .await
        .expect("create");
    (client, adapter)
}

fn finish(adapter: &HeadlessTestAdapter, turn: &str, status: &str) {
    let backend_id = String::from("backend");
    let kind = LocalChatHarnessKind::Acp;
    adapter.emit(LocalChatEvent::End(LocalChatSessionEndEvent {
        backend_session_id: backend_id.clone(),
        harness: kind,
        turn_id: turn.to_string(),
        thread_id: None,
        is_root: true,
        item_id: None,
        result: "assistant reply 1".into(),
        is_error: status == "failed",
        completion_status: Some(status.into()),
        duration_ms: 10,
        cost_usd: 0.0,
        num_turns: 1,
        context_tokens: 0,
        context_window: 0,
    }));
}

#[tokio::test]
async fn daemon_recovery_conforms_and_drains_once() {
    let (_dir, store) = setup_store("chat", "acp");
    let mut lines = Vec::new();
    let observe = |view: &QueueView| observed(&store, view);
    {
        let (before, _adapter) = open_client(store.clone()).await;
        lines.push(observe(&queue(&before, QueueAction::Inspect).await));
        for r in ["r1", "r2", "r3"] {
            before
                .send_command(ChatRuntimeCommand::SubmitTurn {
                    backend_session_id: "backend".into(),
                    request_id: r.into(),
                    content: r.into(),
                    settings: LocalChatTurnSettings::default(),
                })
                .await
                .expect("submit");
            lines.push(observe(&queue(&before, QueueAction::Inspect).await));
        }
    }
    let (client, adapter) = open_client(store.clone()).await;
    for action in [
        QueueAction::Inspect,
        QueueAction::Resume,
        QueueAction::Handled("r1".into()),
        QueueAction::Resume,
    ] {
        let view = queue(&client, action).await;
        lines.push(observe(&view));
        if view.uncertain.is_some() {
            assert!(adapter.sent_prompts.lock().expect("lock").is_empty());
        }
    }
    assert_eq!(*adapter.sent_prompts.lock().expect("lock"), ["r2"]);
    finish(&adapter, "second", "completed");
    let view = queue(&client, QueueAction::Inspect).await;
    assert!(view.waiting.is_empty());
    assert_eq!(*adapter.sent_prompts.lock().expect("lock"), ["r2", "r3"]);
    conform(&lines);
}

#[tokio::test]
async fn daemon_endings_and_restart() {
    for status in ["failed", "interrupted"] {
        let (_dir, store) = setup_store("chat", "acp");
        let mut coord = TurnDeliveryCoordinator::new("chat", store.clone(), 1);
        coord.submit("old", "old", "now").expect("seed");
        coord
            .handle_event(
                TurnDeliveryEvent::ProviderConfirmed {
                    request_id: "old".into(),
                    generation: 1,
                    provider_turn_id: "confirmed".into(),
                },
                "now",
            )
            .expect("confirm");
        let (client, adapter) = open_client(store).await;
        assert!(!queue(&client, QueueAction::Inspect).await.active);
        assert!(send(&client, "first").await);
        finish(&adapter, "first", status);
        assert!(send(&client, "second").await);
        assert!(!send(&client, "third").await);
        finish(&adapter, "second", status);
        let paused = queue(&client, QueueAction::Inspect).await;
        assert!(paused.paused && !paused.active);
        let ids = paused.waiting.into_iter().map(|q| q.request_id).collect();
        let view = queue(&client, QueueAction::Discard(ids)).await;
        assert!(!view.paused && view.waiting.is_empty());
        assert!(send(&client, "fourth").await);
        assert_eq!(
            *adapter.sent_prompts.lock().expect("lock"),
            ["first", "second", "fourth"]
        );
    }
}

#[tokio::test]
async fn only_correlated_response_settles_uncertain() {
    use vertebrae_chat_runtime::store::{TransitionWithTranscript, TurnAttemptState as Stored};
    for linked in [false, true] {
        let (_dir, store) = setup_store("chat", "acp");
        let mut coordinator = TurnDeliveryCoordinator::new("chat", store.clone(), 1);
        coordinator.submit("r1", "repeat", "now").expect("submit");
        store.set_queue_paused("chat", true, "now").expect("pause");
        acp_transcript::append_user_message(&store, "chat", "repeat", "now").expect("user");
        store
            .transition_attempt_and_append_transcript(&TransitionWithTranscript {
                request_id: "r1",
                next_state: Stored::Uncertain,
                provider_turn_id: linked.then_some("provider"),
                error_message: Some("lost"),
                transcript_payload: Some(
                    &json!({"kind":"assistant","text":"done","turnId":"provider"}),
                ),
                now: "now",
            })
            .expect("record");
        let (client, adapter) = open_client(store).await;
        let view = queue(&client, QueueAction::Inspect).await;
        assert_eq!(view.uncertain.is_none(), linked);
        if !linked {
            let view = queue(&client, QueueAction::Retry("r1".into())).await;
            assert_eq!(view.waiting.len(), 1);
            assert_ne!(view.waiting[0].request_id, "r1");
            assert!(adapter.sent_prompts.lock().expect("lock").is_empty());
            queue(&client, QueueAction::Resume).await;
            assert_eq!(*adapter.sent_prompts.lock().expect("lock"), ["repeat"]);
        }
    }
}
fn observed(store: &LocalChatStore, view: &QueueView) -> String {
    let attempts = store.list_turn_attempts("chat").expect("attempts");
    let active = attempts
        .iter()
        .find(|a| matches!(a.state.as_str(), "dispatched" | "confirmed"))
        .map_or("none", |a| a.request_id.as_str());
    let mut ledger = BTreeMap::from([
        ("r1".to_string(), "unseen"),
        ("r2".to_string(), "unseen"),
        ("r3".to_string(), "unseen"),
    ]);
    for a in &attempts {
        ledger.insert(
            a.request_id.clone(),
            if a.generation == 0 {
                "discarded"
            } else {
                a.state.as_str()
            },
        );
    }
    for q in &view.waiting {
        ledger.insert(q.request_id.clone(), "queued");
    }
    json!({"state":{"queuePaused":view.paused,"active":active,"queue":view.waiting.iter().map(|q|&q.request_id).collect::<Vec<_>>(),"ledger":ledger}}).to_string()
}

#[tokio::test]
async fn paused_discard_conforms_through_client() {
    for status in ["failed", "interrupted", "restart"] {
        let (_dir, store) = setup_store("chat", "acp");
        let (mut client, adapter) = open_client(store.clone()).await;
        let mut lines = vec![observed(
            &store,
            &queue(&client, QueueAction::Inspect).await,
        )];
        for id in ["r1", "r2", "r3"] {
            client
                .send_command(ChatRuntimeCommand::SubmitTurn {
                    backend_session_id: "backend".into(),
                    request_id: id.into(),
                    content: id.into(),
                    settings: LocalChatTurnSettings::default(),
                })
                .await
                .expect("submit");
            lines.push(observed(
                &store,
                &queue(&client, QueueAction::Inspect).await,
            ));
        }
        if status == "restart" {
            adapter.emit(LocalChatEvent::TurnStarted(LocalChatTurnStartedEvent {
                backend_session_id: "backend".into(),
                harness: LocalChatHarnessKind::Acp,
                turn_id: "provider".into(),
                thread_id: None,
                is_root: true,
            }));
            lines.push(observed(
                &store,
                &queue(&client, QueueAction::Inspect).await,
            ));
            drop(client);
            (client, _) = open_client(store.clone()).await;
        } else {
            finish(&adapter, "provider", status);
        }
        let view = queue(&client, QueueAction::Inspect).await;
        assert!(view.paused && !view.active);
        lines.push(observed(&store, &view));
        let cleared = queue(
            &client,
            QueueAction::Discard(vec!["r2".into(), "r3".into()]),
        )
        .await;
        assert!(!cleared.paused && cleared.waiting.is_empty());
        lines.push(observed(&store, &cleared));
        conform(&lines);
    }
}
