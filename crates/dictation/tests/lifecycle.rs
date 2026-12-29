//! What a session reports and when it holds the microphone.

mod support;

use std::sync::{Arc, Mutex};

use support::{
    FakeMicrophone, SPEECH, Stage, dictation, error, partial, staged, status, transcript,
};
use uuid::Uuid;
use vertebrae_dictation::{
    Access, AudioFormat, DictationFailure, DictationStartError, DictationStatus, Recognizer,
    ResultSink, Utterance,
};

use DictationStatus::{Cancelled, Recording, Starting, Transcribing};

#[test]
fn a_session_goes_from_the_users_request_to_one_transcript() {
    let (dictation, stage) = staged(None);
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for("the access prompt", |seen| seen.prompts.len() == 1);
    assert_eq!(stage.updates(session), [status(Starting)]);
    assert!(stage.with(|seen| seen.sinks.is_empty()));

    stage.answer(Access::Granted);
    stage.wait_for_update(session, &status(Recording));
    stage.speak(&[0.1; 100]);
    stage.results(0).partial(1, "open the");
    stage.speak(&[0.2; 50]);
    dictation.stop(session);
    assert_eq!(stage.with(|seen| seen.open_streams), 0);

    stage.wait_for("the last audio", |seen| seen.utterances[0].finished);
    assert_eq!(stage.with(|seen| seen.utterances[0].samples.len()), 150);
    // The engine is still at work after `finish` returned.
    assert!(!stage.with(|seen| seen.utterances[0].dropped));
    stage.results(0).finish("open the file");
    stage.wait_for("the engine's release", |seen| seen.utterances[0].dropped);
    assert_eq!(
        stage.updates(session),
        [
            status(Starting),
            status(Recording),
            partial("open the"),
            status(Transcribing),
            transcript("open the file"),
        ]
    );
}

#[test]
fn the_microphone_is_not_touched_until_a_session_starts() {
    let (dictation, stage) = staged(Some(Access::Granted));
    dictation.stop(Uuid::new_v4());
    dictation.cancel(Uuid::new_v4());
    dictation.cancel_active();
    drop(dictation);
    assert!(stage.with(|seen| seen.prompts.is_empty() && seen.sinks.is_empty()));
    assert!(stage.events().is_empty());
}

#[test]
fn a_new_session_works_after_denied_access() {
    let (dictation, stage) = staged(None);
    let denied = Uuid::new_v4();
    dictation.start(denied).unwrap();
    stage.wait_for("the access prompt", |seen| seen.prompts.len() == 1);
    stage.answer(Access::Denied);
    stage.wait_for_update(denied, &error(DictationFailure::MicrophoneDenied));
    assert!(stage.with(|seen| seen.sinks.is_empty()));

    let granted = Uuid::new_v4();
    dictation.start(granted).unwrap();
    stage.wait_for("the second prompt", |seen| seen.prompts.len() == 2);
    stage.answer(Access::Granted);
    stage.wait_for_update(granted, &status(Recording));
}

#[test]
fn a_new_session_works_after_the_device_is_lost_or_missing() {
    let (dictation, stage) = staged(Some(Access::Granted));
    let lost = Uuid::new_v4();
    dictation.start(lost).unwrap();
    stage.wait_for_update(lost, &status(Recording));
    stage.unplug();
    stage.wait_for_update(lost, &error(DictationFailure::MicrophoneLost));

    stage.with(|seen| seen.open_fails = true);
    let missing = Uuid::new_v4();
    dictation.start(missing).unwrap();
    stage.wait_for_update(missing, &error(DictationFailure::MicrophoneUnavailable));

    stage.with(|seen| seen.open_fails = false);
    let working = Uuid::new_v4();
    dictation.start(working).unwrap();
    stage.wait_for_update(working, &status(Recording));
    assert_eq!(stage.with(|seen| seen.most_open_streams), 1);
}

#[test]
fn a_second_session_is_rejected_until_the_first_ends() {
    let (dictation, stage) = staged(Some(Access::Granted));
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    dictation.start(first).unwrap();
    assert_eq!(dictation.start(second), Err(DictationStartError::Busy));
    stage.wait_for_update(first, &status(Recording));
    assert_eq!(dictation.start(second), Err(DictationStartError::Busy));
    dictation.stop(first);
    assert_eq!(dictation.start(second), Err(DictationStartError::Busy));
    dictation.cancel(first);
    assert_eq!(
        dictation.start(first),
        Err(DictationStartError::SessionReused)
    );
    dictation.start(second).unwrap();
    stage.wait_for_update(second, &status(Recording));
}

#[test]
fn stopping_before_the_microphone_opens_cancels() {
    let (dictation, stage) = staged(None);
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for("the access prompt", |seen| seen.prompts.len() == 1);
    dictation.stop(session);
    // The late permission must not open the microphone.
    stage.answer(Access::Granted);
    stage.wait_for("the worker's end", |seen| seen.utterances[0].dropped);
    assert_eq!(
        stage.updates(session),
        [status(Starting), status(Cancelled)]
    );
    assert!(stage.with(|seen| seen.sinks.is_empty()));
}

#[test]
fn rapid_restarts_never_hold_two_microphones() {
    let (dictation, stage) = staged(Some(Access::Granted));
    for round in 0..300 {
        let session = Uuid::new_v4();
        dictation.start(session).unwrap();
        // End some sessions while they open the device, others while recording.
        if round % 3 == 0 {
            stage.wait_for_update(session, &status(Recording));
        }
        if round % 2 == 0 {
            dictation.stop(session);
            dictation.stop(session);
        }
        dictation.cancel(session);
        dictation.cancel(session);
        assert_eq!(stage.with(|seen| seen.open_streams), 0, "round {round}");
        let updates = stage.updates(session);
        assert_eq!(updates.last(), Some(&status(Cancelled)));
        assert_eq!(
            updates.iter().filter(|u| **u == status(Cancelled)).count(),
            1
        );
    }
    stage.wait_for("every worker's end", |seen| {
        seen.utterances.iter().all(|utterance| utterance.dropped)
    });
    assert!(stage.with(|seen| seen.most_open_streams) <= 1);
}

#[test]
fn dropping_the_service_releases_the_microphone() {
    let (dictation, stage) = staged(Some(Access::Granted));
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for_update(session, &status(Recording));
    drop(dictation);
    assert_eq!(stage.with(|seen| seen.open_streams), 0);
    // Callbacks of a dropped service have nowhere to go.
    stage.speak(&[0.0; 10]);
    stage.results(0).finish("late");
    assert_eq!(stage.updates(session).last(), Some(&status(Cancelled)));
}

#[test]
fn an_engine_that_falls_behind_fails_instead_of_filling_memory() {
    struct Stuck(Arc<Mutex<()>>);
    impl Recognizer for Stuck {
        fn begin(&self, _: ResultSink) -> Result<Box<dyn Utterance>, DictationFailure> {
            Ok(Box::new(Stuck(Arc::clone(&self.0))))
        }
    }
    impl Utterance for Stuck {
        fn accept(&mut self, _: &[f32]) -> Result<(), DictationFailure> {
            drop(self.0.lock());
            Ok(())
        }
        fn finish(&mut self) -> Result<(), DictationFailure> {
            Ok(())
        }
    }
    let stage = Arc::new(Stage::default());
    let gate = Arc::new(Mutex::new(()));
    let microphone = FakeMicrophone {
        stage: Arc::clone(&stage),
        access: Some(Access::Granted),
    };
    let dictation = dictation(
        &stage,
        Arc::new(microphone),
        Arc::new(Stuck(Arc::clone(&gate))),
    );
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for_update(session, &status(Recording));
    let stuck = gate.lock().unwrap();
    let second = vec![0.0; SPEECH.sample_rate as usize];
    for _ in 0..70 {
        stage.speak(&second);
    }
    drop(stuck);
    stage.wait_for_update(session, &error(DictationFailure::AudioOverrun));
}

#[test]
fn without_an_engine_the_user_is_not_asked_for_the_microphone() {
    struct Missing;
    impl Recognizer for Missing {
        fn begin(&self, _: ResultSink) -> Result<Box<dyn Utterance>, DictationFailure> {
            Err(DictationFailure::RecognizerUnavailable)
        }
    }
    let stage = Arc::new(Stage::default());
    let microphone = FakeMicrophone {
        stage: Arc::clone(&stage),
        access: Some(Access::Granted),
    };
    let dictation = dictation(&stage, Arc::new(microphone), Arc::new(Missing));
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for_update(session, &error(DictationFailure::RecognizerUnavailable));
    assert!(stage.with(|seen| seen.prompts.is_empty()));
}

#[test]
fn a_panicking_engine_ends_its_session() {
    struct Panics;
    impl Recognizer for Panics {
        fn begin(&self, _: ResultSink) -> Result<Box<dyn Utterance>, DictationFailure> {
            Ok(Box::new(Panics))
        }
    }
    impl Utterance for Panics {
        fn accept(&mut self, _: &[f32]) -> Result<(), DictationFailure> {
            panic!("engine bug")
        }
        fn finish(&mut self) -> Result<(), DictationFailure> {
            Ok(())
        }
    }
    let stage = Arc::new(Stage::default());
    let microphone = FakeMicrophone {
        stage: Arc::clone(&stage),
        access: Some(Access::Granted),
    };
    let dictation = dictation(&stage, Arc::new(microphone), Arc::new(Panics));
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for_update(session, &status(Recording));
    stage.speak(&[0.0]);
    stage.wait_for_update(session, &error(DictationFailure::RecognizerFailed));
    stage.wait_for("the release", |seen| seen.open_streams == 0);
}

#[test]
fn an_unusable_or_changing_format_is_handled() {
    let (dictation, stage) = staged(Some(Access::Granted));
    let changing = Uuid::new_v4();
    dictation.start(changing).unwrap();
    stage.wait_for_update(changing, &status(Recording));
    let sink = stage.with(|seen| seen.sinks[0].clone());
    let headset = AudioFormat {
        sample_rate: 48_000,
        channels: 2,
    };
    sink.push(SPEECH, &[0.5; 1_600]);
    sink.push(headset, &[0.5; 9_600]);
    dictation.stop(changing);
    stage.wait_for("all audio", |seen| seen.utterances[0].finished);
    // A tenth of a second in each format.
    assert_eq!(stage.with(|seen| seen.utterances[0].samples.len()), 3_200);
    dictation.cancel(changing);

    let unusable = Uuid::new_v4();
    dictation.start(unusable).unwrap();
    stage.wait_for_update(unusable, &status(Recording));
    let none = AudioFormat {
        sample_rate: 0,
        channels: 0,
    };
    stage.with(|seen| seen.sinks[1].clone()).push(none, &[]);
    stage.wait_for_update(unusable, &error(DictationFailure::MicrophoneUnavailable));
}

#[test]
fn events_serialize_as_the_desktop_reads_them() {
    let session_id = Uuid::nil();
    let json = |update| {
        serde_json::to_value(vertebrae_dictation::DictationEvent { session_id, update }).unwrap()
            ["update"]
            .clone()
    };
    assert_eq!(
        json(status(Transcribing)),
        serde_json::json!({"type": "status", "status": "transcribing"})
    );
    assert_eq!(
        json(error(DictationFailure::MicrophoneDenied)),
        serde_json::json!({"type": "error", "error": "microphone_denied"})
    );
    assert_eq!(
        json(transcript("hola")),
        serde_json::json!({"type": "final", "text": "hola"})
    );
}
