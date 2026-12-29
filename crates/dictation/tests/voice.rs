//! What a session shows of the user's voice.

mod support;

use std::f32::consts::TAU;
use std::fs::File;
use std::path::PathBuf;

use serde_json::{Value, json};
use support::{noise, staged, status};
use uuid::Uuid;
use vertebrae_dictation::replay::Recording;
use vertebrae_dictation::{
    Access, DictationFailure, DictationStatus, VOICE_BANDS, VoiceAnalyzer, VoiceFrame,
};

const RATE: usize = 16_000;

fn tone(hz: f32, amplitude: f32, samples: usize) -> Vec<f32> {
    (0..samples)
        .map(|index| (TAU * hz * index as f32 / RATE as f32).sin() * amplitude)
        .collect()
}

/// Audio as a microphone delivers it, in 10 ms chunks.
fn frames(samples: &[f32]) -> Vec<VoiceFrame> {
    let mut analyzer = VoiceAnalyzer::default();
    samples
        .chunks(160)
        .filter_map(|chunk| analyzer.push(chunk))
        .collect()
}

fn loudest(frame: &VoiceFrame) -> usize {
    (0..VOICE_BANDS)
        .max_by_key(|band| frame.bands[*band])
        .unwrap()
}

#[test]
fn there_are_thirty_frames_a_second_however_the_audio_arrives() {
    let speech = noise(RATE * 2, 0.2);
    let expected = frames(&speech);
    assert_eq!(expected.len(), 60);
    assert!(expected.iter().map(|frame| frame.sequence).eq(1..=60));
    assert!(expected.iter().all(|frame| frame.bands.len() == 64));

    let mut analyzer = VoiceAnalyzer::default();
    let uneven: Vec<_> = speech
        .chunks(97)
        .filter_map(|chunk| analyzer.push(chunk))
        .collect();
    assert_eq!(uneven, expected);

    // A backlog is not replayed.
    let latest = VoiceAnalyzer::default().push(&speech).unwrap();
    assert_eq!(latest.sequence, 60);
    assert_eq!(latest.bands, expected[59].bands);
}

#[test]
fn equally_loud_tones_have_the_same_level_and_different_shapes() {
    let heard = [150.0, 440.0, 1_200.0, 5_000.0].map(|hz| {
        frames(&tone(hz, 0.2, RATE))
            .pop()
            .unwrap_or_else(|| panic!("no frame for {hz} Hz"))
    });
    for pair in heard.windows(2) {
        assert!(pair[0].level.abs_diff(pair[1].level) <= 3, "{pair:?}");
        assert!(loudest(&pair[0]) + 8 < loudest(&pair[1]), "{pair:?}");
    }
}

#[test]
fn louder_speech_is_higher_and_silence_is_flat() {
    let level = |amplitude| frames(&tone(440.0, amplitude, RATE)).pop().unwrap().level;
    assert!(level(0.01) < level(0.05) && level(0.05) < level(0.3));

    let mut speech = tone(440.0, 0.3, RATE / 2);
    speech.extend(vec![0.0; RATE / 2]);
    let settled = frames(&speech).pop().unwrap();
    assert_eq!((settled.level, settled.flux), (0, 0));
    assert!(settled.bands.iter().all(|band| *band == 0));
}

#[test]
fn an_onset_is_a_change_and_a_steady_tone_is_not() {
    let mut speech = vec![0.0; RATE / 2];
    speech.extend(noise(RATE / 2, 0.3));
    let heard = frames(&speech);
    let onset = heard[14..18].iter().map(|frame| frame.flux).max().unwrap();
    assert!(onset > 200, "{onset}");
    let steady = frames(&tone(440.0, 0.3, RATE)).pop().unwrap();
    assert!(steady.flux < 10, "{}", steady.flux);
}

#[test]
fn a_session_shows_its_voice_only_while_it_records() {
    let (dictation, stage) = staged(Some(Access::Granted));
    let speech = tone(440.0, 0.3, 1_600);
    let record = |utterance: usize| {
        let session = Uuid::new_v4();
        dictation.start(session).unwrap();
        stage.wait_for_update(session, &status(DictationStatus::Recording));
        assert_eq!(dictation.voice(session), None);
        stage.speak(&speech);
        stage.wait_for("the audio", |seen| {
            seen.utterances[utterance].samples.len() == speech.len()
        });
        let frame = dictation.voice(session).expect("a frame");
        assert_eq!(frame.sequence, 3);
        assert!(frame.level > 150);
        // It stays until the next one, and belongs to its session.
        assert_eq!(dictation.voice(session), Some(frame));
        assert_eq!(dictation.voice(Uuid::new_v4()), None);
        session
    };

    let stopped = record(0);
    // A pause is not the end.
    stage.speak(&vec![0.0; RATE * 3]);
    stage.wait_for("the pause", |seen| {
        seen.utterances[0].samples.len() == speech.len() + RATE * 3
    });
    assert_eq!(dictation.voice(stopped).unwrap().level, 0);
    dictation.stop(stopped);
    assert_eq!(dictation.voice(stopped), None);
    stage.wait_for("the last audio", |seen| seen.utterances[0].finished);
    assert_eq!(dictation.voice(stopped), None);
    stage.results(0).finish("done");

    let cancelled = record(1);
    dictation.cancel(cancelled);
    assert_eq!(dictation.voice(cancelled), None);

    let failed = record(2);
    stage.unplug();
    stage.wait_for_update(failed, &support::error(DictationFailure::MicrophoneLost));
    assert_eq!(dictation.voice(failed), None);
}

/// The development preview of the composer plays these frames.
fn preview() -> Value {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/speech");
    let speech = Recording::from_wav(File::open(folder.join("english.wav")).unwrap()).unwrap();
    assert_eq!(speech.format, support::SPEECH);

    // Four seconds from 110 Hz to 6 kHz.
    let mut phase = 0.0;
    let sweep: Vec<f32> = (0..RATE * 4)
        .map(|index| {
            let hz = 110.0 * (6_000.0f64 / 110.0).powf(index as f64 / (RATE * 4) as f64);
            phase += std::f64::consts::TAU * hz / RATE as f64;
            (phase.sin() * 0.2) as f32
        })
        .collect();

    // A low, a middle and a high tone and then two at once, all with the same
    // energy. Each lasts 0.8 seconds with a pause of 0.7 after it.
    let tones: Vec<f32> = [&[180.0][..], &[800.0], &[3_600.0], &[300.0, 2_400.0]]
        .iter()
        .flat_map(|together| {
            let mut samples = vec![0.0; RATE * 3 / 2];
            for hz in *together {
                let amplitude = 0.2 / (together.len() as f32).sqrt();
                for (sum, sample) in samples.iter_mut().zip(tone(*hz, amplitude, RATE * 4 / 5)) {
                    *sum += sample;
                }
            }
            samples
        })
        .collect();

    // Two hexadecimal digits a value: the level, the flux and the bands.
    let text = |samples: &[f32]| -> Vec<String> {
        frames(samples)
            .iter()
            .map(|frame| {
                [frame.level, frame.flux]
                    .iter()
                    .chain(&frame.bands)
                    .map(|value| format!("{value:02x}"))
                    .collect()
            })
            .collect()
    };
    json!({ "speech": text(&speech.samples), "sweep": text(&sweep), "tones": text(&tones) })
}

fn preview_file() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../gui/src/dictation/aurora/preview/voices.json")
}

fn values(frames: &Value) -> Vec<Vec<u8>> {
    let frame = |text: &str| {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    };
    let frames = frames.as_array().unwrap();
    frames
        .iter()
        .map(|text| frame(text.as_str().unwrap()))
        .collect()
}

#[test]
fn the_preview_plays_what_production_would_show() {
    let saved: Value =
        serde_json::from_reader(File::open(preview_file()).expect("run write_the_preview"))
            .unwrap();
    let expected = preview();
    for name in ["speech", "sweep", "tones"] {
        let (saved, expected) = (values(&saved[name]), values(&expected[name]));
        assert_eq!(saved.len(), expected.len());
        for (saved, expected) in saved.iter().flatten().zip(expected.iter().flatten()) {
            // Logarithms differ in the last digit between platforms.
            assert!(saved.abs_diff(*expected) <= 2, "{saved} is not {expected}");
        }
    }
}

#[test]
#[ignore = "writes the file that the_preview_plays_what_production_would_show checks"]
fn write_the_preview() {
    let text = serde_json::to_string_pretty(&preview()).unwrap();
    std::fs::write(preview_file(), text + "\n").unwrap();
}
