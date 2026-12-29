//! Neither speech nor what was said reaches the log, at any level. The log is
//! shared by the whole process, so this file has one test.

mod support;

use std::io;
use std::sync::{Arc, Mutex};

use support::{SPEECH, staged, status};
use uuid::Uuid;
use vertebrae_dictation::{Access, AudioFormat, DictationFailure, DictationStatus};

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(text)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Recognizable in a list of samples, and as 16-bit integers.
const SAMPLE: f32 = 0.123_456_79;

#[test]
fn audio_and_words_stay_out_of_the_log() {
    let log = Log::default();
    let writer = log.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .init();

    let (dictation, stage) = staged(Some(Access::Granted));
    let start = || {
        let session = Uuid::new_v4();
        dictation.start(session).unwrap();
        stage.wait_for_update(session, &status(DictationStatus::Recording));
        stage.speak(&[SAMPLE; 1_600]);
        session
    };

    let finished = start();
    stage.results(0).partial(1, "secret preview");
    dictation.stop(finished);
    stage.wait_for("the audio", |seen| seen.utterances[0].finished);
    assert!(stage.with(|seen| seen.utterances[0].samples.contains(&SAMPLE)));
    stage.results(0).finish("secret transcript");
    stage.results(0).finish("secret repeated");

    let cancelled = start();
    dictation.cancel(cancelled);
    stage.results(1).finish("secret late");

    let failed = start();
    stage.results(2).partial(1, "secret unfinished");
    let sink = stage.with(|seen| seen.sinks.last().cloned().unwrap());
    let unsupported = AudioFormat {
        sample_rate: 192_001,
        ..SPEECH
    };
    sink.push(unsupported, &[SAMPLE; 1_600]);
    let error = support::error(DictationFailure::MicrophoneUnavailable);
    stage.wait_for_update(failed, &error);

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    // The log was listening.
    assert!(log.contains("unsupported microphone format"), "{log}");
    let sample = (SAMPLE * 32_768.0) as i16;
    for private in ["secret", "0.1234", &sample.to_string()] {
        assert!(!log.contains(private), "{private} in {log}");
    }
}
