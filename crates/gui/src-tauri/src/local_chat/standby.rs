//! Provider sessions started ahead of their first turn.
//!
//! A provider process takes seconds to start. Starting it while the user is
//! still writing moves that wait off the first turn. A session started this
//! way stands by, for one chat and one launch, until that chat is created
//! with the same launch and takes it. Until then it belongs to nothing else:
//! it is not a live session, its events are kept back, and the pool closes
//! it when the launch changes, the draft is dropped, it has stood by too
//! long, a newer standby needs its place, or every session is closed.

use std::{
    future::Future,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use tokio::task::{JoinHandle, JoinSet};

use crate::local_chat::{
    CreateLocalChatSessionInput, LocalChatHarness, LocalChatProviderSelection, LocalChatRuntime,
    LocalChatSessionError,
};

/// Sessions standing by at once. A user has one draft in focus; the second
/// place covers switching between two.
const STANDBYS: usize = 2;

/// How long a session stands by before its process is given up.
const IDLE: Duration = Duration::from_secs(5 * 60);

/// Longest the pool waits for one standby's provider to close.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) struct StandbyPool {
    /// The chats that have, had, or are being started a standby; the one
    /// whose standby started longest ago first.
    chats: Mutex<Vec<Chat>>,
    /// Standbys being closed in the background.
    retiring: Mutex<JoinSet<()>>,
    idle: Duration,
}

impl Default for StandbyPool {
    fn default() -> Self {
        Self::with_idle(IDLE)
    }
}

/// One chat's place in the pool.
struct Chat {
    chat_session_id: String,
    slot: Slot,
}

/// A chat's standby, if it has one. Locked while that standby starts, so
/// the chat created meanwhile waits for the session being started for it;
/// other chats are not kept waiting.
type Slot = Arc<tokio::sync::Mutex<Option<Standby>>>;

/// A started session no chat has taken yet.
pub(crate) struct Standby {
    /// What it was started with; it has no first turn.
    launch: CreateLocalChatSessionInput,
    pub(crate) harness: Arc<dyn LocalChatHarness>,
    /// Keeps the session's events back until they are released.
    pub(crate) runtime: LocalChatRuntime,
    _expiry: Expiry,
}

/// The task that gives a standby up once it has idled; stopped with it.
struct Expiry(JoinHandle<()>);

impl Drop for Expiry {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Standby {
    fn backend_session_id(&self) -> &str {
        &self.launch.backend_session_id
    }

    /// Closes the provider session. Its kept-back events go with it.
    pub(crate) async fn close(self) {
        let id = self.backend_session_id();
        match tokio::time::timeout(CLOSE_TIMEOUT, self.harness.close_session(id)).await {
            Ok(Ok(())) | Ok(Err(LocalChatSessionError::SessionNotFound(_))) => {}
            Ok(Err(error)) => log::warn!("[LOCAL_CHAT] standby {id} did not close: {error}"),
            Err(_) => log::error!("[LOCAL_CHAT] standby {id} timed out closing"),
        }
    }
}

impl StandbyPool {
    pub(crate) fn with_idle(idle: Duration) -> Self {
        Self {
            chats: Mutex::default(),
            retiring: Mutex::default(),
            idle,
        }
    }

    /// Has a session stand by for `launch`'s chat. One already standing by
    /// for the same launch is kept; one for another launch of that chat is
    /// closed and replaced, as is the oldest when the pool is full. Returns
    /// whether one stands by: none is started under an id that `is_live`,
    /// which is asked only once no other early start of this chat is under
    /// way, nor while every place is taken by standbys still starting.
    #[expect(
        clippy::too_many_arguments,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(crate) async fn stand_by(
        self: &Arc<Self>,
        launch: CreateLocalChatSessionInput,
        provider: Option<LocalChatProviderSelection>,
        harness: Arc<dyn LocalChatHarness>,
        runtime: LocalChatRuntime,
        is_live: impl Future<Output = bool>,
    ) -> Result<bool, LocalChatSessionError> {
        let launch = without_first_turn(&launch);
        let slot = self.slot(&launch.chat_session_id);
        let mut standing = slot.lock().await;
        if is_live.await {
            return Ok(false);
        }
        if let Some(replaced) = standing.take() {
            if replaced.launch == launch {
                *standing = Some(replaced);
                return Ok(true);
            }
            if replaced.backend_session_id() == launch.backend_session_id {
                // Its id is about to start again.
                replaced.close().await;
            } else {
                self.retire(replaced);
            }
        }
        if !self.make_room(&launch.chat_session_id) {
            return Ok(false);
        }
        let runtime = runtime.holding_events();
        harness
            .create_session(launch.clone().into_harness_input(provider), runtime.clone())
            .await?;
        *standing = Some(Standby {
            _expiry: self.expiry(&launch),
            launch,
            harness,
            runtime,
        });
        Ok(true)
    }

    /// The session standing by for exactly what `input` asks, apart from
    /// its first turn. One standing by for another launch of that chat is
    /// closed instead.
    pub(crate) async fn take(&self, input: &CreateLocalChatSessionInput) -> Option<Standby> {
        let standby = self.vacate(&input.chat_session_id).await?;
        if standby.launch == without_first_turn(input) {
            return Some(standby);
        }
        if standby.backend_session_id() == input.backend_session_id {
            // The caller starts a session under this id next.
            standby.close().await;
        } else {
            self.retire(standby);
        }
        None
    }

    /// Gives up the session standing by for `chat_session_id`, if any.
    pub(crate) async fn release(&self, chat_session_id: &str) {
        if let Some(standby) = self.vacate(chat_session_id).await {
            self.retire(standby);
        }
    }

    /// Closes every standby, those still starting once they have started,
    /// and waits for those already closing.
    pub(crate) async fn drain(&self) {
        let chats = std::mem::take(&mut *self.lock_chats());
        futures::future::join_all(chats.into_iter().map(|chat| async move {
            let standby = chat.slot.lock().await.take();
            if let Some(standby) = standby {
                standby.close().await;
            }
        }))
        .await;
        self.settled().await;
    }

    /// Waits for the standbys closing in the background.
    pub(crate) async fn settled(&self) {
        let mut retiring = std::mem::take(&mut *self.lock_retiring());
        while retiring.join_next().await.is_some() {}
    }

    /// `chat_session_id`'s slot, last in line until a standby starts in it.
    fn slot(&self, chat_session_id: &str) -> Slot {
        let mut chats = self.lock_chats();
        if let Some(chat) = chats
            .iter()
            .find(|chat| chat.chat_session_id == chat_session_id)
        {
            return Arc::clone(&chat.slot);
        }
        let slot = Slot::default();
        chats.push(Chat {
            chat_session_id: chat_session_id.to_string(),
            slot: Arc::clone(&slot),
        });
        slot
    }

    /// Takes `chat_session_id`'s standby out of the pool, once any early
    /// start of it under way has finished.
    async fn vacate(&self, chat_session_id: &str) -> Option<Standby> {
        let slot = self
            .lock_chats()
            .iter()
            .find(|chat| chat.chat_session_id == chat_session_id)
            .map(|chat| Arc::clone(&chat.slot))?;
        let standby = slot.lock().await.take();
        standby
    }

    /// Leaves a place free for `chat_session_id`, whose slot the caller
    /// holds, by retiring the oldest standbys of other chats; the chat goes
    /// last in line. Returns whether there is a place: standbys still
    /// starting cannot be retired.
    fn make_room(&self, chat_session_id: &str) -> bool {
        let mut chats = self.lock_chats();
        let mut others = 0;
        let mut retired = Vec::new();
        // Newest first, so the ones over the limit are the oldest.
        for chat in chats.iter().rev() {
            if chat.chat_session_id == chat_session_id {
                continue;
            }
            match chat.slot.try_lock() {
                Ok(mut standing) if others + 1 >= STANDBYS => retired.extend(standing.take()),
                Ok(standing) => others += usize::from(standing.is_some()),
                // Starting, or being taken.
                Err(_) => others += 1,
            }
        }
        for standby in retired {
            self.retire(standby);
        }
        // Chats nothing stands by for, and nobody is at, are forgotten.
        chats.retain(|chat| {
            chat.chat_session_id == chat_session_id
                || Arc::strong_count(&chat.slot) > 1
                || chat
                    .slot
                    .try_lock()
                    .is_ok_and(|standing| standing.is_some())
        });
        if let Some(at) = chats
            .iter()
            .position(|chat| chat.chat_session_id == chat_session_id)
        {
            let chat = chats.remove(at);
            chats.push(chat);
        }
        others < STANDBYS
    }

    fn expiry(self: &Arc<Self>, launch: &CreateLocalChatSessionInput) -> Expiry {
        let pool: Weak<Self> = Arc::downgrade(self);
        let idle = self.idle;
        let chat_session_id = launch.chat_session_id.clone();
        let backend_session_id = launch.backend_session_id.clone();
        Expiry(tokio::spawn(async move {
            tokio::time::sleep(idle).await;
            let Some(pool) = pool.upgrade() else {
                return;
            };
            let Some(slot) = pool
                .lock_chats()
                .iter()
                .find(|chat| chat.chat_session_id == chat_session_id)
                .map(|chat| Arc::clone(&chat.slot))
            else {
                return;
            };
            let mut standing = slot.lock().await;
            if let Some(expired) =
                standing.take_if(|standby| standby.backend_session_id() == backend_session_id)
            {
                // Moved into the closing task, so this one is not stopped
                // before it has handed the standby over.
                pool.retire(expired);
            }
        }))
    }

    /// Closes `standby` in the background.
    fn retire(&self, standby: Standby) {
        let mut retiring = self.lock_retiring();
        while retiring.try_join_next().is_some() {}
        retiring.spawn(standby.close());
    }

    fn lock_chats(&self) -> std::sync::MutexGuard<'_, Vec<Chat>> {
        self.chats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_retiring(&self) -> std::sync::MutexGuard<'_, JoinSet<()>> {
        self.retiring.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn without_first_turn(input: &CreateLocalChatSessionInput) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        initial_prompt: None,
        ..input.clone()
    }
}

#[cfg(test)]
mod tests;
