//! Thin Tauri command and event adapter over `vertebrae_dictation`.
//!
//! The caller picks each session's ID and matches events by it. Nothing here
//! may log an event's text.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager, Runtime, State};
use tauri_specta::Event;
use uuid::Uuid;
use vertebrae_dictation::{
    CaptureDevice, Dictation, DictationStartError, DictationUpdate, Recognizer, VoiceFrame,
};

use crate::commands::CommandError;

/// Something that happened to a dictation session. A session's last event is
/// its only final transcript, error or cancellation.
#[derive(Debug, Clone, Serialize, specta::Type, Event)]
pub struct DictationEvent {
    pub session_id: Uuid,
    pub update: DictationUpdate,
}

pub struct DesktopDictation(Arc<Dictation>);

impl DesktopDictation {
    pub fn for_app<R: Runtime>(app: AppHandle<R>, recognizer: Arc<dyn Recognizer>) -> Self {
        let publish = move |event: vertebrae_dictation::DictationEvent| {
            let event = DictationEvent {
                session_id: event.session_id,
                update: event.update,
            };
            if let Err(error) = event.emit(&app) {
                tracing::warn!(%error, "a dictation event was not delivered");
            }
        };
        Self(Arc::new(Dictation::new(microphone(), recognizer, publish)))
    }
}

#[cfg(not(feature = "dictation-replay"))]
fn microphone() -> Arc<dyn CaptureDevice> {
    vertebrae_dictation::system_microphone()
}

/// For checks without a microphone: every session hears the WAV file named by
/// `VTB_DICTATION_WAV`, at the speed it was spoken. Never in a release.
#[cfg(feature = "dictation-replay")]
#[expect(
    clippy::expect_used,
    reason = "a check without its recording must not start"
)]
fn microphone() -> Arc<dyn CaptureDevice> {
    use vertebrae_dictation::replay::{Pace, Recording, ReplayMicrophone};

    let path = std::env::var_os("VTB_DICTATION_WAV").expect("VTB_DICTATION_WAV names a recording");
    let file = std::fs::File::open(path).expect("the recording opens");
    let recording = Recording::from_wav(file).expect("the recording is a WAV file");
    Arc::new(ReplayMicrophone::new(recording, vec![160], Pace::RealTime))
}

/// Releases the microphone when the page or window that started dictating goes
/// away. Closing a device can take a moment, so this does not wait for it.
pub fn cancel_abandoned(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<DesktopDictation>() {
        let dictation = Arc::clone(&dictation.0);
        tauri::async_runtime::spawn_blocking(move || dictation.cancel_active());
    }
}

/// Starts recording, which may ask for microphone access. Call it only when the
/// user asked to dictate, with a new ID and after subscribing to the events.
#[tauri::command]
#[specta::specta]
pub async fn start_dictation(
    dictation: State<'_, DesktopDictation>,
    session_id: Uuid,
) -> Result<(), DictationStartError> {
    dictation.0.start(session_id)
}

/// Stops recording and transcribes what was said. Repeating it does nothing.
#[tauri::command]
#[specta::specta]
pub async fn stop_dictation(
    dictation: State<'_, DesktopDictation>,
    session_id: Uuid,
) -> Result<(), CommandError> {
    release(&dictation, move |dictation| dictation.stop(session_id)).await
}

/// Discards the session. No transcript follows.
#[tauri::command]
#[specta::specta]
pub async fn cancel_dictation(
    dictation: State<'_, DesktopDictation>,
    session_id: Uuid,
) -> Result<(), CommandError> {
    release(&dictation, move |dictation| dictation.cancel(session_id)).await
}

/// What the voice sounds like now, or nothing unless the session records. Ask
/// again only after the answer, so that a slow page skips frames.
#[tauri::command]
#[specta::specta]
pub async fn dictation_voice(
    dictation: State<'_, DesktopDictation>,
    session_id: Uuid,
) -> Result<Option<VoiceFrame>, CommandError> {
    Ok(dictation.0.voice(session_id))
}

/// Runs a call that waits for the microphone to close.
async fn release(
    dictation: &DesktopDictation,
    call: impl FnOnce(&Dictation) + Send + 'static,
) -> Result<(), CommandError> {
    let dictation = Arc::clone(&dictation.0);
    tauri::async_runtime::spawn_blocking(move || call(&dictation))
        .await
        .map_err(|error| CommandError {
            message: error.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    use serde_json::json;
    use tauri::{Listener, Manager};
    use uuid::Uuid;
    use vertebrae_dictation::parakeet;

    use super::{start_dictation, stop_dictation, DesktopDictation, DictationEvent};

    fn read(name: &str) -> String {
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(name)).expect(name)
    }

    #[test]
    fn a_session_without_a_speech_model_reports_why_it_ended() {
        let app = tauri::test::mock_app();
        tauri_specta::Builder::<tauri::test::MockRuntime>::new()
            .events(tauri_specta::collect_events![DictationEvent])
            .mount_events(&app);
        app.manage(DesktopDictation::for_app(
            app.handle().clone(),
            parakeet(|| None),
        ));
        let (sender, events) = mpsc::channel();
        app.listen_any("dictation-event", move |event| {
            let _ = sender.send(event.payload().to_owned());
        });

        let session = Uuid::new_v4();
        tauri::async_runtime::block_on(async {
            start_dictation(app.state(), session)
                .await
                .expect("started");
            for update in [
                json!({"type": "status", "status": "starting"}),
                json!({"type": "error", "error": "recognizer_unavailable"}),
            ] {
                let event = events
                    .recv_timeout(Duration::from_secs(10))
                    .expect("an event");
                let event: serde_json::Value = serde_json::from_str(&event).expect("valid JSON");
                assert_eq!(event, json!({"session_id": session, "update": update}));
            }
            stop_dictation(app.state(), session).await.expect("ignored");
            let again = start_dictation(app.state(), session).await;
            assert_eq!(json!(again.expect_err("reused")), json!("session_reused"));
        });
        assert!(events.try_recv().is_err());
    }

    /// macOS ends an app that asks for the microphone without this text, and
    /// denies a signed one without the entitlement.
    #[test]
    fn the_bundle_declares_its_use_of_the_microphone() {
        let info = read("Info.plist");
        let (_, purpose) = info
            .split_once("<key>NSMicrophoneUsageDescription</key>")
            .expect("a usage description");
        assert!(purpose.trim_start().starts_with("<string>Vertebrae "));

        let config: serde_json::Value =
            serde_json::from_str(&read("tauri.conf.json")).expect("valid JSON");
        let entitlements = config["bundle"]["macOS"]["entitlements"]
            .as_str()
            .expect("an entitlements file");
        let (_, value) = read(entitlements)
            .split_once("<key>com.apple.security.device.audio-input</key>")
            .map(|(before, after)| (before.to_owned(), after.trim_start().to_owned()))
            .expect("the microphone entitlement");
        assert!(value.starts_with("<true/>"));
    }
}
