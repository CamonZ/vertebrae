//! What speech looks like, for showing the user that they are heard.
//!
//! A [`VoiceFrame`] is a coarse summary from which speech cannot be rebuilt. It
//! is the only thing about the audio that leaves this crate besides text.

use serde::{Deserialize, Serialize};

use crate::convert::SPEECH_SAMPLE_RATE;

const RATE: usize = SPEECH_SAMPLE_RATE as usize;
const WINDOW: usize = 512;
const BINS: usize = WINDOW / 2;
/// Frames per second of audio.
const FRAME_RATE: usize = 30;
pub const VOICE_BANDS: usize = 64;

const LOWEST_HZ: f32 = 90.0;
const HIGHEST_HZ: f32 = 7_000.0;

/// Decibels below full scale that map to 0 and 255.
const LEVEL_DB: (f32, f32) = (-50.0, -10.0);
const BAND_DB: (f32, f32) = (-70.0, -16.0);

/// One thirtieth of a second of a voice. Values go from 0, for silence, to 255.
// Fields have plain comments: exported ones leave trailing spaces in the
// generated TypeScript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct VoiceFrame {
    // Counts from 1 in each session. Skipped numbers are frames nobody asked for.
    pub sequence: u32,
    // Loudness.
    pub level: u8,
    // How much louder the bands became since the last frame, as at a syllable.
    pub flux: u8,
    // `VOICE_BANDS` levels, from low to high pitch on a logarithmic scale.
    pub bands: Vec<u8>,
}

/// Summarizes one recording. Frames depend on the audio alone if each call adds
/// less than a frame; a longer call yields only its latest frame.
pub struct VoiceAnalyzer {
    /// The latest samples, oldest first. At most a hop or a window is needed.
    recent: Vec<f32>,
    heard: usize,
    sequence: u32,
    bands: Vec<f32>,
    fourier: Fourier,
}

impl Default for VoiceAnalyzer {
    fn default() -> Self {
        Self {
            recent: vec![0.0; hop_end(1).max(WINDOW)],
            heard: 0,
            sequence: 0,
            bands: vec![0.0; VOICE_BANDS],
            fourier: Fourier::new(),
        }
    }
}

impl VoiceAnalyzer {
    /// Adds 16 kHz mono samples. Returns the last frame they complete.
    pub fn push(&mut self, samples: &[f32]) -> Option<VoiceFrame> {
        let heard = self.heard + samples.len();
        let sequence = heard * FRAME_RATE / RATE;
        let (before, after) = samples.split_at(
            hop_end(sequence)
                .saturating_sub(self.heard)
                .min(samples.len()),
        );
        self.remember(before);
        let latest = u32::try_from(sequence).unwrap_or(u32::MAX);
        let frame = (latest > self.sequence).then(|| {
            self.sequence = latest;
            self.frame()
        });
        self.remember(after);
        self.heard = heard;
        frame
    }

    fn remember(&mut self, samples: &[f32]) {
        let kept = self.recent.len();
        self.recent
            .extend_from_slice(&samples[samples.len().saturating_sub(kept)..]);
        self.recent.drain(..self.recent.len() - kept);
    }

    fn frame(&mut self) -> VoiceFrame {
        let energy: f32 = self.recent.iter().map(|sample| sample * sample).sum();
        let rms = (energy / self.recent.len() as f32).sqrt();
        let magnitudes = self
            .fourier
            .magnitudes(&self.recent[self.recent.len() - WINDOW..]);
        let bands: Vec<f32> = (0..VOICE_BANDS)
            .map(|band| scaled(peak(&magnitudes, band), BAND_DB))
            .collect();
        let rise: f32 = bands
            .iter()
            .zip(&self.bands)
            .map(|(now, before)| (now - before).max(0.0))
            .sum();
        self.bands = bands;
        VoiceFrame {
            sequence: self.sequence,
            level: byte(scaled(rms, LEVEL_DB)),
            // Even a loud onset leaves many bands as they were.
            flux: byte(rise / VOICE_BANDS as f32 * 3.0),
            bands: self.bands.iter().copied().map(byte).collect(),
        }
    }
}

/// The sample at which a frame ends. Hops differ by a sample, so that frames
/// stay in step with the audio.
fn hop_end(sequence: usize) -> usize {
    (sequence * RATE).div_ceil(FRAME_RATE)
}

/// The amplitude's place in a range of decibels, from 0 to 1.
fn scaled(amplitude: f32, (lowest, highest): (f32, f32)) -> f32 {
    let decibels = 20.0 * amplitude.max(1e-9).log10();
    ((decibels - lowest) / (highest - lowest)).clamp(0.0, 1.0)
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The strongest amplitude in a band. Low bands are narrower than a bin.
fn peak(magnitudes: &[f32; BINS], band: usize) -> f32 {
    let bin_at = |position: f32| {
        let hz = LOWEST_HZ * (HIGHEST_HZ / LOWEST_HZ).powf(position / VOICE_BANDS as f32);
        hz * WINDOW as f32 / RATE as f32
    };
    let center = bin_at(band as f32 + 0.5);
    let below = center as usize;
    let between = magnitudes[below]
        + (magnitudes[(below + 1).min(BINS - 1)] - magnitudes[below]) * center.fract();
    let first = bin_at(band as f32).ceil() as usize;
    let last = bin_at(band as f32 + 1.0) as usize;
    (first..=last.min(BINS - 1)).fold(between, |peak, bin| peak.max(magnitudes[bin]))
}

/// A radix-2 transform of one Hann window.
struct Fourier {
    window: Vec<f32>,
    /// Cosine and sine of each step around the circle.
    circle: Vec<(f32, f32)>,
}

impl Fourier {
    fn new() -> Self {
        let turn = |index: usize| std::f32::consts::TAU * index as f32 / WINDOW as f32;
        Self {
            window: (0..WINDOW)
                .map(|index| 0.5 - 0.5 * turn(index).cos())
                .collect(),
            circle: (0..BINS)
                .map(|index| (turn(index).cos(), -turn(index).sin()))
                .collect(),
        }
    }

    /// Amplitudes, so that a full-scale sine has a peak of 1.
    fn magnitudes(&self, samples: &[f32]) -> [f32; BINS] {
        let mut values = [(0f32, 0f32); WINDOW];
        for (index, (sample, weight)) in samples.iter().zip(&self.window).enumerate() {
            let reversed = index.reverse_bits() >> (usize::BITS - WINDOW.ilog2());
            values[reversed].0 = sample * weight;
        }
        let mut half = 1;
        while half < WINDOW {
            let step = WINDOW / (2 * half);
            for block in values.chunks_exact_mut(2 * half) {
                let (low, high) = block.split_at_mut(half);
                for (index, (low, high)) in low.iter_mut().zip(high).enumerate() {
                    let (cos, sin) = self.circle[index * step];
                    let turned = (high.0 * cos - high.1 * sin, high.0 * sin + high.1 * cos);
                    *high = (low.0 - turned.0, low.1 - turned.1);
                    *low = (low.0 + turned.0, low.1 + turned.1);
                }
            }
            half *= 2;
        }
        // Half of a sine is in the negative frequencies, and half of the rest
        // is lost to the window.
        std::array::from_fn(|bin| values[bin].0.hypot(values[bin].1) * 4.0 / WINDOW as f32)
    }
}
