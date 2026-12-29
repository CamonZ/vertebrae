//! Streaming conversion of interleaved microphone samples to 16 kHz mono.
//!
//! Every output sample is computed from its absolute position in the recording,
//! so the result is bit for bit the same however the input is split into chunks.
//!
//! Channels are averaged. The low-pass filter is a Kaiser-windowed sinc with
//! 80 dB of stopband attenuation, flat up to about 6.7 kHz and closed from 8 kHz
//! (or from the input's own Nyquist frequency when that is lower).

use crate::capture::AudioFormat;

/// The rate speech models expect.
pub const SPEECH_SAMPLE_RATE: u32 = 16_000;

const SAMPLE_RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;
const MAX_CHANNELS: u16 = 64;
/// Filter half-width in samples of the slower of the two rates.
const HALF_WIDTH: f64 = 32.0;
/// Kaiser window shape for 80 dB.
const BETA: f64 = 7.857;
/// The cutoff, as a fraction of the slower rate, that puts the end of the
/// transition band at its Nyquist frequency.
const CUTOFF: f64 = 0.4608;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("cannot convert {} channels at {} Hz", .0.channels, .0.sample_rate)]
pub struct UnsupportedFormat(pub AudioFormat);

/// Converts one recording. Samples that are not finite become silence and the
/// rest is limited to -1..=1. An incomplete last frame is dropped.
pub struct SpeechConverter {
    channels: usize,
    /// The part of an interleaved frame that the last chunk ended in.
    frame: Vec<f32>,
    resampler: Resampler,
}

impl SpeechConverter {
    pub fn new(format: AudioFormat) -> Result<Self, UnsupportedFormat> {
        let supported = SAMPLE_RATES.contains(&format.sample_rate)
            && (1..=MAX_CHANNELS).contains(&format.channels);
        if !supported {
            return Err(UnsupportedFormat(format));
        }
        Ok(Self {
            channels: usize::from(format.channels),
            frame: Vec::with_capacity(usize::from(format.channels)),
            resampler: Resampler::new(format.sample_rate),
        })
    }

    /// Adds interleaved samples and returns the output they complete.
    pub fn push(&mut self, samples: &[f32]) -> Vec<f32> {
        for &sample in samples {
            self.frame.push(if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            });
            if self.frame.len() == self.channels {
                let mono = self.frame.iter().sum::<f32>() / f32::from(self.channels as u16);
                self.resampler.input.push(mono);
                self.frame.clear();
            }
        }
        self.resampler.produce(false)
    }

    /// Ends the recording and returns the rest of the output, which then covers
    /// the recording's full duration.
    pub fn finish(mut self) -> Vec<f32> {
        self.resampler.produce(true)
    }
}

struct Resampler {
    /// Input samples per output sample, as a reduced fraction.
    step: usize,
    phases: usize,
    /// Input samples on each side of an output sample that contribute to it.
    reach: usize,
    /// Low-pass cutoff in cycles per input sample.
    cutoff: f64,
    /// The filter for each fractional position, computed when first needed.
    filters: Vec<Vec<f32>>,
    /// Input that is still needed, starting at sample `dropped`.
    input: Vec<f32>,
    dropped: usize,
    produced: usize,
}

impl Resampler {
    fn new(sample_rate: u32) -> Self {
        let divisor = gcd(sample_rate, SPEECH_SAMPLE_RATE);
        let phases = (SPEECH_SAMPLE_RATE / divisor) as usize;
        let slower = (f64::from(SPEECH_SAMPLE_RATE) / f64::from(sample_rate)).min(1.0);
        Self {
            step: (sample_rate / divisor) as usize,
            phases,
            reach: (HALF_WIDTH / slower).ceil() as usize,
            cutoff: CUTOFF * slower,
            filters: vec![Vec::new(); phases],
            input: Vec::new(),
            dropped: 0,
            produced: 0,
        }
    }

    fn produce(&mut self, ended: bool) -> Vec<f32> {
        if self.step == self.phases {
            return std::mem::take(&mut self.input);
        }
        let received = self.dropped + self.input.len();
        let mut output = Vec::new();
        loop {
            let position = self.produced * self.step;
            let (center, phase) = (position / self.phases, position % self.phases);
            let complete = center + self.reach < received;
            if !complete && !(ended && center < received) {
                break;
            }
            output.push(self.sample(center, phase));
            self.produced += 1;
        }
        let center = self.produced * self.step / self.phases;
        let done = (center + 1)
            .saturating_sub(self.reach)
            .clamp(self.dropped, received);
        self.input.drain(..done - self.dropped);
        self.dropped = done;
        output
    }

    /// The filtered input at `center + phase / phases`. There is silence before
    /// and after the recording.
    fn sample(&mut self, center: usize, phase: usize) -> f32 {
        if self.filters[phase].is_empty() {
            self.filters[phase] = self.filter(phase);
        }
        self.filters[phase]
            .iter()
            .enumerate()
            .filter_map(|(tap, weight)| {
                let index = (center + 1 + tap).checked_sub(self.reach + self.dropped)?;
                Some(self.input.get(index)? * weight)
            })
            .sum()
    }

    /// Weights for the `2 * reach` samples around a position, summing to one.
    fn filter(&self, phase: usize) -> Vec<f32> {
        let reach = self.reach as f64;
        let fraction = phase as f64 / self.phases as f64;
        let weights: Vec<f64> = (0..2 * self.reach)
            .map(|tap| {
                let distance = tap as f64 + 1.0 - reach - fraction;
                let shape = (1.0 - (distance / reach).powi(2)).max(0.0).sqrt();
                sinc(2.0 * self.cutoff * distance) * bessel_i0(BETA * shape)
            })
            .collect();
        let sum: f64 = weights.iter().sum();
        weights.iter().map(|weight| (weight / sum) as f32).collect()
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    let x = std::f64::consts::PI * x;
    x.sin() / x
}

/// The modified Bessel function of the first kind, order zero, by its series.
fn bessel_i0(x: f64) -> f64 {
    let mut term = 1.0;
    let mut sum = 1.0;
    for k in 1..=32 {
        term *= (x / (2.0 * f64::from(k))).powi(2);
        sum += term;
    }
    sum
}
