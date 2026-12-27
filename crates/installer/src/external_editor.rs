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

/// Resolve a local file reference strictly inside the captured project root or
/// one of its Git worktrees (discovered via `git worktree list --porcelain`).
pub fn resolve_local_file(project_root: &str, path: &str) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(project_root)
        .map_err(|error| format!("Could not resolve project root: {error}"))?;
    if !root.is_dir() {
        return Err("The captured project root is not a directory".to_string());
    }
    let file = std::fs::canonicalize(root.join(path))
        .map_err(|error| format!("Could not resolve local file reference: {error}"))?;
    let mut allowed_roots = vec![root.clone()];
    if let Ok(output) = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(&root)
        .output()
        && output.status.success()
    {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if let Some(worktree) = line.strip_prefix("worktree ")
                && let Ok(canonical) = std::fs::canonicalize(worktree.trim())
                && canonical.is_dir()
                && !allowed_roots.contains(&canonical)
            {
                allowed_roots.push(canonical);
            }
        }
    }
    if !allowed_roots
        .iter()
        .any(|allowed_root| file.starts_with(allowed_root))
        || !file.is_file()
    {
        return Err(
            "Local file reference is outside the captured project or its Git worktrees".to_string(),
        );
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_local_file_requires_a_canonical_file_under_the_project_root() {
        let root = tempfile::tempdir().expect("temporary root");
        let inside = root.path().join("src").join("main.rs");
        std::fs::create_dir_all(inside.parent().expect("parent")).expect("source directory");
        std::fs::write(&inside, "fn main() {}\n").expect("source file");

        let resolved = resolve_local_file(root.path().to_str().unwrap(), "src/main.rs")
            .expect("contained source file");
        assert_eq!(resolved, std::fs::canonicalize(inside).unwrap());

        let outside_dir = tempfile::tempdir().expect("outside dir");
        let outside = outside_dir.path().join("outside.rs");
        std::fs::write(&outside, "fn outside() {}\n").expect("outside file");
        let error = resolve_local_file(root.path().to_str().unwrap(), outside.to_str().unwrap())
            .expect_err("outside file must be rejected");
        assert!(error.contains("outside the captured project"));
    }
}
