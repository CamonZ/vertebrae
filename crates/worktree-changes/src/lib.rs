//! How a worktree's changes are read and reviewed: comparisons between two
//! endpoints, both sides of a changed file and their semantic diff, the
//! steps a hunk walk takes, the units the code-scoring model reads, and the
//! one score artifact a ticket keeps.
//!
//! Every surface that splits or scores a worktree (the GUI, vtb-daemon)
//! goes through this crate, so they cut, route and reuse alike. It links
//! neither llama.cpp nor tauri: callers bring the model runtime.
pub mod branches;
pub mod capture;
pub mod checkouts;
pub mod chunks;
pub mod comparison;
pub mod excerpt;
pub mod files;
pub mod findings;
pub mod fingerprint;
pub mod git;
pub mod integration;
pub mod intelligence;
pub mod merged;
pub mod outline;
pub mod patch;
pub mod scores;
pub mod service;
pub mod sides;
pub mod sync;
pub mod undo;
pub mod units;
pub mod walk;
pub mod workspaces;

/// `git` for test fixtures, free of the repository a hook runs in: a
/// pre-commit hook exports `GIT_DIR`/`GIT_INDEX_FILE`, which would point
/// every fixture command at the real repository.
#[cfg(test)]
pub(crate) fn fixture_git() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    for variable in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GRAFT_FILE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_WORK_TREE",
    ] {
        command.env_remove(variable);
    }
    command
}
