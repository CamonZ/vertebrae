//! What [`Transcriber`] makes of a session's audio, with scripted models.
//! `parakeet.rs` runs the same path with the real one.

mod support;

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use support::{
    FakeMicrophone, SPEECH, Stage, dictation, error, noise, partial, status, transcript,
};
use uuid::Uuid;
use vertebrae_dictation::replay::{Pace, Recording, ReplayMicrophone};
use vertebrae_dictation::{
    Access, Dictation, DictationFailure, DictationStatus, DictationUpdate, ModelSource, Recognizer,
    ResultSink, SpeechModel, Transcriber, Utterance,
};

use DictationStatus::{Cancelled, Recording as Listening, Starting, Transcribing};

const SECOND: usize = SPEECH.sample_rate as usize;

type Reply = Result<String, DictationFailure>;
type Script = dyn Fn(&[f32]) -> Reply + Send + Sync;

/// A model that answers with a function of the audio.
struct Scripted {
    installed: bool,
    script: Arc<Script>,
    loads: Mutex<Vec<Result<(), DictationFailure>>>,
    loaded: Arc<Mutex<usize>>,
}

impl Scripted {
    fn new(script: impl Fn(&[f32]) -> Reply + Send + Sync + 'static) -> Self {
        Self {
            installed: true,
            script: Arc::new(script),
            loads: Mutex::default(),
            loaded: Arc::default(),
        }
    }
}

struct Loaded {
    script: Arc<Script>,
    loaded: Arc<Mutex<usize>>,
}

impl SpeechModel for Loaded {
    fn transcribe(&mut self, samples: &[f32]) -> Reply {
        (self.script)(samples)
    }
}

impl Drop for Loaded {
    fn drop(&mut self) {
        *self.loaded.lock().unwrap() -= 1;
    }
}

impl ModelSource for Scripted {
    fn is_installed(&self) -> bool {
        self.installed
    }

    fn load(&self) -> Result<Box<dyn SpeechModel>, DictationFailure> {
        self.loads.lock().unwrap().pop().unwrap_or(Ok(()))?;
        *self.loaded.lock().unwrap() += 1;
        Ok(Box::new(Loaded {
            script: Arc::clone(&self.script),
            loaded: Arc::clone(&self.loaded),
        }))
    }
}

fn microphone(transcriber: Transcriber) -> (Dictation, Arc<Stage>) {
    let stage = Arc::new(Stage::default());
    let microphone = FakeMicrophone {
        stage: Arc::clone(&stage),
        access: Some(Access::Granted),
    };
    let dictation = dictation(&stage, Arc::new(microphone), Arc::new(transcriber));
    (dictation, stage)
}

fn scripted(
    script: impl Fn(&[f32]) -> Reply + Send + Sync + 'static,
) -> (Dictation, Arc<Stage>, Arc<Scripted>) {
    let source = Arc::new(Scripted::new(script));
    let model: Arc<dyn ModelSource> = source.clone();
    let (dictation, stage) = microphone(Transcriber::new(model));
    (dictation, stage, source)
}

fn listen(dictation: &Dictation, stage: &Stage) -> Uuid {
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for_update(session, &status(Listening));
    session
}

/// A hum at the pitch of a voice.
fn voice(samples: usize) -> Vec<f32> {
    (0..samples)
        .map(|i| (i as f32 * 150.0 * std::f32::consts::TAU / SECOND as f32).sin() * 0.3)
        .collect()
}

/// "word word word", one for every half second of sound.
fn words(samples: &[f32]) -> Reply {
    let sound = samples.iter().filter(|sample| **sample != 0.0).count();
    Ok(vec!["word"; (sound + SECOND / 20) / (SECOND / 2)].join(" "))
}

#[test]
fn previews_evolve_through_a_pause_until_the_user_stops() {
    let (dictation, stage, _) = scripted(words);
    let session = listen(&dictation, &stage);
    stage.speak(&voice(SECOND / 2));
    stage.wait_for_update(session, &partial("word"));
    stage.speak(&vec![0.0; 5 * SECOND]);
    stage.speak(&voice(SECOND / 2));
    stage.wait_for_update(session, &partial("word word"));
    assert!(stage.with(|seen| seen.open_streams == 1));

    // Too little for another preview.
    stage.speak(&voice(SECOND / 2 - 1));
    dictation.stop(session);
    stage.wait_for_update(session, &transcript("word word word"));
    assert_eq!(
        stage.updates(session),
        [
            status(Starting),
            status(Listening),
            partial("word"),
            partial("word word"),
            status(Transcribing),
            transcript("word word word"),
        ]
    );
}

#[test]
fn a_transcript_follows_reordered_previews_once() {
    let (dictation, stage) = support::staged(Some(Access::Granted));
    let session = listen(&dictation, &stage);
    let results = stage.results(0);
    results.partial(2, "open the");
    results.partial(1, "open");
    results.partial(4, "open the main file");
    results.partial(3, "open the main");
    results.finish("too early");
    dictation.stop(session);
    results.partial(4, "stale");
    results.finish("Open the main file.");
    results.partial(5, "late");
    results.finish("again");
    assert_eq!(
        stage.updates(session)[2..],
        [
            partial("open the"),
            partial("open the main file"),
            status(Transcribing),
            transcript("Open the main file."),
        ]
    );
}

#[test]
fn silence_and_noise_yield_an_empty_transcript() {
    let (dictation, stage, _) = scripted(|_| Ok("Thank you.".into()));
    for unspoken in [vec![], vec![0.0; 2 * SECOND], noise(2 * SECOND, 0.05)] {
        let session = listen(&dictation, &stage);
        stage.speak(&unspoken);
        dictation.stop(session);
        stage.wait_for_update(session, &transcript(""));
        let previews = |update: &DictationUpdate| matches!(update, DictationUpdate::Partial { .. });
        assert!(!stage.updates(session).iter().any(previews));
    }
}

/// Names every segment by its content, so that a different division shows.
fn fingerprint(samples: &[f32]) -> Reply {
    let sum = samples
        .iter()
        .fold(0u64, |sum, s| sum.rotate_left(5) ^ u64::from(s.to_bits()));
    Ok(format!("{} samples of audio: {sum:x};", samples.len()))
}

#[test]
fn a_long_utterance_is_divided_the_same_way_however_it_arrives() {
    let mut samples = Vec::new();
    // Below the minute that may wait for a session, as this is played at once.
    for sentence in 1..=12 {
        samples.extend(voice(SECOND * 4 + sentence * 700));
        samples.extend(vec![0.0; SECOND / 3]);
    }
    let run = |chunks: Vec<usize>| {
        let stage = Arc::new(Stage::default());
        let recording = Recording {
            format: SPEECH,
            samples: samples.clone(),
        };
        let microphone = Arc::new(ReplayMicrophone::new(recording, chunks, Pace::Accelerated));
        let transcriber = Transcriber::new(Arc::new(Scripted::new(fingerprint)));
        let dictation = dictation(&stage, microphone.clone(), Arc::new(transcriber));
        let session = listen(&dictation, &stage);
        assert!(microphone.wait_until_played(1, Duration::from_secs(10)));
        dictation.stop(session);
        let is_final = |update: &DictationUpdate| matches!(update, DictationUpdate::Final { .. });
        stage.wait_for("the transcript", |seen| {
            seen.events.iter().any(|event| is_final(&event.update))
        });
        stage.updates(session).into_iter().find(is_final).unwrap()
    };

    let whole = run(vec![]);
    let DictationUpdate::Final { text } = &whole else {
        unreachable!()
    };
    let lengths: Vec<usize> = text
        .split(';')
        .filter_map(|segment| segment.split_whitespace().next()?.parse().ok())
        .collect();
    assert_eq!(lengths.iter().sum::<usize>(), samples.len());
    assert!(lengths.len() >= 3 && lengths.iter().all(|length| *length <= 20 * SECOND));
    let mut end = 0;
    for length in &lengths[..lengths.len() - 1] {
        end += length;
        assert_eq!(samples[end], 0.0, "divided within a word");
    }
    for chunks in [vec![160], vec![4_096, 1, 777], vec![25 * SECOND]] {
        assert_eq!(run(chunks), whole);
    }
}

/// A model that reports when it was asked and waits to be told the answer.
fn gated() -> (
    impl Fn(&[f32]) -> Reply + Send + Sync + 'static,
    Receiver<()>,
    Sender<Reply>,
) {
    let (asked, questions) = channel();
    let (answers, answer) = channel();
    let answer = Mutex::new(answer);
    let script = move |_: &[f32]| {
        asked.send(()).unwrap();
        answer.lock().unwrap().recv().unwrap()
    };
    (script, questions, answers)
}

#[test]
fn cancelling_during_a_decode_discards_it_and_the_next_session_works() {
    let (script, questions, answers) = gated();
    let (dictation, stage, source) = scripted(script);
    for stopped_first in [false, true] {
        let cancelled = listen(&dictation, &stage);
        stage.speak(&voice(SECOND));
        if stopped_first {
            dictation.stop(cancelled);
        }
        questions.recv().unwrap();
        dictation.cancel(cancelled);
        assert_eq!(stage.with(|seen| seen.open_streams), 0);

        // The engine is still busy with the cancelled audio.
        let next = listen(&dictation, &stage);
        stage.speak(&voice(SECOND / 4));
        dictation.stop(next);
        answers.send(Ok("words from before".into())).unwrap();
        questions.recv().unwrap();
        answers.send(Ok("the next words".into())).unwrap();
        stage.wait_for_update(next, &transcript("the next words"));
        assert_eq!(stage.updates(cancelled).last(), Some(&status(Cancelled)));
        assert_eq!(stage.updates(next).len(), 4);
    }
    assert_eq!(*source.loaded.lock().unwrap(), 1);
}

#[test]
fn a_failing_model_ends_its_session_and_is_loaded_again() {
    let failures = Mutex::new(vec![
        Some(Err(DictationFailure::RecognizerFailed)),
        None, // Panics.
    ]);
    let (dictation, stage, source) = scripted(move |samples| {
        let failure = failures.lock().unwrap().pop();
        match failure {
            Some(failure) => failure.expect("engine bug"),
            None => words(samples),
        }
    });
    source
        .loads
        .lock()
        .unwrap()
        .push(Err(DictationFailure::RecognizerFailed));
    let unloadable = Uuid::new_v4();
    dictation.start(unloadable).unwrap();
    stage.wait_for_update(unloadable, &error(DictationFailure::RecognizerFailed));
    // That may be before, while or after the microphone opens.
    stage.wait_for("the release", |seen| seen.open_streams == 0);

    // It panics, then reports a failure.
    for _ in 0..2 {
        let session = listen(&dictation, &stage);
        stage.speak(&voice(SECOND / 4));
        dictation.stop(session);
        stage.wait_for_update(session, &error(DictationFailure::RecognizerFailed));
        assert_eq!(stage.with(|seen| seen.open_streams), 0);
    }
    let session = listen(&dictation, &stage);
    stage.speak(&voice(SECOND));
    dictation.stop(session);
    stage.wait_for_update(session, &transcript("word word"));
}

/// Gives the engine time to notice that its session was abandoned, before the
/// session reports why.
struct Unhurried(Transcriber);

struct UnhurriedUtterance(Option<Box<dyn Utterance>>);

impl Recognizer for Unhurried {
    fn begin(&self, results: ResultSink) -> Result<Box<dyn Utterance>, DictationFailure> {
        let utterance = self.0.begin(results)?;
        Ok(Box::new(UnhurriedUtterance(Some(utterance))))
    }
}

impl Utterance for UnhurriedUtterance {
    fn accept(&mut self, samples: &[f32]) -> Result<(), DictationFailure> {
        self.0.as_mut().unwrap().accept(samples)
    }

    fn finish(&mut self) -> Result<(), DictationFailure> {
        self.0.as_mut().unwrap().finish()
    }
}

impl Drop for UnhurriedUtterance {
    fn drop(&mut self) {
        drop(self.0.take());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_microphone_failure_is_not_blamed_on_the_engine() {
    let stage = Arc::new(Stage::default());
    let microphone = FakeMicrophone {
        stage: Arc::clone(&stage),
        access: None,
    };
    let transcriber = Transcriber::new(Arc::new(Scripted::new(words)));
    let recognizer = Arc::new(Unhurried(transcriber));
    let dictation = dictation(&stage, Arc::new(microphone), recognizer);
    let mut prompts = 0;
    let mut start = |access| {
        let session = Uuid::new_v4();
        dictation.start(session).unwrap();
        prompts += 1;
        stage.wait_for("the access prompt", |seen| seen.prompts.len() == prompts);
        stage.answer(access);
        session
    };
    let fails_with = |session, failure| {
        stage.wait_for("the session's end", |seen| {
            seen.events.iter().any(|event| {
                event.session_id == session && matches!(event.update, DictationUpdate::Error { .. })
            })
        });
        assert_eq!(stage.updates(session).last(), Some(&error(failure)));
    };

    // Loads the model.
    let working = start(Access::Granted);
    stage.wait_for_update(working, &status(Listening));
    stage.speak(&voice(SECOND));
    dictation.stop(working);
    stage.wait_for_update(working, &transcript("word word"));

    let denied = start(Access::Denied);
    fails_with(denied, DictationFailure::MicrophoneDenied);

    stage.with(|seen| seen.open_fails = true);
    let missing = start(Access::Granted);
    fails_with(missing, DictationFailure::MicrophoneUnavailable);
    stage.with(|seen| seen.open_fails = false);

    let lost = start(Access::Granted);
    stage.wait_for_update(lost, &status(Listening));
    stage.unplug();
    fails_with(lost, DictationFailure::MicrophoneLost);

    let overrun = start(Access::Granted);
    stage.wait_for_update(overrun, &status(Listening));
    stage.speak(&vec![0.0; 61 * SECOND]);
    fails_with(overrun, DictationFailure::AudioOverrun);
}

#[test]
fn without_a_model_the_user_is_not_asked_for_the_microphone() {
    let mut source = Scripted::new(words);
    source.installed = false;
    let (dictation, stage) = microphone(Transcriber::new(Arc::new(source)));
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for_update(session, &error(DictationFailure::RecognizerUnavailable));
    assert!(stage.with(|seen| seen.prompts.is_empty()));
}

#[test]
fn the_model_is_unloaded_with_its_owner() {
    let (dictation, stage, source) = scripted(words);
    let session = listen(&dictation, &stage);
    stage.speak(&voice(SECOND));
    stage.wait_for_update(session, &partial("word word"));
    drop(dictation);
    support::eventually("the model to be unloaded", || {
        *source.loaded.lock().unwrap() == 0
    });
}

#[test]
fn an_unused_model_is_unloaded_until_the_next_session() {
    let source = Arc::new(Scripted::new(words));
    let loaded = Arc::clone(&source.loaded);
    let transcriber = Transcriber::new(source).keep_loaded(Duration::from_millis(50));
    let (dictation, stage) = microphone(transcriber);
    for _ in 0..2 {
        let session = listen(&dictation, &stage);
        stage.speak(&voice(SECOND));
        dictation.stop(session);
        stage.wait_for_update(session, &transcript("word word"));
        support::eventually("the model to be unloaded", || *loaded.lock().unwrap() == 0);
    }
}
