//! Records, per root tool call of a live local chat runtime, the change it
//! made to the session's associated Git worktree as a Git-format patch in the
//! annotation sidecar. Recording is read-only toward the worktree and never
//! blocks tool event delivery. Terminal events briefly await a durable turn
//! capture before the UI can dispatch the next turn.

pub(crate) mod delta;
pub(super) mod recorder;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use vertebrae_core::session::{HarnessEventPayloadV1, ToolStatus, UpdateSemantics};
use vertebrae_worktree_changes::git;

use crate::{file_history::reply_key, LocalChatAnnotationStore};
pub(crate) use recorder::RecorderConfig;
use recorder::{Boundary, Recorder, RecorderEvent, RecorderGate};

struct ActiveRecorder {
    worktree: PathBuf,
    intended_branch: String,
    sender: mpsc::Sender<RecorderEvent>,
    gate: Arc<RecorderGate>,
}

/// The runtime's handle to its current recorder. Clones share the recorder;
/// with none started, forwarded events are discarded.
#[derive(Clone, Default)]
pub(crate) struct RecordingTap {
    active: Arc<Mutex<Option<ActiveRecorder>>>,
}

pub(crate) struct ForwardedEvent<'a> {
    pub(crate) payload: &'a HarnessEventPayloadV1,
    pub(crate) semantics: UpdateSemantics,
    pub(crate) is_root_stream: bool,
    pub(crate) parent_tool_id: Option<&'a str>,
    pub(crate) turn_id: Option<&'a str>,
    pub(crate) reply: Option<(&'a str, &'a str)>,
}

impl RecordingTap {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<ActiveRecorder>> {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Forward the recording-relevant part of a projected harness event.
    /// Tools never wait. A terminal event waits at most five seconds for its
    /// capture before the UI may submit another turn.
    pub(crate) async fn forward(&self, event: ForwardedEvent<'_>) {
        let checkpoint = event.is_root_stream
            && event.parent_tool_id.is_none()
            && event.turn_id.is_some()
            && matches!(
                event.payload,
                HarnessEventPayloadV1::TurnFinished(_) | HarnessEventPayloadV1::RunFinished(_)
            );
        let (completion, mut completed) = tokio::sync::oneshot::channel();
        let recorder_event = resolve_recorder_event(&event, completion);
        self.enqueue(recorder_event);
        if checkpoint {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), &mut completed).await;
        }
    }

    fn enqueue(&self, event: Option<RecorderEvent>) {
        let active = self.lock();
        let Some(recorder) = active.as_ref() else {
            if matches!(event, Some(RecorderEvent::Started { .. })) {
                log::info!("[WORKTREE_DELTA] tool start seen but no recorder is active");
            }
            return;
        };
        let Some(event) = event else {
            return;
        };
        if let RecorderEvent::TurnCheckpoint { turn_id, .. } = &event {
            if !recorder.gate.accept_terminal(turn_id) {
                return;
            }
        }
        #[cfg(test)]
        if !recorder.sender.is_closed() {
            recorder.gate.enter(recorder::Phase::Working);
        }

        let start = matches!(event, RecorderEvent::Started { .. });
        if start {
            recorder.gate.start_queued();
        }
        let sent = recorder.sender.try_send(event);
        if start && sent.is_err() {
            recorder.gate.start_dequeued();
        }
        if let Err(mpsc::error::TrySendError::Full(_)) = sent {
            if recorder.gate.mark_overflow() {
                log::warn!(
                    "[WORKTREE_DELTA] recorder for {} is behind; dropping the open segment",
                    recorder.worktree.display()
                );
            }
        }
    }

    /// Start recording into `worktree`, replacing any current recorder.
    pub(crate) fn start(
        &self,
        chat_session_id: String,
        target: (PathBuf, Option<String>),
        store: LocalChatAnnotationStore,
        config: RecorderConfig,
    ) {
        if let Some((recorder, events)) = self.activate(chat_session_id, target, store, config) {
            tokio::spawn(recorder.run(events));
        }
    }

    /// Put a recorder that is yet to run in the place of the current one.
    fn activate(
        &self,
        chat_session_id: String,
        (worktree, intended_branch): (PathBuf, Option<String>),
        store: LocalChatAnnotationStore,
        config: RecorderConfig,
    ) -> Option<(Recorder, mpsc::Receiver<RecorderEvent>)> {
        let Some(intended_branch) = intended_branch else {
            self.stop();
            return None;
        };
        let (sender, receiver) = mpsc::channel(config.channel_capacity.max(1));
        let gate = Arc::new(RecorderGate::new());
        let recorder = Recorder {
            chat_session_id,
            worktree: worktree.clone(),
            intended_branch: intended_branch.clone(),
            store,
            config,
            gate: gate.clone(),
        };
        let previous = self.lock().replace(ActiveRecorder {
            worktree,
            intended_branch,
            sender,
            gate,
        });
        if let Some(previous) = previous {
            previous.gate.deactivate();
        }
        Some((recorder, receiver))
    }

    /// Stop recording. Open windows are dropped and results that are still
    /// being computed are discarded.
    pub(crate) fn stop(&self) {
        let previous = self.lock().take();
        if let Some(previous) = previous {
            previous.gate.deactivate();
        }
    }

    #[cfg(test)]
    pub(crate) fn worktree(&self) -> Option<PathBuf> {
        self.lock()
            .as_ref()
            .map(|recorder| recorder.worktree.clone())
    }

    pub(crate) fn targets(&self, worktree: &Path, intended_branch: Option<&str>) -> bool {
        self.lock().as_ref().is_some_and(|recorder| {
            recorder.worktree == worktree
                && Some(recorder.intended_branch.as_str()) == intended_branch
        })
    }
}

/// Root-stream tool boundaries open and close windows; any other tool or
/// turn activity on a child stream marks the spawning window as aggregate.
fn resolve_recorder_event(
    event: &ForwardedEvent<'_>,
    completion: tokio::sync::oneshot::Sender<()>,
) -> Option<RecorderEvent> {
    if !event.is_root_stream || event.parent_tool_id.is_some() {
        let child_activity = matches!(
            event.payload,
            HarnessEventPayloadV1::TurnStarted(_)
                | HarnessEventPayloadV1::ToolCall(_)
                | HarnessEventPayloadV1::ToolOutput(_)
                | HarnessEventPayloadV1::FileChange(_)
        ) || (matches!(event.payload, HarnessEventPayloadV1::Text(_))
            && event.semantics != UpdateSemantics::Delta);
        return child_activity.then(|| RecorderEvent::Child {
            parent_tool_id: event.parent_tool_id.map(str::to_owned),
        });
    }
    root_recorder_event(event, completion)
}

fn file_change_event(change: &vertebrae_core::session::FileChangeEvent) -> Option<RecorderEvent> {
    let tool_id = change.tool_call_id.as_ref()?.to_string();
    let boundary = Boundary::FileChange;
    Some(match change.status {
        ToolStatus::Started | ToolStatus::Running => RecorderEvent::Started { tool_id, boundary },
        ToolStatus::Completed
        | ToolStatus::Failed
        | ToolStatus::Declined
        | ToolStatus::Cancelled => RecorderEvent::Finished { tool_id, boundary },
    })
}

fn root_recorder_event(
    event: &ForwardedEvent<'_>,
    completion: tokio::sync::oneshot::Sender<()>,
) -> Option<RecorderEvent> {
    match event.payload {
        HarnessEventPayloadV1::Text(_) if event.semantics == UpdateSemantics::Snapshot => {
            let turn_id = event.turn_id?;
            let (thread, item) = event.reply?;
            Some(RecorderEvent::Reply {
                turn_id: turn_id.into(),
                key: reply_key(thread, item),
            })
        }
        HarnessEventPayloadV1::ToolCall(call) => Some(RecorderEvent::Started {
            tool_id: call.tool_call_id.to_string(),
            boundary: Boundary::ToolCall,
        }),
        HarnessEventPayloadV1::ToolOutput(output) => Some(RecorderEvent::Finished {
            tool_id: output.tool_call_id.to_string(),
            boundary: Boundary::ToolCall,
        }),
        HarnessEventPayloadV1::FileChange(change) => file_change_event(change),
        HarnessEventPayloadV1::TurnStarted(_) => Some(match event.turn_id {
            Some(id) => RecorderEvent::TurnIdentity { turn_id: id.into() },
            None => RecorderEvent::TurnStarted,
        }),
        HarnessEventPayloadV1::TurnFinished(_) | HarnessEventPayloadV1::RunFinished(_) => {
            Some(match event.turn_id {
                Some(id) => RecorderEvent::TurnCheckpoint {
                    turn_id: id.to_owned(),
                    completion: Some(completion),
                },
                None => RecorderEvent::TurnEnded,
            })
        }
        HarnessEventPayloadV1::SessionStarted(_)
        | HarnessEventPayloadV1::SessionTitle(_)
        | HarnessEventPayloadV1::ThreadDeclared(_)
        | HarnessEventPayloadV1::TurnInput(_)
        | HarnessEventPayloadV1::Text(_)
        | HarnessEventPayloadV1::Reasoning(_)
        | HarnessEventPayloadV1::Plan(_)
        | HarnessEventPayloadV1::Usage(_)
        | HarnessEventPayloadV1::Warning(_)
        | HarnessEventPayloadV1::Error(_)
        | HarnessEventPayloadV1::Compaction(_)
        | HarnessEventPayloadV1::BackgroundWork(_)
        | HarnessEventPayloadV1::BackgroundRoster(_)
        | HarnessEventPayloadV1::ControlRequested(_)
        | HarnessEventPayloadV1::ControlResolved(_)
        | HarnessEventPayloadV1::SessionClosed(_)
        | HarnessEventPayloadV1::Unknown { .. } => None,
    }
}

/// Canonical project root followed by the canonical roots of its
/// `git worktree list` entries.
pub fn project_worktree_roots(project_root: &Path) -> Vec<PathBuf> {
    let mut roots = vec![project_root.to_path_buf()];

    // Legacy project roots may be subdirectories; preserve that discovery
    // contract while exact worktree consumers use git::repository.
    if let Ok(discovered) = git2::Repository::discover(project_root)
        .map_err(git::GitError::from)
        .and_then(|repo| git::worktree_roots(&repo))
    {
        for path in discovered {
            if let Ok(path) = fs::canonicalize(path) {
                if path.is_dir() && !roots.contains(&path) {
                    roots.push(path);
                }
            }
        }
    }

    roots
}

/// Canonical recording target, accepted only when it is the session's
/// project root or one of that project's Git worktrees.
pub(crate) fn resolve_recording_worktree(
    project_root: Option<&str>,
    worktree: &str,
) -> Result<PathBuf, String> {
    let project_root = project_root.ok_or("the session has no project root")?;
    let root = fs::canonicalize(project_root)
        .map_err(|error| format!("could not resolve project root {project_root}: {error}"))?;
    let target = fs::canonicalize(worktree)
        .map_err(|error| format!("could not resolve worktree {worktree}: {error}"))?;
    if project_worktree_roots(&root).contains(&target) {
        Ok(target)
    } else {
        Err(format!(
            "{} is not the project root or one of its Git worktrees",
            target.display()
        ))
    }
}

/// Return the canonical project root directory.
pub fn captured_project_root(project_root: &str) -> Result<PathBuf, String> {
    let root = fs::canonicalize(project_root)
        .map_err(|error| format!("Could not resolve project root: {error}"))?;
    if !root.is_dir() {
        return Err("The captured project root is not a directory".to_string());
    }
    Ok(root)
}

/// Return canonical project and Git worktree roots as strings.
pub fn local_file_roots(project_root: &str) -> Result<Vec<String>, String> {
    let root = captured_project_root(project_root)?;
    Ok(project_worktree_roots(&root)
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect())
}

/// Resolve a local file reference strictly inside the captured project root or
/// one of its Git worktrees.
pub fn resolve_local_file(project_root: &str, path: &str) -> Result<PathBuf, String> {
    let root = captured_project_root(project_root)?;
    let file = fs::canonicalize(root.join(path))
        .map_err(|error| format!("Could not resolve local file reference: {error}"))?;
    let allowed_roots = project_worktree_roots(&root);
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
mod tests;

#[cfg(test)]
mod local_file_tests {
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

        let elsewhere = tempdir().expect("another directory");
        let outside = elsewhere.path().join("outside.rs");
        fs::write(&outside, "fn outside() {}\n").expect("outside file");
        let error = resolve_local_file(root.path().to_str().unwrap(), outside.to_str().unwrap())
            .expect_err("outside file must be rejected");
        assert!(error.contains("outside the captured project"));
    }
}
