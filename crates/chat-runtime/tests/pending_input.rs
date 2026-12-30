#![allow(clippy::expect_used)]

//! Messages waiting behind a running turn: when they reach the provider, where
//! they belong in the chat, and how they are taken back.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use hegel::generators as gs;
use tempfile::TempDir;
use tokio::sync::oneshot;

use vertebrae_chat_runtime::events::{
    LocalChatEvent, LocalChatEventSink, LocalChatSessionEndEvent, LocalChatSteeringInputEvent,
    LocalChatTurnStartedEvent,
};
use vertebrae_chat_runtime::harness::HarnessCreateSessionInput;
use vertebrae_chat_runtime::store::LocalChatStore;
use vertebrae_chat_runtime::turn_delivery::{QueueAction, QueueView};
use vertebrae_chat_runtime::{
    acp_transcript, CreateLocalChatSessionInput, LocalChatHarness, LocalChatHarnessInfo,
    LocalChatHarnessKind, LocalChatRuntime, LocalChatSessionError, LocalChatSessionManager,
    LocalChatTurnSettings, TurnAttemptState,
};

const KINDS: [LocalChatHarnessKind; 3] = [
    LocalChatHarnessKind::Claude,
    LocalChatHarnessKind::Codex,
    LocalChatHarnessKind::Acp,
];
const CHAT: &str = "chat";
const BACKEND: &str = "backend";

type SteerReply = Result<String, LocalChatSessionError>;

/// A provider that only does what the test tells it to.
struct Provider {
    kind: LocalChatHarnessKind,
    sent: Mutex<Vec<String>>,
    interrupts: Mutex<usize>,
    steers: Mutex<Vec<oneshot::Sender<SteerReply>>>,
    runtime: Mutex<Option<LocalChatRuntime>>,
}

impl Provider {
    fn emit(&self, event: LocalChatEvent) {
        let runtime = self.runtime.lock().expect("lock").clone().expect("session");
        runtime.event_sink().emit(event);
    }

    fn start(&self, turn: &str) {
        self.emit(LocalChatEvent::TurnStarted(LocalChatTurnStartedEvent {
            backend_session_id: BACKEND.into(),
            harness: self.kind,
            turn_id: turn.into(),
            thread_id: None,
            is_root: true,
        }));
    }

    fn end(&self, turn: &str) {
        self.emit(LocalChatEvent::End(LocalChatSessionEndEvent {
            backend_session_id: BACKEND.into(),
            harness: self.kind,
            turn_id: turn.into(),
            thread_id: None,
            is_root: true,
            item_id: None,
            result: String::new(),
            is_error: false,
            completion_status: Some("completed".into()),
            duration_ms: 1,
            cost_usd: 0.0,
            num_turns: 1,
            context_tokens: 0,
            context_window: 0,
        }));
    }

    fn apply_steer(&self, turn: &str, content: &str) {
        self.emit(LocalChatEvent::SteeringInput(LocalChatSteeringInputEvent {
            backend_session_id: BACKEND.into(),
            turn_id: turn.into(),
            input_id: "steer:1".into(),
            content: content.into(),
            observed_at: "now".into(),
        }));
    }

    fn sent(&self) -> Vec<String> {
        self.sent.lock().expect("lock").clone()
    }

    fn interrupts(&self) -> usize {
        *self.interrupts.lock().expect("lock")
    }

    async fn answer_steer(&self, reply: SteerReply) {
        eventually("the steer reaches the provider", || {
            !self.steers.lock().expect("lock").is_empty()
        })
        .await;
        let steer = self.steers.lock().expect("lock").remove(0);
        steer.send(reply).expect("steer still waits");
    }
}

#[async_trait]
impl LocalChatHarness for Provider {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    async fn info(&self) -> LocalChatHarnessInfo {
        LocalChatHarnessInfo {
            harness: self.kind,
            label: "Provider".into(),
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
        _id: &str,
        content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        self.sent.lock().expect("lock").push(content.into());
        Ok(())
    }

    async fn steer_turn(&self, _id: &str, _turn: &str, _content: String) -> SteerReply {
        let (reply, answered) = oneshot::channel();
        self.steers.lock().expect("lock").push(reply);
        answered
            .await
            .unwrap_or_else(|_| Err(LocalChatSessionError::SendFailed("closed".into())))
    }

    async fn interrupt_turn(
        &self,
        _id: &str,
        _turn: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        *self.interrupts.lock().expect("lock") += 1;
        Ok(())
    }

    async fn close_session(&self, _id: &str) -> Result<(), LocalChatSessionError> {
        self.steers.lock().expect("lock").clear();
        *self.runtime.lock().expect("lock") = None;
        Ok(())
    }

    async fn has_session(&self, _id: &str) -> bool {
        self.runtime.lock().expect("lock").is_some()
    }
}

struct Chat {
    provider: Arc<Provider>,
    manager: Arc<LocalChatSessionManager>,
    store: LocalChatStore,
    events: Arc<Mutex<Vec<String>>>,
}

impl Chat {
    async fn open(kind: LocalChatHarnessKind, store: &LocalChatStore) -> Self {
        let provider = Arc::new(Provider {
            kind,
            sent: Mutex::default(),
            interrupts: Mutex::default(),
            steers: Mutex::default(),
            runtime: Mutex::default(),
        });
        let manager = Arc::new(
            LocalChatSessionManager::with_harnesses(vec![
                Arc::clone(&provider) as Arc<dyn LocalChatHarness>
            ])
            .with_store(store.clone()),
        );
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&events);
        let input: CreateLocalChatSessionInput = serde_json::from_value(serde_json::json!({
            "backend_session_id": BACKEND, "chat_session_id": CHAT, "harness": kind,
        }))
        .expect("input");
        manager
            .create_session_with_runtime_sinks(
                input,
                LocalChatEventSink::from_emitter(Arc::new(move |event| {
                    let line = match event {
                        LocalChatEvent::TurnStarted(e) => format!("start {}", e.turn_id),
                        LocalChatEvent::End(e) => format!("end {}", e.turn_id),
                        LocalChatEvent::SteeringInput(e) => format!("steer {}", e.content),
                        LocalChatEvent::DeliveredInput(e) => {
                            format!("input {} {} {}", e.request_id, e.content, e.queued)
                        }
                        other => format!("{other:?}"),
                    };
                    seen.lock().expect("lock").push(line);
                    Ok(())
                })),
                Arc::new(|_| Ok(())),
            )
            .await
            .expect("create session");
        Self {
            provider,
            manager,
            store: store.clone(),
            events,
        }
    }

    async fn submit(&self, id: &str, text: &str) -> TurnAttemptState {
        self.manager
            .submit_turn(BACKEND, id, text, LocalChatTurnSettings::default())
            .await
            .expect("submit")
            .state
    }

    /// Fails when the queue does not answer while something else is pending.
    async fn queue(&self, action: QueueAction) -> QueueView {
        tokio::time::timeout(Duration::from_secs(5), self.manager.queue(BACKEND, action))
            .await
            .expect("the queue answers at once")
            .expect("queue")
    }

    async fn cancel(&self, id: &str) -> QueueView {
        self.queue(QueueAction::Cancel(id.into())).await
    }

    fn steer(&self, turn: &'static str) -> tokio::task::JoinHandle<SteerReply> {
        let manager = Arc::clone(&self.manager);
        tokio::spawn(async move { manager.steer_turn(BACKEND, turn, "steer".into()).await })
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().expect("lock").clone()
    }

    async fn sends(&self, count: usize) {
        eventually("the next message is sent", || {
            self.provider.sent().len() == count
        })
        .await;
    }
}

async fn eventually(what: &str, holds: impl Fn() -> bool) {
    for _ in 0..500 {
        if holds() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened: {what}");
}

fn store() -> (TempDir, LocalChatStore) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = LocalChatStore::open(&dir.path().join("chat.db")).expect("store");
    (dir, store)
}

fn waiting(view: &QueueView) -> Vec<&str> {
    view.waiting.iter().map(|q| q.request_id.as_str()).collect()
}

#[tokio::test]
async fn queued_messages_are_delivered_as_their_turns_start() {
    for kind in KINDS {
        let (_dir, store) = store();
        let chat = Chat::open(kind, &store).await;
        chat.submit("a", "first").await;
        chat.provider.start("t1");
        for id in ["b", "c", "d"] {
            assert!(matches!(
                chat.submit(id, "same").await,
                TurnAttemptState::Queued { .. }
            ));
        }
        assert_eq!(chat.events(), ["input a first false", "start t1"]);

        let view = chat.cancel("c").await;
        assert_eq!(waiting(&view), ["b", "d"]);
        assert_eq!(view.cancelled, ["c"]);

        chat.provider.end("t1");
        chat.sends(2).await;
        // Handed over, but the provider has not taken it up.
        let view = chat.cancel("b").await;
        assert_eq!(view.dispatched.map(|q| q.request_id).as_deref(), Some("b"));
        assert_eq!(view.cancelled, ["c"]);
        assert_eq!(chat.events().last().expect("event"), "end t1");

        chat.provider.start("t2");
        chat.provider.end("t2");
        chat.sends(3).await;
        chat.provider.start("t3");
        assert_eq!(
            chat.events()[3..],
            [
                "input b same true",
                "start t2",
                "end t2",
                "input d same true",
                "start t3"
            ]
        );
        assert_eq!(chat.provider.sent(), ["first", "same", "same"]);
    }
}

#[tokio::test]
async fn an_unconfirmed_steer_leaves_the_queue_usable_and_unsent() {
    for kind in KINDS {
        let (_dir, store) = store();
        let chat = Chat::open(kind, &store).await;
        chat.submit("a", "first").await;
        chat.provider.start("t1");
        let steer = chat.steer("t1");
        eventually("the steer is in flight", || {
            !chat.provider.steers.lock().expect("lock").is_empty()
        })
        .await;

        chat.submit("b", "same").await;
        chat.submit("c", "same").await;
        assert_eq!(waiting(&chat.cancel("b").await), ["c"]);
        let manager = Arc::clone(&chat.manager);
        let stop = tokio::spawn(async move { manager.interrupt_turn(BACKEND, None).await });
        chat.queue(QueueAction::Inspect).await;
        assert_eq!(chat.provider.interrupts(), 0);

        chat.provider.apply_steer("t1", "steer");
        chat.provider.answer_steer(Ok("t1".into())).await;
        assert_eq!(steer.await.expect("join").expect("steer"), "t1");
        stop.await.expect("join").expect("interrupt");
        assert_eq!(chat.provider.interrupts(), 1);

        chat.provider.end("t1");
        chat.sends(2).await;
        chat.provider.start("t2");
        assert_eq!(
            chat.events(),
            [
                "input a first false",
                "start t1",
                "steer steer",
                "end t1",
                "input c same true",
                "start t2"
            ]
        );
        if kind == LocalChatHarnessKind::Acp {
            let rows = acp_transcript::load_entries(&chat.store, CHAT).expect("rows");
            let texts: Vec<_> = rows.iter().map(|row| row["text"].as_str()).collect();
            assert_eq!(texts, [Some("first"), Some("steer"), Some("same")]);
            assert_eq!(rows[1]["inputId"], "steer:1");
        }
    }
}

#[tokio::test]
async fn the_queue_waits_for_a_turn_that_a_late_steer_started() {
    // The follow-up can also end before the daemon hears that it began.
    for ends_first in [false, true] {
        let (_dir, store) = store();
        let chat = Chat::open(LocalChatHarnessKind::Claude, &store).await;
        chat.submit("a", "first").await;
        chat.provider.start("t1");
        let steer = chat.steer("t1");
        eventually("the steer is in flight", || {
            !chat.provider.steers.lock().expect("lock").is_empty()
        })
        .await;
        chat.submit("b", "next").await;
        chat.provider.end("t1");
        chat.provider.start("follow-up");
        if ends_first {
            chat.provider.end("follow-up");
        }
        assert_eq!(waiting(&chat.queue(QueueAction::Inspect).await), ["b"]);
        chat.provider.answer_steer(Ok("follow-up".into())).await;
        steer.await.expect("join").expect("steer");
        if !ends_first {
            assert_eq!(waiting(&chat.queue(QueueAction::Inspect).await), ["b"]);
            assert_eq!(chat.provider.sent(), ["first"]);
            chat.provider.end("follow-up");
        }
        chat.sends(2).await;
        assert!(chat.queue(QueueAction::Inspect).await.uncertain.is_none());
    }
}

#[tokio::test]
async fn closing_does_not_wait_for_an_unconfirmed_steer() {
    let (_dir, store) = store();
    let chat = Chat::open(LocalChatHarnessKind::Claude, &store).await;
    chat.submit("a", "first").await;
    chat.provider.start("t1");
    chat.submit("b", "next").await;
    let steer = chat.steer("t1");
    eventually("the steer is in flight", || {
        !chat.provider.steers.lock().expect("lock").is_empty()
    })
    .await;
    chat.provider.end("t1");
    tokio::time::timeout(Duration::from_secs(5), chat.manager.close_session(BACKEND))
        .await
        .expect("closes at once")
        .expect("close");
    assert!(steer.await.expect("join").is_err());

    let reopened = Chat::open(LocalChatHarnessKind::Claude, &store).await;
    let view = reopened.queue(QueueAction::Inspect).await;
    assert_eq!(waiting(&view), ["b"]);
    assert!(view.uncertain.is_none());
}

#[tokio::test]
async fn cancelling_beside_an_unsettled_message_sends_nothing() {
    let (_dir, store) = store();
    let chat = Chat::open(LocalChatHarnessKind::Codex, &store).await;
    chat.submit("a", "first").await;
    chat.submit("b", "second").await;
    chat.submit("c", "third").await;
    chat.manager.close_session(BACKEND).await.expect("close");

    let chat = Chat::open(LocalChatHarnessKind::Codex, &store).await;
    let view = chat.cancel("b").await;
    assert_eq!(view.uncertain.map(|q| q.request_id).as_deref(), Some("a"));
    assert_eq!(waiting(&chat.queue(QueueAction::Inspect).await), ["c"]);
    let view = chat.queue(QueueAction::Handled("a".into())).await;
    assert!(view.paused);
    assert_eq!(view.cancelled, ["b"]);

    // Nothing is left to review, so the next message goes out by itself.
    assert!(!chat.cancel("c").await.paused);
    assert!(chat.provider.sent().is_empty());
    chat.submit("d", "fourth").await;
    assert_eq!(chat.provider.sent(), ["fourth"]);
}

#[hegel::test]
fn cancelling_races_dispatch_without_loss_or_duplicates(tc: hegel::TestCase) {
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(race(tc));
}

/// The model is a plain list: every message is waiting, sent or taken back,
/// and what the daemon says of a cancelled one decides which.
async fn race(tc: hegel::TestCase) {
    let kind = KINDS[tc.draw(gs::integers::<usize>().min_value(0).max_value(2))];
    let (_dir, store) = store();
    let mut chat = Chat::open(kind, &store).await;
    let mut queue: Vec<String> = Vec::new();
    let mut cancelled: Vec<String> = Vec::new();
    let mut expected: Vec<String> = Vec::new();
    let mut running: Option<String> = None;
    let mut next = 0;

    for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(14)) {
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(5)) {
            0..=2 => {
                next += 1;
                let id = format!("m{next}");
                chat.submit(&id, "same words").await;
                // A repeated request is the same message.
                chat.submit(&id, "same words").await;
                if running.is_none() {
                    chat.provider.start(&id);
                    expected.push(id.clone());
                    running = Some(id);
                } else {
                    queue.push(id);
                }
            }
            3 if running.is_some() => {
                let turn = running.take().expect("running");
                let target = (!queue.is_empty() && tc.draw(gs::booleans())).then(|| {
                    let last = queue.len() - 1;
                    queue[tc.draw(gs::integers::<usize>().min_value(0).max_value(last))].clone()
                });
                let end = async {
                    tokio::task::yield_now().await;
                    chat.provider.end(&turn);
                };
                if let Some(target) = target {
                    let (view, ()) = tokio::join!(chat.cancel(&target), end);
                    if view.cancelled.contains(&target) {
                        queue.retain(|id| *id != target);
                        cancelled.push(target);
                    } else {
                        assert_eq!(queue[0], target, "only the head can be too late");
                    }
                } else {
                    end.await;
                }
                if !queue.is_empty() {
                    let head = queue.remove(0);
                    chat.sends(expected.len() + 1).await;
                    chat.provider.start(&head);
                    expected.push(head.clone());
                    running = Some(head);
                }
            }
            4 if !queue.is_empty() => {
                let last = queue.len() - 1;
                let index = tc.draw(gs::integers::<usize>().min_value(0).max_value(last));
                let id = queue.remove(index);
                chat.cancel(&id).await;
                cancelled.push(id);
            }
            5 => {
                chat.manager.close_session(BACKEND).await.expect("close");
                assert_delivered(&chat, &expected);
                expected.clear();
                chat = Chat::open(kind, &store).await;
                running = None;
                let view = chat.queue(QueueAction::Inspect).await;
                assert!(view.uncertain.is_none());
                assert_eq!(waiting(&view), queue);
                chat.queue(QueueAction::Resume).await;
                if !queue.is_empty() {
                    let head = queue.remove(0);
                    chat.provider.start(&head);
                    expected.push(head.clone());
                    running = Some(head);
                }
            }
            _ => {}
        }
        let mut view = chat.queue(QueueAction::Inspect).await;
        assert_eq!(waiting(&view), queue);
        view.cancelled.sort();
        cancelled.sort();
        assert_eq!(view.cancelled, cancelled);
    }
    assert_delivered(&chat, &expected);
}

fn assert_delivered(chat: &Chat, expected: &[String]) {
    let delivered: Vec<_> = chat
        .events()
        .iter()
        .filter_map(|line| Some(line.strip_prefix("input ")?.split(' ').next()?.to_owned()))
        .collect();
    assert_eq!(delivered, expected);
    assert_eq!(chat.provider.sent().len(), expected.len());
}
