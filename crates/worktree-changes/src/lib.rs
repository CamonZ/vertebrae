//! How a worktree's changes are read and reviewed: comparisons between two
//! endpoints, both sides of a changed file and their semantic diff, the
//! steps a hunk walk takes, the units the code-scoring model reads, and the
//! one score artifact a ticket keeps.
//!
//! Every surface that splits or scores a worktree (the GUI, vtb-daemon)
//! goes through this crate, so they cut, route and reuse alike. It links
//! neither llama.cpp nor tauri: callers bring the model runtime.
pub mod comparison;
pub mod excerpt;
pub mod files;
pub mod findings;
pub mod fingerprint;
pub mod git;
pub mod intelligence;
pub mod patch;
pub mod scores;
pub mod sides;
pub mod units;
pub mod walk;

/// `git` for test fixtures, free of the repository a hook runs in: a
/// pre-commit hook exports `GIT_DIR`/`GIT_INDEX_FILE`, which would point
/// every fixture command at the real repository.
#[cfg(test)]
pub(crate) fn fixture_git() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(variable);
    }
    command
}
