//! Runs dictation sessions: one worker thread per session feeds the recognizer,
//! while the session's owner may stop or cancel it at any time.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError, Weak};

use uuid::Uuid;

use crate::capture::{Access, AudioFormat, AudioSink, CaptureDevice, CaptureStream, Input};
use crate::convert::SpeechConverter;
use crate::session::{DictationEvent, DictationFailure, DictationStartError, Sessions, Stop};
use crate::spectrum::{VoiceAnalyzer, VoiceFrame};

/// A speech engine.
pub trait Recognizer: Send + Sync {
    /// Prepares to transcribe one session. This runs on the session's thread,
    /// before microphone access is requested. The microphone opens only after
    /// it returns, so load slow models in the background and queue the audio.
    fn begin(&self, results: ResultSink) -> Result<Box<dyn Utterance>, DictationFailure>;
}

/// One session's audio, delivered on the session's thread. Results go to the
/// session's [`ResultSink`], from any thread. Dropping the utterance abandons it.
pub trait Utterance {
    /// Adds 16 kHz mono samples.
    fn accept(&mut self, samples: &[f32]) -> Result<(), DictationFailure>;

    /// All audio was delivered. The engine must now report a transcript, or a
    /// failure, through its [`ResultSink`]. It may do so after returning.
    fn finish(&mut self) -> Result<(), DictationFailure>;
}

/// Reports one session's results. Results that are late, repeated or out of
/// order are discarded.
#[derive(Clone)]
pub struct ResultSink {
    shared: Weak<Shared>,
    session: Uuid,
}

impl ResultSink {
    /// Shows a preview of the utterance so far. Previews may arrive out of
    /// order; one whose revision is not above the last shown is discarded.
    pub fn partial(&self, revision: u64, text: impl Into<String>) {
        if let Some(shared) = self.shared.upgrade() {
            let mut sessions = shared.sessions();
            if let Some(event) = sessions.partial(self.session, revision, text.into()) {
                (shared.publish)(event);
            }
        }
    }

    /// Ends the session with its transcript. Ignored until the user stops.
    pub fn finish(&self, text: impl Into<String>) {
        if let Some(shared) = self.shared.upgrade() {
            shared.end(self.session, |sessions| {
                sessions.finish(self.session, text.into())
            });
        }
    }

    pub fn fail(&self, failure: DictationFailure) {
        if let Some(shared) = self.shared.upgrade() {
            shared.fail(self.session, failure);
        }
    }
}

/// Dictation for one application. At most one session is active, and so at most
/// one microphone is open. Dropping it cancels the active session.
pub struct Dictation {
    shared: Arc<Shared>,
}

struct Shared {
    /// Never acquire `microphone` while holding this. Events are published
    /// under this lock, so they are in order and none follows a session's last.
    sessions: Mutex<Sessions>,
    /// Signalled when a session ends.
    ended: Condvar,
    /// The open microphone. A session's worker holds the lock while it opens the
    /// device, so whoever ends the session waits for that and then releases it.
    microphone: Mutex<Option<OpenMicrophone>>,
    /// The latest look at the voice. A worker skips a frame rather than wait for
    /// this lock, and acquires no other while holding it.
    voice: Mutex<Option<(Uuid, VoiceFrame)>>,
    device: Arc<dyn CaptureDevice>,
    recognizer: Arc<dyn Recognizer>,
    publish: Box<dyn Fn(DictationEvent) + Send + Sync>,
}

struct OpenMicrophone {
    session: Uuid,
    /// Tells the worker that the microphone was released.
    inputs: Sender<Input>,
    stream: Box<dyn CaptureStream>,
}

impl Dictation {
    /// `publish` receives every event. It must return quickly and must not call
    /// back into this value.
    pub fn new(
        device: Arc<dyn CaptureDevice>,
        recognizer: Arc<dyn Recognizer>,
        publish: impl Fn(DictationEvent) + Send + Sync + 'static,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                sessions: Mutex::default(),
                ended: Condvar::new(),
                microphone: Mutex::default(),
                voice: Mutex::default(),
                device,
                recognizer,
                publish: Box::new(publish),
            }),
        }
    }

    /// Starts a session under an ID the caller chose, so that it can recognize
    /// the session's events and cancel it from the first moment. What happens
    /// next, including a denied microphone, is reported by events.
    pub fn start(&self, session: Uuid) -> Result<(), DictationStartError> {
        {
            let mut sessions = self.shared.sessions();
            (self.shared.publish)(sessions.start(session)?);
        }
        let worker = Worker {
            shared: Arc::clone(&self.shared),
            session,
        };
        let spawned = std::thread::Builder::new()
            .name("dictation-session".into())
            .spawn(move || worker.run());
        if let Err(error) = spawned {
            tracing::warn!(%error, "could not start a dictation thread");
            self.shared
                .fail(session, DictationFailure::RecognizerUnavailable);
        }
        Ok(())
    }

    /// Ends the recording and asks for its transcript. The microphone is
    /// released when this returns. A session that was not recording yet is
    /// cancelled. Repeating this, or stopping an ended session, does nothing.
    pub fn stop(&self, session: Uuid) {
        let stop = {
            let mut sessions = self.shared.sessions();
            let stop = sessions.stop(session);
            if let Stop::Finish(event) = &stop {
                (self.shared.publish)(event.clone());
            }
            stop
        };
        match stop {
            Stop::Ignored => {}
            Stop::NotRecording => self.cancel(session),
            Stop::Finish(_) => {
                if let Some(inputs) = self.shared.release(session) {
                    // Fails only if the session was cancelled meanwhile.
                    let _ = inputs.send(Input::Stopped);
                }
            }
        }
    }

    /// Discards the session. The microphone is released when this returns, and
    /// no further event follows. Cancelling an ended session does nothing.
    pub fn cancel(&self, session: Uuid) {
        self.shared
            .end(session, |sessions| sessions.cancel(session));
    }

    /// What the voice sounds like now, while the session records. There is only
    /// ever the latest frame, so a caller that asks late or not at all costs
    /// the session nothing. Ask about 30 times a second.
    pub fn voice(&self, session: Uuid) -> Option<VoiceFrame> {
        if !self.shared.sessions().is_recording(session) {
            return None;
        }
        self.shared
            .voice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|(owner, _)| *owner == session)
            .map(|(_, frame)| frame.clone())
    }

    /// Cancels whichever session is active, for when its owner goes away.
    pub fn cancel_active(&self) {
        let active = self.shared.sessions().active();
        if let Some(session) = active {
            self.cancel(session);
        }
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.cancel_active();
    }
}

impl Shared {
    fn sessions(&self) -> MutexGuard<'_, Sessions> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn microphone(&self) -> MutexGuard<'_, Option<OpenMicrophone>> {
        self.microphone
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn fail(&self, session: Uuid, failure: DictationFailure) {
        self.end(session, |sessions| sessions.fail(session, failure));
    }

    fn end(&self, session: Uuid, end: impl FnOnce(&mut Sessions) -> Option<DictationEvent>) {
        let ended = {
            let mut sessions = self.sessions();
            let event = end(&mut sessions);
            let ended = event.is_some();
            if let Some(event) = event {
                (self.publish)(event);
            }
            ended
        };
        if ended {
            self.ended.notify_all();
            if let Some(inputs) = self.release(session) {
                // Wakes the worker, which then finds its session over.
                let _ = inputs.send(Input::Stopped);
            }
        }
    }

    fn wait_until_ended(&self, session: Uuid) {
        let mut sessions = self.sessions();
        while sessions.is_active(session) {
            sessions = self
                .ended
                .wait(sessions)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Closes the session's microphone if it is open.
    fn release(&self, session: Uuid) -> Option<Sender<Input>> {
        let mut microphone = self.microphone();
        let open = microphone.take_if(|open| open.session == session)?;
        drop(open.stream);
        Some(open.inputs)
    }

    /// Leaves a frame for whoever asks next.
    fn show(&self, session: Uuid, frame: VoiceFrame) {
        let mut voice = match self.voice.try_lock() {
            Ok(voice) => voice,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        *voice = Some((session, frame));
    }

    /// Opens the microphone unless the session ended meanwhile.
    fn open_microphone(&self, session: Uuid) -> Result<Option<Inputs>, DictationFailure> {
        let mut microphone = self.microphone();
        if !self.sessions().is_active(session) {
            return Ok(None);
        }
        // Left by a session that ended but has not reached `release` yet.
        *microphone = None;
        let (sender, receiver) = mpsc::channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let sink = AudioSink::new(sender.clone(), Arc::clone(&queued));
        let stream = self.device.open(sink)?;
        let recording = {
            let mut sessions = self.sessions();
            let event = sessions.recording(session);
            let recording = event.is_some();
            if let Some(event) = event {
                (self.publish)(event);
            }
            recording
        };
        // Otherwise the stream closes here, still under the microphone lock.
        Ok(recording.then(|| {
            *microphone = Some(OpenMicrophone {
                session,
                inputs: sender,
                stream,
            });
            Inputs { receiver, queued }
        }))
    }
}

struct Inputs {
    receiver: Receiver<Input>,
    queued: Arc<AtomicUsize>,
}

struct Worker {
    shared: Arc<Shared>,
    session: Uuid,
}

impl Worker {
    fn run(self) {
        if let Err(failure) = self.transcribe() {
            self.shared.fail(self.session, failure);
        }
    }

    fn transcribe(&self) -> Result<(), DictationFailure> {
        // Without an engine there is no reason to ask for the microphone.
        let mut utterance = self.shared.recognizer.begin(ResultSink {
            shared: Arc::downgrade(&self.shared),
            session: self.session,
        })?;
        if !self.is_active() {
            return Ok(());
        }
        if self.shared.device.request_access() == Access::Denied {
            return Err(DictationFailure::MicrophoneDenied);
        }
        let Some(inputs) = self.shared.open_microphone(self.session)? else {
            return Ok(());
        };
        let mut speech = Speech::default();
        let mut analyzer = VoiceAnalyzer::default();
        for input in inputs.receiver {
            if !self.is_active() {
                return Ok(());
            }
            match input {
                Input::Audio { format, samples } => {
                    inputs.queued.fetch_sub(samples.len(), Ordering::Relaxed);
                    let samples = speech.convert(format, &samples)?;
                    if let Some(frame) = analyzer.push(&samples) {
                        self.shared.show(self.session, frame);
                    }
                    if !samples.is_empty() {
                        utterance.accept(&samples)?;
                    }
                }
                Input::Failed(failure) => return Err(failure),
                Input::Stopped => {
                    let rest = speech.finish();
                    if !rest.is_empty() {
                        utterance.accept(&rest)?;
                    }
                    utterance.finish()?;
                    // The transcript may still be on its way.
                    self.shared.wait_until_ended(self.session);
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn is_active(&self) -> bool {
        self.shared.sessions().is_active(self.session)
    }
}

impl Drop for Worker {
    /// An engine that panics ends the session instead of leaving it active.
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.shared
                .fail(self.session, DictationFailure::RecognizerFailed);
        }
    }
}

/// The session's audio at 16 kHz mono, across changes of the device's format.
#[derive(Default)]
struct Speech(Option<(AudioFormat, SpeechConverter)>);

impl Speech {
    fn convert(
        &mut self,
        format: AudioFormat,
        samples: &[f32],
    ) -> Result<Vec<f32>, DictationFailure> {
        let mut converted = Vec::new();
        if self
            .0
            .as_ref()
            .is_some_and(|(current, _)| *current != format)
        {
            converted = self.finish();
        }
        if self.0.is_none() {
            let converter = SpeechConverter::new(format).map_err(|error| {
                tracing::warn!(%error, "unsupported microphone format");
                DictationFailure::MicrophoneUnavailable
            })?;
            self.0 = Some((format, converter));
        }
        if let Some((_, converter)) = &mut self.0 {
            converted.extend(converter.push(samples));
        }
        Ok(converted)
    }

    fn finish(&mut self) -> Vec<f32> {
        self.0
            .take()
            .map(|(_, converter)| converter.finish())
            .unwrap_or_default()
    }
}
