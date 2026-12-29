//! Desktop dictation sessions, without Tauri.
//!
//! [`Dictation`] owns one session at a time, from the user's request to exactly
//! one outcome. It opens the microphone through a [`CaptureDevice`], converts
//! what it hears to 16 kHz mono and hands it to a [`Recognizer`]. The one the app
//! uses is [`parakeet`], a [`Transcriber`] around the installed speech model.
//!
//! Audio and transcripts stay in memory. This crate never logs either.

mod capture;
mod convert;
mod parakeet;
#[cfg(feature = "test-support")]
pub mod replay;
mod service;
mod session;
mod transcriber;
mod voice;

pub use capture::{
    Access, AudioFormat, AudioSink, CaptureDevice, CaptureStream, system_microphone,
};
pub use convert::{SPEECH_SAMPLE_RATE, SpeechConverter, UnsupportedFormat};
pub use parakeet::parakeet;
pub use service::{Dictation, Recognizer, ResultSink, Utterance};
pub use session::{
    DictationEvent, DictationFailure, DictationStartError, DictationStatus, DictationUpdate,
};
pub use transcriber::{ModelSource, SpeechModel, Transcriber};
