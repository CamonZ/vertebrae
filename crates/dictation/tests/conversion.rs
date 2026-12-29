//! The audio a recognizer gets, compared with signals whose 16 kHz mono form is
//! known exactly, both directly and replayed through a whole session.

mod support;

use std::f64::consts::TAU;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hegel::TestCase;
use hegel::generators as gs;
use support::{FakeRecognizer, Stage, dictation, error, status};
use uuid::Uuid;
use vertebrae_dictation::replay::{Pace, Recording, ReplayMicrophone};
use vertebrae_dictation::{
    AudioFormat, DictationFailure, DictationStatus, SPEECH_SAMPLE_RATE, SpeechConverter,
};

/// Largest error of a converted sample below 6.5 kHz, about -60 dB.
const TOLERANCE: f64 = 1e-3;
/// The filter reaches this many samples of the slower rate into the silence
/// around a recording, where the ideal signal does not stop.
const REACH: usize = 33;

/// Tones whose loudness differs per channel.
#[derive(Debug, Clone)]
struct Tones(Vec<Tone>);

#[derive(Debug, Clone)]
struct Tone {
    hertz: f64,
    phase: f64,
    amplitudes: Vec<f64>,
}

impl Tones {
    fn at(&self, time: f64, channel: usize) -> f64 {
        self.0
            .iter()
            .map(|tone| tone.amplitudes[channel] * (TAU * tone.hertz * time + tone.phase).sin())
            .sum()
    }

    fn record(&self, format: AudioFormat, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|frame| {
                let time = frame as f64 / f64::from(format.sample_rate);
                (0..format.channels.into()).map(move |channel| self.at(time, channel) as f32)
            })
            .collect()
    }

    /// The mean of the channels at 16 kHz, without any filter.
    fn reference(&self, channels: u16, samples: usize) -> Vec<f64> {
        (0..samples)
            .map(|sample| {
                let time = sample as f64 / f64::from(SPEECH_SAMPLE_RATE);
                let sum: f64 = (0..channels.into()).map(|c| self.at(time, c)).sum();
                sum / f64::from(channels)
            })
            .collect()
    }
}

fn draw_format(tc: &TestCase) -> AudioFormat {
    const COMMON: [u32; 9] = [
        16_000, 48_000, 44_100, 8_000, 24_000, 32_000, 96_000, 22_050, 192_000,
    ];
    let choice = tc.draw(gs::integers::<usize>().max_value(COMMON.len()));
    AudioFormat {
        sample_rate: COMMON.get(choice).copied().unwrap_or_else(|| {
            // Any whole number of 100 Hz, to keep the filter tables small.
            100 * tc.draw(gs::integers::<u32>().min_value(80).max_value(1_920))
        }),
        channels: tc.draw(gs::integers::<u16>().min_value(1).max_value(6)),
    }
}

fn draw_tones(tc: &TestCase, format: AudioFormat) -> Tones {
    let count = tc.draw(gs::integers::<u32>().min_value(1).max_value(3));
    // The flat part of the filter, for whichever Nyquist frequency is lower.
    let highest = 6_500 * format.sample_rate.min(16_000) / 16_000;
    Tones(
        (0..count)
            .map(|_| Tone {
                hertz: f64::from(tc.draw(gs::integers::<u32>().min_value(50).max_value(highest))),
                phase: f64::from(tc.draw(gs::integers::<u32>().max_value(628))) / 100.0,
                amplitudes: (0..format.channels)
                    .map(|_| {
                        let percent = tc.draw(gs::integers::<i32>().min_value(-100).max_value(100));
                        f64::from(percent) / 100.0 / f64::from(count)
                    })
                    .collect(),
            })
            .collect(),
    )
}

fn draw_chunks(tc: &TestCase) -> Vec<usize> {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    (0..count)
        .map(|_| tc.draw(gs::integers::<usize>().min_value(1).max_value(3_000)))
        .collect()
}

fn convert(format: AudioFormat, samples: &[f32], chunks: &[usize]) -> Vec<f32> {
    let mut converter = SpeechConverter::new(format).unwrap();
    let mut output = Vec::new();
    let mut rest = samples;
    for size in chunks.iter().cycle() {
        if rest.is_empty() {
            break;
        }
        let (chunk, after) = rest.split_at(rest.len().min(*size));
        output.extend(converter.push(chunk));
        rest = after;
    }
    output.extend(converter.finish());
    output
}

fn assert_close(format: AudioFormat, actual: &[f32], expected: &[f64]) {
    assert_eq!(actual.len(), expected.len());
    let edge = REACH * SPEECH_SAMPLE_RATE.div_ceil(format.sample_rate) as usize;
    let inner = edge..actual.len().saturating_sub(edge);
    for index in inner {
        let difference = (f64::from(actual[index]) - expected[index]).abs();
        assert!(
            difference <= TOLERANCE,
            "sample {index} is {} instead of {}",
            actual[index],
            expected[index]
        );
    }
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

fn output_length(format: AudioFormat, frames: usize) -> usize {
    (frames * SPEECH_SAMPLE_RATE as usize).div_ceil(format.sample_rate as usize)
}

#[hegel::test(test_cases = 100)]
fn conversion_matches_the_ideal_signal_for_any_chunks(tc: TestCase) {
    let format = draw_format(&tc);
    let tones = draw_tones(&tc, format);
    let milliseconds = tc.draw(gs::integers::<usize>().max_value(120));
    let frames = format.sample_rate as usize * milliseconds / 1_000;
    let recording = tones.record(format, frames);

    let output = convert(format, &recording, &draw_chunks(&tc));
    let expected = tones.reference(format.channels, output_length(format, frames));
    assert_close(format, &output, &expected);
    let whole = convert(format, &recording, &[usize::MAX]);
    assert_eq!(bits(&output), bits(&whole));
}

#[hegel::test(test_cases = 100)]
fn corrupt_samples_convert_to_bounded_audio(tc: TestCase) {
    let format = draw_format(&tc);
    let count = tc.draw(gs::integers::<usize>().max_value(400));
    let samples: Vec<f32> = (0..count)
        .map(|_| match tc.draw(gs::integers::<u8>().max_value(5)) {
            0 => 0.0,
            1 => f32::NAN,
            2 => f32::INFINITY,
            3 => f32::NEG_INFINITY,
            4 => f32::MAX,
            _ => f32::from_bits(tc.draw(gs::integers::<u32>())),
        })
        .collect();
    let output = convert(format, &samples, &draw_chunks(&tc));
    let frames = count / usize::from(format.channels);
    assert_eq!(output.len(), output_length(format, frames));
    // The filter overshoots at jumps, by less than its weights add up to.
    assert!(output.iter().all(|sample| sample.abs() < 4.0));
    let whole = convert(format, &samples, &[usize::MAX]);
    assert_eq!(bits(&output), bits(&whole));
}

#[test]
fn invalid_samples_become_silence_and_loud_ones_are_limited() {
    let output = convert(
        support::SPEECH,
        &[f32::NAN, 0.25, f32::INFINITY, -7.0],
        &[1],
    );
    assert_eq!(output, [0.0, 0.25, 0.0, -1.0]);
}

#[test]
fn frequencies_above_the_speech_band_do_not_alias() {
    for sample_rate in [44_100, 48_000, 96_000] {
        for hertz in [8_100.0, 11_000.0, 15_900.0, 20_000.0] {
            let format = AudioFormat {
                sample_rate,
                channels: 1,
            };
            let tone = Tones(vec![Tone {
                hertz,
                phase: 0.3,
                amplitudes: vec![1.0],
            }]);
            let output = convert(format, &tone.record(format, 9_600), &[480]);
            let loudest = output[REACH..output.len() - REACH]
                .iter()
                .fold(0f32, |loudest, sample| loudest.max(sample.abs()));
            assert!(
                loudest < 1e-3,
                "{hertz} Hz at {sample_rate} Hz left {loudest}"
            );
        }
    }
}

/// Shrunk by Hegel. At 8 kHz the filter reaches twice as many output samples
/// past the edges of the recording as at any rate from 16 kHz.
#[test]
fn a_low_tone_at_eight_kilohertz_keeps_its_level() {
    let format = AudioFormat {
        sample_rate: 8_000,
        channels: 1,
    };
    let tones = Tones(vec![Tone {
        hertz: 50.0,
        phase: 0.0,
        amplitudes: vec![-0.37],
    }]);
    let output = convert(format, &tones.record(format, 400), &[1]);
    assert_close(format, &output, &tones.reference(1, 800));
}

#[test]
fn unsupported_formats_are_refused() {
    for (sample_rate, channels) in [(0, 1), (7_999, 1), (192_001, 1), (48_000, 0), (48_000, 65)] {
        let format = AudioFormat {
            sample_rate,
            channels,
        };
        assert!(SpeechConverter::new(format).is_err(), "{format:?}");
    }
}

fn wav(format: AudioFormat, samples: &[f32]) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: format.channels,
        sample_rate: format.sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
    for sample in samples {
        writer.write_sample((sample * 32_767.0) as i16).unwrap();
    }
    writer.finalize().unwrap();
    bytes.into_inner()
}

fn a_second_of_tones() -> (AudioFormat, Tones, Vec<f32>) {
    let format = AudioFormat {
        sample_rate: 44_100,
        channels: 2,
    };
    let tones = Tones(vec![
        Tone {
            hertz: 440.0,
            phase: 0.0,
            amplitudes: vec![0.4, 0.1],
        },
        Tone {
            hertz: 3_100.0,
            phase: 1.0,
            amplitudes: vec![0.1, 0.3],
        },
    ]);
    let samples = tones.record(format, 44_100);
    (format, tones, samples)
}

/// What the recognizer hears when a session records the whole replay.
fn hear(recording: Recording, chunks: Vec<usize>, pace: Pace) -> Vec<f32> {
    let stage = Arc::new(Stage::default());
    let microphone = Arc::new(ReplayMicrophone::new(recording, chunks, pace));
    let recognizer = Arc::new(FakeRecognizer(Arc::clone(&stage)));
    let dictation = dictation(&stage, microphone.clone(), recognizer);
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    assert!(microphone.wait_until_played(1, Duration::from_secs(10)));
    stage.wait_for_update(session, &status(DictationStatus::Recording));
    dictation.stop(session);
    stage.wait_for("all audio", |seen| seen.utterances[0].finished);
    stage.with(|seen| std::mem::take(&mut seen.utterances[0].samples))
}

#[test]
fn a_replayed_wav_reaches_the_recognizer_converted_at_either_pace() {
    let (format, tones, samples) = a_second_of_tones();
    let recording = Recording::from_wav(&wav(format, &samples)[..]).unwrap();
    assert_eq!(recording.format, format);

    let accelerated = hear(recording.clone(), vec![1_023, 1, 4_096], Pace::Accelerated);
    assert_close(format, &accelerated, &tones.reference(2, 16_000));

    let started = Instant::now();
    let paced = hear(recording, vec![1_024], Pace::RealTime);
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(bits(&paced), bits(&accelerated));
}

#[test]
fn a_damaged_wav_plays_up_to_the_damage_or_is_refused() {
    let (format, tones, samples) = a_second_of_tones();
    let whole = wav(format, &samples);
    // Half the data, ending within a sample.
    let cut = Recording::from_wav(&whole[..44 + 88_201]).unwrap();
    let heard = hear(cut, vec![777], Pace::Accelerated);
    assert_close(format, &heard, &tones.reference(2, 8_000));

    assert!(Recording::from_wav(&whole[..30]).is_err());
    assert!(Recording::from_wav(&b"not a wav file"[..]).is_err());
}

#[test]
fn a_recording_no_model_can_use_fails_its_session() {
    let stage = Arc::new(Stage::default());
    let recording = Recording {
        format: AudioFormat {
            sample_rate: 4_000,
            channels: 1,
        },
        samples: vec![0.0; 100],
    };
    let microphone = ReplayMicrophone::new(recording, Vec::new(), Pace::Accelerated);
    let recognizer = FakeRecognizer(Arc::clone(&stage));
    let dictation = dictation(&stage, Arc::new(microphone), Arc::new(recognizer));
    let session = Uuid::new_v4();
    dictation.start(session).unwrap();
    stage.wait_for_update(session, &error(DictationFailure::MicrophoneUnavailable));
}
