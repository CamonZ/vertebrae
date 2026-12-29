//! What a stretch of 16 kHz mono audio holds, before and after a model heard it.
//!
//! Speech models invent words for audio without speech, mostly short ones such
//! as "Yeah." or "Thank you.". Quiet input makes that much more likely.

const SAMPLE_RATE: usize = crate::convert::SPEECH_SAMPLE_RATE as usize;

/// Quieter than any microphone's own noise.
const SILENT_PEAK: f32 = 1e-4;
const MODEL_PEAK: f32 = 0.5;
/// Shorter than any word. The model cannot process a few samples.
const SHORTEST: usize = SAMPLE_RATE / 10;

/// Longer texts are never taken for an invention.
const MOST_INVENTED_WORDS: usize = 3;

/// The samples at the level the model expects, or none if nothing can be heard.
pub(crate) fn audible(samples: &[f32]) -> Option<Vec<f32>> {
    let peak = samples
        .iter()
        .fold(0f32, |peak, sample| peak.max(sample.abs()));
    (samples.len() >= SHORTEST && peak >= SILENT_PEAK).then(|| {
        let gain = MODEL_PEAK / peak;
        samples.iter().map(|sample| sample * gain).collect()
    })
}

/// Whether a model made up `text`: a few words from audio in which nobody
/// used their voice.
pub(crate) fn is_invented(text: &str, samples: &[f32]) -> bool {
    text.split_whitespace().count() <= MOST_INVENTED_WORDS && !is_voiced(samples)
}

/// Every spoken word has a vowel, whose waveform repeats at the pitch of the
/// voice. Noise, clicks and breath do not repeat.
fn is_voiced(samples: &[f32]) -> bool {
    /// The audio is halved to 8 kHz first.
    const RATE: usize = SAMPLE_RATE / 2;
    const WINDOW: usize = RATE * 32 / 1000;
    const HOP: usize = RATE / 100;
    const SHORTEST_PITCH: usize = RATE / 400;
    const LONGEST_PITCH: usize = RATE / 70;
    /// 80 ms in a row, counting the window.
    const FRAMES: usize = 6;

    let halved: Vec<f32> = samples
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[first, second]| (first + second) / 2.0)
        .collect();
    let mut in_a_row = 0;
    halved
        .windows(WINDOW + LONGEST_PITCH + 1)
        .step_by(HOP)
        .any(|frame| {
            let repeats = repeats(frame, WINDOW, SHORTEST_PITCH..=LONGEST_PITCH);
            in_a_row = if repeats { in_a_row + 1 } else { 0 };
            in_a_row >= FRAMES
        })
}

/// Whether the first `window` samples resemble themselves after one of `lags`,
/// more than after the lags next to it.
fn repeats(frame: &[f32], window: usize, lags: std::ops::RangeInclusive<usize>) -> bool {
    const LIKENESS: f32 = 0.6;
    let likeness = |lag: usize| {
        let (first, later) = (&frame[..window], &frame[lag..lag + window]);
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
        let energy = (dot(first, first) * dot(later, later)).sqrt();
        if energy > 0.0 {
            dot(first, later) / energy
        } else {
            0.0
        }
    };
    let likeness: Vec<f32> = (lags.start() - 1..=lags.end() + 1).map(likeness).collect();
    likeness
        .windows(3)
        .any(|near| near[1] >= LIKENESS && near[1] > near[0] && near[1] >= near[2])
}

/// Where to divide `samples` so that no word is cut: the middle of the quietest
/// moment at or after `earliest`.
pub(crate) fn quietest_moment(samples: &[f32], earliest: usize) -> usize {
    const STEP: usize = SAMPLE_RATE / 50;
    /// 240 ms.
    const STEPS: usize = 12;
    let energies: Vec<f64> = samples[earliest..]
        .as_chunks::<STEP>()
        .0
        .iter()
        .map(|step| step.iter().map(|sample| f64::from(sample * sample)).sum())
        .collect();
    energies
        .windows(STEPS)
        .map(|moment| moment.iter().sum::<f64>())
        .enumerate()
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map_or(samples.len(), |(step, _)| {
            earliest + (step + STEPS / 2) * STEP
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(length: usize, amplitude: f32) -> Vec<f32> {
        let mut state = 0x2545_F491_u32;
        std::iter::repeat_with(|| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f32 / u32::MAX as f32 * 2.0 - 1.0) * amplitude
        })
        .take(length)
        .collect()
    }

    /// Two harmonics of a voice, in noise.
    fn vowel(pitch: f32, length: usize) -> Vec<f32> {
        let turn = pitch * std::f32::consts::TAU / SAMPLE_RATE as f32;
        noise(length, 0.05)
            .iter()
            .enumerate()
            .map(|(i, noise)| {
                0.3 * (i as f32 * turn).sin() + 0.2 * (2.0 * i as f32 * turn).sin() + noise
            })
            .collect()
    }

    #[test]
    fn quiet_audio_is_raised_and_silence_is_not_heard() {
        assert_eq!(audible(&[0.0; SAMPLE_RATE]), None);
        assert_eq!(audible(&noise(SAMPLE_RATE, 5e-5)), None);
        assert_eq!(audible(&[0.3; 100]), None);
        let raised = audible(&noise(SAMPLE_RATE, 0.002)).unwrap();
        let peak = raised.iter().fold(0f32, |peak, s| peak.max(s.abs()));
        assert!((peak - MODEL_PEAK).abs() < 1e-3);
    }

    #[test]
    fn a_few_words_count_only_if_someone_used_their_voice() {
        let clicks: Vec<f32> = noise(2 * SAMPLE_RATE, 0.3)
            .iter()
            .enumerate()
            .map(|(i, s)| if (i / 800) % 9 == 0 { *s } else { 0.0 })
            .collect();
        for unvoiced in [noise(2 * SAMPLE_RATE, 0.1), clicks] {
            assert!(is_invented("Thank you.", &unvoiced));
            // Whispered speech has no pitch either.
            assert!(!is_invented("Open the settings file.", &unvoiced));
        }
        for pitch in [80.0, 120.0, 220.0, 350.0] {
            let mut word = noise(SAMPLE_RATE, 0.02);
            word.extend(vowel(pitch, SAMPLE_RATE / 5));
            assert!(!is_invented("Yes.", &word), "{pitch} Hz");
        }
    }

    #[test]
    fn audio_is_divided_at_its_quietest_moment() {
        let mut speech = vowel(150.0, 10 * SAMPLE_RATE);
        let pause = 6 * SAMPLE_RATE..6 * SAMPLE_RATE + SAMPLE_RATE / 3;
        speech[pause.clone()].fill(0.001);
        // A deeper pause that comes too early.
        speech[SAMPLE_RATE..2 * SAMPLE_RATE].fill(0.0);
        assert!(pause.contains(&quietest_moment(&speech, 4 * SAMPLE_RATE)));
    }
}
