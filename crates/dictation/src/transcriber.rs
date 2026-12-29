//! Transcribes sessions with a model that takes a whole utterance at once.
//!
//! One engine thread owns the model. While the user speaks it transcribes the
//! audio so far again and again, for the previews. Long audio is divided at
//! quiet moments into segments, so that this takes bounded time. Where it is
//! divided depends on the audio alone and not on when it arrived, and so does
//! the transcript.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::convert::SPEECH_SAMPLE_RATE;
use crate::service::{Recognizer, ResultSink, Utterance};
use crate::session::DictationFailure;
use crate::voice::{audible, is_invented, quietest_moment};

const SECOND: usize = SPEECH_SAMPLE_RATE as usize;
/// The model gets worse beyond this.
const LONGEST_SEGMENT: usize = 20 * SECOND;
const SHORTEST_SEGMENT: usize = 8 * SECOND;
/// New audio worth another preview.
const PREVIEW_STEP: usize = SECOND / 2;
/// How far the engine may fall behind before the session fails.
const MOST_WAITING: usize = 300 * SECOND;
/// The model takes most of a gigabyte, so it is unloaded when unused.
const KEEP_LOADED: Duration = Duration::from_secs(300);

/// A loaded model, used from one thread.
pub trait SpeechModel {
    /// The words in up to 20 seconds of 16 kHz mono audio, empty if there are none.
    fn transcribe(&mut self, samples: &[f32]) -> Result<String, DictationFailure>;
}

/// Where the model comes from.
pub trait ModelSource: Send + Sync {
    /// Whether [`load`](Self::load) has something to load. Returns quickly.
    fn is_installed(&self) -> bool;

    /// Loads the model, on the engine's thread.
    fn load(&self) -> Result<Box<dyn SpeechModel>, DictationFailure>;
}

/// A [`Recognizer`] on top of a [`ModelSource`]. The model is loaded for the
/// first session, and unloaded after a while without one or when this is dropped.
pub struct Transcriber {
    source: Arc<dyn ModelSource>,
    keep_loaded: Duration,
    engine: Arc<Mutex<Option<Sender<Task>>>>,
}

impl Transcriber {
    pub fn new(source: Arc<dyn ModelSource>) -> Self {
        Self {
            source,
            keep_loaded: KEEP_LOADED,
            engine: Arc::default(),
        }
    }

    /// Unloads the model after this long without a session.
    #[must_use]
    pub fn keep_loaded(mut self, time: Duration) -> Self {
        self.keep_loaded = time;
        self
    }

    fn start_engine(&self) -> Result<Sender<Task>, DictationFailure> {
        let (sender, tasks) = mpsc::channel();
        let engine = Engine {
            source: Arc::clone(&self.source),
            keep_loaded: self.keep_loaded,
            sender: Arc::downgrade(&self.engine),
            tasks,
        };
        std::thread::Builder::new()
            .name("dictation-engine".into())
            .spawn(move || engine.run())
            .map_err(|error| {
                tracing::warn!(%error, "could not start the speech engine");
                DictationFailure::RecognizerFailed
            })?;
        Ok(sender)
    }
}

impl Recognizer for Transcriber {
    fn begin(&self, results: ResultSink) -> Result<Box<dyn Utterance>, DictationFailure> {
        if !self.source.is_installed() {
            return Err(DictationFailure::RecognizerUnavailable);
        }
        let speech = Arc::new(Speech::default());
        let mut task = Task {
            speech: Arc::clone(&speech),
            results,
        };
        let mut engine = lock(&self.engine);
        if let Some(running) = engine.as_ref() {
            match running.send(task) {
                Ok(()) => return Ok(Box::new(Listener(speech))),
                // It panicked in an earlier session.
                Err(mpsc::SendError(unsent)) => task = unsent,
            }
        }
        let started = self.start_engine()?;
        // The new engine waits for its first task, so this arrives.
        let _ = started.send(task);
        *engine = Some(started);
        Ok(Box::new(Listener(speech)))
    }
}

/// The session's end of the audio.
struct Listener(Arc<Speech>);

impl Utterance for Listener {
    fn accept(&mut self, samples: &[f32]) -> Result<(), DictationFailure> {
        self.0.change(|heard| {
            heard.samples.extend_from_slice(samples);
            if heard.samples.len() > MOST_WAITING {
                Err(DictationFailure::AudioOverrun)
            } else {
                Ok(())
            }
        })
    }

    fn finish(&mut self) -> Result<(), DictationFailure> {
        self.0.change(|heard| heard.stage = Stage::Complete);
        Ok(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.change(|heard| {
            heard.stage = Stage::Over;
            heard.samples = Vec::new();
        });
    }
}

/// Audio on its way from the session to the engine.
#[derive(Default)]
struct Speech {
    heard: Mutex<Heard>,
    changed: Condvar,
}

#[derive(Default)]
struct Heard {
    /// Everything since the last segment.
    samples: Vec<f32>,
    stage: Stage,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Stage {
    #[default]
    Speaking,
    /// The user stopped, and all audio is here.
    Complete,
    /// Nobody waits for a transcript any more.
    Over,
}

/// What the engine does next.
enum Work {
    /// Transcribe the audio so far, to show it.
    Preview(Vec<f32>),
    /// Transcribe audio that is followed by more.
    Segment(Vec<f32>),
    /// Transcribe the rest.
    Last(Vec<f32>),
    Nothing,
}

impl Speech {
    fn change<T>(&self, change: impl FnOnce(&mut Heard) -> T) -> T {
        let result = change(&mut lock(&self.heard));
        self.changed.notify_all();
        result
    }

    /// Waits for work. A preview needs more than the `previewed` samples and
    /// comes no earlier than `rested`, everything else comes at once.
    fn next(&self, previewed: usize, rested: Instant) -> Work {
        let mut heard = lock(&self.heard);
        loop {
            if heard.stage == Stage::Over {
                return Work::Nothing;
            }
            if heard.samples.len() >= LONGEST_SEGMENT {
                let end = quietest_moment(&heard.samples[..LONGEST_SEGMENT], SHORTEST_SEGMENT);
                return Work::Segment(heard.samples.drain(..end).collect());
            }
            if heard.stage == Stage::Complete {
                return Work::Last(std::mem::take(&mut heard.samples));
            }
            let rest = rested.saturating_duration_since(Instant::now());
            heard = if heard.samples.len() < previewed + PREVIEW_STEP {
                self.changed
                    .wait(heard)
                    .unwrap_or_else(PoisonError::into_inner)
            } else if rest.is_zero() {
                return Work::Preview(heard.samples.clone());
            } else {
                self.changed
                    .wait_timeout(heard, rest)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            };
        }
    }

    fn is_over(&self) -> bool {
        lock(&self.heard).stage == Stage::Over
    }
}

/// One session's work for the engine.
struct Task {
    speech: Arc<Speech>,
    results: ResultSink,
}

impl Drop for Task {
    /// An engine that panics ends this session, running or queued. A session that
    /// was abandoned reports the reason itself.
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.results.fail(DictationFailure::RecognizerFailed);
        }
    }
}

impl Task {
    fn run(&self, model: &mut dyn SpeechModel) -> Result<(), DictationFailure> {
        let mut transcript = String::new();
        let mut shown = String::new();
        let mut revision = 0;
        let mut previewed = 0;
        let mut rested = Instant::now();
        loop {
            match self.speech.next(previewed, rested) {
                Work::Preview(samples) => {
                    let started = Instant::now();
                    let mut preview = transcript.clone();
                    append(&mut preview, &hear(model, &samples)?);
                    previewed = samples.len();
                    // Leaves the processor alone half of the time.
                    rested = Instant::now() + started.elapsed();
                    if preview != shown {
                        revision += 1;
                        self.results.partial(revision, preview.as_str());
                        shown = preview;
                    }
                }
                Work::Segment(samples) => {
                    append(&mut transcript, &hear(model, &samples)?);
                    previewed = 0;
                }
                Work::Last(samples) => {
                    append(&mut transcript, &hear(model, &samples)?);
                    self.results.finish(transcript);
                    return Ok(());
                }
                Work::Nothing => return Ok(()),
            }
        }
    }
}

fn hear(model: &mut dyn SpeechModel, samples: &[f32]) -> Result<String, DictationFailure> {
    let Some(audible) = audible(samples) else {
        return Ok(String::new());
    };
    let text = model.transcribe(&audible)?;
    Ok(if is_invented(&text, &audible) {
        String::new()
    } else {
        text
    })
}

fn append(transcript: &mut String, text: &str) {
    let text = text.trim();
    if !transcript.is_empty() && !text.is_empty() {
        transcript.push(' ');
    }
    transcript.push_str(text);
}

struct Engine {
    source: Arc<dyn ModelSource>,
    keep_loaded: Duration,
    /// Where sessions find this engine. Cleared when it stops.
    sender: Weak<Mutex<Option<Sender<Task>>>>,
    tasks: Receiver<Task>,
}

impl Engine {
    fn run(self) {
        // Dropped after the engine if it panics. When its session hears of the
        // failure, the next one can no longer be sent to this engine.
        let mut current = None;
        let engine = self;
        let mut model = None;
        while let Some(task) = engine.next_task() {
            let task = current.insert(task);
            // Otherwise cancelled while an earlier session was being transcribed.
            if !task.speech.is_over()
                && let Err(failure) = engine.transcribe(task, &mut model)
            {
                task.results.fail(failure);
                // It may be the model's fault. The next session loads it again.
                model = None;
            }
            current = None;
        }
    }

    fn transcribe(
        &self,
        task: &Task,
        model: &mut Option<Box<dyn SpeechModel>>,
    ) -> Result<(), DictationFailure> {
        let model = match model {
            Some(model) => model,
            None => model.insert(self.source.load()?),
        };
        task.run(model.as_mut())
    }

    /// The next session, or none if there was none for a while.
    fn next_task(&self) -> Option<Task> {
        match self.tasks.recv_timeout(self.keep_loaded) {
            Ok(task) => Some(task),
            Err(RecvTimeoutError::Disconnected) => None,
            Err(RecvTimeoutError::Timeout) => {
                let sender = self.sender.upgrade()?;
                let mut sender = lock(&sender);
                // One may have started just now. Under the lock, none can.
                let task = self.tasks.try_recv().ok();
                if task.is_none() {
                    *sender = None;
                }
                task
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
