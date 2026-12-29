//! Thin Tauri command and event adapter over
//! `vertebrae_sacrum_realtime::parakeet_model`, which owns the license
//! decision and checks it before every download.

use serde::Serialize;
use tauri::{AppHandle, State as TauriState};
use tauri_specta::Event;
use vertebrae_sacrum_realtime::parakeet_model as native;

use crate::commands::CommandError;

pub use native::{ParakeetAction, ParakeetDetails, ParakeetStatus, ParakeetTerms};

/// The download page's state, emitted whenever it changes.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type, tauri_specta::Event)]
pub struct ParakeetModelSnapshot {
    pub status: ParakeetStatus,
    /// Whether the saved decision covers the current revision and license.
    pub license_accepted: bool,
    pub actions: Vec<ParakeetAction>,
}

impl From<native::ParakeetSnapshot> for ParakeetModelSnapshot {
    fn from(snapshot: native::ParakeetSnapshot) -> Self {
        Self {
            status: snapshot.status,
            license_accepted: snapshot.license_accepted,
            actions: snapshot.actions,
        }
    }
}

/// Tauri-managed wrapper around the Tauri-free `ParakeetModel`.
pub struct ParakeetModel {
    inner: native::ParakeetModel,
}

impl ParakeetModel {
    pub fn for_app(app: AppHandle) -> Result<Self, String> {
        let runtime = tauri::async_runtime::handle().inner().clone();
        // No installer is connected yet, so the page says downloads are
        // unavailable. VTB-2607 passes the native one here.
        let installer = None;
        let inner = native::ParakeetModel::with_publisher(
            runtime,
            installer,
            Box::new(move |snapshot| {
                if let Err(error) = ParakeetModelSnapshot::from(snapshot).emit(&app) {
                    tracing::warn!(%error, "speech model state was not delivered");
                }
            }),
        )?;
        Ok(Self { inner })
    }
}

fn command_error(error: native::ParakeetError) -> CommandError {
    CommandError {
        message: error.to_string(),
    }
}

/// What is offered for download, with the full license text.
#[tauri::command]
#[specta::specta]
pub async fn get_parakeet_details(
    model: TauriState<'_, ParakeetModel>,
) -> Result<ParakeetDetails, CommandError> {
    Ok(model.inner.details())
}

#[tauri::command]
#[specta::specta]
pub async fn get_parakeet_model(
    model: TauriState<'_, ParakeetModel>,
) -> Result<ParakeetModelSnapshot, CommandError> {
    Ok(model.inner.snapshot().await.into())
}

/// Save the user's acceptance of the terms they were shown. Only called from
/// an explicit agreement on the download page.
#[tauri::command]
#[specta::specta]
pub async fn accept_parakeet_license(
    model: TauriState<'_, ParakeetModel>,
    terms: ParakeetTerms,
) -> Result<(), CommandError> {
    model
        .inner
        .accept_license(&terms)
        .await
        .map_err(command_error)
}

/// Start or retry the download. Refused unless the saved decision covers
/// `terms` and they are still current.
#[tauri::command]
#[specta::specta]
pub async fn download_parakeet_model(
    model: TauriState<'_, ParakeetModel>,
    terms: ParakeetTerms,
) -> Result<(), CommandError> {
    model.inner.download(&terms).await.map_err(command_error)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_parakeet_model_download(
    model: TauriState<'_, ParakeetModel>,
) -> Result<(), CommandError> {
    model.inner.cancel().await.map_err(command_error)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use futures::future::BoxFuture;
    use serde_json::{json, Value};
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
    use tauri::webview::InvokeRequest;
    use tokio::sync::watch;
    use tokio_util::sync::CancellationToken;

    use super::*;

    #[derive(Default)]
    struct CountingInstaller(AtomicUsize);

    impl native::ParakeetInstaller for CountingInstaller {
        fn is_installed<'a>(
            &'a self,
            _: &'static native::ParakeetRelease,
        ) -> BoxFuture<'a, Result<bool, String>> {
            Box::pin(async { Ok(false) })
        }

        fn install<'a>(
            &'a self,
            _: native::DownloadGrant,
            _: watch::Sender<native::InstallProgress>,
            _: CancellationToken,
        ) -> BoxFuture<'a, Result<(), String>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err("offline".to_owned()) })
        }
    }

    /// A webview call straight to the command, without the page's checks.
    #[test]
    fn direct_download_calls_are_refused_until_the_license_is_accepted() {
        let root = tempfile::tempdir().unwrap();
        let installer = Arc::new(CountingInstaller::default());
        let inner = native::ParakeetModel::new(native::Config {
            root: root.path().to_path_buf(),
            release: &native::CURRENT,
            installer: Some(Arc::clone(&installer) as Arc<dyn native::ParakeetInstaller>),
            publish: Box::new(|_| {}),
            runtime: tauri::async_runtime::handle().inner().clone(),
        });
        let app = mock_builder()
            .manage(ParakeetModel { inner })
            .invoke_handler(tauri::generate_handler![
                get_parakeet_details,
                get_parakeet_model,
                accept_parakeet_license,
                download_parakeet_model
            ])
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let call = |command: &str, body: Value| -> Result<Value, Value> {
            get_ipc_response(
                &webview,
                InvokeRequest {
                    cmd: command.into(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: "tauri://localhost".parse().unwrap(),
                    body: body.into(),
                    headers: Default::default(),
                    invoke_key: INVOKE_KEY.to_string(),
                },
            )
            .map(|body| body.deserialize().unwrap())
        };
        while call("get_parakeet_model", json!({})).unwrap()["status"]["state"] == "checking" {
            std::thread::yield_now();
        }
        let terms = call("get_parakeet_details", json!({})).unwrap()["terms"].clone();
        let stale = json!({ "revision": "older", "license_digest": terms["license_digest"] });

        let download = |terms: &Value| call("download_parakeet_model", json!({ "terms": terms }));
        assert!(download(&terms).unwrap_err()["message"]
            .as_str()
            .unwrap()
            .contains("Accept the model license"));
        assert!(call("accept_parakeet_license", json!({ "terms": stale })).is_err());
        assert!(download(&stale).is_err());
        assert_eq!(installer.0.load(Ordering::SeqCst), 0);

        call("accept_parakeet_license", json!({ "terms": terms })).unwrap();
        download(&terms).unwrap();
        while installer.0.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
    }
}
