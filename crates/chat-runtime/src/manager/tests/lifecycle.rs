use super::*;
use crate::events::{LocalChatEvent, LocalChatEventSink, LocalChatSessionEndEvent};
use crate::store::{LocalChatStore, TurnAttemptState};
use serde_json::json;

fn end(id: &str, root: bool) -> LocalChatEvent {
    LocalChatEvent::End(LocalChatSessionEndEvent {
        backend_session_id: "one".into(),
        harness: LocalChatHarnessKind::Claude,
        turn_id: id.into(),
        thread_id: None,
        is_root: root,
        item_id: None,
        result: String::new(),
        is_error: false,
        completion_status: Some("completed".into()),
        duration_ms: 0,
        cost_usd: 0.0,
        num_turns: 1,
        context_tokens: 0,
        context_window: 0,
    })
}

#[tokio::test]
async fn lifecycle_conformance() {
    for (name, adopted, interrupted) in [
        ("cold", false, false),
        ("adopted", true, false),
        ("interrupted", true, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalChatStore::open(dir.path().join("chat.db")).unwrap();
        let harness = Arc::new(MockHarness::new(LocalChatHarnessKind::Claude));
        let manager = LocalChatSessionManager::with_harnesses(vec![harness.clone()])
            .with_store(store.clone());
        let mut input = create_input(LocalChatHarnessKind::Claude, "one");
        input.initial_prompt = None;
        input.provider_resume_id = None;
        if adopted {
            assert!(manager
                .prewarm_session_with_runtime_sinks(
                    input.clone(),
                    LocalChatEventSink::inert(),
                    Arc::new(|_| Ok(()))
                )
                .await
                .unwrap());
        }
        let create = |input| {
            manager.create_session_with_runtime_sinks(
                input,
                LocalChatEventSink::inert(),
                Arc::new(|_| Ok(())),
            )
        };
        create(input.clone()).await.unwrap();
        assert_eq!(harness.calls().len(), 1);
        let handle = manager.conversation_handle("one").unwrap();
        let sink = harness.sink.lock().unwrap().clone().unwrap();
        let mut trace =
            vec![json!({"state":{"adopted":adopted,"owner":1,"phase":"ready"}}).to_string()];
        let mut record = |action: &str, request: &str, state: serde_json::Value| {
            trace.push(
                json!({"action":action,"state":state,"conversation":handle.conversation_id,
                "backend":"one","epoch":handle.epoch,"request":request})
                .to_string(),
            );
        };
        for request in ["r1", "r2"] {
            manager
                .submit_turn("one", request, request, LocalChatTurnSettings::default())
                .await
                .unwrap();
        }
        let sends = || {
            harness
                .calls()
                .into_iter()
                .filter(|c| matches!(c, MockCall::Send { .. }))
                .count()
        };
        let status = |id: &str| {
            store
                .list_turn_attempts("chat-1")
                .unwrap()
                .into_iter()
                .find(|row| row.request_id == id)
                .unwrap()
                .state
        };
        assert_eq!(store.list_queued_messages("chat-1").unwrap().len(), 1);
        record("Dispatch", "r1", json!({"sends":sends()}));
        input.backend_session_id = "two".into();
        if interrupted {
            assert!(matches!(
                create(input.clone()).await,
                Err(LocalChatSessionError::SessionExists(_))
            ));
            assert_eq!(status("r1"), TurnAttemptState::Dispatched);
            record("Reopen", "r1", json!({"owner":1,"reopened":true}));
        }
        if !interrupted {
            handle.saturate();
            record("Saturate", "r1", json!({"full":true}));
            for (index, id) in ["r1", "r2"].into_iter().enumerate() {
                if index == 1 {
                    record("Dispatch", id, json!({"sends":sends()}));
                    sink.emit(end("r1", true));
                }
                record("Emit", id, json!({"attempt":index+1}));
                sink.emit(end(id, true));
                let observations = handle.observations();
                assert_eq!(observations, ["Route", "Mailbox"]);
                for action in observations {
                    record(action, id, json!({}));
                }
                if index == 0 {
                    // This current-thread runtime has not polled the actor since End.
                    assert_eq!(status(id), TurnAttemptState::Dispatched);
                    assert!(matches!(
                        create(input.clone()).await,
                        Err(LocalChatSessionError::SessionExists(_))
                    ));
                    record("Reopen", id, json!({"owner":1,"reopened":true}));
                }
                manager.conversation_snapshot("one").await.unwrap();
                assert_eq!(handle.observations(), ["Process"]);
                record("Process", id, json!({}));
                assert_eq!(status(id), TurnAttemptState::Completed);
                record("Commit", id, json!({"completed":index+1}));
            }
        }
        manager.close_session("one").await.unwrap();
        let last = if interrupted { "r1" } else { "r2" };
        record("Crash", last, json!({"owner":0}));
        create(input).await.unwrap();
        manager.conversation_snapshot("two").await.unwrap();
        let paused = store
            .get_conversation("chat-1")
            .unwrap()
            .unwrap()
            .queue_paused;
        assert_eq!(paused, interrupted);
        assert_eq!(
            status(last),
            if interrupted {
                TurnAttemptState::Uncertain
            } else {
                TurnAttemptState::Completed
            }
        );
        assert_eq!(sends(), if interrupted { 1 } else { 2 });
        trace.push(json!({"action":"Recover","conversation":"chat-1","backend":"two","request":last,
            "epoch":manager.conversation_handle("two").unwrap().epoch,"state":{"owner":2,"paused":paused,"sends":sends()}}).to_string());
        if let Some(path) = std::env::var_os("VTB_LIFECYCLE_TRACES") {
            std::fs::write(
                std::path::Path::new(&path).join(format!("{name}.jsonl")),
                trace.join("\n") + "\n",
            )
            .unwrap();
        }
        manager.close_session("two").await.unwrap();
    }
}

#[hegel::test(test_cases = 40, suppress_health_check = [hegel::HealthCheck::TooSlow])]
fn generated_lifecycle(tc: hegel::TestCase) {
    use crate::events::{LocalChatSessionErrorEvent, LocalChatTurnStartedEvent};
    use hegel::generators as gs;
    let ops = tc.draw(gs::vecs(gs::integers::<u8>().min_value(0).max_value(35)).max_size(32));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let kind = LocalChatHarnessKind::Claude;
            let dir = tempfile::tempdir().unwrap();
            let store = LocalChatStore::open(dir.path().join("chat.db")).unwrap();
            let harness = Arc::new(MockHarness::new(kind));
            let manager = LocalChatSessionManager::with_harnesses(vec![harness.clone()])
                .with_store(store.clone());
            let mut input = create_input(kind, "one");
            input.initial_prompt = None;
            manager
                .create_session_with_runtime_sinks(
                    input,
                    LocalChatEventSink::inert(),
                    Arc::new(|_| Ok(())),
                )
                .await
                .unwrap();
            let handle = manager.conversation_handle("one").unwrap();
            for id in ["first", "next"] {
                manager
                    .submit_turn("one", id, id, LocalChatTurnSettings::default())
                    .await
                    .unwrap();
            }
            let mut release = handle.bind_turn("first");
            let mut terminal = None;
            let mut confirmed = false;
            for op in ops.into_iter().chain([1, 0, 1, 2]) {
                let root = op % 6 < 3;
                let epoch = handle.epoch + u64::from(op % 12 >= 6);
                let id = ["first", "other", "late"][usize::from(op / 12)];
                let event = match op % 3 {
                    0 => LocalChatEvent::TurnStarted(LocalChatTurnStartedEvent {
                        backend_session_id: "one".into(),
                        harness: kind,
                        turn_id: id.into(),
                        thread_id: None,
                        is_root: root,
                    }),
                    1 => end(id, root),
                    _ => LocalChatEvent::Error(LocalChatSessionErrorEvent {
                        backend_session_id: "one".into(),
                        harness: kind,
                        turn_id: Some(id.into()),
                        thread_id: None,
                        is_root: root,
                        error: "failed".into(),
                        item_id: None,
                    }),
                };
                route_delivery_event_to_actor(&handle, epoch, &event);
                if terminal.is_none() && op == 0 {
                    confirmed = true;
                }
                if terminal.is_none() && (op == 1 || op == 2) {
                    terminal = Some(op);
                    drop(release.take());
                }
                manager.conversation_snapshot("one").await.unwrap();
                let attempts = store.list_turn_attempts("chat-1").unwrap();
                let first = &attempts
                    .iter()
                    .find(|row| row.request_id == "first")
                    .unwrap()
                    .state;
                match terminal {
                    Some(1) => {
                        assert_eq!(*first, TurnAttemptState::Completed);
                        if release.is_none() {
                            release = handle.bind_turn("next");
                        }
                        assert!(attempts.iter().any(|row| row.request_id == "next"
                            && row.state == TurnAttemptState::Dispatched));
                    }
                    Some(_) if confirmed => assert_eq!(*first, TurnAttemptState::Completed),
                    Some(_) => assert_eq!(*first, TurnAttemptState::Uncertain),
                    None if confirmed => assert_eq!(*first, TurnAttemptState::Confirmed),
                    None => assert_eq!(*first, TurnAttemptState::Dispatched),
                }
            }
            assert_eq!(
                harness
                    .calls()
                    .iter()
                    .filter(|c| matches!(c, MockCall::Send { .. }))
                    .count(),
                if terminal == Some(1) { 2 } else { 1 }
            );
            manager.close_session("one").await.unwrap();
        });
}
