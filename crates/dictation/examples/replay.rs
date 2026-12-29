//! Production dictation with recordings for a microphone, driven over standard
//! input and output. `scripts/verify-dictation.py` connects it to the real chat
//! composer.
//!
//! ```text
//! replay <model folder>
//! ```
//!
//! Each input line is a [`Request`] and is answered by a line with its `id`.
//! Every session event is a line with an `event`, in the form that the desktop
//! app sends to its page. Standard error gets the complete log.

use std::fs::File;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vertebrae_dictation::replay::{Pace, Recording, ReplayMicrophone};
use vertebrae_dictation::{
    Access, AudioSink, CaptureDevice, CaptureStream, Dictation, DictationFailure, parakeet,
};

#[derive(Deserialize)]
struct Request {
    id: u64,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
enum Command {
    /// The recording that the next sessions hear.
    Load {
        wav: PathBuf,
    },
    /// Answers once the recording was heard in full.
    Played,
    /// Whether the user allows the microphone. They do at first.
    Allow {
        access: bool,
    },
    Start {
        session: Uuid,
    },
    Stop {
        session: Uuid,
    },
    Cancel {
        session: Uuid,
    },
}

struct Room {
    microphone: Option<Arc<ReplayMicrophone>>,
    access: Access,
}

#[derive(Clone)]
struct Device(Arc<Mutex<Room>>);

impl Device {
    fn with<T>(&self, change: impl FnOnce(&mut Room) -> T) -> T {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl CaptureDevice for Device {
    fn request_access(&self) -> Access {
        self.with(|room| room.access)
    }

    fn open(&self, sink: AudioSink) -> Result<Box<dyn CaptureStream>, DictationFailure> {
        self.with(|room| room.microphone.clone())
            .ok_or(DictationFailure::MicrophoneUnavailable)?
            .open(sink)
    }
}

fn print(line: &Value) {
    let mut output = io::stdout().lock();
    // The reader is gone, and so will be the input.
    let _ = writeln!(output, "{line}").and_then(|()| output.flush());
}

fn run(device: &Device, dictation: &Dictation, command: Command) -> Result<(), Value> {
    let message = |error: &dyn std::fmt::Display| json!({ "message": error.to_string() });
    match command {
        Command::Load { wav } => {
            let file = File::open(&wav).map_err(|error| message(&error))?;
            let recording = Recording::from_wav(file).map_err(|error| message(&error))?;
            // 10 ms at 16 kHz, as a device delivers it.
            let microphone = ReplayMicrophone::new(recording, vec![160], Pace::Accelerated);
            device.with(|room| room.microphone = Some(Arc::new(microphone)));
        }
        Command::Played => {
            let microphone = device.with(|room| room.microphone.clone());
            let heard = microphone.is_some_and(|m| m.wait_until_played(1, Duration::from_secs(20)));
            if !heard {
                return Err(message(&"the recording was not heard in full"));
            }
        }
        Command::Allow { access } => {
            let access = if access {
                Access::Granted
            } else {
                Access::Denied
            };
            device.with(|room| room.access = access);
        }
        Command::Start { session } => dictation.start(session).map_err(|error| json!(error))?,
        Command::Stop { session } => dictation.stop(session),
        Command::Cancel { session } => dictation.cancel(session),
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(io::stderr)
        .init();
    let model = PathBuf::from(std::env::args_os().nth(1).ok_or("replay <model folder>")?);
    let device = Device(Arc::new(Mutex::new(Room {
        microphone: None,
        access: Access::Granted,
    })));
    let recognizer = parakeet(move || Some(model.clone()));
    let dictation = Dictation::new(Arc::new(device.clone()), recognizer, |event| {
        print(&json!({ "event": event }));
    });
    tracing::info!("ready");
    for line in io::stdin().lock().lines() {
        let Request { id, command } = serde_json::from_str(&line?)?;
        print(&match run(&device, &dictation, command) {
            Ok(()) => json!({ "id": id, "result": { "status": "ok", "data": null } }),
            Err(error) => json!({ "id": id, "result": { "status": "error", "error": error } }),
        });
    }
    Ok(())
}
