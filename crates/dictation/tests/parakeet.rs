//! Transcribes recorded speech with the installed Parakeet model, through
//! production conversion and sessions. Needs the model on this Mac, so these
//! tests are ignored by default. Without the model they fail. See docs/testing.md.
#![cfg(target_os = "macos")]

mod support;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use support::{Stage, dictation, noise, status};
use uuid::Uuid;
use vertebrae_dictation::replay::{Pace, Recording, ReplayMicrophone};
use vertebrae_dictation::{DictationStatus, DictationUpdate, Recognizer, parakeet};

fn folder(variable: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {variable}, see docs/testing.md"))
}

/// Shared, so that the model is loaded once.
static PARAKEET: LazyLock<Arc<dyn Recognizer>> = LazyLock::new(|| {
    let model = folder("PARAKEET_MODEL_DIR");
    assert!(model.join("encoder.int8.onnx").is_file(), "{model:?}");
    parakeet(move || Some(model.clone()))
});

fn recording(path: &Path) -> Recording {
    Recording::from_wav(File::open(path).unwrap_or_else(|error| panic!("{path:?}: {error}")))
        .unwrap()
}

fn committed(name: &str) -> Recording {
    recording(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/speech/{name}.wav")))
}

/// Everything the session reported. One session at a time, as in the app: the
/// shared engine finishes one before it begins the next.
fn dictate(recording: Recording, chunks: Vec<usize>, pace: Pace) -> Vec<DictationUpdate> {
    static ENGINE: Mutex<()> = Mutex::new(());
    let _engine = ENGINE.lock().unwrap_or_else(PoisonError::into_inner);
    let length = recording.samples.len() as f64 / f64::from(recording.format.sample_rate);
    let microphone = Arc::new(ReplayMicrophone::new(recording, chunks, pace));
    let stage = Arc::new(Stage::default());
    let dictation = dictation(&stage, microphone.clone(), Arc::clone(&PARAKEET));
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    assert!(microphone.wait_until_played(1, Duration::from_secs_f64(length + 10.0)));
    dictation.stop(session);
    // An unoptimized build decodes as fast, since the runtime is prebuilt.
    support::eventually("the transcript", || {
        matches!(
            stage.updates(session).last(),
            Some(DictationUpdate::Final { .. } | DictationUpdate::Error { .. })
        )
    });
    stage.updates(session)
}

fn transcript(updates: &[DictationUpdate]) -> &str {
    match updates.last() {
        Some(DictationUpdate::Final { text }) => text,
        other => panic!("no transcript: {other:?}"),
    }
}

/// Lowercase words without punctuation.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[test]
#[ignore = "needs the installed speech model"]
fn recorded_english_and_spanish_are_transcribed_word_for_word() {
    for (name, expected) in [
        (
            "english",
            "the internet combines elements of both mass and interpersonal communication",
        ),
        (
            "spanish",
            "los luchadores compañeros de luna también le rindieron homenaje",
        ),
    ] {
        let updates = dictate(committed(name), vec![1_600], Pace::Accelerated);
        assert_eq!(words(transcript(&updates)).join(" "), expected);
    }
}

#[test]
#[ignore = "needs the installed speech model"]
fn silence_inserts_nothing() {
    let updates = dictate(committed("silence"), vec![1_600], Pace::Accelerated);
    assert_eq!(transcript(&updates), "");
}

/// The model alone hears "Yeah." or "Thank you." in some of these.
#[test]
#[ignore = "needs the installed speech model"]
fn noise_of_any_level_inserts_nothing() {
    let mut recording = committed("silence");
    for seconds in [1, 2, 3] {
        for amplitude in [0.0002, 0.002, 0.02, 0.2] {
            let hiss = noise(seconds * 16_000, amplitude);
            let clicks = |(i, s): (usize, &f32)| if (i / 800) % 9 == 0 { *s } else { s * 0.05 };
            let typing = hiss.iter().enumerate().map(clicks).collect();
            for samples in [hiss, typing] {
                recording.samples = samples;
                let updates = dictate(recording.clone(), vec![], Pace::Accelerated);
                assert_eq!(transcript(&updates), "", "{seconds} s at {amplitude}");
            }
        }
    }
}

#[test]
#[ignore = "needs the installed speech model"]
fn previews_appear_while_speaking_and_a_pause_does_not_end_the_session() {
    let mut recording = committed("english");
    let sentence = recording.samples.clone();
    recording.samples.extend(vec![0.0; 2 * 16_000]);
    recording.samples.extend(sentence);
    let updates = dictate(recording, vec![160], Pace::RealTime);
    let stopped = updates
        .iter()
        .position(|update| *update == status(DictationStatus::Transcribing))
        .unwrap();
    let previews = updates[..stopped]
        .iter()
        .filter(|update| matches!(update, DictationUpdate::Partial { .. }))
        .count();
    assert!(previews >= 4, "{updates:?}");
    let ends = |word: &String| word == "communication";
    let words = words(transcript(&updates));
    assert_eq!(words.iter().filter(|word| ends(word)).count(), 2);
    assert!(words.last().is_some_and(ends));
}

#[test]
#[ignore = "needs the installed speech model"]
fn a_folder_without_a_usable_model_fails_the_session() {
    let folder = std::env::temp_dir().join(format!("vertebrae-parakeet-{}", Uuid::new_v4()));
    std::fs::create_dir(&folder).unwrap();
    let broken = folder.clone();
    let stage = Arc::new(Stage::default());
    let microphone = ReplayMicrophone::new(committed("silence"), vec![], Pace::Accelerated);
    let recognizer = parakeet(move || Some(broken.clone()));
    let dictation = dictation(&stage, Arc::new(microphone), recognizer);
    for damaged in [false, true] {
        if damaged {
            for name in ["encoder", "decoder", "joiner"] {
                std::fs::write(folder.join(format!("{name}.int8.onnx")), "damaged").unwrap();
            }
            std::fs::write(folder.join("tokens.txt"), "a 0\n").unwrap();
        }
        let session = Uuid::new_v4();
        dictation.start(session).unwrap();
        let failed = support::error(vertebrae_dictation::DictationFailure::RecognizerFailed);
        stage.wait_for_update(session, &failed);
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[derive(serde::Deserialize)]
struct Fixture {
    file: String,
    words: Vec<String>,
}

/// Each generated file, in one piece and in small and uneven ones.
#[test]
#[ignore = "needs the installed speech model and generated speech"]
fn generated_speech_has_its_key_words_however_it_is_chunked() {
    let folder = folder("DICTATION_FIXTURES_DIR");
    let manifest = std::fs::read(folder.join("fixtures.json")).unwrap();
    let fixtures: Vec<Fixture> = serde_json::from_slice(&manifest).unwrap();
    assert!(!fixtures.is_empty());
    let mut wrong = Vec::new();
    for Fixture {
        file,
        words: expected,
    } in fixtures
    {
        let recording = recording(&folder.join(&file));
        let replay = |chunks| {
            let updates = dictate(recording.clone(), chunks, Pace::Accelerated);
            transcript(&updates).to_owned()
        };
        let text = replay(vec![]);
        println!("{file}: {text}");
        for chunks in [vec![160], vec![4_096, 1, 777]] {
            assert_eq!(replay(chunks), text, "{file}");
        }
        let heard = words(&text);
        let missing = expected.iter().any(|word| !heard.contains(word));
        if missing || (expected.is_empty() && !text.is_empty()) {
            wrong.push(format!("{file}: expected {expected:?}, heard {text:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
