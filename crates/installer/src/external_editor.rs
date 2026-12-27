//! Shared Tauri-free external editor discovery and command launch helpers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

pub const APPLICATION_EDITOR_PREFIX: &str = "app:";
pub const COMMAND_EDITOR_PREFIX: &str = "command:";

/// An application or editor command that can open local source/text files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LocalFileEditor {
    pub id: String,
    pub name: String,
    pub path: String,
}

pub fn deduplicate_editors(editors: Vec<LocalFileEditor>) -> Vec<LocalFileEditor> {
    let mut by_name = BTreeMap::<String, LocalFileEditor>::new();

    for editor in editors {
        let identity = editor_identity(&editor.name);
        match by_name.get(&identity) {
            Some(existing) if is_application_editor(existing) => continue,
            Some(existing) if !is_application_editor(&editor) && existing.path <= editor.path => {
                continue;
            }
            _ => {}
        }
        by_name.insert(identity, editor);
    }

    by_name.into_values().collect()
}

pub fn sort_and_deduplicate_editors(editors: Vec<LocalFileEditor>) -> Vec<LocalFileEditor> {
    let mut editors = deduplicate_editors(editors);
    editors.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
            .then_with(|| left.path.cmp(&right.path))
    });
    editors
}

pub fn editor_identity(name: &str) -> String {
    name.strip_suffix(" (command)")
        .unwrap_or(name)
        .trim()
        .to_ascii_lowercase()
}

pub fn is_application_editor(editor: &LocalFileEditor) -> bool {
    editor.id.starts_with(APPLICATION_EDITOR_PREFIX)
}

pub fn spawn_editor_command(
    command_path: &str,
    file: &Path,
    line: Option<u32>,
    column: Option<u32>,
) -> Result<(), String> {
    let command_path = Path::new(command_path);
    if !command_path.is_file() {
        return Err(format!(
            "Configured editor command does not exist: {command_path:?}"
        ));
    }

    let command_name = command_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let is_emacs_client = command_name.eq_ignore_ascii_case("emacsclient");
    let is_emacs = is_emacs_client || command_name.eq_ignore_ascii_case("emacs");

    let mut command = Command::new(command_path);
    if is_emacs_client {
        command.arg("--no-wait");
    }
    if is_emacs && let Some(location) = emacs_location_argument(line, column) {
        command.arg(location);
    }
    command.arg(file);
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not launch editor command {command_path:?}: {error}"))
}

pub fn emacs_location_argument(line: Option<u32>, column: Option<u32>) -> Option<String> {
    line.map(|line| match column {
        Some(column) => format!("+{line}:{column}"),
        None => format!("+{line}"),
    })
}

pub fn emacs_command_for_application(application_path: &str) -> Option<PathBuf> {
    let application_path = Path::new(application_path);
    match application_path.file_name()?.to_str()? {
        "Emacs.app" => {
            let executable = application_path.join("Contents/MacOS/Emacs");
            executable.is_file().then_some(executable)
        }
        "Emacs Client.app" => command_on_path("emacsclient"),
        _ => None,
    }
}

pub fn command_local_file_editors() -> Vec<LocalFileEditor> {
    [
        ("emacsclient", "Emacs Client"),
        ("emacs", "Emacs"),
        ("code", "Visual Studio Code"),
        ("cursor", "Cursor"),
        ("zed", "Zed"),
        ("subl", "Sublime Text"),
    ]
    .into_iter()
    .filter_map(|(command, name)| {
        let path = command_on_path(command)?;
        let path = path.to_string_lossy().into_owned();
        Some(LocalFileEditor {
            id: format!("{COMMAND_EDITOR_PREFIX}{path}"),
            name: format!("{name} (command)"),
            path,
        })
    })
    .collect()
}

pub fn command_on_path(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH");
    let mut directories = path
        .as_deref()
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

    for directory in ["/opt/homebrew/bin", "/usr/local/bin"] {
        let directory = PathBuf::from(directory);
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }

    directories
        .into_iter()
        .map(|directory| directory.join(command))
        .find(|path| path.is_file())
}
