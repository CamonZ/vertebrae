//! Reads of a task's worktree changes and conversations from the machine that
//! owns them.
//!
//! The owning core answers from its own checkout and chat store and never
//! writes either. The asking core only relays the answer: what it returns
//! always came from the owner, or there is an error.

mod reader;
mod requester;

use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::task::JoinHandle;
use uuid::Uuid;
use vertebrae_chat_runtime::LocalChatHarnessKind;
use vertebrae_core::{ProjectId, TaskId};
use vertebrae_worktree_changes::comparison::WorktreeChanges;

pub(crate) use reader::ReadContext;
pub use reader::WorkspaceReader;
pub(crate) use requester::{WorkspaceReadError, read_from_owner};

pub const WORKSPACE_READ_VERSION: u32 = 1;
pub(crate) const READ_EVENT: &str = "workspace_read";
pub(crate) const CANCEL_EVENT: &str = "workspace_read_cancel";
pub(crate) const RESULT_EVENT: &str = "workspace_read_result";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceReadOperation {
    Changes,
    Conversation,
}

/// The task to read, and the location that must own it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WorkspaceReadTarget {
    pub project_id: ProjectId,
    pub task_id: TaskId,
    pub location_id: Uuid,
}

/// A read as Sacrum pushes it to the owning daemon.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WorkspaceReadRequest {
    pub version: u32,
    pub request_id: Uuid,
    pub operation: WorkspaceReadOperation,
    #[serde(flatten)]
    pub target: WorkspaceReadTarget,
    pub user_id: Uuid,
    pub daemon_id: Uuid,
    /// The project membership the read was authorized under.
    pub generation: String,
}

/// The owner's answer. It repeats the target so that the asking side can tell
/// it from the answer to another read.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WorkspaceReadAnswer {
    pub target: WorkspaceReadTarget,
    pub outcome: WorkspaceReadOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum WorkspaceReadOutcome {
    Changes(Box<WorktreeChanges>),
    Conversations(Vec<RemoteConversation>),
    Refused(WorkspaceReadRefusal),
}

/// Why the owner did not read. Details stay in its own log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceReadRefusal {
    /// The task, project or membership is not this location's.
    OutOfScope,
    /// The task has no worktree in the project's repository.
    NoWorktree,
    Unreadable,
}

/// A saved conversation with the most recent part of its transcript.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RemoteConversation {
    pub id: String,
    pub title: Option<String>,
    pub label: String,
    pub harness: LocalChatHarnessKind,
    pub provider_resume_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub transcript: RemoteTranscript,
    /// Earlier messages were left out.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RemoteTranscript {
    /// Serialized `HarnessEventV1` objects, as in a local replay page.
    HarnessEvents(Vec<String>),
    /// `ChatMessage` objects, as ACP transcripts are saved.
    ChatMessages(Vec<serde_json::Value>),
    /// The provider's transcript is missing or cannot be read.
    Unavailable,
}

/// A task that does not outlive its owner.
pub(crate) struct AbortOnDrop<T>(pub JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
