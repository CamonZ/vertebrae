//! What the manager knows about each live runtime beyond its harness: the
//! persistent chat session it serves and its worktree recorder.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::worktree_delta::{resolve_recording_worktree, RecorderConfig, RecordingTap};
use crate::worktree_turns::TurnHold;
use crate::{LocalChatAnnotationStore, LocalChatSessionError};

#[derive(Default)]
pub(super) struct Recordings {
    live: Arc<Mutex<HashMap<String, Recording>>>,
    /// Where recorders write; without one, recording stays off.
    pub(super) store: Option<LocalChatAnnotationStore>,
    pub(super) config: RecorderConfig,
}

#[derive(Clone)]
struct Recording {
    chat_session_id: String,
    project_root: Option<String>,
    tap: RecordingTap,
    turns: TurnHold,
}

impl Recordings {
    /// Notes a runtime that just became live. It records nothing until it
    /// is given a worktree.
    pub(super) fn begin(
        &self,
        backend_session_id: &str,
        chat_session_id: &str,
        project_root: Option<String>,
        (tap, turns): (RecordingTap, TurnHold),
    ) {
        self.lock().insert(
            backend_session_id.to_string(),
            Recording {
                chat_session_id: chat_session_id.to_string(),
                project_root,
                tap,
                turns,
            },
        );
    }

    /// Sets, replaces or clears the worktree a live runtime records into. A
    /// changed target stops the old recorder and starts a fresh one; an
    /// invalid target leaves recording off.
    pub(super) async fn retarget(
        &self,
        backend_session_id: &str,
        worktree_path: Option<String>,
        intended_branch: Option<String>,
    ) -> Result<(), LocalChatSessionError> {
        let recording = self.lock().get(backend_session_id).cloned();
        let Recording {
            chat_session_id,
            project_root,
            tap,
            turns,
        } = recording.ok_or_else(|| {
            LocalChatSessionError::SessionNotFound(backend_session_id.to_string())
        })?;
        let Some(worktree_path) = worktree_path else {
            log::info!("[LOCAL_CHAT] recording cleared for session {backend_session_id}");
            turns.work_in(None);
            tap.stop();
            return Ok(());
        };
        let resolved = tokio::task::spawn_blocking(move || {
            resolve_recording_worktree(project_root.as_deref(), &worktree_path)
        })
        .await
        .unwrap_or_else(|error| Err(error.to_string()));
        let worktree = match resolved {
            Ok(worktree) => worktree,
            Err(error) => {
                log::warn!(
                    "[LOCAL_CHAT] recording target rejected for session {backend_session_id}: {error}"
                );
                tap.stop();
                return Err(LocalChatSessionError::InvalidRecordingWorktree(error));
            }
        };
        turns.work_in(Some(worktree.clone()));
        if tap.targets(&worktree, intended_branch.as_deref()) {
            log::info!(
                "[LOCAL_CHAT] recording already targets {} for session {backend_session_id}",
                worktree.display()
            );
            return Ok(());
        }
        let Some(store) = self.store.clone() else {
            log::warn!("[LOCAL_CHAT] no annotation store; worktree recording is off");
            return Ok(());
        };
        // A runtime closed while the target was resolving stays stopped.
        if !self.lock().contains_key(backend_session_id) {
            log::info!("[LOCAL_CHAT] runtime {backend_session_id} closed before recording started");
            return Ok(());
        }
        log::info!(
            "[LOCAL_CHAT] recording started for session {backend_session_id} (chat {chat_session_id}) in {}",
            worktree.display()
        );
        tap.start(
            chat_session_id,
            (worktree, intended_branch),
            store,
            self.config,
        );
        Ok(())
    }

    /// Stops and forgets one runtime's recorder.
    pub(super) fn end(&self, backend_session_id: &str) {
        if let Some(recording) = self.lock().remove(backend_session_id) {
            recording.tap.stop();
        }
    }

    pub(super) fn end_handle(&self) -> impl FnOnce(&str) + Send + 'static {
        let live = Arc::clone(&self.live);
        move |backend_session_id: &str| {
            let mut guard = live.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(recording) = guard.remove(backend_session_id) {
                recording.tap.stop();
            }
        }
    }

    pub(super) fn end_all(&self) {
        for (_, recording) in self.lock().drain() {
            recording.tap.stop();
        }
    }

    /// Each runtime's backend session id with the chat session it serves.
    pub(super) fn chat_session_ids(&self) -> Vec<(String, String)> {
        self.lock()
            .iter()
            .map(|(backend_session_id, recording)| {
                (
                    backend_session_id.clone(),
                    recording.chat_session_id.clone(),
                )
            })
            .collect()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Recording>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
