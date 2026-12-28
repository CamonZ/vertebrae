//! Turns that change one worktree's files, through real sessions.

use std::path::Path;

use super::*;
use crate::worktree_turns::{ChatTurns, EditTurn, ReviewEdits, TurnHold, WorktreeTurns};
use crate::LocalChatEvent;

/// What the record of edits was told, and whether anything else could change
/// the worktree just then.
struct Edits {
    turns: WorktreeTurns,
    worktree: std::path::PathBuf,
    told: Mutex<Vec<String>>,
}

impl Edits {
    fn note(&self, what: String) {
        assert!(self.turns.try_edit(&self.worktree).is_none());
        lock(&self.told).push(what);
    }

    fn told(&self) -> Vec<String> {
        lock(&self.told).clone()
    }
}

#[async_trait]
impl ReviewEdits for Edits {
    async fn asked(&self, _: &str, _: &Path, _: &str) -> Result<String, String> {
        Ok("edit".into())
    }

    async fn began(&self, id: &str, _: &Path) -> Result<(), String> {
        self.note(format!("{id} began"));
        Ok(())
    }

    async fn ended(&self, id: &str, outcome: EditOutcome) {
        tokio::task::yield_now().await;
        lock(&self.told).push(format!("{id} {outcome:?}"));
        // Nobody may begin before this returns.
        if lock(&self.told).iter().any(|told| told.ends_with("began")) {
            assert!(self.turns.try_edit(&self.worktree).is_none());
        }
    }
}

struct World {
    dir: tempfile::TempDir,
    turns: WorktreeTurns,
    edits: Arc<Edits>,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let turns = WorktreeTurns::default();
        let edits = Arc::new(Edits {
            turns: turns.clone(),
            worktree: dir.path().to_owned(),
            told: Mutex::default(),
        });
        Self { dir, turns, edits }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    async fn session(&self, hold: TurnHold) -> Live {
        let (mut runtime, events) = Runtime::capturing_for_tests();
        runtime.turn_hold = hold;
        let sessions = Sessions::default();
        let session = sessions
            .reserve(&input(), &runtime, &AcpLocalChatHarness::POLICY)
            .unwrap();
        let fake = fake_handle();
        session.publish(fake.clone()).await.unwrap();
        Live {
            _sessions: sessions,
            session,
            fake,
            events,
        }
    }

    async fn chat(&self) -> Live {
        let chat = ChatTurns::new(self.turns.clone(), self.path().to_str());
        self.session(TurnHold::Chat(Arc::new(chat))).await
    }

    async fn edit(&self) -> Live {
        let edits: Arc<dyn ReviewEdits> = self.edits.clone();
        let path = self.path().to_str().unwrap();
        let edit = EditTurn::new(edits, self.turns.clone(), path, "edit".into());
        self.session(TurnHold::Edit(edit)).await
    }

    fn free(&self) -> bool {
        self.turns.try_edit(self.path()).is_some()
    }
}

struct Live {
    _sessions: Sessions,
    session: Arc<InteractiveSession>,
    fake: Arc<Fake>,
    events: Arc<Mutex<Vec<LocalChatEvent>>>,
}

impl Live {
    async fn say(&self) {
        self.fake.turn.interrupted.store(false, Ordering::SeqCst);
        let sent = self
            .session
            .clone()
            .send("hello".into(), Settings::default());
        sent.await.unwrap();
    }

    /// Whether the provider has its turn.
    fn runs(&self) -> bool {
        self.session.active_turn().is_some()
    }

    async fn stop(&self) {
        self.session.interrupt(None).await.unwrap();
    }
}

async fn until(done: impl Fn() -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !done() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("it never came to that");
}

#[tokio::test]
async fn a_chat_and_edits_in_one_worktree_take_turns_and_say_so() {
    let world = World::new();
    let (chat, first, second) = (world.chat().await, world.edit().await, world.edit().await);

    chat.say().await;
    first.say().await;
    second.say().await;
    assert!(chat.runs() && !first.runs() && !second.runs());
    assert!(world.edits.told().is_empty());

    chat.stop().await;
    until(|| first.runs()).await;
    chat.say().await;
    assert!(!chat.runs() && !second.runs());
    let warned = |live: &Live| {
        lock(&live.events)
            .iter()
            .any(|event| matches!(event, LocalChatEvent::Warning(w) if w.warning == WAITS_FOR_EDIT))
    };
    assert!(warned(&chat) && !warned(&first));

    first.stop().await;
    until(|| second.runs()).await;
    assert!(!chat.runs());
    assert_eq!(
        world.edits.told(),
        ["edit began", "edit Stopped", "edit began"]
    );
    second.stop().await;
    until(|| chat.runs()).await;
    chat.stop().await;
    until(|| world.free()).await;
}

#[tokio::test]
async fn a_turn_that_waits_can_be_stopped_and_was_never_sent() {
    let world = World::new();
    let (chat, edit) = (world.chat().await, world.edit().await);
    chat.say().await;
    edit.say().await;

    edit.stop().await;
    until(|| !world.edits.told().is_empty()).await;

    assert_eq!(world.edits.told(), ["edit Stopped"]);
    assert!(!edit.fake.turn.interrupted.load(Ordering::SeqCst));
    let events = lock(&edit.events).clone();
    let started = events.iter().find_map(|event| match event {
        LocalChatEvent::TurnStarted(started) => Some(started.turn_id.clone()),
        _ => None,
    });
    assert!(started.is_some());
    assert!(events.iter().any(|event| matches!(event, LocalChatEvent::End(end)
        if end.completion_status.as_deref() == Some("interrupted") && Some(&end.turn_id) == started.as_ref())));
    chat.stop().await;
    until(|| world.free()).await;
}

#[tokio::test]
async fn an_edits_session_is_for_one_edit_and_closing_it_ends_that() {
    let world = World::new();
    let edit = world.edit().await;
    edit.say().await;
    until(|| edit.runs()).await;

    edit.session.clone().close().await.unwrap();
    until(|| world.free()).await;
    assert_eq!(world.edits.told(), ["edit began", "edit Stopped"]);

    let again = world.edit().await;
    again.say().await;
    until(|| again.runs()).await;
    again.stop().await;
    until(|| world.free()).await;
    let refused = again
        .session
        .clone()
        .send("hello".into(), Settings::default())
        .await;
    assert!(matches!(refused, Err(Error::SendFailed(_))), "{refused:?}");
}
