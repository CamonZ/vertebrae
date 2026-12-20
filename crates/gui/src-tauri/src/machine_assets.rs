use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use serde::Serialize;

use crate::commands::CommandError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AssetInstall {
    Installed { path: String, files: u32 },
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct MachineAssets {
    pub skills: AssetInstall,
    pub agent_context: AssetInstall,
}

impl MachineAssets {
    pub fn provision() -> Self {
        Self {
            skills: record("managed skill files", provision_managed_skills()),
            agent_context: record("agent-context docs", provision_agent_context_docs()),
        }
    }
}

pub struct MachineAssetsState(Mutex<MachineAssets>);

impl MachineAssetsState {
    pub fn new(assets: MachineAssets) -> Self {
        Self(Mutex::new(assets))
    }

    pub fn provisioned() -> Self {
        Self::new(MachineAssets::provision())
    }

    fn snapshot(&self) -> MachineAssets {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn replace(&self, assets: MachineAssets) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = assets;
    }
}

#[tauri::command]
#[specta::specta]
pub async fn machine_assets_status(
    state: tauri::State<'_, MachineAssetsState>,
) -> Result<MachineAssets, CommandError> {
    Ok(state.snapshot())
}

#[tauri::command]
#[specta::specta]
pub async fn provision_machine_assets(
    state: tauri::State<'_, MachineAssetsState>,
) -> Result<MachineAssets, CommandError> {
    let assets = tauri::async_runtime::spawn_blocking(MachineAssets::provision)
        .await
        .map_err(|error| CommandError {
            message: format!("Could not stage the managed assets: {error}"),
        })?;

    state.replace(assets.clone());
    Ok(assets)
}

fn record(kind: &str, outcome: Result<(PathBuf, usize), String>) -> AssetInstall {
    match outcome {
        Ok((root, files)) => {
            log::info!(
                "[MACHINE_ASSETS] Staged {files} {kind} in {}",
                root.display()
            );
            AssetInstall::Installed {
                path: root.display().to_string(),
                files: u32::try_from(files).unwrap_or(u32::MAX),
            }
        }
        Err(message) => {
            log::warn!("[MACHINE_ASSETS] Failed to stage {kind}: {message}");
            AssetInstall::Failed { message }
        }
    }
}

fn provision_managed_skills() -> Result<(PathBuf, usize), String> {
    let root =
        vertebrae_installer::provision_installed_skills_dir().map_err(|error| error.to_string())?;
    let installed = vertebrae_skills_assets::install_embedded_skills(&root)
        .map_err(|error| error.to_string())?;

    Ok((root, installed))
}

fn provision_agent_context_docs() -> Result<(PathBuf, usize), String> {
    let root =
        vertebrae_installer::installed_agent_context_dir().map_err(|error| error.to_string())?;
    let installed = vertebrae_agent_context::install(&root).map_err(|error| error.to_string())?;

    Ok((root, installed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_where_the_files_landed() {
        let outcome = record("skills", Ok((PathBuf::from("/tmp/skills"), 27)));

        assert_eq!(
            outcome,
            AssetInstall::Installed {
                path: "/tmp/skills".into(),
                files: 27
            }
        );
    }

    #[test]
    fn keeps_the_failure_message_for_the_checklist() {
        let outcome = record("skills", Err("permission denied".into()));

        assert_eq!(
            serde_json::to_value(outcome).expect("serialize"),
            serde_json::json!({ "state": "failed", "message": "permission denied" })
        );
    }

    #[test]
    fn a_retry_replaces_the_recorded_outcome() {
        let failed = MachineAssets {
            skills: AssetInstall::Failed {
                message: "disk full".into(),
            },
            agent_context: AssetInstall::Failed {
                message: "disk full".into(),
            },
        };
        let installed = MachineAssets {
            skills: AssetInstall::Installed {
                path: "/skills".into(),
                files: 3,
            },
            agent_context: AssetInstall::Installed {
                path: "/docs".into(),
                files: 9,
            },
        };
        let state = MachineAssetsState::new(failed);

        state.replace(installed.clone());

        assert_eq!(state.snapshot(), installed);
    }
}
