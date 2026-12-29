//! The session state machine: which session is active, how far it got and what
//! it may still report. It performs no I/O; `service` carries out its decisions.
//!
//! ```text
//! start -> Starting -> Recording -> Transcribing -> final
//!             |            |             |
//!             +------------+-------------+--> cancelled or error
//! ```
//!
//! An ended session leaves the machine, so whatever still arrives for it has
//! nothing to act on. `verification/dictation/Dictation.tla` models this.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Something that happened to one session. A session's last event is its only
/// `final`, `error` or `cancelled` one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DictationEvent {
    pub session_id: Uuid,
    pub update: DictationUpdate,
}

// Variants have plain comments: exported ones leave trailing spaces in the
// generated TypeScript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DictationUpdate {
    Status { status: DictationStatus },
    // A preview of the whole utterance so far. It replaces the previous one.
    Partial { text: String },
    // The transcript. Empty when nothing was said.
    Final { text: String },
    Error { error: DictationFailure },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum DictationStatus {
    // Waiting for the recognizer, microphone access or the device.
    Starting,
    Recording,
    // The microphone is released and the transcript is pending.
    Transcribing,
    Cancelled,
}

/// Why a session ended without a transcript. A new session may be started after
/// any of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum DictationFailure {
    #[error("microphone access is denied")]
    MicrophoneDenied,
    #[error("no usable microphone")]
    MicrophoneUnavailable,
    #[error("the microphone was disconnected")]
    MicrophoneLost,
    #[error("speech recognition is not available")]
    RecognizerUnavailable,
    #[error("speech recognition failed")]
    RecognizerFailed,
    #[error("speech recognition fell too far behind the microphone")]
    AudioOverrun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum DictationStartError {
    #[error("another dictation session is active")]
    Busy,
    #[error("this dictation session ID was already used")]
    SessionReused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Starting,
    Recording,
    Transcribing,
}

/// What the caller of [`Sessions::stop`] has to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The session was already stopped or is over.
    Ignored,
    /// There is no audio to transcribe. Cancel the session.
    NotRecording,
    /// Release the microphone, then have the recognizer finish.
    Finish(DictationEvent),
}

#[derive(Debug)]
struct Active {
    id: Uuid,
    stage: Stage,
    preview: Option<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct Sessions {
    active: Option<Active>,
    used: HashSet<Uuid>,
}

impl Sessions {
    pub(crate) fn start(&mut self, id: Uuid) -> Result<DictationEvent, DictationStartError> {
        if self.active.is_some() {
            return Err(DictationStartError::Busy);
        }
        if !self.used.insert(id) {
            return Err(DictationStartError::SessionReused);
        }
        self.active = Some(Active {
            id,
            stage: Stage::Starting,
            preview: None,
        });
        Ok(status(id, DictationStatus::Starting))
    }

    pub(crate) fn active(&self) -> Option<Uuid> {
        self.active.as_ref().map(|active| active.id)
    }

    pub(crate) fn is_active(&self, id: Uuid) -> bool {
        self.active() == Some(id)
    }

    pub(crate) fn is_recording(&self, id: Uuid) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.id == id && active.stage == Stage::Recording)
    }

    /// The microphone is open.
    pub(crate) fn recording(&mut self, id: Uuid) -> Option<DictationEvent> {
        let active = self.active.as_mut().filter(|active| active.id == id)?;
        (active.stage == Stage::Starting).then(|| {
            active.stage = Stage::Recording;
            status(id, DictationStatus::Recording)
        })
    }

    pub(crate) fn stop(&mut self, id: Uuid) -> Stop {
        let Some(active) = self.active.as_mut().filter(|active| active.id == id) else {
            return Stop::Ignored;
        };
        match active.stage {
            Stage::Starting => Stop::NotRecording,
            Stage::Recording => {
                active.stage = Stage::Transcribing;
                Stop::Finish(status(id, DictationStatus::Transcribing))
            }
            Stage::Transcribing => Stop::Ignored,
        }
    }

    pub(crate) fn cancel(&mut self, id: Uuid) -> Option<DictationEvent> {
        self.end(id).then(|| status(id, DictationStatus::Cancelled))
    }

    pub(crate) fn fail(&mut self, id: Uuid, error: DictationFailure) -> Option<DictationEvent> {
        self.end(id)
            .then(|| event(id, DictationUpdate::Error { error }))
    }

    /// A preview counts only when it is newer than the last one shown.
    pub(crate) fn partial(
        &mut self,
        id: Uuid,
        revision: u64,
        text: String,
    ) -> Option<DictationEvent> {
        let active = self.active.as_mut().filter(|active| active.id == id)?;
        let stale = active.preview.is_some_and(|shown| revision <= shown);
        if active.stage == Stage::Starting || stale {
            return None;
        }
        active.preview = Some(revision);
        Some(event(id, DictationUpdate::Partial { text }))
    }

    /// Only the user ends an utterance, so a transcript counts after a stop.
    pub(crate) fn finish(&mut self, id: Uuid, text: String) -> Option<DictationEvent> {
        self.active
            .take_if(|active| active.id == id && active.stage == Stage::Transcribing)
            .map(|_| event(id, DictationUpdate::Final { text }))
    }

    fn end(&mut self, id: Uuid) -> bool {
        self.active.take_if(|active| active.id == id).is_some()
    }
}

fn event(session_id: Uuid, update: DictationUpdate) -> DictationEvent {
    DictationEvent { session_id, update }
}

fn status(id: Uuid, status: DictationStatus) -> DictationEvent {
    event(id, DictationUpdate::Status { status })
}
