//! Parakeet TDT, run by sherpa-onnx inside this process and without a network.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::service::Recognizer;
use crate::session::DictationFailure;
use crate::transcriber::{ModelSource, SpeechModel, Transcriber};

/// Recognizes speech with the Parakeet model in the folder that `installed`
/// returns. It is asked at the start of every session, and must return a
/// folder only if the model in it is complete and verified.
pub fn parakeet(
    installed: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
) -> Arc<dyn Recognizer> {
    Arc::new(Transcriber::new(Arc::new(Installed(installed))))
}

struct Installed<F>(F);

impl<F: Fn() -> Option<PathBuf> + Send + Sync> ModelSource for Installed<F> {
    fn is_installed(&self) -> bool {
        (self.0)().is_some()
    }

    fn load(&self) -> Result<Box<dyn SpeechModel>, DictationFailure> {
        let directory = (self.0)().ok_or(DictationFailure::RecognizerUnavailable)?;
        load(&directory)
    }
}

/// Dictation ships for macOS only.
#[cfg(not(target_os = "macos"))]
fn load(_directory: &Path) -> Result<Box<dyn SpeechModel>, DictationFailure> {
    Err(DictationFailure::RecognizerUnavailable)
}

#[cfg(target_os = "macos")]
fn load(directory: &Path) -> Result<Box<dyn SpeechModel>, DictationFailure> {
    use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};

    let file = |name: &str| Some(directory.join(name).to_string_lossy().into_owned());
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.transducer = OfflineTransducerModelConfig {
        encoder: file("encoder.int8.onnx"),
        decoder: file("decoder.int8.onnx"),
        joiner: file("joiner.int8.onnx"),
    };
    config.model_config.tokens = file("tokens.txt");
    config.model_config.model_type = Some("nemo_transducer".into());
    config.model_config.num_threads = threads();
    // sherpa-onnx prints what it recognized in debug mode.
    config.model_config.debug = false;
    let recognizer = OfflineRecognizer::create(&config).ok_or_else(|| {
        tracing::warn!("the installed speech model could not be loaded");
        DictationFailure::RecognizerFailed
    })?;
    Ok(Box::new(Parakeet(recognizer)))
}

/// Half of the processor, up to where more threads stop helping.
#[cfg(target_os = "macos")]
fn threads() -> i32 {
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    (cores / 2).clamp(1, 4) as i32
}

#[cfg(target_os = "macos")]
struct Parakeet(sherpa_onnx::OfflineRecognizer);

#[cfg(target_os = "macos")]
impl SpeechModel for Parakeet {
    fn transcribe(&mut self, samples: &[f32]) -> Result<String, DictationFailure> {
        let stream = self.0.create_stream();
        stream.accept_waveform(crate::convert::SPEECH_SAMPLE_RATE as i32, samples);
        self.0.decode(&stream);
        stream
            .get_result()
            .map(|result| result.text)
            .ok_or(DictationFailure::RecognizerFailed)
    }
}
