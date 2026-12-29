//! A microphone and a recognizer that do what a test tells them, one step at a
//! time, around the production [`Dictation`].
#![allow(dead_code)]

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use uuid::Uuid;
use vertebrae_dictation::{
    Access, AudioFormat, AudioSink, CaptureDevice, CaptureStream, Dictation, DictationEvent,
    DictationFailure, DictationStatus, DictationUpdate, Recognizer, ResultSink, Utterance,
};

/// Needs no conversion, so sample counts stay exact.
pub const SPEECH: AudioFormat = AudioFormat {
    sample_rate: 16_000,
    channels: 1,
};

#[derive(Default)]
pub struct Observed {
    pub events: Vec<DictationEvent>,
    /// One entry per access prompt, with the user's answer.
    pub prompts: Vec<Option<Access>>,
    pub open_fails: bool,
    pub open_streams: usize,
    pub most_open_streams: usize,
    /// The sink of every stream that was opened.
    pub sinks: Vec<AudioSink>,
    /// One entry per session that reached the recognizer.
    pub utterances: Vec<Heard>,
}

pub struct Heard {
    pub results: ResultSink,
    pub samples: Vec<f32>,
    pub finished: bool,
    pub dropped: bool,
}

#[derive(Default)]
pub struct Stage {
    observed: Mutex<Observed>,
    changed: Condvar,
}

impl Stage {
    pub fn with<T>(&self, change: impl FnOnce(&mut Observed) -> T) -> T {
        let result = change(&mut self.observed.lock().unwrap());
        self.changed.notify_all();
        result
    }

    pub fn wait_for(&self, what: &str, ready: impl Fn(&Observed) -> bool) {
        let (observed, timeout) = self
            .changed
            .wait_timeout_while(
                self.observed.lock().unwrap(),
                Duration::from_secs(10),
                |observed| !ready(observed),
            )
            .unwrap();
        let events = observed.events.clone();
        drop(observed);
        assert!(
            !timeout.timed_out(),
            "timed out waiting for {what}: {events:?}"
        );
    }

    pub fn events(&self) -> Vec<DictationEvent> {
        self.with(|observed| observed.events.clone())
    }

    pub fn updates(&self, session: Uuid) -> Vec<DictationUpdate> {
        self.events()
            .into_iter()
            .filter(|event| event.session_id == session)
            .map(|event| event.update)
            .collect()
    }

    pub fn wait_for_update(&self, session: Uuid, update: &DictationUpdate) {
        self.wait_for(&format!("{update:?}"), |observed| {
            observed
                .events
                .iter()
                .any(|event| event.session_id == session && event.update == *update)
        });
    }

    pub fn results(&self, utterance: usize) -> ResultSink {
        self.with(|observed| observed.utterances[utterance].results.clone())
    }

    /// Delivers audio through the stream that was opened last, even if it is
    /// closed by now.
    pub fn speak(&self, samples: &[f32]) {
        let sink = self.with(|observed| observed.sinks.last().cloned());
        sink.expect("a stream was opened").push(SPEECH, samples);
    }

    pub fn unplug(&self) {
        let sink = self.with(|observed| observed.sinks.last().cloned());
        sink.expect("a stream was opened").lost();
    }

    pub fn answer(&self, access: Access) {
        self.with(|observed| {
            for prompt in &mut observed.prompts {
                prompt.get_or_insert(access);
            }
        });
    }
}

pub struct FakeMicrophone {
    pub stage: Arc<Stage>,
    /// Answers prompts by itself.
    pub access: Option<Access>,
}

impl CaptureDevice for FakeMicrophone {
    fn request_access(&self) -> Access {
        let prompt = self.stage.with(|observed| {
            observed.prompts.push(self.access);
            observed.prompts.len() - 1
        });
        let observed = self
            .stage
            .changed
            .wait_while(self.stage.observed.lock().unwrap(), |observed| {
                observed.prompts[prompt].is_none()
            })
            .unwrap();
        observed.prompts[prompt].unwrap()
    }

    fn open(&self, sink: AudioSink) -> Result<Box<dyn CaptureStream>, DictationFailure> {
        self.stage.with(|observed| {
            if observed.open_fails {
                return Err(DictationFailure::MicrophoneUnavailable);
            }
            observed.sinks.push(sink);
            observed.open_streams += 1;
            observed.most_open_streams = observed.most_open_streams.max(observed.open_streams);
            Ok(Box::new(FakeStream(Arc::clone(&self.stage))) as Box<dyn CaptureStream>)
        })
    }
}

struct FakeStream(Arc<Stage>);

impl CaptureStream for FakeStream {}

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.0.with(|observed| observed.open_streams -= 1);
    }
}

pub struct FakeRecognizer(pub Arc<Stage>);

impl Recognizer for FakeRecognizer {
    fn begin(&self, results: ResultSink) -> Result<Box<dyn Utterance>, DictationFailure> {
        let index = self.0.with(|observed| {
            observed.utterances.push(Heard {
                results,
                samples: Vec::new(),
                finished: false,
                dropped: false,
            });
            observed.utterances.len() - 1
        });
        Ok(Box::new(FakeUtterance {
            stage: Arc::clone(&self.0),
            index,
        }))
    }
}

struct FakeUtterance {
    stage: Arc<Stage>,
    index: usize,
}

impl Utterance for FakeUtterance {
    fn accept(&mut self, samples: &[f32]) -> Result<(), DictationFailure> {
        self.stage
            .with(|observed| observed.utterances[self.index].samples.extend(samples));
        Ok(())
    }

    fn finish(&mut self) -> Result<(), DictationFailure> {
        self.stage
            .with(|observed| observed.utterances[self.index].finished = true);
        Ok(())
    }
}

impl Drop for FakeUtterance {
    fn drop(&mut self) {
        self.stage
            .with(|observed| observed.utterances[self.index].dropped = true);
    }
}

/// A dictation whose microphone and recognizer the test controls.
pub fn staged(access: Option<Access>) -> (Dictation, Arc<Stage>) {
    let stage = Arc::new(Stage::default());
    let microphone = FakeMicrophone {
        stage: Arc::clone(&stage),
        access,
    };
    let recognizer = FakeRecognizer(Arc::clone(&stage));
    let dictation = dictation(&stage, Arc::new(microphone), Arc::new(recognizer));
    (dictation, stage)
}

pub fn dictation(
    stage: &Arc<Stage>,
    device: Arc<dyn CaptureDevice>,
    recognizer: Arc<dyn Recognizer>,
) -> Dictation {
    let publisher = Arc::clone(stage);
    Dictation::new(device, recognizer, move |event| {
        publisher.with(|observed| observed.events.push(event));
    })
}

pub fn status(status: DictationStatus) -> DictationUpdate {
    DictationUpdate::Status { status }
}

pub fn partial(text: &str) -> DictationUpdate {
    DictationUpdate::Partial { text: text.into() }
}

pub fn transcript(text: &str) -> DictationUpdate {
    DictationUpdate::Final { text: text.into() }
}

pub fn error(error: DictationFailure) -> DictationUpdate {
    DictationUpdate::Error { error }
}

pub fn eventually(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The same white noise every time.
pub fn noise(samples: usize, amplitude: f32) -> Vec<f32> {
    let mut state = 0x2545_F491_u32;
    std::iter::repeat_with(|| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state as f32 / u32::MAX as f32 * 2.0 - 1.0) * amplitude
    })
    .take(samples)
    .collect()
}
