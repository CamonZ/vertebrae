use super::{invalid, AssociationWorktree, IntelligenceError};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use vertebrae_project_registry::ProjectRegistry;
use vertebrae_sacrum_client::{Projects, VertebraeConfigFile};
use vertebrae_worktree_changes::git;

pub(super) struct Scope {
    pub root: PathBuf,
    project_root: PathBuf,
    /// Registered project the conversation root belongs to.
    pub project: String,
    pub config: VertebraeConfigFile,
    pub worktrees: Vec<AssociationWorktree>,
}

const GIT_OUTPUT_LIMIT: u64 = 256_000;
const GIT_TIMEOUT: Duration = Duration::from_secs(5);
const DIRECTORY_ENTRY_LIMIT: usize = 512;
const WORKTREE_LIMIT: usize = 1024;

impl Scope {
    pub(super) fn owns_cache_root(&self, root: &Path) -> bool {
        root == self.project_root || self.worktrees.iter().any(|w| Path::new(&w.path) == root)
    }
}

/// Bounded `git worktree list`: output is capped while reading and a stuck
/// process is killed and reaped at the deadline. Blocking; call from a blocking context.
fn git_worktree_list(root: &Path, deadline: Instant) -> Result<Vec<u8>, IntelligenceError> {
    let unavailable = || invalid("Git worktree inventory is unavailable.");
    if Instant::now() >= deadline {
        return Err(unavailable());
    }
    let mut command = Command::new("git");
    // A caller's Git environment must not redirect this read-only inventory.
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let mut child = command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(root)
        .args(["worktree", "list", "--porcelain", "-z"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| unavailable())?;
    let stdout = child.stdout.take().ok_or_else(unavailable)?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let read = stdout.take(GIT_OUTPUT_LIMIT + 1).read_to_end(&mut buffer);
        let _ = sender.send(read.map(|_| buffer));
    });
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(buffer)) if buffer.len() as u64 <= GIT_OUTPUT_LIMIT => loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return if status.success() {
                        Ok(buffer)
                    } else {
                        Err(unavailable())
                    }
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(unavailable());
                }
            }
        },
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            Err(unavailable())
        }
    }
}

fn worktrees(
    root: &Path,
    deadline: Instant,
) -> Result<Vec<AssociationWorktree>, IntelligenceError> {
    let stdout = git_worktree_list(root, deadline)?;
    let text = String::from_utf8_lossy(&stdout);
    let mut entries: Vec<AssociationWorktree> = vec![];
    let mut current = None;
    for field in text.split('\0') {
        if let Some(path) = field.strip_prefix("worktree ") {
            current = None;
            if let Ok(path) = std::fs::canonicalize(path) {
                entries.push(AssociationWorktree {
                    path: path.to_string_lossy().into(),
                    branch: None,
                });
                current = entries.last_mut();
            }
        } else if let Some(branch) = field.strip_prefix("branch refs/heads/") {
            if let Some(entry) = current.take() {
                entry.branch = Some(branch.into());
            }
        }
    }
    Ok(entries)
}

/// Registered local workspaces are trusted directories, not a sandbox against
/// concurrent hostile filesystem changes. Discovery is shallow and bounded;
/// child symlinks and linked checkouts of foreign repositories are not roots.
fn project_worktrees(
    project_root: &Path,
    registered: &[(String, PathBuf)],
    deadline: Instant,
) -> Result<Vec<AssociationWorktree>, IntelligenceError> {
    if project_root.join(".git").exists() {
        return worktrees(project_root, deadline);
    }
    let mut seen = HashSet::new();
    let mut entries = vec![];
    for repository in primary_repositories(project_root, registered)? {
        for entry in worktrees(&repository, deadline)? {
            if seen.insert(entry.path.clone()) {
                entries.push(entry);
            }
            if entries.len() > WORKTREE_LIMIT {
                return Err(invalid("Project exceeds the worktree discovery limit."));
            }
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

/// The primary repositories directly inside a project container, without
/// those of a project registered below it. Reads the directory only.
fn primary_repositories(
    project_root: &Path,
    registered: &[(String, PathBuf)],
) -> Result<Vec<PathBuf>, IntelligenceError> {
    let unavailable = || invalid("Project repository inventory is unavailable.");
    let children = std::fs::read_dir(project_root)
        .map_err(|_| unavailable())?
        .take(DIRECTORY_ENTRY_LIMIT + 1)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| unavailable())?;
    if children.len() > DIRECTORY_ENTRY_LIMIT {
        return Err(invalid(
            "Project directory exceeds the repository discovery limit.",
        ));
    }
    let mut repositories = vec![];
    for child in children {
        if !child.file_type().map_err(|_| unavailable())?.is_dir() {
            continue;
        }
        let path = child.path();
        // Owned primary repositories have a .git directory. A .git file may
        // belong to a repository registered elsewhere (e.g. a sibling project).
        let primary =
            std::fs::symlink_metadata(path.join(".git")).is_ok_and(|metadata| metadata.is_dir());
        if !primary {
            continue;
        }
        let path = std::fs::canonicalize(path).map_err(|_| unavailable())?;
        if registered.iter().any(|(_, other)| {
            other != project_root && other.starts_with(project_root) && path.starts_with(other)
        }) {
            continue;
        }
        repositories.push(path);
    }
    repositories.sort();
    Ok(repositories)
}

pub(super) fn main_chat_worktree(
    projects: &ProjectRegistry,
    root: &str,
) -> Option<AssociationWorktree> {
    let root = std::fs::canonicalize(root).ok()?;
    if git::repository(&root).is_ok() {
        return main_checkout(&root);
    }
    container_main_worktree(&root, &projects.projects().ok()?)
}

/// A project container has a default only when it owns a single main checkout.
/// Every new chat waits for this, so it never lists worktrees: that starts Git
/// once per repository, which takes seconds in a large container.
fn container_main_worktree(root: &Path, projects: &Projects) -> Option<AssociationWorktree> {
    let registered = registered_projects(projects);
    if !registered.iter().any(|(_, path)| path == root) {
        return None;
    }
    match primary_repositories(root, &registered).ok()?.as_slice() {
        [only] => main_checkout(only),
        _ => None,
    }
}

fn main_checkout(checkout: &Path) -> Option<AssociationWorktree> {
    let repo = git::repository(checkout).ok()?;
    let main = git::main_worktree(&repo).ok()??.canonicalize().ok()?;
    Some(AssociationWorktree {
        path: main.to_str()?.into(),
        branch: git::branch(&main).ok()?,
    })
}

fn registered_projects(projects: &Projects) -> Vec<(String, PathBuf)> {
    projects
        .iter()
        .filter_map(|(slug, project)| {
            std::fs::canonicalize(&project.path)
                .ok()
                .map(|path| (slug.clone(), path))
        })
        .collect()
}

enum DirectoryProbe {
    LiveDir,
    ConfirmedRemoved,
    PermissionDenied,
    IoError(String),
}

fn probe_directory(path: &Path) -> DirectoryProbe {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => DirectoryProbe::LiveDir,
        Ok(_) => DirectoryProbe::ConfirmedRemoved,
        Err(err) => {
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) {
                DirectoryProbe::ConfirmedRemoved
            } else if err.kind() == std::io::ErrorKind::PermissionDenied {
                DirectoryProbe::PermissionDenied
            } else {
                DirectoryProbe::IoError(err.to_string())
            }
        }
    }
}

/// Returns a Git worktree descriptor only when `project_root` itself is a Git
/// worktree root. Non-Git project folders (including multi-repository
/// containers) return `None` so execution and recording stay on the root.
fn project_root_git_worktree(project_root: &str) -> Option<AssociationWorktree> {
    let canonical_root = std::fs::canonicalize(project_root).ok()?;
    let repo = git::repository(&canonical_root).ok()?;
    let workdir = repo.workdir()?.canonicalize().ok()?;
    if workdir != canonical_root {
        return None;
    }
    Some(AssociationWorktree {
        path: project_root.to_owned(),
        branch: git::branch(&canonical_root).ok().flatten(),
    })
}

fn unavailable_project(
    project_root: &str,
    prefix: &str,
    probe: DirectoryProbe,
) -> super::ChatCheckoutStatus {
    let reason = match probe {
        DirectoryProbe::ConfirmedRemoved => format!(
            "{prefix}the configured project directory '{project_root}' does not exist. Restore the project directory or update the project path in Settings."
        ),
        DirectoryProbe::PermissionDenied => format!(
            "{prefix}the configured project directory '{project_root}' cannot be accessed (permission denied). Check directory permissions or update the project path in Settings."
        ),
        DirectoryProbe::IoError(err) => format!(
            "{prefix}the configured project directory '{project_root}' is unavailable: {err}"
        ),
        DirectoryProbe::LiveDir => String::new(),
    };
    super::ChatCheckoutStatus::ProjectUnavailable {
        project_root: project_root.to_owned(),
        reason,
    }
}

pub(super) fn resolve_checkout(
    project_root: Option<&str>,
    worktree_path: Option<&str>,
) -> super::ChatCheckoutStatus {
    use super::ChatCheckoutStatus;

    let project = project_root.map(str::trim).filter(|s| !s.is_empty());
    let worktree = worktree_path.map(str::trim).filter(|s| !s.is_empty());

    if let Some(wt) = worktree {
        return match probe_directory(Path::new(wt)) {
            DirectoryProbe::LiveDir => ChatCheckoutStatus::Valid,
            DirectoryProbe::PermissionDenied => ChatCheckoutStatus::Inconclusive {
                reason: format!("Cannot access worktree '{wt}': permission denied."),
            },
            DirectoryProbe::IoError(err) => ChatCheckoutStatus::Inconclusive {
                reason: format!("Cannot inspect worktree '{wt}': {err}"),
            },
            DirectoryProbe::ConfirmedRemoved => {
                let Some(root) = project else {
                    return ChatCheckoutStatus::ProjectUnavailable {
                        project_root: String::new(),
                        reason: "The associated worktree was removed and no project directory is configured for this conversation.".into(),
                    };
                };
                match probe_directory(Path::new(root)) {
                    DirectoryProbe::LiveDir => ChatCheckoutStatus::RecoveredToProjectRoot {
                        project_root: root.to_owned(),
                        worktree: project_root_git_worktree(root),
                    },
                    probe @ (DirectoryProbe::ConfirmedRemoved
                    | DirectoryProbe::PermissionDenied
                    | DirectoryProbe::IoError(_)) => {
                        unavailable_project(root, "The associated worktree was removed and ", probe)
                    }
                }
            }
        };
    }

    let Some(root) = project else {
        return ChatCheckoutStatus::Valid;
    };
    match probe_directory(Path::new(root)) {
        DirectoryProbe::LiveDir => ChatCheckoutStatus::Valid,
        probe @ (DirectoryProbe::ConfirmedRemoved
        | DirectoryProbe::PermissionDenied
        | DirectoryProbe::IoError(_)) => unavailable_project(root, "", probe),
    }
}

/// Resolve the conversation against registered project containers and their
/// actual Git worktrees. More-specific registrations own their own repositories.
pub(super) fn scope(projects: &ProjectRegistry, root: &str) -> Result<Scope, IntelligenceError> {
    let root = std::fs::canonicalize(root)
        .map_err(|_| invalid("Conversation workspace is unavailable."))?;
    let config = vertebrae_sacrum_client::load_config_file()
        .map_err(|_| invalid("Could not read shared settings."))?;
    let projects = projects
        .projects()
        .map_err(|_| invalid("Could not read the registered projects."))?;
    scope_among(root, &projects, config)
}

fn scope_among(
    root: PathBuf,
    projects: &Projects,
    config: VertebraeConfigFile,
) -> Result<Scope, IntelligenceError> {
    let mut registered = registered_projects(projects);
    registered.sort_by_key(|(_, path)| {
        (
            !root.starts_with(path),
            std::cmp::Reverse(path.components().count()),
        )
    });
    // One deadline covers all Git commands, not five seconds per repository.
    let deadline = Instant::now() + GIT_TIMEOUT;
    for (slug, project_root) in &registered {
        let entries = project_worktrees(project_root, &registered, deadline);
        if root == *project_root {
            return Ok(Scope {
                root,
                project_root: project_root.clone(),
                project: slug.clone(),
                worktrees: entries?,
                config,
            });
        }
        if let Ok(entries) = entries {
            if entries.iter().any(|w| Path::new(&w.path) == root) {
                return Ok(Scope {
                    root,
                    project_root: project_root.clone(),
                    project: slug.clone(),
                    worktrees: entries,
                    config,
                });
            }
        }
        if Instant::now() >= deadline {
            return Err(invalid("Project repository inventory timed out."));
        }
    }
    Err(invalid(
        "Conversation workspace is not registered to a project.",
    ))
}

/// Collect every string, plus explicit `cwd`/`workdir` values, from tool JSON.
fn collect(
    value: &serde_json::Value,
    strings: &mut Vec<String>,
    dirs: &mut Vec<String>,
    depth: usize,
) {
    if depth > 8 || strings.len() >= 64 {
        return;
    }
    match value {
        serde_json::Value::String(s) => strings.push(s.clone()),
        serde_json::Value::Array(a) => a
            .iter()
            .take(32)
            .for_each(|v| collect(v, strings, dirs, depth + 1)),
        serde_json::Value::Object(o) => {
            for (key, v) in o.iter().take(32) {
                match v.as_str() {
                    Some(dir)
                        if matches!(
                            key.as_str(),
                            "cwd" | "workdir" | "working_directory" | "working_dir"
                        ) =>
                    {
                        dirs.push(dir.into())
                    }
                    _ => collect(v, strings, dirs, depth + 1),
                }
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => (),
    }
}

fn is_explicit_path(token: &str) -> bool {
    !token.contains("://")
        && (token.starts_with('/')
            || token.starts_with("./")
            || token.starts_with("../")
            || token == "..")
}

/// Worktrees touched by a tool call/result. Only real `git worktree list` entries count.
pub(super) fn observed_worktrees(
    text: &str,
    root: &Path,
    inventory: &[AssociationWorktree],
) -> Vec<AssociationWorktree> {
    let mut strings = vec![text.to_owned()];
    let mut dirs = vec![];
    if let Ok(value) = serde_json::from_str(text) {
        collect(&value, &mut strings, &mut dirs, 0);
    }
    dirs.sort();
    dirs.dedup();
    // A single explicit execution directory is the base for relative paths.
    let base = if dirs.len() == 1 {
        root.join(&dirs[0])
    } else {
        root.into()
    };
    let mut paths: Vec<(PathBuf, bool)> = dirs.iter().map(|d| (root.join(d), true)).collect();
    for value in &strings {
        let tokens = value.split(|c: char| {
            c.is_whitespace()
                || [
                    '\'', '"', '`', '(', ')', ',', ';', '=', '{', '}', '[', ']', '<', '>', '“',
                    '”', '‘', '’',
                ]
                .contains(&c)
        });
        for token in tokens
            .chain([value.trim()])
            .filter(|s| s.contains('/'))
            .take(64)
        {
            // Bare `a/b` tokens (URLs, "and/or") count only when their first
            // component already exists under the base directory.
            let explicit = is_explicit_path(token)
                || (!token.contains("://")
                    && token
                        .split('/')
                        .find(|part| !part.is_empty())
                        .is_some_and(|first| base.join(first).exists()));
            paths.push((base.join(token), explicit));
        }
    }
    let mut found = vec![];
    for (path, explicit) in paths.into_iter().take(128) {
        // A write may name a new file: walk up to the nearest existing ancestor.
        let mut ancestor = path.as_path();
        let canonical = loop {
            if let Ok(value) = std::fs::canonicalize(ancestor) {
                break Some(value);
            }
            match ancestor.parent().filter(|_| explicit) {
                Some(parent) => ancestor = parent,
                None => break None,
            }
        };
        let entry = canonical.and_then(|c| {
            inventory
                .iter()
                .filter(|w| c.starts_with(&w.path))
                .max_by_key(|w| w.path.len())
        });
        if let Some(entry) = entry.filter(|e| !found.contains(*e)) {
            found.push(entry.clone());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn extracts_explicit_paths_and_ignores_urls_and_prose() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let main = root.join("main");
        let work = root.join("feature-97a3edab");
        std::fs::create_dir_all(main.join("src")).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let inventory = vec![AssociationWorktree {
            path: work.to_string_lossy().into(),
            branch: Some("feature".into()),
        }];
        let observe = |text: &str| observed_worktrees(text, &main, &inventory);
        assert!(observe("see https://example.com/docs/page").is_empty());
        assert!(observe("use and/or here").is_empty());
        assert_eq!(observe("write ../feature-97a3edab/new.rs"), inventory);
        assert_eq!(observe(&format!("cat {}/a.rs", work.display())), inventory);
        let created = format!(
            "Created worktree at “{}” on branch “feature”.",
            work.display()
        );
        assert_eq!(observe(&created), inventory);
        assert_eq!(
            observe(r#"{"working_directory":"../feature-97a3edab","cmd":"cat new.rs"}"#),
            inventory
        );
        assert_eq!(
            observe(r#"{"workdir":"../feature-97a3edab","cmd":"ls"}"#),
            inventory
        );
    }

    #[test]
    fn execution_directory_aliases_resolve_relative_paths_into_nested_worktrees() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let main = root.join("main");
        let work = root.join("work with spaces");
        let nested = work.join("nested");
        std::fs::create_dir(&main).unwrap();
        std::fs::create_dir_all(&nested).unwrap();
        let inventory = vec![
            AssociationWorktree {
                path: work.to_string_lossy().into(),
                branch: None,
            },
            AssociationWorktree {
                path: nested.to_string_lossy().into(),
                branch: None,
            },
        ];
        for key in ["cwd", "workdir", "working_directory", "working_dir"] {
            let text = serde_json::json!({ key: work, "cmd": "cat nested/new.rs" }).to_string();
            let observed = observed_worktrees(&text, &main, &inventory);
            assert!(observed.contains(&inventory[1]), "{key}: {observed:?}");
        }
    }

    #[test]
    fn git_inventory_reports_real_worktrees_and_branches() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let other = dir.path().join("other");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = isolated_fixture_git()
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=Test", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        git(&["init", "-b", "trunk"]);
        git(&["commit", "--allow-empty", "-m", "fixture"]);
        git(&["worktree", "add", "-b", "feature", other.to_str().unwrap()]);
        let registry = ProjectRegistry::in_data_dir(dir.path());
        let main = main_chat_worktree(&registry, other.to_str().unwrap()).expect("main checkout");
        assert_eq!(Path::new(&main.path), std::fs::canonicalize(&repo).unwrap());
        assert_eq!(main.branch.as_deref(), Some("trunk"));
        let all = worktrees(&repo, Instant::now() + GIT_TIMEOUT).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|w| w.branch.as_deref() == Some("feature")
            && Path::new(&w.path) == std::fs::canonicalize(&other).unwrap()));
        assert_eq!(
            resolve_checkout(repo.to_str(), other.to_str()),
            super::super::ChatCheckoutStatus::Valid
        );
        std::fs::remove_dir_all(&other).unwrap();
        assert_eq!(
            resolve_checkout(repo.to_str(), other.to_str()),
            super::super::ChatCheckoutStatus::RecoveredToProjectRoot {
                project_root: repo.to_string_lossy().into(),
                worktree: Some(AssociationWorktree {
                    path: repo.to_string_lossy().into(),
                    branch: Some("trunk".into()),
                }),
            }
        );
    }

    fn isolated_fixture_git() -> Command {
        let mut command = Command::new("git");
        for var in [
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
            command.env_remove(var);
        }
        command
    }

    fn fixture_git(repo: &Path, args: &[&str]) {
        let output = isolated_fixture_git()
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn fixture_repo(path: &Path) -> PathBuf {
        std::fs::create_dir_all(path).unwrap();
        fixture_git(path, &["init"]);
        fixture_git(path, &["commit", "--allow-empty", "-m", "fixture"]);
        std::fs::canonicalize(path).unwrap()
    }

    fn register(projects: &mut Projects, slug: &str, path: &Path) {
        projects.insert(
            slug.into(),
            vertebrae_sacrum_client::ProjectSection {
                id: "unused-in-inventory-test".into(),
                path: path.to_string_lossy().into(),
            },
        );
    }

    #[test]
    fn container_default_is_its_only_primary_checkout() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut projects = Projects::default();
        let default_of = |projects: &Projects| container_main_worktree(&root, projects);

        let repo = fixture_repo(&root.join("app"));
        fixture_git(&repo, &["checkout", "-b", "trunk"]);
        let linked = root.join("app-feature");
        fixture_git(&repo, &["worktree", "add", linked.to_str().unwrap()]);
        let only = Some(AssociationWorktree {
            path: repo.to_string_lossy().into(),
            branch: Some("trunk".into()),
        });

        // A folder no project is registered at has no default.
        assert_eq!(default_of(&projects), None);
        register(&mut projects, "container", &root);
        // The linked checkout beside it is not a second repository.
        assert_eq!(default_of(&projects), only);
        fixture_git(&repo, &["checkout", "--detach"]);
        assert_eq!(default_of(&projects).unwrap().branch, None);
        fixture_git(&repo, &["checkout", "trunk"]);

        // A second repository leaves no default, unless it is another project's.
        let other = fixture_repo(&root.join("other"));
        assert_eq!(default_of(&projects), None);
        register(&mut projects, "other", &other);
        assert_eq!(default_of(&projects), only);
    }

    #[test]
    fn container_with_unreadable_repositories_has_no_default() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut projects = Projects::default();
        register(&mut projects, "container", &root);

        assert_eq!(container_main_worktree(&root, &projects), None);
        std::fs::create_dir_all(root.join("broken/.git")).unwrap();
        assert_eq!(container_main_worktree(&root, &projects), None);
        // A repository Git cannot read still counts, so the choice stays open.
        fixture_repo(&root.join("app"));
        assert_eq!(container_main_worktree(&root, &projects), None);
    }

    #[test]
    fn resolve_checkout_recovers_non_git_multi_repo_container_and_handles_unavailable_project() {
        use super::super::ChatCheckoutStatus;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let repo_a = fixture_repo(&root.join("market_processor"));
        let _repo_b = fixture_repo(&root.join("trade_gym"));
        let nested_wt = root.join("market_processor-f6f6bf5e");
        fixture_git(
            &repo_a,
            &[
                "worktree",
                "add",
                "-b",
                "fix/f6f6bf5e",
                nested_wt.to_str().unwrap(),
            ],
        );

        // Live nested worktree in a multi-repo non-Git root stays valid even if
        // the root exceeds the directory discovery limit.
        for index in 0..=DIRECTORY_ENTRY_LIMIT {
            std::fs::write(root.join(format!("entry-{index}")), "").unwrap();
        }
        assert_eq!(
            resolve_checkout(root.to_str(), nested_wt.to_str()),
            ChatCheckoutStatus::Valid
        );

        // Confirmed removal falls back to the non-Git project root with no stale worktree/branch.
        std::fs::remove_dir_all(&nested_wt).unwrap();
        assert_eq!(
            resolve_checkout(root.to_str(), nested_wt.to_str()),
            ChatCheckoutStatus::RecoveredToProjectRoot {
                project_root: root.to_string_lossy().into(),
                worktree: None,
            }
        );

        // Opening directly at the non-Git multi-repo root is valid.
        assert_eq!(
            resolve_checkout(root.to_str(), None),
            ChatCheckoutStatus::Valid
        );

        // When the project directory is also gone, report ProjectUnavailable without choosing another dir.
        let missing_project = temp.path().join("missing-project");
        match resolve_checkout(missing_project.to_str(), nested_wt.to_str()) {
            ChatCheckoutStatus::ProjectUnavailable {
                project_root,
                reason,
            } => {
                assert_eq!(project_root, missing_project.to_string_lossy());
                assert!(reason.contains("does not exist"), "{reason}");
            }
            other => panic!("expected ProjectUnavailable, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolve_checkout_treats_permission_denied_as_inconclusive_not_removed() {
        use super::super::ChatCheckoutStatus;
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let locked_parent = root.join("locked");
        let worktree = locked_parent.join("wt");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::set_permissions(&locked_parent, std::fs::Permissions::from_mode(0o000)).unwrap();

        let denied_by_os = std::fs::metadata(&worktree)
            .is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied);
        let status = resolve_checkout(root.to_str(), worktree.to_str());
        // Restore permissions before assertions so tempdir cleanup always succeeds.
        std::fs::set_permissions(&locked_parent, std::fs::Permissions::from_mode(0o755)).unwrap();

        if denied_by_os {
            assert!(
                matches!(status, ChatCheckoutStatus::Inconclusive { .. }),
                "expected Inconclusive for permission denied, got {status:?}"
            );
        }
    }

    #[test]
    fn project_container_discovers_child_repositories_and_a_later_created_worktree() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let repo = fixture_repo(&root.join("market_processor"));
        let other_repo = fixture_repo(&root.join("trade_gym"));
        let mut projects = Projects::default();
        register(&mut projects, "tradebananas", &root);
        let before = scope_among(root.clone(), &projects, VertebraeConfigFile::default()).unwrap();
        assert_eq!(before.project, "tradebananas");
        assert_eq!(before.root, root);
        assert_eq!(before.worktrees.len(), 2);
        assert!(before.owns_cache_root(&root));
        assert!(before.owns_cache_root(&other_repo));
        assert!(!before.owns_cache_root(&root.join("unregistered")));

        let created = root.join("market_processor-f6f6bf5e");
        fixture_git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "fix/f6f6bf5e",
                created.to_str().unwrap(),
            ],
        );
        let after = scope_among(root.clone(), &projects, VertebraeConfigFile::default()).unwrap();
        let touched = observed_worktrees(
            &serde_json::json!({"cwd": created, "cmd": "cargo test"}).to_string(),
            &after.root,
            &after.worktrees,
        );
        assert_eq!(touched.len(), 1);
        assert_eq!(Path::new(&touched[0].path), created);
        assert_eq!(touched[0].branch.as_deref(), Some("fix/f6f6bf5e"));
        assert!(!before.worktrees.contains(&touched[0]));
        let from_worktree =
            scope_among(created, &projects, VertebraeConfigFile::default()).unwrap();
        assert_eq!(from_worktree.project, "tradebananas");
        assert!(from_worktree.owns_cache_root(&root));
        assert_eq!(from_worktree.worktrees, after.worktrees);
    }

    #[test]
    fn container_does_not_claim_a_foreign_repositorys_linked_checkout() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let owned = fixture_repo(&root.join("market_processor"));
        let foreign = fixture_repo(&temp.path().join("foreign"));
        let linked = root.join("foreign-worktree");
        fixture_git(
            &foreign,
            &["worktree", "add", "-b", "foreign", linked.to_str().unwrap()],
        );
        let root = std::fs::canonicalize(root).unwrap();
        let mut projects = Projects::default();
        register(&mut projects, "container", &root);
        register(&mut projects, "foreign", &foreign);
        let scope = scope_among(root.clone(), &projects, VertebraeConfigFile::default()).unwrap();
        assert_eq!(scope.worktrees.len(), 1);
        assert_eq!(Path::new(&scope.worktrees[0].path), owned);
        assert!(!scope.owns_cache_root(&foreign));
        assert!(!scope.owns_cache_root(&linked));
        assert!(observed_worktrees(linked.to_str().unwrap(), &root, &scope.worktrees).is_empty());
        assert_eq!(
            scope_among(
                std::fs::canonicalize(linked).unwrap(),
                &projects,
                VertebraeConfigFile::default()
            )
            .unwrap()
            .project,
            "foreign"
        );
    }

    #[test]
    fn separately_registered_child_project_keeps_its_own_scope_and_cache() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let child = fixture_repo(&root.join("child"));
        let mut projects = Projects::default();
        register(&mut projects, "parent", &root);
        register(&mut projects, "child", &child);
        let parent = scope_among(root.clone(), &projects, VertebraeConfigFile::default()).unwrap();
        assert!(parent.worktrees.is_empty());
        assert!(parent.owns_cache_root(&root));
        assert!(!parent.owns_cache_root(&child));
        let scope = scope_among(child.clone(), &projects, VertebraeConfigFile::default()).unwrap();
        assert_eq!(scope.project, "child");
        assert!(scope.owns_cache_root(&child));
        assert!(!scope.owns_cache_root(&root));
    }

    #[cfg(unix)]
    #[test]
    fn container_discovery_does_not_follow_child_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let foreign = fixture_repo(&temp.path().join("foreign"));
        std::os::unix::fs::symlink(&foreign, root.join("alias")).unwrap();
        let mut projects = Projects::default();
        register(&mut projects, "container", &root);
        assert!(scope_among(root, &projects, VertebraeConfigFile::default())
            .unwrap()
            .worktrees
            .is_empty());
        assert!(scope_among(foreign, &projects, VertebraeConfigFile::default()).is_err());
    }

    #[test]
    fn container_discovery_rejects_an_incomplete_directory_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        for index in 0..=DIRECTORY_ENTRY_LIMIT {
            std::fs::write(root.join(index.to_string()), "").unwrap();
        }
        let mut projects = Projects::default();
        register(&mut projects, "container", &root);
        assert!(scope_among(root, &projects, VertebraeConfigFile::default()).is_err());
    }
}
