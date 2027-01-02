//! The owner's side: checks what it is asked for, then reads it.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use vertebrae_chat_runtime::account_catalog::{
    CatalogProject, LocalChatSessionIndexEntry, project_in_scope, task_chats::load_task_chats,
};
use vertebrae_chat_runtime::replay::{self, LoadLocalChatSessionReplayInput};
use vertebrae_chat_runtime::store::LocalChatStore;
use vertebrae_chat_runtime::{LocalChatHarnessKind, acp_transcript};
use vertebrae_project_registry::Container;
use vertebrae_sacrum_client::GraphqlClient;
use vertebrae_worktree_changes::comparison::{
    self, ComparisonEndpoint, ComparisonRequest, WorktreeChanges,
};
use vertebrae_worktree_changes::git;

use super::{
    RemoteConversation, RemoteTranscript, WorkspaceReadAnswer, WorkspaceReadOperation,
    WorkspaceReadOutcome, WorkspaceReadRefusal, WorkspaceReadRequest,
};
use crate::actors::ProjectLoader;

/// Reads that touch the disk at once; others wait until they are cancelled.
const CONCURRENT_READS: usize = 2;
const MAX_CONVERSATIONS: usize = 5;
const EVENTS_PER_CONVERSATION: u32 = 200;
const MAX_TRANSCRIPT_BYTES: usize = 2 * 1024 * 1024;

/// Answers reads from this installation's checkouts and chat store.
pub struct WorkspaceReader {
    store: LocalChatStore,
    permits: Arc<Semaphore>,
}

/// What the daemon connection knows that the reader does not.
pub(crate) struct ReadContext {
    pub load_projects: ProjectLoader,
    pub sacrum: GraphqlClient,
}

impl WorkspaceReader {
    pub fn new(store: LocalChatStore) -> Self {
        Self {
            store,
            permits: Arc::new(Semaphore::new(CONCURRENT_READS)),
        }
    }

    /// Read what `request` names. Its membership generation must have been
    /// checked already.
    pub(crate) async fn answer(
        &self,
        request: &WorkspaceReadRequest,
        context: ReadContext,
    ) -> WorkspaceReadAnswer {
        let outcome = self
            .read(request, context)
            .await
            .unwrap_or_else(WorkspaceReadOutcome::Refused);
        WorkspaceReadAnswer {
            target: request.target,
            outcome,
        }
    }

    async fn read(
        &self,
        request: &WorkspaceReadRequest,
        context: ReadContext,
    ) -> Result<WorkspaceReadOutcome, WorkspaceReadRefusal> {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(unreadable)?;

        let project = self.project_for(request, context.load_projects).await?;
        let task = context
            .sacrum
            .assigned_task(request.target.task_id)
            .await
            .map_err(unreadable)?;
        let workspace = task
            .workspace
            .filter(|workspace| workspace.daemon_id == Some(request.daemon_id))
            .filter(|_| task.project_id == request.target.project_id)
            .ok_or(WorkspaceReadRefusal::OutOfScope)?;

        match request.operation {
            WorkspaceReadOperation::Changes => {
                let worktree = workspace
                    .worktree_path
                    .ok_or(WorkspaceReadRefusal::NoWorktree)?;
                read_changes(PathBuf::from(project.path), PathBuf::from(worktree), permit)
                    .await
                    .map(|changes| WorkspaceReadOutcome::Changes(Box::new(changes)))
            }
            WorkspaceReadOperation::Conversation => self
                .read_conversations(request, project, &context.sacrum)
                .await
                .map(WorkspaceReadOutcome::Conversations),
        }
    }

    /// The project's only checkout on this machine.
    async fn project_for(
        &self,
        request: &WorkspaceReadRequest,
        load_projects: ProjectLoader,
    ) -> Result<CatalogProject, WorkspaceReadRefusal> {
        let store = self.store.clone();
        let target = request.target;
        tokio::task::spawn_blocking(move || {
            let machine = store.installation_id().map_err(unreadable)?.to_string();
            let project_id = target.project_id.to_string();
            let projects: Vec<_> = load_projects()
                .map_err(unreadable)?
                .into_iter()
                .filter(|project| project.project_id == project_id)
                .map(|project| CatalogProject {
                    project_id: project.project_id,
                    slug: project.slug,
                    path: project.path,
                })
                .collect();

            let is_ambiguous = projects.windows(2).any(|pair| pair[0].path != pair[1].path);
            if is_ambiguous {
                return Err(WorkspaceReadRefusal::OutOfScope);
            }
            let location = target.location_id.to_string();
            project_in_scope(&location, &project_id, &machine, projects)
                .ok_or(WorkspaceReadRefusal::OutOfScope)
        })
        .await
        .map_err(unreadable)?
    }

    async fn read_conversations(
        &self,
        request: &WorkspaceReadRequest,
        project: CatalogProject,
        sacrum: &GraphqlClient,
    ) -> Result<Vec<RemoteConversation>, WorkspaceReadRefusal> {
        let store = self.store.clone();
        let backend = sacrum.backend_identity();
        let user = request.user_id.to_string();
        let task = request.target.task_id.to_string();
        let chats = tokio::task::spawn_blocking(move || {
            load_task_chats(&store, &backend, &user, &project, &task)
        })
        .await
        .map_err(unreadable)?
        .map_err(unreadable)?;

        let mut budget = MAX_TRANSCRIPT_BYTES;
        let mut conversations = Vec::new();
        for chat in chats.into_iter().take(MAX_CONVERSATIONS) {
            conversations.push(self.conversation(chat, &mut budget).await);
        }
        Ok(conversations)
    }

    async fn conversation(
        &self,
        chat: LocalChatSessionIndexEntry,
        budget: &mut usize,
    ) -> RemoteConversation {
        let (transcript, truncated) = match self.transcript(&chat, budget).await {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(chat_id = chat.id, error, "Transcript not read");
                (RemoteTranscript::Unavailable, false)
            }
        };

        RemoteConversation {
            id: chat.id,
            title: chat.metadata.title,
            label: chat.metadata.label,
            harness: chat.metadata.harness,
            provider_resume_id: chat.metadata.provider_resume_id,
            created_at: chat.metadata.created_at,
            updated_at: chat.metadata.updated_at,
            transcript,
            truncated,
        }
    }

    async fn transcript(
        &self,
        chat: &LocalChatSessionIndexEntry,
        budget: &mut usize,
    ) -> Result<(RemoteTranscript, bool), String> {
        if chat.metadata.harness == LocalChatHarnessKind::Acp {
            let mut messages = self.acp_messages(chat.id.clone()).await?;
            let limited = keep_newest(&mut messages, budget, |message| message.to_string().len());
            return Ok((RemoteTranscript::ChatMessages(messages), limited));
        }

        let page = replay::load(LoadLocalChatSessionReplayInput {
            session_id: chat.id.clone(),
            harness: chat.metadata.harness,
            provider_resume_id: chat.metadata.provider_resume_id.clone(),
            project_path: chat.project_path.clone(),
            created_at: Some(chat.metadata.created_at.clone()),
            cursor: None,
            limit: Some(EVENTS_PER_CONVERSATION),
        })
        .await?;
        if page.cache_key.is_none() {
            return Ok((RemoteTranscript::Unavailable, false));
        }
        let mut events = page.events;
        let limited = keep_newest(&mut events, budget, String::len);
        Ok((
            RemoteTranscript::HarnessEvents(events),
            page.has_more || limited,
        ))
    }

    async fn acp_messages(&self, chat_id: String) -> Result<Vec<serde_json::Value>, String> {
        let store = self.store.clone();
        let id = chat_id.clone();
        let saved = tokio::task::spawn_blocking(move || acp_transcript::load_entries(&store, &id))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        if !saved.is_empty() {
            return Ok(saved);
        }
        acp_transcript::load(chat_id)
            .await
            .map_err(|error| error.to_string())
    }
}

fn unreadable(error: impl std::fmt::Display) -> WorkspaceReadRefusal {
    tracing::warn!(%error, "Workspace read failed");
    WorkspaceReadRefusal::Unreadable
}

/// Drop the oldest items that do not fit `budget`. Returns whether any were.
fn keep_newest<T>(items: &mut Vec<T>, budget: &mut usize, size: impl Fn(&T) -> usize) -> bool {
    let fitting = items
        .iter()
        .rev()
        .take_while(|item| match budget.checked_sub(size(item)) {
            Some(left) => {
                *budget = left;
                true
            }
            None => false,
        })
        .count();
    let dropped = items.len() - fitting;
    items.drain(..dropped);
    dropped > 0
}

/// Holds `permit` for as long as the disk is read, even if nobody waits for
/// the result any more.
async fn read_changes(
    project: PathBuf,
    worktree: PathBuf,
    permit: OwnedSemaphorePermit,
) -> Result<WorktreeChanges, WorkspaceReadRefusal> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        changes_in(&project, &worktree)
    })
    .await
    .map_err(unreadable)?
}

/// The changes of `worktree`, which must be a worktree of the repository at
/// `project`, or of one directly in it. No other checkout is read in its place.
fn changes_in(project: &Path, worktree: &Path) -> Result<WorktreeChanges, WorkspaceReadRefusal> {
    let is_direct = worktree.is_absolute()
        && !worktree
            .components()
            .any(|component| component == Component::ParentDir);
    if !is_direct {
        return Err(WorkspaceReadRefusal::NoWorktree);
    }

    let repositories = match git::repository(project) {
        Ok(_) => vec![project.to_owned()],
        Err(error) => Container::read(project)
            .map(|folder| folder.repositories)
            .ok()
            .filter(|repositories| !repositories.is_empty())
            .ok_or_else(|| unreadable(error))?,
    };
    let (repository, root) = repositories
        .iter()
        .find_map(|repository| {
            let repository = git::repository(repository).ok()?;
            let root = git::registered_worktree(&repository, worktree).ok()?;
            Some((repository, root))
        })
        .ok_or_else(|| {
            tracing::warn!("Task worktree refused: not one of the project's");
            WorkspaceReadRefusal::NoWorktree
        })?;
    let has_default_base = comparison::default_base_ref(&repository)
        .map_err(unreadable)?
        .is_some();

    let request = ComparisonRequest {
        base: (!has_default_base).then_some(ComparisonEndpoint::Head),
        target: ComparisonEndpoint::WorkingTree,
        merge_base: has_default_base,
    };
    comparison::load_comparison(&root, request).map_err(unreadable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::{TestCase, generators as gs};
    use std::fs;

    fn fixture_git(directory: &Path, args: &[&str]) {
        let mut command = std::process::Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let output = command
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(directory)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    /// Two repositories side by side, each with a changed linked worktree.
    fn repositories() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        for name in ["app", "foreign"] {
            let repository = root.join(name);
            fs::create_dir_all(repository.join("src")).unwrap();
            fixture_git(&repository, &["init", "-q", "-b", "main"]);
            fs::write(repository.join("src/work.txt"), "first\n").unwrap();
            fixture_git(&repository, &["add", "."]);
            fixture_git(&repository, &["commit", "-q", "-m", "first"]);
            let linked = format!("../{name}-task");
            fixture_git(
                &repository,
                &["worktree", "add", "-q", "-b", "task", &linked],
            );
            for checkout in [name.to_owned(), format!("{name}-task")] {
                let content = format!("changed in {checkout}\n");
                fs::write(root.join(&checkout).join("src/work.txt"), content).unwrap();
            }
        }
        (directory, root)
    }

    /// Only the exact root of one of the project's own worktrees is read; any
    /// other spelling or place is refused without naming its content.
    #[hegel::test(test_cases = 200)]
    fn only_the_projects_own_worktrees_are_read(tc: TestCase) {
        static FIXTURE: std::sync::LazyLock<(tempfile::TempDir, PathBuf)> =
            std::sync::LazyLock::new(repositories);
        let root = &FIXTURE.1;
        let parts = vec![
            "app",
            "app-task",
            "foreign",
            "foreign-task",
            "src",
            "..",
            ".git",
            "missing",
        ];
        let count = tc.draw(gs::integers::<usize>().max_value(3));
        let drawn: Vec<_> = (0..count)
            .map(|_| tc.draw(gs::sampled_from(parts.clone())))
            .collect();
        let is_absolute = tc.draw(gs::booleans());
        let relative = drawn.join("/");
        let worktree = if is_absolute {
            root.join(&relative)
        } else {
            PathBuf::from(&relative)
        };

        let read = changes_in(&root.join("app"), &worktree);

        let owned = is_absolute && matches!(relative.as_str(), "app" | "app-task");
        match read {
            Ok(changes) => {
                assert!(owned, "read {worktree:?}");
                assert!(
                    changes.files[0]
                        .patch
                        .contains(&format!("changed in {relative}\n"))
                );
            }
            Err(refusal) => {
                assert!(!owned, "refused {worktree:?}");
                assert_eq!(refusal, WorkspaceReadRefusal::NoWorktree);
            }
        }
    }

    #[test]
    fn a_link_out_of_the_worktree_is_shown_as_a_link() {
        let (_directory, root) = repositories();
        let secret = root.join("secret.txt");
        fs::write(&secret, "do not read me").unwrap();
        std::os::unix::fs::symlink(&secret, root.join("app-task/link")).unwrap();
        std::os::unix::fs::symlink(root.join("foreign-task"), root.join("app-linked")).unwrap();

        let changes = changes_in(&root.join("app"), &root.join("app-task")).unwrap();
        let link = changes.files.iter().find(|file| file.path == "link");
        assert!(!link.unwrap().patch.contains("do not read me"));

        let refused = changes_in(&root.join("app"), &root.join("app-linked"));
        assert_eq!(refused.unwrap_err(), WorkspaceReadRefusal::NoWorktree);
    }

    /// The owner registered the folder around both, so the worktrees of either
    /// are read, and those of a repository linked into it are not.
    #[test]
    fn worktrees_of_every_repository_in_a_folder_are_read() {
        let (_directory, folder) = repositories();
        for name in ["app", "app-task", "foreign-task"] {
            let changes = changes_in(&folder, &folder.join(name)).unwrap();
            assert!(changes.files[0].patch.contains(&format!("in {name}\n")));
        }

        let (_elsewhere, outside) = repositories();
        std::os::unix::fs::symlink(outside.join("app"), folder.join("link")).unwrap();
        for refused in [
            outside.join("app-task"),
            folder.join("link"),
            folder.clone(),
        ] {
            assert_eq!(
                changes_in(&folder, &refused).unwrap_err(),
                WorkspaceReadRefusal::NoWorktree
            );
        }
        assert!(!folder.join(".git").exists());
    }

    #[test]
    fn a_repository_without_a_default_branch_shows_uncommitted_work() {
        let directory = tempfile::tempdir().unwrap();
        fixture_git(directory.path(), &["init", "-q", "-b", "trunk"]);
        fs::write(directory.path().join("a.txt"), "first\n").unwrap();
        fixture_git(directory.path(), &["add", "."]);
        fixture_git(directory.path(), &["commit", "-q", "-m", "first"]);
        fs::write(directory.path().join("a.txt"), "second\n").unwrap();

        let changes = changes_in(directory.path(), directory.path()).unwrap();
        assert_eq!(changes.files.len(), 1);
        assert_eq!(changes.base_branch, None);
    }

    #[hegel::test]
    fn the_newest_items_within_the_budget_are_kept(tc: TestCase) {
        let sizes: Vec<usize> = tc.draw(gs::vecs(gs::integers().max_value(20)).max_size(12));
        let limit = tc.draw(gs::integers::<usize>().max_value(60));

        let (mut kept, mut left) = (sizes.clone(), limit);
        let was_limited = keep_newest(&mut kept, &mut left, |size| *size);

        assert!(sizes.ends_with(&kept));
        assert_eq!(left + kept.iter().sum::<usize>(), limit);
        assert_eq!(was_limited, kept.len() < sizes.len());
        if was_limited {
            assert!(
                sizes[sizes.len() - kept.len() - 1] > left,
                "one more fitted"
            );
        }
    }
}
