//! A capture device that plays recorded or synthetic audio. Everything behind
//! the capture boundary, including the conversion, is the production code.

use std::io::Read;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::capture::{Access, AudioFormat, AudioSink, CaptureDevice, CaptureStream};
use crate::session::DictationFailure;

/// Interleaved audio to replay.
#[derive(Clone)]
pub struct Recording {
    pub format: AudioFormat,
    pub samples: Vec<f32>,
}

impl Recording {
    /// Reads an integer or 32-bit float WAV file. When its data is cut short,
    /// the recording has the samples before the cut.
    pub fn from_wav(wav: impl Read) -> Result<Self, hound::Error> {
        let reader = hound::WavReader::new(wav)?;
        let spec = reader.spec();
        let samples = match spec.sample_format {
            hound::SampleFormat::Float => {
                reader.into_samples::<f32>().map_while(Result::ok).collect()
            }
            hound::SampleFormat::Int => {
                let scale = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
                reader
                    .into_samples::<i32>()
                    .map_while(Result::ok)
                    .map(|sample| sample as f32 / scale)
                    .collect()
            }
        };
        Ok(Self {
            format: AudioFormat {
                sample_rate: spec.sample_rate,
                channels: spec.channels,
            },
            samples,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// As fast as the recording plays.
    RealTime,
    /// Without waiting.
    Accelerated,
}

/// Plays its recording from the start each time it is opened, then stays silent
/// until it is closed, like a microphone in a quiet room.
pub struct ReplayMicrophone {
    recording: Recording,
    chunks: Vec<usize>,
    pace: Pace,
    played: Arc<Played>,
}

#[derive(Default)]
struct Played {
    times: Mutex<usize>,
    changed: Condvar,
}

impl ReplayMicrophone {
    /// `chunks` are the numbers of samples per callback, repeated as needed. A
    /// chunk may end within a frame. An empty list delivers one chunk.
    pub fn new(recording: Recording, chunks: Vec<usize>, pace: Pace) -> Self {
        Self {
            recording,
            chunks,
            pace,
            played: Arc::default(),
        }
    }

    /// Waits until the recording was delivered in full `times` times. Returns
    /// false on a timeout.
    pub fn wait_until_played(&self, times: usize, timeout: Duration) -> bool {
        let played = self
            .played
            .times
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (played, _) = self
            .played
            .changed
            .wait_timeout_while(played, timeout, |played| *played < times)
            .unwrap_or_else(PoisonError::into_inner);
        *played >= times
    }
}

impl CaptureDevice for ReplayMicrophone {
    fn request_access(&self) -> Access {
        Access::Granted
    }

    fn open(&self, sink: AudioSink) -> Result<Box<dyn CaptureStream>, DictationFailure> {
        let (close, closed) = mpsc::channel::<()>();
        let Recording { format, samples } = self.recording.clone();
        let chunks = self.chunks.clone();
        let samples_per_second = f64::from(format.sample_rate) * f64::from(format.channels);
        let pace = self.pace;
        let played = Arc::clone(&self.played);
        let thread = std::thread::Builder::new()
            .name("dictation-replay".into())
            .spawn(move || {
                let started = Instant::now();
                let mut sizes = chunks.iter().copied().filter(|size| *size > 0).cycle();
                let mut position = 0;
                while position < samples.len() {
                    let size = sizes.next().unwrap_or(samples.len());
                    let end = samples.len().min(position + size);
                    // A microphone delivers a chunk once its last sample was heard.
                    let wait = match pace {
                        Pace::Accelerated => Duration::ZERO,
                        Pace::RealTime => Duration::from_secs_f64(end as f64 / samples_per_second)
                            .saturating_sub(started.elapsed()),
                    };
                    if closed.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
                        return;
                    }
                    sink.push(format, &samples[position..end]);
                    position = end;
                }
                *played.times.lock().unwrap_or_else(PoisonError::into_inner) += 1;
                played.changed.notify_all();
                let _ = closed.recv();
            })
            .map_err(|_| DictationFailure::MicrophoneUnavailable)?;
        Ok(Box::new(Stream {
            close: Some(close),
            thread: Some(thread),
        }))
    }
}

struct Stream {
    close: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl CaptureStream for Stream {}

impl Drop for Stream {
    fn drop(&mut self) {
        drop(self.close.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
