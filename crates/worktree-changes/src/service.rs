//! Shared bounded async wrappers over blocking worktree operations so both
//! the desktop shell and `vtb-daemon` share concurrency limits and semantics.

use std::path::Path;

use tokio::sync::Semaphore;

use crate::{comparison, files, intelligence, sides, walk};

/// Change sides (and their semantic diffs) load on blocking workers; a
/// scroll through many files must not occupy them all.
static SEMANTIC_IN_FLIGHT: Semaphore = Semaphore::const_new(4);

/// Code-intelligence requests run on blocking workers; a burst of
/// expansions in a call tree must not occupy them all.
static INTELLIGENCE_IN_FLIGHT: Semaphore = Semaphore::const_new(2);

/// A changed file's patch, to cut into walk pieces when it is new.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct NewFilePatch {
    pub path: String,
    pub patch: String,
}

async fn blocking<T: Send + 'static, E: std::fmt::Display + Send + 'static>(
    task: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

pub async fn file_exists(worktree_path: String, path: String) -> Result<bool, String> {
    blocking(move || {
        let root = files::worktree_root(Path::new(&worktree_path))?;
        files::existing_file(&root, &path).map(|file| file.is_some())
    })
    .await
}

pub async fn load_changes(
    worktree_path: String,
    request: comparison::ComparisonRequest,
) -> Result<comparison::WorktreeChanges, String> {
    blocking(move || comparison::load_comparison(Path::new(&worktree_path), request)).await
}

pub async fn load_change_sides(
    worktree_path: String,
    comparison: comparison::ComparisonSnapshot,
    path: String,
    old_path: Option<String>,
    semantic: bool,
) -> Result<sides::ChangeSides, String> {
    let _permit = SEMANTIC_IN_FLIGHT
        .acquire()
        .await
        .map_err(|error| error.to_string())?;
    blocking(move || {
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

pub async fn walk_pieces(
    files: Vec<NewFilePatch>,
) -> Result<Vec<Option<Vec<vertebrae_syntax::semantic::LineSpan>>>, String> {
    tokio::task::spawn_blocking(move || {
        files
            .iter()
            .map(|file| walk::pieces(&file.path, &file.patch))
            .collect()
    })
    .await
    .map_err(|error| error.to_string())
}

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

pub async fn list_comparison_choices(
    worktree_path: String,
) -> Result<Vec<comparison::ComparisonChoice>, String> {
    blocking(move || comparison::choices(Path::new(&worktree_path))).await
}

pub async fn list_directory(
    worktree_path: String,
    path: String,
) -> Result<files::DirectoryListing, String> {
    blocking(move || files::list_directory(Path::new(&worktree_path), &path)).await
}

pub async fn read_file(worktree_path: String, path: String) -> Result<files::FileBody, String> {
    blocking(move || files::read_file(Path::new(&worktree_path), &path)).await
}

pub async fn read_baseline_file(
    worktree_path: String,
    path: String,
    commit: String,
) -> Result<files::FileBody, String> {
    blocking(move || files::read_commit(Path::new(&worktree_path), &path, &commit)).await
}

pub async fn save_file(
    worktree_path: String,
    path: String,
    contents: String,
    expected_revision: String,
) -> Result<files::SaveOutcome, String> {
    blocking(move || {
        files::save_file(
            Path::new(&worktree_path),
            &path,
            &contents,
            &expected_revision,
        )
    })
    .await
}
