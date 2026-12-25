//! Thin Tauri command and event adapter over
//! `vertebrae_sacrum_realtime::vertebrae_model`.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, State as TauriState};
use tauri_specta::Event;

use crate::commands::CommandError;

pub use vertebrae_sacrum_realtime::vertebrae_model::{
    ModelError, VertebraeModelAction, VertebraeModelSource, VertebraeModelStatus,
};

/// The model section's state, emitted whenever it changes.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type, tauri_specta::Event)]
pub struct VertebraeModelSnapshot {
    pub status: VertebraeModelStatus,
    pub local_path: Option<String>,
    pub actions: Vec<VertebraeModelAction>,
    pub size_bytes: f64,
}

impl From<vertebrae_sacrum_realtime::vertebrae_model::VertebraeModelSnapshot>
    for VertebraeModelSnapshot
{
    fn from(snapshot: vertebrae_sacrum_realtime::vertebrae_model::VertebraeModelSnapshot) -> Self {
        Self {
            status: snapshot.status,
            local_path: snapshot.local_path,
            actions: snapshot.actions,
            size_bytes: snapshot.size_bytes,
        }
    }
}

/// Tauri-managed wrapper around the Tauri-free `VertebraeModel`.
pub struct VertebraeModel {
    inner: vertebrae_sacrum_realtime::vertebrae_model::VertebraeModel,
}

impl VertebraeModel {
    pub fn for_app(app: AppHandle) -> Result<Self, String> {
        let runtime = tauri::async_runtime::handle().inner().clone();
        let inner = vertebrae_sacrum_realtime::vertebrae_model::VertebraeModel::with_publisher(
            runtime,
            Box::new(move |snapshot| {
                if let Err(error) = VertebraeModelSnapshot::from(snapshot).emit(&app) {
                    tracing::warn!(%error, "vertebrae model state was not delivered");
                }
            }),
        )?;
        Ok(Self { inner })
    }

    pub async fn snapshot(&self) -> VertebraeModelSnapshot {
        self.inner.snapshot().await.into()
    }

    pub async fn ready_directory(&self) -> Option<PathBuf> {
        self.inner.ready_directory().await
    }
}

fn map_model_error(error: ModelError) -> CommandError {
    CommandError {
        message: error.to_string(),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_vertebrae_model(
    model: TauriState<'_, VertebraeModel>,
) -> Result<VertebraeModelSnapshot, CommandError> {
    Ok(model.snapshot().await)
}

/// Starts only from an explicit click in Settings.
#[tauri::command]
#[specta::specta]
pub async fn download_vertebrae_model(
    model: TauriState<'_, VertebraeModel>,
) -> Result<(), CommandError> {
    model.inner.download().await.map_err(map_model_error)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_vertebrae_model_download(
    model: TauriState<'_, VertebraeModel>,
) -> Result<(), CommandError> {
    model.inner.cancel().await.map_err(map_model_error)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_vertebrae_model(
    model: TauriState<'_, VertebraeModel>,
) -> Result<(), CommandError> {
    model.inner.delete().await.map_err(map_model_error)
}

/// Use the model files in `path`, or the download when `path` is empty.
/// Choosing the same folder again checks it again.
#[tauri::command]
#[specta::specta]
pub async fn set_vertebrae_model_path(
    model: TauriState<'_, VertebraeModel>,
    path: Option<String>,
) -> Result<(), CommandError> {
    let path = path
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    if path.as_ref().is_some_and(|path| !path.is_absolute()) {
        return Err(map_model_error(ModelError::Refused(
            "Enter the full path of a folder",
        )));
    }
    model.inner.use_path(path).await.map_err(map_model_error)
}
