//! The boundary to the microphone.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;

use crate::session::DictationFailure;

#[cfg(target_os = "macos")]
mod macos;

/// How much audio may wait for the recognizer before the session fails.
const MAX_QUEUED_SECONDS: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Granted,
    Denied,
}

/// A source of live audio. Sessions call it from their own thread, and only
/// after the user asked to dictate.
pub trait CaptureDevice: Send + Sync {
    /// Asks for microphone access, waiting for the user's answer if necessary.
    fn request_access(&self) -> Access;

    /// Starts capturing into `sink`. At most one stream is open at a time.
    fn open(&self, sink: AudioSink) -> Result<Box<dyn CaptureStream>, DictationFailure>;
}

/// An open microphone. Dropping it releases the device, after which it must not
/// use its sink again. The drop must not wait for a call into this crate.
pub trait CaptureStream: Send {}

pub(crate) enum Input {
    Audio {
        format: AudioFormat,
        samples: Vec<f32>,
    },
    /// Capture ended before the user stopped it.
    Failed(DictationFailure),
    /// The microphone was released. All audio of the session came before this.
    Stopped,
}

/// Where a capture stream delivers audio. It never blocks.
#[derive(Clone)]
pub struct AudioSink {
    inputs: Sender<Input>,
    queued: Arc<AtomicUsize>,
}

impl AudioSink {
    pub(crate) fn new(inputs: Sender<Input>, queued: Arc<AtomicUsize>) -> Self {
        Self { inputs, queued }
    }

    /// Delivers interleaved samples. The format may change between calls, and a
    /// call may end within a frame.
    pub fn push(&self, format: AudioFormat, samples: &[f32]) {
        let limit =
            MAX_QUEUED_SECONDS * format.sample_rate as usize * usize::from(format.channels).max(1);
        let queued = self.queued.fetch_add(samples.len(), Ordering::Relaxed);
        let input = if queued + samples.len() > limit {
            Input::Failed(DictationFailure::AudioOverrun)
        } else {
            Input::Audio {
                format,
                samples: samples.to_vec(),
            }
        };
        // A send fails only once the session is over.
        let _ = self.inputs.send(input);
    }

    /// Reports that the device went away.
    pub fn lost(&self) {
        let _ = self
            .inputs
            .send(Input::Failed(DictationFailure::MicrophoneLost));
    }
}

/// The user's default microphone.
pub fn system_microphone() -> Arc<dyn CaptureDevice> {
    #[cfg(target_os = "macos")]
    return Arc::new(macos::Microphone);
    #[cfg(not(target_os = "macos"))]
    Arc::new(NoMicrophone)
}

/// Dictation ships for macOS only.
#[cfg(not(target_os = "macos"))]
struct NoMicrophone;

#[cfg(not(target_os = "macos"))]
impl CaptureDevice for NoMicrophone {
    fn request_access(&self) -> Access {
        Access::Granted
    }

    fn open(&self, _sink: AudioSink) -> Result<Box<dyn CaptureStream>, DictationFailure> {
        Err(DictationFailure::MicrophoneUnavailable)
    }
}
