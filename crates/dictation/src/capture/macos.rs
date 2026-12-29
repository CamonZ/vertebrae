//! The default input device through AVFoundation (access) and Core Audio.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use block2::RcBlock;
use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::macos_helpers::{
    AliveListener, RateListener, audio_unit_from_device_id_uninitialized, get_default_device_id,
};
use coreaudio::audio_unit::render_callback::{Args, data::Interleaved};
use coreaudio::audio_unit::{AudioUnit, Element, SampleFormat, Scope, StreamFormat};
use objc2::runtime::Bool;
use objc2_audio_toolbox::kAudioUnitProperty_StreamFormat;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};

use super::{Access, AudioFormat, AudioSink, CaptureDevice, CaptureStream};
use crate::session::DictationFailure;

/// How often an open microphone is checked for a disconnect or a new format.
const DEVICE_CHECK: Duration = Duration::from_millis(200);

pub(super) struct Microphone;

impl CaptureDevice for Microphone {
    fn request_access(&self) -> Access {
        // SAFETY: AVFoundation defines this constant on every supported macOS.
        let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
            return Access::Denied;
        };
        // SAFETY: `audio` is a media type this call accepts.
        let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) };
        if status == AVAuthorizationStatus::Authorized {
            return Access::Granted;
        }
        if status != AVAuthorizationStatus::NotDetermined {
            return Access::Denied;
        }
        let (answer, answered) = mpsc::channel();
        let handler = RcBlock::new(move |granted: Bool| {
            let _ = answer.send(granted.as_bool());
        });
        // SAFETY: The system calls the handler on a queue of its own. The block
        // is copied, and it only uses a channel that may be used on any thread.
        unsafe {
            AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &handler);
        }
        drop(handler);
        match answered.recv() {
            Ok(true) => Access::Granted,
            Ok(false) | Err(_) => Access::Denied,
        }
    }

    fn open(&self, sink: AudioSink) -> Result<Box<dyn CaptureStream>, DictationFailure> {
        let (opened, open_result) = mpsc::channel();
        let (close, closed) = mpsc::channel();
        // Core Audio listeners refer to their own address, so one thread owns
        // the device from opening it to releasing it.
        let thread = std::thread::Builder::new()
            .name("dictation-microphone".into())
            .spawn(move || {
                let mut device = match OpenDevice::open(&sink) {
                    Ok(device) => device,
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                let _ = opened.send(Ok(()));
                while closed.recv_timeout(DEVICE_CHECK) == Err(RecvTimeoutError::Timeout) {
                    if !device.keep_open(&sink) {
                        drop(device);
                        sink.lost();
                        return;
                    }
                }
            })
            .map_err(|error| unavailable(&error))?;
        let stream = Stream {
            close: Some(close),
            thread: Some(thread),
        };
        match open_result.recv() {
            Ok(Ok(())) => Ok(Box::new(stream)),
            Ok(Err(error)) => Err(unavailable(&error)),
            Err(error) => Err(unavailable(&error)),
        }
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

struct OpenDevice {
    id: u32,
    format: AudioFormat,
    /// Dropped first, which stops the callbacks.
    unit: Option<AudioUnit>,
    alive: Box<AliveListener>,
    rate: Box<RateListener>,
}

impl OpenDevice {
    fn open(sink: &AudioSink) -> Result<Self, coreaudio::Error> {
        let id = get_default_device_id(true)
            .filter(|id| *id != 0)
            .ok_or(coreaudio::Error::NoMatchingDefaultAudioUnitFound)?;
        // Registration hands out a listener's address, so box them first.
        let mut alive = Box::new(AliveListener::new(id));
        alive.register()?;
        let mut rate = Box::new(RateListener::new(id, None));
        rate.register()?;
        let (unit, format) = start(id, sink.clone())?;
        Ok(Self {
            id,
            format,
            unit: Some(unit),
            alive,
            rate,
        })
    }

    /// Follows a change of the device's sample rate, as when a headset switches
    /// profiles. Returns false when the device is gone.
    fn keep_open(&mut self, sink: &AudioSink) -> bool {
        if !self.alive.is_alive() {
            return false;
        }
        let current = f64::from(self.format.sample_rate);
        if self
            .rate
            .drain_values()
            .last()
            .is_none_or(|rate| *rate == current)
        {
            return true;
        }
        self.unit = None;
        match start(self.id, sink.clone()) {
            Ok((unit, format)) => {
                self.unit = Some(unit);
                self.format = format;
                true
            }
            Err(error) => {
                tracing::warn!(%error, "could not reopen the microphone in its new format");
                false
            }
        }
    }
}

fn start(id: u32, sink: AudioSink) -> Result<(AudioUnit, AudioFormat), coreaudio::Error> {
    let mut unit = audio_unit_from_device_id_uninitialized(id, true)?;
    // The hardware's side of the input element.
    let hardware = unit.stream_format(Scope::Input, Element::Input)?;
    let channels =
        u16::try_from(hardware.channels).map_err(|_| coreaudio::Error::UnsupportedStreamFormat)?;
    let format = AudioFormat {
        sample_rate: hardware.sample_rate as u32,
        channels,
    };
    let samples = StreamFormat {
        sample_rate: f64::from(format.sample_rate),
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
        channels: u32::from(format.channels),
    };
    unit.set_property(
        kAudioUnitProperty_StreamFormat,
        Scope::Output,
        Element::Input,
        Some(&samples.to_asbd()),
    )?;
    unit.initialize()?;
    unit.set_input_callback(move |args: Args<Interleaved<f32>>| {
        sink.push(format, args.data.buffer);
        Ok(())
    })?;
    unit.start()?;
    Ok((unit, format))
}

fn unavailable(error: &dyn std::error::Error) -> DictationFailure {
    tracing::warn!(%error, "could not open the microphone");
    DictationFailure::MicrophoneUnavailable
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::capture::Input;

    /// Counts samples and keeps none of them.
    #[test]
    #[ignore = "opens the real microphone and may ask for access"]
    fn the_default_microphone_delivers_audio_until_it_is_closed() {
        assert_eq!(Microphone.request_access(), Access::Granted);
        for _ in 0..2 {
            let (inputs, received) = mpsc::channel();
            let sink = AudioSink::new(inputs, Arc::new(AtomicUsize::new(0)));
            let stream = Microphone.open(sink).unwrap();
            std::thread::sleep(Duration::from_secs(1));
            drop(stream);
            let mut seconds = 0.0;
            // Ends because the closed stream dropped its sink.
            for input in received {
                let Input::Audio { format, samples } = input else {
                    panic!("the microphone was lost");
                };
                let rate = f64::from(format.sample_rate) * f64::from(format.channels);
                seconds += samples.len() as f64 / rate;
            }
            assert!((0.5..1.5).contains(&seconds), "{seconds} s of audio");
        }
    }
}
