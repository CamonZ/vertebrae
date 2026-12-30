use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use async_trait::async_trait;
use hegel::{generators as gs, TestCase};
use tokio::sync::oneshot;

mod closing;

use super::*;
use crate::{
    HarnessCreateSessionInput, LocalChatEvent, LocalChatHarnessInfo, LocalChatHarnessKind,
    LocalChatSessionManager, LocalChatSessionWarningEvent, LocalChatTurnSettings,
    StructuredRunInput,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Call {
    Start {
        id: String,
        first_turn: Option<String>,
    },
    Turn {
        id: String,
        content: String,
    },
    Close {
        id: String,
    },
}

/// A provider whose processes can exit on their own, and which warns as
/// each one starts.
struct Provider {
    kind: LocalChatHarnessKind,
    running: Mutex<BTreeSet<String>>,
    calls: Mutex<Vec<Call>>,
    /// Makes the next start report that it began, then wait to be let on.
    held_start: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    /// Makes the next close report that it began, then wait to be let on.
    held_close: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    /// Makes turns fail on sessions that are still running.
    refuses_turns: Mutex<bool>,
}

impl Provider {
    fn new(kind: LocalChatHarnessKind) -> Arc<Self> {
        Arc::new(Self {
            kind,
            running: Mutex::default(),
            calls: Mutex::default(),
            held_start: Mutex::default(),
            held_close: Mutex::default(),
            refuses_turns: Mutex::default(),
        })
    }

    fn take_calls(&self) -> Vec<Call> {
        let mut calls = std::mem::take(&mut *self.calls.lock().unwrap());
        calls.sort();
        calls
    }

    fn running(&self) -> BTreeSet<String> {
        self.running.lock().unwrap().clone()
    }
}

fn warning(backend_session_id: &str) -> LocalChatEvent {
    LocalChatEvent::Warning(LocalChatSessionWarningEvent {
        backend_session_id: backend_session_id.into(),
        harness: LocalChatHarnessKind::Claude,
        turn_id: None,
        thread_id: None,
        is_root: true,
        warning: "started".into(),
    })
}

#[async_trait]
impl LocalChatHarness for Arc<Provider> {
    fn kind(&self) -> LocalChatHarnessKind {
        self.kind
    }

    fn starts_sessions_ahead(&self) -> bool {
        self.kind == LocalChatHarnessKind::Claude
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
        input: HarnessCreateSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        if self
            .running
            .lock()
            .unwrap()
            .contains(&input.backend_session_id)
        {
            return Err(LocalChatSessionError::SessionExists(
                input.backend_session_id,
            ));
        }
        let held = self.held_start.lock().unwrap().take();
        if let Some((began, let_on)) = held {
            began.send(()).unwrap();
            let_on.await.unwrap();
        }
        // Until here there is no session to close.
        self.running
            .lock()
            .unwrap()
            .insert(input.backend_session_id.clone());
        runtime
            .event_sink()
            .emit(warning(&input.backend_session_id));
        self.calls.lock().unwrap().push(Call::Start {
            id: input.backend_session_id,
            first_turn: input.initial_prompt,
        });
        Ok(())
    }

    async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        _settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        if !self.running.lock().unwrap().contains(backend_session_id) {
            return Err(LocalChatSessionError::SessionNotFound(
                backend_session_id.into(),
            ));
        }
        if *self.refuses_turns.lock().unwrap() {
            return Err(LocalChatSessionError::SendFailed("refused".into()));
        }
        self.calls.lock().unwrap().push(Call::Turn {
            id: backend_session_id.into(),
            content: content.into(),
        });
        Ok(())
    }

    async fn close_session(&self, backend_session_id: &str) -> Result<(), LocalChatSessionError> {
        self.calls.lock().unwrap().push(Call::Close {
            id: backend_session_id.into(),
        });
        let held = self.held_close.lock().unwrap().take();
        if let Some((began, let_on)) = held {
            began.send(()).unwrap();
            let_on.await.unwrap();
        }
        if self.running.lock().unwrap().remove(backend_session_id) {
            Ok(())
        } else {
            Err(LocalChatSessionError::SessionNotFound(
                backend_session_id.into(),
            ))
        }
    }

    async fn interrupt_turn(
        &self,
        _backend_session_id: &str,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        Ok(())
    }

    async fn has_session(&self, backend_session_id: &str) -> bool {
        self.running.lock().unwrap().contains(backend_session_id)
    }

    async fn run_structured(
        &self,
        _input: StructuredRunInput,
    ) -> Result<serde_json::Value, LocalChatSessionError> {
        Err(LocalChatSessionError::RunStopped {})
    }
}

fn input(
    chat: &str,
    id: &str,
    model: &str,
    first_turn: Option<&str>,
) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        discussion: false,
        harness: LocalChatHarnessKind::Claude,
        backend_session_id: id.into(),
        chat_session_id: chat.into(),
        project_id: None,
        recording_worktree: None,
        recording_branch: None,
        working_dir: Some("/tmp/project".into()),
        initial_prompt: first_turn.map(str::to_string),
        provider_resume_id: None,
        model_id: Some(model.into()),
        reasoning_effort: None,
        speed_tier: None,
        permission_mode: None,
        personality: None,
        provider_id: None,
        gate: None,
        review: None,
        edit: false,
    }
}

fn manager(provider: &Arc<Provider>) -> LocalChatSessionManager {
    LocalChatSessionManager::with_harnesses_for_tests(vec![Arc::new(Arc::clone(provider))])
}

/// One session standing by, as the model knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StandingBy {
    chat: &'static str,
    id: String,
    model: &'static str,
}

fn close(id: &str) -> Call {
    Call::Close { id: id.into() }
}

/**
 * The manager against a model, over generated histories of early starts,
 * creates (with or without a first turn, for the launch started early or
 * another), closes, dropped drafts, project switches, and provider
 * processes exiting on their own, across more chats than may stand by at
 * once. Checked after every step, once background closes have finished:
 * - an early start is kept when the chat already has one for that launch;
 *   otherwise it replaces the chat's standby and, when the pool is full,
 *   the oldest one;
 * - a create is served by the session standing by exactly when it was
 *   started for the same chat and launch and is still running; the
 *   provider then starts nothing and receives the first turn once;
 * - any other standby of that chat is closed, and a session is never
 *   started under an id still running;
 * - a session standing by is never a live session, and closing it by id
 *   is refused;
 * - the provider runs exactly the live sessions and the standbys, minus
 *   those that exited on their own, and none after a project switch.
 */
#[hegel::test(test_cases = 300)]
fn a_create_takes_only_the_standby_started_for_its_chat_and_launch(tc: TestCase) {
    const CHATS: [&str; 3] = ["chat-1", "chat-2", "chat-3"];
    const MODELS: [&str; 2] = ["model-a", "model-b"];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let provider = Provider::new(LocalChatHarnessKind::Claude);
    let manager = manager(&provider);
    // Live sessions, by backend id.
    let mut live: BTreeMap<String, &'static str> = BTreeMap::new();
    // Oldest first.
    let mut standing: Vec<StandingBy> = Vec::new();
    let mut exited: BTreeSet<String> = BTreeSet::new();

    for _ in 0..tc.draw(gs::integers::<usize>().max_value(40)) {
        let chat = CHATS[tc.draw(gs::integers::<usize>().max_value(2))];
        let id = format!("{chat}-{}", tc.draw(gs::integers::<u8>().max_value(1)));
        let model = MODELS[tc.draw(gs::integers::<usize>().max_value(1))];
        let of_chat = standing.iter().position(|standby| standby.chat == chat);
        let mut expected = Vec::new();
        match tc.draw(gs::integers::<u8>().max_value(8)) {
            0..=2 => {
                let stands_by = runtime.block_on(manager.prewarm_session_with_runtime(
                    input(
                        chat,
                        &id,
                        model,
                        tc.draw(gs::booleans()).then_some("ignored"),
                    ),
                    LocalChatRuntime::inert_for_tests(),
                ));
                let wanted = StandingBy {
                    chat,
                    id: id.clone(),
                    model,
                };
                if live.contains_key(&id) {
                    assert_eq!(stands_by.ok(), Some(false));
                } else {
                    assert_eq!(stands_by.ok(), Some(true));
                    if of_chat.map(|at| &standing[at]) != Some(&wanted) {
                        let mut replaced: Vec<_> =
                            of_chat.map(|at| standing.remove(at)).into_iter().collect();
                        while standing.len() >= STANDBYS {
                            replaced.push(standing.remove(0));
                        }
                        for standby in replaced {
                            exited.remove(&standby.id);
                            expected.push(close(&standby.id));
                        }
                        expected.push(Call::Start {
                            id: id.clone(),
                            first_turn: None,
                        });
                        standing.push(wanted);
                    }
                }
            }
            3 | 4 => {
                let first_turn = tc.draw(gs::booleans()).then_some("hello");
                let created = runtime.block_on(manager.create_session_with_runtime(
                    input(chat, &id, model, first_turn),
                    LocalChatRuntime::inert_for_tests(),
                ));
                if live.contains_key(&id) {
                    assert!(matches!(
                        created,
                        Err(LocalChatSessionError::SessionExists(_))
                    ));
                } else {
                    created.unwrap();
                    let standby = of_chat.map(|at| standing.remove(at));
                    let taken = standby.as_ref().is_some_and(|standby| {
                        standby.id == id && standby.model == model && !exited.contains(&id)
                    });
                    if taken {
                        expected.extend(first_turn.map(|content| Call::Turn {
                            id: id.clone(),
                            content: content.into(),
                        }));
                    } else {
                        if let Some(standby) = standby {
                            exited.remove(&standby.id);
                            expected.push(close(&standby.id));
                        }
                        expected.push(Call::Start {
                            id: id.clone(),
                            first_turn: first_turn.map(str::to_string),
                        });
                    }
                    live.insert(id.clone(), chat);
                }
            }
            5 => {
                let closed = runtime.block_on(manager.close_session(&id));
                if live.remove(&id).is_some() {
                    expected.push(close(&id));
                    assert_eq!(closed.is_ok(), !exited.remove(&id));
                } else {
                    assert!(closed.is_err());
                }
            }
            // The chat's draft went away.
            6 => {
                runtime.block_on(manager.release_standby(chat));
                if let Some(at) = of_chat {
                    let standby = standing.remove(at);
                    exited.remove(&standby.id);
                    expected.push(close(&standby.id));
                }
            }
            7 => {
                runtime.block_on(manager.close_all_sessions());
                expected.extend(live.keys().map(|id| close(id)));
                expected.extend(standing.iter().map(|standby| close(&standby.id)));
                live.clear();
                standing.clear();
                exited.clear();
            }
            // A provider process exits on its own.
            _ => {
                if provider.running.lock().unwrap().remove(&id) {
                    exited.insert(id.clone());
                }
            }
        }
        runtime.block_on(manager.standbys_for_tests().settled());

        expected.sort();
        assert_eq!(provider.take_calls(), expected);
        let should_run: BTreeSet<String> = live
            .keys()
            .chain(standing.iter().map(|standby| &standby.id))
            .filter(|id| !exited.contains(*id))
            .cloned()
            .collect();
        assert_eq!(provider.running(), should_run);
        let live_chats: std::collections::HashSet<String> =
            live.values().map(|chat| (*chat).to_string()).collect();
        assert_eq!(
            runtime.block_on(manager.live_chat_session_ids()),
            live_chats
        );
    }
}

async fn settle() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}

/// A session nobody takes is closed once it has stood by its time; one
/// that was taken is left alone.
#[tokio::test(start_paused = true)]
async fn a_standby_is_given_up_after_idling_and_kept_once_taken() {
    let idle = Duration::from_secs(60);
    let provider = Provider::new(LocalChatHarnessKind::Claude);
    let manager = manager(&provider).with_standbys_for_tests(StandbyPool::with_idle(idle));
    for chat in ["chat-1", "chat-2"] {
        let stands_by = manager
            .prewarm_session_with_runtime(
                input(chat, &format!("{chat}-0"), "model-a", None),
                LocalChatRuntime::inert_for_tests(),
            )
            .await;
        assert_eq!(stands_by.ok(), Some(true));
    }
    manager
        .create_session_with_runtime(
            input("chat-1", "chat-1-0", "model-a", Some("hello")),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .unwrap();
    provider.take_calls();

    tokio::time::sleep(idle - Duration::from_secs(1)).await;
    settle().await;
    assert_eq!(provider.take_calls(), []);

    tokio::time::sleep(Duration::from_secs(2)).await;
    settle().await;
    manager.standbys_for_tests().settled().await;

    assert_eq!(provider.take_calls(), [close("chat-2-0")]);
    assert_eq!(provider.running(), BTreeSet::from(["chat-1-0".to_string()]));
}

/// What a session emits while standing by reaches the chat once, in order,
/// when the chat takes it, and never when the session is given up.
#[tokio::test]
async fn events_of_a_standby_are_shown_only_once_its_chat_takes_it() {
    let provider = Provider::new(LocalChatHarnessKind::Claude);
    let manager = manager(&provider);
    let mut shown = Vec::new();
    for chat in ["chat-1", "chat-2"] {
        let (runtime, events) = LocalChatRuntime::capturing_for_tests();
        let stands_by = manager
            .prewarm_session_with_runtime(
                input(chat, &format!("{chat}-0"), "model-a", None),
                runtime,
            )
            .await;
        assert_eq!(stands_by.ok(), Some(true));
        assert_eq!(*events.lock().unwrap(), []);
        shown.push(events);
    }

    manager
        .create_session_with_runtime(
            input("chat-1", "chat-1-0", "model-a", None),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .unwrap();
    manager.release_standby("chat-2").await;
    manager.standbys_for_tests().settled().await;

    assert_eq!(*shown[0].lock().unwrap(), [warning("chat-1-0")]);
    assert_eq!(*shown[1].lock().unwrap(), []);
}

/// A chat created while its early start is still under way waits for that
/// session and takes it, instead of starting a second one under its id.
#[tokio::test]
async fn a_create_during_its_early_start_waits_for_that_session() {
    let provider = Provider::new(LocalChatHarnessKind::Claude);
    let manager = Arc::new(manager(&provider));
    let (began, has_begun) = oneshot::channel();
    let (let_on, may_go_on) = oneshot::channel();
    *provider.held_start.lock().unwrap() = Some((began, may_go_on));
    let starting_ahead = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move {
            manager
                .prewarm_session_with_runtime(
                    input("chat-1", "chat-1-0", "model-a", None),
                    LocalChatRuntime::inert_for_tests(),
                )
                .await
        }
    });
    has_begun.await.unwrap();
    let creating = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move {
            manager
                .create_session_with_runtime(
                    input("chat-1", "chat-1-0", "model-a", Some("hello")),
                    LocalChatRuntime::inert_for_tests(),
                )
                .await
        }
    });
    settle().await;
    assert!(!creating.is_finished());

    let_on.send(()).unwrap();

    assert_eq!(starting_ahead.await.unwrap().ok(), Some(true));
    creating.await.unwrap().unwrap();
    assert_eq!(
        provider.take_calls(),
        [
            Call::Start {
                id: "chat-1-0".into(),
                first_turn: None,
            },
            Call::Turn {
                id: "chat-1-0".into(),
                content: "hello".into(),
            },
        ]
    );
}

/// Gate chats and harnesses that gain nothing from an early start are not
/// started ahead.
#[tokio::test]
async fn only_ungated_chats_on_harnesses_that_start_ahead_stand_by() {
    let claude = Provider::new(LocalChatHarnessKind::Claude);
    let codex = Provider::new(LocalChatHarnessKind::Codex);
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![
        Arc::new(Arc::clone(&claude)),
        Arc::new(Arc::clone(&codex)),
    ]);
    let gated = CreateLocalChatSessionInput {
        gate: Some(crate::LocalChatGateBinding {
            project_id: None,
            task_run_id: "run".into(),
            step_id: Some(vertebrae_core::Id::fixture("approve")),
            step_name: "approve".into(),
            execution_id: "execution".into(),
            artifact: "approval".into(),
            role: None,
            question: None,
            output_schema: None,
            revision: None,
            draftable: None,
            draft: None,
        }),
        ..input("chat-1", "backend-gated", "model-a", None)
    };
    let on_codex = CreateLocalChatSessionInput {
        harness: LocalChatHarnessKind::Codex,
        ..input("chat-2", "backend-codex", "model-a", None)
    };

    for early in [gated, on_codex] {
        let stands_by = manager
            .prewarm_session_with_runtime(early, LocalChatRuntime::inert_for_tests())
            .await;
        assert_eq!(stands_by.ok(), Some(false));
    }

    assert_eq!(claude.take_calls(), []);
    assert_eq!(codex.take_calls(), []);
}

/// One chat's early start, however long it takes, keeps no other chat
/// from starting early or being created.
#[tokio::test]
async fn a_slow_early_start_holds_up_only_its_own_chat() {
    let provider = Provider::new(LocalChatHarnessKind::Claude);
    let manager = Arc::new(manager(&provider));
    let (began, has_begun) = oneshot::channel();
    let (let_on, may_go_on) = oneshot::channel();
    *provider.held_start.lock().unwrap() = Some((began, may_go_on));
    let slow = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move {
            manager
                .prewarm_session_with_runtime(
                    input("chat-1", "chat-1-0", "model-a", None),
                    LocalChatRuntime::inert_for_tests(),
                )
                .await
        }
    });
    has_begun.await.unwrap();

    let stands_by = manager
        .prewarm_session_with_runtime(
            input("chat-2", "chat-2-0", "model-a", None),
            LocalChatRuntime::inert_for_tests(),
        )
        .await;
    assert_eq!(stands_by.ok(), Some(true));
    manager
        .create_session_with_runtime(
            input("chat-2", "chat-2-0", "model-a", Some("hello")),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .unwrap();
    manager
        .create_session_with_runtime(
            input("chat-3", "chat-3-0", "model-a", Some("hi")),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .unwrap();
    assert!(!slow.is_finished());

    let_on.send(()).unwrap();
    assert_eq!(slow.await.unwrap().ok(), Some(true));
    assert_eq!(
        provider.running(),
        ["chat-1-0", "chat-2-0", "chat-3-0"]
            .map(String::from)
            .into()
    );
}

/// A launch that changed is started under its new id at once: the standby
/// it replaces closes in the background, however long that takes.
#[tokio::test]
async fn a_changed_launch_does_not_wait_for_the_standby_it_replaces() {
    let provider = Provider::new(LocalChatHarnessKind::Claude);
    let manager = manager(&provider);
    manager
        .prewarm_session_with_runtime(
            input("chat-1", "chat-1-0", "model-a", None),
            LocalChatRuntime::inert_for_tests(),
        )
        .await
        .unwrap();
    let (began, has_begun) = oneshot::channel();
    let (let_on, may_go_on) = oneshot::channel();
    *provider.held_close.lock().unwrap() = Some((began, may_go_on));

    let stands_by = manager
        .prewarm_session_with_runtime(
            input("chat-1", "chat-1-1", "model-b", None),
            LocalChatRuntime::inert_for_tests(),
        )
        .await;

    assert_eq!(stands_by.ok(), Some(true));
    has_begun.await.unwrap();
    assert_eq!(
        provider.running(),
        ["chat-1-0", "chat-1-1"].map(String::from).into()
    );
    let_on.send(()).unwrap();
    manager.standbys_for_tests().settled().await;
    assert_eq!(provider.running(), ["chat-1-1".to_string()].into());
}

/// A standby that is alive and refuses the first turn may have it all the
/// same, so the create fails instead of running the turn on a second
/// session; one whose process is gone is replaced.
#[tokio::test]
async fn a_create_starts_anew_only_when_its_standby_is_gone() {
    let provider = Provider::new(LocalChatHarnessKind::Claude);
    let manager = manager(&provider);
    let early = input("chat-1", "chat-1-0", "model-a", None);
    let create = input("chat-1", "chat-1-0", "model-a", Some("hello"));
    manager
        .prewarm_session_with_runtime(early.clone(), LocalChatRuntime::inert_for_tests())
        .await
        .unwrap();
    *provider.refuses_turns.lock().unwrap() = true;

    let refused = manager
        .create_session_with_runtime(create.clone(), LocalChatRuntime::inert_for_tests())
        .await;

    assert!(matches!(refused, Err(LocalChatSessionError::SendFailed(_))));
    assert_eq!(
        provider.take_calls(),
        [
            Call::Start {
                id: "chat-1-0".into(),
                first_turn: None,
            },
            close("chat-1-0"),
        ]
    );
    assert_eq!(provider.running(), BTreeSet::new());

    *provider.refuses_turns.lock().unwrap() = false;
    manager
        .prewarm_session_with_runtime(early, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap();
    provider.running.lock().unwrap().clear();
    provider.take_calls();

    manager
        .create_session_with_runtime(create, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap();

    assert_eq!(
        provider.take_calls(),
        [
            Call::Start {
                id: "chat-1-0".into(),
                first_turn: Some("hello".into()),
            },
            close("chat-1-0"),
        ]
    );
}

#[tokio::test]
async fn adopt_does_not_retry_when_standby_crashes_after_stdin_write() {
    struct PostWriteCrashHarness {
        running: Mutex<BTreeSet<String>>,
        starts: Mutex<Vec<(String, Option<String>)>>,
        sends: Mutex<Vec<(String, String)>>,
    }

    #[async_trait]
    impl LocalChatHarness for PostWriteCrashHarness {
        fn kind(&self) -> LocalChatHarnessKind {
            LocalChatHarnessKind::Claude
        }

        async fn info(&self) -> LocalChatHarnessInfo {
            LocalChatHarnessInfo {
                harness: LocalChatHarnessKind::Claude,
                label: "Claude".into(),
                available: true,
                unavailable_reason: None,
                default_model_id: Some("model-a".into()),
                models: Vec::new(),
                default_reasoning_effort: None,
                reasoning_efforts: Vec::new(),
                speed_tiers: Vec::new(),
                permission_modes: None,
                personality_options: None,
                supports_resume: true,
            }
        }

        fn starts_sessions_ahead(&self) -> bool {
            true
        }

        async fn create_session(
            &self,
            input: HarnessCreateSessionInput,
            _runtime: LocalChatRuntime,
        ) -> Result<(), LocalChatSessionError> {
            self.starts
                .lock()
                .unwrap()
                .push((input.backend_session_id.clone(), input.initial_prompt));
            self.running
                .lock()
                .unwrap()
                .insert(input.backend_session_id);
            Ok(())
        }

        async fn has_session(&self, backend_session_id: &str) -> bool {
            self.running.lock().unwrap().contains(backend_session_id)
        }

        async fn send_message(
            &self,
            backend_session_id: &str,
            content: &str,
            _settings: LocalChatTurnSettings,
        ) -> Result<(), LocalChatSessionError> {
            self.sends
                .lock()
                .unwrap()
                .push((backend_session_id.to_string(), content.to_string()));
            // Simulate the standby process crashing AFTER prompt bytes were written to stdin.
            self.running.lock().unwrap().remove(backend_session_id);
            Err(LocalChatSessionError::SendFailed(
                "standby exited after receiving turn".into(),
            ))
        }

        async fn interrupt_turn(
            &self,
            _backend_session_id: &str,
            _turn_id: Option<&str>,
        ) -> Result<(), LocalChatSessionError> {
            Ok(())
        }

        async fn close_session(
            &self,
            backend_session_id: &str,
        ) -> Result<(), LocalChatSessionError> {
            self.running.lock().unwrap().remove(backend_session_id);
            Ok(())
        }
    }

    let harness = Arc::new(PostWriteCrashHarness {
        running: Mutex::new(BTreeSet::new()),
        starts: Mutex::new(Vec::new()),
        sends: Mutex::new(Vec::new()),
    });
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![harness.clone()]);
    let early = input("chat-1", "chat-1-0", "model-a", None);
    let create = input("chat-1", "chat-1-0", "model-a", Some("edit file once"));

    assert!(manager
        .prewarm_session_with_runtime(early, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap());

    let result = manager
        .create_session_with_runtime(create, LocalChatRuntime::inert_for_tests())
        .await;

    assert!(matches!(result, Err(LocalChatSessionError::SendFailed(_))));
    assert_eq!(
        *harness.starts.lock().unwrap(),
        vec![("chat-1-0".to_string(), None)],
        "must not spawn a second session after a post-stdin failure"
    );
    assert_eq!(
        *harness.sends.lock().unwrap(),
        vec![("chat-1-0".to_string(), "edit file once".to_string())],
        "must not resend initial_prompt"
    );
}

#[tokio::test]
async fn adopt_died_fallback_keeps_replacement_registered_when_standby_on_exit_fires() {
    struct DyingStandbyHarness {
        standby_runtime: Mutex<Option<LocalChatRuntime>>,
        live: Mutex<BTreeSet<String>>,
        starts: Mutex<Vec<(String, Option<String>)>>,
        sends: Mutex<Vec<(String, String)>>,
    }

    #[async_trait]
    impl LocalChatHarness for DyingStandbyHarness {
        fn kind(&self) -> LocalChatHarnessKind {
            LocalChatHarnessKind::Claude
        }

        async fn info(&self) -> LocalChatHarnessInfo {
            LocalChatHarnessInfo {
                harness: LocalChatHarnessKind::Claude,
                label: "Claude".into(),
                available: true,
                unavailable_reason: None,
                default_model_id: Some("model-a".into()),
                models: Vec::new(),
                default_reasoning_effort: None,
                reasoning_efforts: Vec::new(),
                speed_tiers: Vec::new(),
                permission_modes: None,
                personality_options: None,
                supports_resume: true,
            }
        }

        fn starts_sessions_ahead(&self) -> bool {
            true
        }

        async fn create_session(
            &self,
            input: HarnessCreateSessionInput,
            runtime: LocalChatRuntime,
        ) -> Result<(), LocalChatSessionError> {
            self.starts.lock().unwrap().push((
                input.backend_session_id.clone(),
                input.initial_prompt.clone(),
            ));
            if input.initial_prompt.is_none() {
                *self.standby_runtime.lock().unwrap() = Some(runtime);
            } else {
                self.live.lock().unwrap().insert(input.backend_session_id);
            }
            Ok(())
        }

        async fn has_session(&self, backend_session_id: &str) -> bool {
            self.live.lock().unwrap().contains(backend_session_id)
        }

        async fn send_message(
            &self,
            backend_session_id: &str,
            content: &str,
            _settings: LocalChatTurnSettings,
        ) -> Result<(), LocalChatSessionError> {
            if let Some(runtime) = self.standby_runtime.lock().unwrap().take() {
                // Simulate standby exiting after bind_session attached on_exit,
                // before returning SessionNotFound to trigger Adoption::Died.
                runtime.notify_exit();
                return Err(LocalChatSessionError::SessionNotFound(
                    backend_session_id.to_string(),
                ));
            }
            self.sends
                .lock()
                .unwrap()
                .push((backend_session_id.to_string(), content.to_string()));
            Ok(())
        }

        async fn interrupt_turn(
            &self,
            _backend_session_id: &str,
            _turn_id: Option<&str>,
        ) -> Result<(), LocalChatSessionError> {
            Ok(())
        }

        async fn close_session(
            &self,
            backend_session_id: &str,
        ) -> Result<(), LocalChatSessionError> {
            self.live.lock().unwrap().remove(backend_session_id);
            Ok(())
        }
    }

    let harness = Arc::new(DyingStandbyHarness {
        standby_runtime: Mutex::new(None),
        live: Mutex::new(BTreeSet::new()),
        starts: Mutex::new(Vec::new()),
        sends: Mutex::new(Vec::new()),
    });
    let manager = LocalChatSessionManager::with_harnesses_for_tests(vec![harness.clone()]);
    let early = input("chat-1", "chat-1-0", "model-a", None);
    let create = input("chat-1", "chat-1-0", "model-a", Some("hello"));

    assert!(manager
        .prewarm_session_with_runtime(early, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap());

    manager
        .create_session_with_runtime(create, LocalChatRuntime::inert_for_tests())
        .await
        .unwrap();

    assert!(
        manager.has_session("chat-1-0").await,
        "replacement session must remain registered after standby on_exit fires during adopt"
    );
    manager
        .send_message("chat-1-0", "follow up", LocalChatTurnSettings::default())
        .await
        .unwrap();
    assert_eq!(
        *harness.sends.lock().unwrap(),
        vec![("chat-1-0".to_string(), "follow up".to_string())]
    );
}
