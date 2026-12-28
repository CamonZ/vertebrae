//! Who may change a worktree's files now.
//!
//! Turns of chats share a worktree, as they always did. An edit asked for in a
//! discussion of a review has it to itself, so what changed meanwhile is that
//! edit's. Who comes later waits, in the order they came.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Chat,
    Edit,
}

#[derive(Default)]
struct Worktree {
    chats: usize,
    editing: bool,
    waiting: VecDeque<(Kind, oneshot::Sender<WorktreeHold>)>,
}

impl Worktree {
    fn admits(&self, kind: Kind) -> bool {
        !self.editing && (kind == Kind::Chat || self.chats == 0)
    }

    fn take(&mut self, kind: Kind) {
        match kind {
            Kind::Chat => self.chats += 1,
            Kind::Edit => self.editing = true,
        }
    }

    /// Who is first in the queue, if they need wait no longer.
    fn next(&mut self) -> Option<(Kind, oneshot::Sender<WorktreeHold>)> {
        let (kind, _) = self.waiting.front()?;
        self.admits(*kind).then(|| self.waiting.pop_front())?
    }

    fn unused(&self) -> bool {
        self.chats == 0 && !self.editing && self.waiting.is_empty()
    }
}

/// The worktrees of one daemon whose files are being changed.
#[derive(Clone, Default)]
pub struct WorktreeTurns(Arc<Mutex<HashMap<PathBuf, Worktree>>>);

/// A turn's hold on one worktree, given back when dropped.
#[must_use]
pub struct WorktreeHold {
    turns: WorktreeTurns,
    worktree: PathBuf,
    kind: Kind,
}

impl std::fmt::Debug for WorktreeHold {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:?} in {}", self.kind, self.worktree.display())
    }
}

impl Drop for WorktreeHold {
    fn drop(&mut self) {
        let kind = self.kind;
        self.turns.moved(&self.worktree, |worktree| match kind {
            Kind::Chat => worktree.chats -= 1,
            Kind::Edit => worktree.editing = false,
        });
    }
}

/// A place in a worktree's queue, given up when dropped.
struct Place {
    turns: WorktreeTurns,
    worktree: PathBuf,
    hold: oneshot::Receiver<WorktreeHold>,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.hold.close();
        self.turns.moved(&self.worktree, |_| {});
    }
}

impl WorktreeTurns {
    fn lock(&self) -> MutexGuard<'_, HashMap<PathBuf, Worktree>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hold(&self, path: &Path, kind: Kind) -> WorktreeHold {
        WorktreeHold {
            turns: self.clone(),
            worktree: path.to_owned(),
            kind,
        }
    }

    /// Let in whoever's turn it is; the holds of those who stopped waiting
    /// meanwhile.
    fn admit(&self, path: &Path, worktree: &mut Worktree) -> Vec<WorktreeHold> {
        let mut refused = Vec::new();
        worktree.waiting.retain(|(_, waiting)| !waiting.is_closed());
        while let Some((kind, waiting)) = worktree.next() {
            worktree.take(kind);
            refused.extend(waiting.send(self.hold(path, kind)).err());
        }
        refused
    }

    /// Something was given back or given up in `path`.
    fn moved(&self, path: &Path, change: impl FnOnce(&mut Worktree)) {
        let mut worktrees = self.lock();
        let Some(worktree) = worktrees.get_mut(path) else {
            return;
        };
        change(worktree);
        let refused = self.admit(path, worktree);
        if worktree.unused() {
            worktrees.remove(path);
        }

        // Dropping a refused hold comes back here.
        drop(worktrees);
        drop(refused);
    }

    /// The hold, or a place in the queue for it.
    fn ask(&self, path: &Path, kind: Kind) -> Result<WorktreeHold, Place> {
        let mut worktrees = self.lock();
        let worktree = worktrees.entry(path.to_owned()).or_default();
        if worktree.waiting.is_empty() && worktree.admits(kind) {
            worktree.take(kind);
            return Ok(self.hold(path, kind));
        }
        let (sender, hold) = oneshot::channel();
        worktree.waiting.push_back((kind, sender));
        Err(Place {
            turns: self.clone(),
            worktree: path.to_owned(),
            hold,
        })
    }

    /// A hold for an edit if nobody changes `path`'s files or waits to.
    pub fn try_edit(&self, path: &Path) -> Option<WorktreeHold> {
        self.ask(&worktree_of(path), Kind::Edit).ok()
    }

    /// Count a turn already under way as one in `path` too. It cannot wait
    /// for an edit there: it holds other worktrees that edit may wait for.
    fn join(&self, path: &Path) -> WorktreeHold {
        self.lock()
            .entry(path.to_owned())
            .or_default()
            .take(Kind::Chat);
        self.hold(path, Kind::Chat)
    }
}

/// The checkout `path` is in, by its one true path.
fn worktree_of(path: &Path) -> PathBuf {
    let root = git2::Repository::discover(path)
        .ok()
        .and_then(|repository| repository.workdir().map(Path::to_owned));
    let root = root.as_deref().unwrap_or(path);

    root.canonicalize().unwrap_or_else(|_| root.to_owned())
}

/// Wait for `asked`, telling `waits` first if it takes a wait.
async fn answer(
    asked: Result<WorktreeHold, Place>,
    waits: &mut (dyn FnMut() + Send),
) -> Option<WorktreeHold> {
    match asked {
        Ok(hold) => Some(hold),
        Err(mut place) => {
            waits();
            (&mut place.hold).await.ok()
        }
    }
}

#[derive(Default)]
struct ChatState {
    /// Where its association says it works, if that is elsewhere.
    recording: Option<PathBuf>,
    /// What the turn under way holds.
    held: Option<Vec<WorktreeHold>>,
}

/// The worktrees one chat's turns may change.
pub(crate) struct ChatTurns {
    turns: WorktreeTurns,
    working_dir: Option<PathBuf>,
    state: Mutex<ChatState>,
}

impl ChatTurns {
    pub(crate) fn new(turns: WorktreeTurns, working_dir: Option<&str>) -> Self {
        Self {
            turns,
            working_dir: working_dir.map(|path| worktree_of(Path::new(path))),
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ChatState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn worktrees(&self) -> Vec<PathBuf> {
        let recording = self.lock().recording.clone();
        // Everyone takes them in one order, so nobody waits in a circle.
        let mut all: Vec<_> = self
            .working_dir
            .clone()
            .into_iter()
            .chain(recording)
            .collect();
        all.sort();
        all.dedup();
        all
    }

    async fn begin(&self, waits: &mut (dyn FnMut() + Send)) {
        let mut held = Vec::new();
        for worktree in self.worktrees() {
            held.extend(answer(self.turns.ask(&worktree, Kind::Chat), waits).await);
        }
        self.lock().held = Some(held);
        self.hold_recording();
    }

    /// The chat works in `worktree` from now on, also in the turn under way.
    pub(crate) fn work_in(&self, worktree: Option<PathBuf>) {
        self.lock().recording = worktree.map(|path| worktree_of(&path));
        self.hold_recording();
    }

    fn hold_recording(&self) {
        let ChatState { recording, held } = &mut *self.lock();
        let (Some(worktree), Some(held)) = (recording, held) else {
            return;
        };
        if held.iter().all(|hold| hold.worktree != *worktree) {
            held.push(self.turns.join(worktree));
        }
    }

    fn end(&self) {
        let held = self.lock().held.take();
        drop(held);
    }
}

/// How an edit's turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditOutcome {
    Done,
    Failed(String),
    /// The user stopped it, or its session was closed.
    Stopped,
}

/// Keeps the record of edits asked for in a review's discussions. The
/// daemon's reviews do; without one, no discussion may edit.
#[async_trait::async_trait]
pub trait ReviewEdits: Send + Sync {
    /// Note an edit of `discussion_id` as waiting; its ID, or why there can be
    /// none.
    async fn asked(
        &self,
        discussion_id: &str,
        worktree: &Path,
        request: &str,
    ) -> Result<String, String>;

    /// Nobody else changes the files from here until `ended` returns.
    async fn began(&self, edit_id: &str, worktree: &Path) -> Result<(), String>;

    /// It is over, also when it never began.
    async fn ended(&self, edit_id: &str, outcome: EditOutcome);
}

enum EditState {
    Waiting,
    Running(WorktreeHold),
    Over,
}

/// The one edit a discussion's session is for.
pub(crate) struct EditTurn {
    edits: Arc<dyn ReviewEdits>,
    turns: WorktreeTurns,
    worktree: PathBuf,
    id: String,
    state: Mutex<EditState>,
}

impl EditTurn {
    pub(crate) fn new(
        edits: Arc<dyn ReviewEdits>,
        turns: WorktreeTurns,
        worktree: &str,
        id: String,
    ) -> Arc<Self> {
        Arc::new(Self {
            edits,
            turns,
            worktree: worktree_of(Path::new(worktree)),
            id,
            state: Mutex::new(EditState::Waiting),
        })
    }

    fn lock(&self) -> MutexGuard<'_, EditState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn waiting(&self) -> bool {
        matches!(*self.lock(), EditState::Waiting)
    }

    async fn begin(&self, waits: &mut (dyn FnMut() + Send)) -> Result<(), String> {
        const OVER: &str = "This edit is over. Ask for another.";
        if !self.waiting() {
            return Err(OVER.into());
        }
        let Some(hold) = answer(self.turns.ask(&self.worktree, Kind::Edit), waits).await else {
            return Err(OVER.into());
        };
        {
            let mut state = self.lock();
            if !matches!(*state, EditState::Waiting) {
                return Err(OVER.into());
            }
            *state = EditState::Running(hold);
        }
        self.edits.began(&self.id, &self.worktree).await
    }

    /// Note how it ended, once. The next one waits until that is done.
    pub(crate) fn end(&self, outcome: EditOutcome) {
        let state = std::mem::replace(&mut *self.lock(), EditState::Over);
        let hold = match state {
            EditState::Over => return,
            EditState::Waiting => None,
            EditState::Running(hold) => Some(hold),
        };
        let (edits, id) = (Arc::clone(&self.edits), self.id.clone());
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            // The daemon is going down. It settles the edit when it is back.
            return;
        };
        runtime.spawn(async move {
            edits.ended(&id, outcome).await;
            drop(hold);
        });
    }
}

impl Drop for EditTurn {
    fn drop(&mut self) {
        self.end(EditOutcome::Stopped);
    }
}

/// What a session's turns hold while they run.
#[derive(Clone, Default)]
pub(crate) enum TurnHold {
    /// It only reads.
    #[default]
    Nothing,
    Chat(Arc<ChatTurns>),
    Edit(Arc<EditTurn>),
}

impl TurnHold {
    /// Returns once a turn may change files, calling `waits` first if that
    /// takes a wait. A caller that gives up leaves nothing held.
    pub(crate) async fn begin(&self, waits: &mut (dyn FnMut() + Send)) -> Result<(), String> {
        match self {
            Self::Nothing => Ok(()),
            Self::Chat(chat) => {
                chat.begin(waits).await;
                Ok(())
            }
            Self::Edit(edit) => edit.begin(waits).await,
        }
    }

    pub(crate) fn end(&self, outcome: EditOutcome) {
        match self {
            Self::Nothing => {}
            Self::Chat(chat) => chat.end(),
            Self::Edit(edit) => edit.end(outcome),
        }
    }

    pub(crate) fn work_in(&self, worktree: Option<PathBuf>) {
        if let Self::Chat(chat) = self {
            chat.work_in(worktree);
        }
    }

    pub(crate) fn edits(&self) -> bool {
        matches!(self, Self::Edit(_))
    }
}

#[cfg(test)]
mod tests;
