use super::CommandError;
use serde::Deserialize;
use std::path::Path;
use vertebrae_installer::external_editor::{
    self, command_local_file_editors, emacs_command_for_application, sort_and_deduplicate_editors,
    spawn_editor_command, APPLICATION_EDITOR_PREFIX, COMMAND_EDITOR_PREFIX,
};

pub use external_editor::LocalFileEditor;

/// Return applications and known editor commands that can open local files.
#[tauri::command]
#[specta::specta]
pub fn get_local_file_editors() -> Result<Vec<LocalFileEditor>, CommandError> {
    let mut editors = Vec::new();
    #[cfg(target_os = "macos")]
    {
        editors.extend(macos_local_file_editors()?);
    }
    editors.extend(command_local_file_editors());
    Ok(sort_and_deduplicate_editors(editors))
}

/// Open a validated local file using either the selected application bundle or
/// the selected editor command. Bare application paths remain supported for
/// settings persisted by older builds.
pub fn open_local_file_with_editor(
    app_handle: &tauri::AppHandle,
    file: &Path,
    line: Option<u32>,
    column: Option<u32>,
    editor: Option<&str>,
) -> Result<(), CommandError> {
    if let Some(editor) = editor.filter(|editor| !editor.is_empty()) {
        if let Some(command_path) = editor.strip_prefix(COMMAND_EDITOR_PREFIX) {
            return spawn_editor_command(command_path, file, line, column)
                .map_err(|message| CommandError { message });
        }
        let application_path = editor
            .strip_prefix(APPLICATION_EDITOR_PREFIX)
            .unwrap_or(editor);
        if let Some(emacs_command) = emacs_command_for_application(application_path) {
            return spawn_editor_command(&emacs_command.to_string_lossy(), file, line, column)
                .map_err(|message| CommandError { message });
        }
        return tauri_plugin_opener::OpenerExt::opener(app_handle)
            .open_path(
                file.to_string_lossy().to_string(),
                Some(application_path.to_string()),
            )
            .map_err(|error| CommandError {
                message: format!("Could not open local file: {error}"),
            });
    }
    tauri_plugin_opener::OpenerExt::opener(app_handle)
        .open_path(file.to_string_lossy().to_string(), None::<String>)
        .map_err(|error| CommandError {
            message: format!("Could not open local file: {error}"),
        })
}

#[cfg(target_os = "macos")]
fn macos_local_file_editors() -> Result<Vec<LocalFileEditor>, CommandError> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSArray, NSURL};
    use objc2_uniform_type_identifiers::{UTTypePlainText, UTTypeSourceCode, UTTypeText};
    use std::collections::BTreeMap;

    let workspace = NSWorkspace::sharedWorkspace();
    let mut editors = BTreeMap::<String, LocalFileEditor>::new();
    let mut add_applications = |applications: &NSArray<NSURL>| {
        for index in 0..applications.count() {
            let Some(application_path) = applications.objectAtIndex(index).to_file_path() else {
                continue;
            };
            if !application_path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
            {
                continue;
            }
            let path = application_path.to_string_lossy().into_owned();
            let name = application_path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            editors.entry(path.clone()).or_insert(LocalFileEditor {
                id: format!("{APPLICATION_EDITOR_PREFIX}{path}"),
                name,
                path,
            });
        }
    };
    let content_types = unsafe { [UTTypeText, UTTypePlainText, UTTypeSourceCode] };
    for content_type in content_types {
        add_applications(&workspace.URLsForApplicationsToOpenContentType(content_type));
    }
    for extension in ["txt", "md", "rs", "ts", "tsx", "js", "py"] {
        if let Some(sample_url) =
            NSURL::from_file_path(format!("/tmp/vertebrae-file-reference.{extension}"))
        {
            add_applications(&workspace.URLsForApplicationsToOpenURL(&sample_url));
        }
    }
    Ok(editors.into_values().collect())
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenLocalFileInput {
    project_root: String,
    path: String,
    line: Option<u32>,
    column: Option<u32>,
    editor: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub fn open_local_file(
    app_handle: tauri::AppHandle,
    input: OpenLocalFileInput,
) -> Result<(), CommandError> {
    let file = vertebrae_chat_runtime::worktree_delta::resolve_local_file(
        &input.project_root,
        &input.path,
    )
    .map_err(|message| CommandError { message })?;
    let editor = input.editor.as_deref().map(str::trim);
    open_local_file_with_editor(&app_handle, &file, input.line, input.column, editor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_editor_ids_use_a_distinct_namespace() {
        let editors = command_local_file_editors();
        for editor in editors {
            assert!(editor.id.starts_with(COMMAND_EDITOR_PREFIX));
        }
    }

    #[test]
    fn application_editor_ids_use_a_distinct_namespace() {
        let editor = LocalFileEditor {
            id: format!("{APPLICATION_EDITOR_PREFIX}/Applications/Emacs.app"),
            name: "Emacs".to_string(),
            path: "/Applications/Emacs.app".to_string(),
        };
        assert!(editor.id.starts_with(APPLICATION_EDITOR_PREFIX));
    }

    #[test]
    fn emacs_location_arguments_preserve_line_and_column_suffixes() {
        assert_eq!(
            external_editor::emacs_location_argument(Some(29), Some(4)),
            Some("+29:4".to_string())
        );
        assert_eq!(
            external_editor::emacs_location_argument(Some(29), None),
            Some("+29".to_string())
        );
        assert_eq!(
            external_editor::emacs_location_argument(None, Some(4)),
            None
        );
    }

    #[test]
    fn emacs_application_bundles_resolve_to_line_aware_commands() {
        let emacs = emacs_command_for_application("/Applications/Emacs.app");
        if Path::new("/Applications/Emacs.app").is_dir() {
            assert_eq!(
                emacs.as_deref(),
                Some(Path::new("/Applications/Emacs.app/Contents/MacOS/Emacs"))
            );
        }
        if Path::new("/Applications/Emacs Client.app").is_dir() {
            assert!(emacs_command_for_application("/Applications/Emacs Client.app").is_some());
        }
    }

    #[test]
    fn deduplication_prefers_the_application_over_its_command_wrapper() {
        let editors = external_editor::deduplicate_editors(vec![
            LocalFileEditor {
                id: "command:/opt/homebrew/bin/code".to_string(),
                name: "Visual Studio Code (command)".to_string(),
                path: "/opt/homebrew/bin/code".to_string(),
            },
            LocalFileEditor {
                id: "app:/Applications/Visual Studio Code.app".to_string(),
                name: "Visual Studio Code".to_string(),
                path: "/Applications/Visual Studio Code.app".to_string(),
            },
        ]);
        assert_eq!(editors.len(), 1);
        assert_eq!(editors[0].id, "app:/Applications/Visual Studio Code.app");
    }
}
