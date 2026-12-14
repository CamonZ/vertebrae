use super::{command_error, CommandError};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};
use vertebrae_worktree_changes::{comparison, files, intelligence, sides};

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
    let file = resolve_local_file(&input.project_root, &input.path)?;
    let editor = input.editor.as_deref().map(str::trim);
    super::open_local_file_with_editor(&app_handle, &file, input.line, input.column, editor)
}

/// Return the canonical project and Git worktree roots that local-chat file
/// references may target.
#[tauri::command]
#[specta::specta]
pub fn get_local_file_roots(project_root: String) -> Result<Vec<String>, CommandError> {
    let root = captured_root(&project_root)?;
    Ok(local_file_roots(&root)
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect())
}

/// A metadata-only availability check for editor actions.
#[tauri::command]
#[specta::specta]
pub async fn worktree_file_exists(
    worktree_path: String,
    path: String,
) -> Result<bool, CommandError> {
    worktree_task(move || {
        let root = files::worktree_root(Path::new(&worktree_path))?;
        files::existing_file(&root, &path).map(|file| file.is_some())
    })
    .await
}

fn captured_root(project_root: &str) -> Result<PathBuf, CommandError> {
    let root = fs::canonicalize(project_root)
        .map_err(|error| command_error(format!("Could not resolve project root: {error}")))?;
    if !root.is_dir() {
        return Err(CommandError {
            message: "The captured project root is not a directory".to_string(),
        });
    }

    Ok(root)
}

fn resolve_local_file(project_root: &str, path: &str) -> Result<PathBuf, CommandError> {
    let root = captured_root(project_root)?;
    let file = fs::canonicalize(root.join(path)).map_err(|error| {
        command_error(format!("Could not resolve local file reference: {error}"))
    })?;
    let allowed_roots = local_file_roots(&root);
    if !allowed_roots
        .iter()
        .any(|allowed_root| file.starts_with(allowed_root))
        || !file.is_file()
    {
        return Err(CommandError {
            message: "Local file reference is outside the captured project or its Git worktrees"
                .to_string(),
        });
    }
    Ok(file)
}

fn local_file_roots(project_root: &Path) -> Vec<PathBuf> {
    crate::local_chat::worktree_delta::project_worktree_roots(project_root)
}

/// Read a worktree only when the chat changes view is opened or refreshed.
#[tauri::command]
#[specta::specta]
pub async fn load_worktree_changes(
    worktree_path: String,
    request: comparison::ComparisonRequest,
) -> Result<comparison::WorktreeChanges, CommandError> {
    worktree_task(move || comparison::load_comparison(Path::new(&worktree_path), request)).await
}

/// Change sides (and their semantic diffs) load on blocking workers; a
/// scroll through many files must not occupy them all.
static SEMANTIC_IN_FLIGHT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// Both sides of one changed file, and in semantic mode its semantic diff
/// (computed off the UI thread from those same texts, and cached in Rust).
#[tauri::command]
#[specta::specta]
pub async fn load_change_sides(
    worktree_path: String,
    comparison: comparison::ComparisonSnapshot,
    path: String,
    old_path: Option<String>,
    semantic: bool,
) -> Result<sides::ChangeSides, CommandError> {
    let _permit = SEMANTIC_IN_FLIGHT.acquire().await.map_err(command_error)?;
    worktree_task(move || {
        sides::load(
            Path::new(&worktree_path),
            &comparison,
            &path,
            old_path.as_deref(),
            semantic,
        )
    })
    .await
}

/// A changed file's patch, to cut into walk pieces when it is new.
#[derive(serde::Deserialize, specta::Type)]
pub struct NewFilePatch {
    pub path: String,
    pub patch: String,
}

/// The pieces a hunk walk reads each new file in: line spans covering it
/// from its first line to its last, one per code block. `None` for a file
/// that is not new or not cut (another language, or too slow to parse).
#[tauri::command]
#[specta::specta]
pub async fn walk_pieces(
    files: Vec<NewFilePatch>,
) -> Result<Vec<Option<Vec<vertebrae_syntax::semantic::LineSpan>>>, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        files
            .iter()
            .map(|file| vertebrae_worktree_changes::walk::pieces(&file.path, &file.patch))
            .collect()
    })
    .await
    .map_err(command_error)
}

/// Code-intelligence requests run on blocking workers; a burst of
/// expansions in a call tree must not occupy them all.
static INTELLIGENCE_IN_FLIGHT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// Semantic edits and their one-hop call relations for a comparison.
#[tauri::command]
#[specta::specta]
pub async fn compare_changed_symbols(
    worktree_path: String,
    comparison: comparison::ComparisonSnapshot,
    paths: Vec<sides::ChangedPath>,
) -> Result<vertebrae_syntax::changed_symbols::ChangedSymbols, intelligence::CodeIntelligenceError>
{
    let limit = sides::GRAPH_TIME + std::time::Duration::from_secs(1);
    intelligence::bounded(&INTELLIGENCE_IN_FLIGHT, limit, move || {
        sides::changed_symbols(Path::new(&worktree_path), &comparison, paths)
    })
    .await
}

/// Definitions, references, or incoming/outgoing calls in a worktree's
/// working copy or one of its commits. Each answer names its provider and
/// says when it was cut short by the request budget; a request never
/// blocks past the budget plus a margin.
#[tauri::command]
#[specta::specta]
pub async fn code_intelligence(
    worktree_path: String,
    snapshot: intelligence::IntelligenceSnapshot,
    request: intelligence::IntelligenceRequest,
) -> Result<intelligence::IntelligenceAnswer, intelligence::CodeIntelligenceError> {
    let limit = intelligence::budget().time + std::time::Duration::from_secs(1);
    intelligence::bounded(&INTELLIGENCE_IN_FLIGHT, limit, move || {
        intelligence::answer(Path::new(&worktree_path), &snapshot, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_comparison_choices(
    worktree_path: String,
) -> Result<Vec<comparison::ComparisonChoice>, CommandError> {
    worktree_task(move || comparison::choices(Path::new(&worktree_path))).await
}

async fn worktree_task<T: Send + 'static, E: std::fmt::Display + Send + 'static>(
    task: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, CommandError> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(command_error)?
        .map_err(command_error)
}

/// List one worktree directory for the Files sidebar; `""` is the root.
#[tauri::command]
#[specta::specta]
pub async fn list_worktree_directory(
    worktree_path: String,
    path: String,
) -> Result<files::DirectoryListing, CommandError> {
    worktree_task(move || files::list_directory(Path::new(&worktree_path), &path)).await
}

/// Read the working copy of a worktree file for editing.
#[tauri::command]
#[specta::specta]
pub async fn read_worktree_file(
    worktree_path: String,
    path: String,
) -> Result<files::FileBody, CommandError> {
    worktree_task(move || files::read_file(Path::new(&worktree_path), &path)).await
}

/// Read a worktree file at the selected changes baseline.
#[tauri::command]
#[specta::specta]
pub async fn read_worktree_baseline_file(
    worktree_path: String,
    path: String,
    commit: String,
) -> Result<files::FileBody, CommandError> {
    worktree_task(move || files::read_commit(Path::new(&worktree_path), &path, &commit)).await
}

/// Save a worktree file only if it still holds the revision that was read.
#[tauri::command]
#[specta::specta]
pub async fn save_worktree_file(
    worktree_path: String,
    path: String,
    contents: String,
    expected_revision: String,
) -> Result<files::SaveOutcome, CommandError> {
    worktree_task(move || {
        files::save_file(
            Path::new(&worktree_path),
            &path,
            &contents,
            &expected_revision,
        )
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn local_file_resolution_requires_a_canonical_file_under_the_project_root() {
        let root = tempdir().expect("temporary root");
        let inside = root.path().join("src").join("main.rs");
        fs::create_dir_all(inside.parent().expect("parent")).expect("source directory");
        fs::write(&inside, "fn main() {}\n").expect("source file");

        let resolved = resolve_local_file(root.path().to_str().unwrap(), "src/main.rs")
            .expect("contained source file");
        assert_eq!(resolved, fs::canonicalize(inside).unwrap());

        let outside = root.path().parent().unwrap().join("outside.rs");
        fs::write(&outside, "fn outside() {}\n").expect("outside file");
        let error = resolve_local_file(root.path().to_str().unwrap(), outside.to_str().unwrap())
            .expect_err("outside file must be rejected");
        assert!(error.message.contains("outside the captured project"));
        let _ = fs::remove_file(outside);
    }
}
