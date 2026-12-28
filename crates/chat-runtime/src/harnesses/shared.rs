use std::sync::{Mutex, Weak};

use super::{interactive::InteractiveSession, Policy};
use crate::worktree_delta::RecordingTap;
use crate::{
    LocalChatBackgroundRosterEntry, LocalChatBackgroundRosterEvent, LocalChatBackgroundWorkEvent,
    LocalChatCompactionEvent, LocalChatEvent, LocalChatEventSink, LocalChatFileChange,
    LocalChatFileChangeEvent, LocalChatHarnessKind, LocalChatRuntime, LocalChatSessionEndEvent,
    LocalChatSessionErrorEvent, LocalChatSessionInitEvent, LocalChatSessionTitleEvent,
    LocalChatSessionUsageEvent, LocalChatSessionWarningEvent, LocalChatSpeedTierStatus,
    LocalChatTextEvent, LocalChatToolCallEvent, LocalChatToolResultEvent,
    LocalChatTurnStartedEvent,
};
use async_trait::async_trait;
use vertebrae_core::session::{self, SessionCloseStatus};
use vertebrae_core::session::{
    CompactionState, CompletionStatus, ControlRequestEnvelope, ControlResolution, ControlSink,
    EventSink, FileChangeKind, HarnessError, HarnessEventPayloadV1, HarnessEventV1, ToolStatus,
    UpdateSemantics,
};

fn narrow(v: u64) -> u32 {
    v.min(u64::from(u32::MAX)) as u32
}

type Delivery = Result<(), HarnessError>;

#[derive(Default)]
struct LocalChatSessionStats {
    pub(crate) turns: u32,
    pub(crate) context_tokens: u32,
    pub(crate) context_window: u32,
    pub(crate) model: String,
}

pub(super) fn completion_status_name(status: &CompletionStatus) -> &'static str {
    match status {
        CompletionStatus::Completed => "completed",
        CompletionStatus::Failed => "failed",
        CompletionStatus::Interrupted => "interrupted",
        CompletionStatus::Cancelled => "cancelled",
    }
}

/// Translates provider-neutral harness events into the GUI's local-chat
/// events. Provider adapters only own startup, session lifecycle, and
/// provider-specific configuration; event compatibility stays here.
pub(crate) struct LocalChatHarnessEventSink {
    pub(crate) backend_session_id: String,
    harness: LocalChatHarnessKind,
    sink: LocalChatEventSink,
    stats: Mutex<LocalChatSessionStats>,
    policy: &'static Policy,
    recording: RecordingTap,
    session: Weak<InteractiveSession>,
}

impl LocalChatHarnessEventSink {
    pub(super) fn attached(
        backend_session_id: String,
        policy: &'static Policy,
        runtime: &LocalChatRuntime,
        session: Weak<InteractiveSession>,
    ) -> Self {
        Self {
            backend_session_id,
            harness: policy.kind,
            policy,
            session,
            sink: runtime.event_sink(),
            stats: Default::default(),
            recording: runtime.recording(),
        }
    }

    pub(super) fn set_model(&self, model: Option<String>) -> Delivery {
        self.stats()?.model = model.unwrap_or_default();
        Ok(())
    }

    pub(super) fn record_turn(&self) -> Result<u32, HarnessError> {
        let mut stats = self.stats()?;
        stats.turns = stats.turns.saturating_add(1);
        Ok(stats.turns)
    }

    fn value_text(value: &serde_json::Value) -> String {
        value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned)
    }

    pub(crate) fn emit_error(&self, error: impl Into<String>) -> Delivery {
        if self.session.upgrade().is_none_or(|s| s.closed()) {
            return Ok(());
        }

        self.emit_local(LocalChatEvent::Error(LocalChatSessionErrorEvent {
            backend_session_id: self.backend_session_id.clone(),
            harness: self.harness,
            turn_id: None,
            thread_id: None,
            is_root: true,
            error: error.into(),
            item_id: None,
        }))
    }

    pub(super) fn emit_warning(&self, warning: &str) -> Delivery {
        self.emit_local(LocalChatEvent::Warning(LocalChatSessionWarningEvent {
            backend_session_id: self.backend_session_id.clone(),
            harness: self.harness,
            turn_id: None,
            thread_id: None,
            is_root: true,
            warning: warning.into(),
        }))
    }

    /// The end of a turn that was stopped before the provider had it. Nobody
    /// was told its ID yet, and an end counts only for a turn that is known.
    pub(super) fn emit_stopped(&self, turn_id: &session::TurnId) -> Delivery {
        self.emit_local(LocalChatEvent::TurnStarted(LocalChatTurnStartedEvent {
            backend_session_id: self.backend_session_id.clone(),
            harness: self.harness,
            turn_id: turn_id.to_string(),
            thread_id: None,
            is_root: true,
        }))?;
        self.emit_end(
            Context {
                backend_session_id: self.backend_session_id.clone(),
                harness: self.harness,
                turn_id: Some(turn_id.to_string()),
                thread_id: None,
                item_id: None,
                parent_tool_use_id: None,
                observed_at: String::new(),
                is_root_stream: true,
                event_id: String::new(),
                partial: false,
            },
            CompletionStatus::Interrupted,
            None,
            &session::OutcomeMetrics::default(),
        )
    }

    fn stats(&self) -> Result<std::sync::MutexGuard<'_, LocalChatSessionStats>, HarnessError> {
        self.stats
            .lock()
            .map_err(|_| HarnessError::EventSink("GUI event state is poisoned".into()))
    }

    fn emit_local(&self, event: LocalChatEvent) -> Delivery {
        self.sink.try_emit(event).map_err(HarnessError::EventSink)
    }

    fn emit_end(
        &self,
        ctx: Context,
        status: CompletionStatus,
        result: Option<String>,
        metrics: &session::OutcomeMetrics,
    ) -> Result<(), HarnessError> {
        let root = ctx.is_root_stream;
        if root && ctx.turn_id.is_none() {
            return Ok(());
        }

        let mut num_turns = narrow(metrics.turn_count.unwrap_or_default());
        let (context_tokens, context_window) = if root {
            let mut stats = self.stats()?;
            if metrics.turn_count.is_some() {
                stats.turns = num_turns;
            }
            if let Some(window) = self.policy.terminal_window {
                stats.context_tokens = 0;
                stats.context_window = window;
            } else {
                num_turns = stats.turns;
            }
            if let Some(n) = metrics.context_tokens {
                stats.context_tokens = narrow(n);
            }
            if let Some(n) = metrics.context_window {
                stats.context_window = narrow(n);
            }
            (stats.context_tokens, stats.context_window)
        } else {
            (0, 0)
        };

        self.emit_local(LocalChatEvent::End(LocalChatSessionEndEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id: ctx.turn_id.unwrap_or_default(),
            thread_id: ctx.thread_id,
            is_root: root,
            duration_ms: narrow(metrics.duration_ms.unwrap_or_default()),
            cost_usd: metrics.total_cost_usd.unwrap_or_default(),
            num_turns,
            result: result.unwrap_or_default(),
            is_error: status != CompletionStatus::Completed,
            context_tokens,
            context_window,
            item_id: ctx.item_id,
            completion_status: Some(completion_status_name(&status).into()),
        }))
    }
}

#[async_trait]
impl EventSink for LocalChatHarnessEventSink {
    async fn emit(&self, event: HarnessEventV1) -> Delivery {
        let Some(session) = self.session.upgrade().filter(|s| !s.closed()) else {
            return Ok(());
        };
        session.observe(&event);

        let backend_session_id = self.backend_session_id.clone();
        let harness = self.harness;
        let parent_tool_use_id = event
            .correlation
            .parent_tool_call_id
            .as_ref()
            .map(ToString::to_string);
        let is_root_stream =
            event.stream_id.as_str() == format!("local-chat:{}", self.backend_session_id);
        let turn_id = event.correlation.turn_id.as_ref().map(ToString::to_string);
        let thread_id = event
            .correlation
            .thread_id
            .as_ref()
            .map(ToString::to_string);
        let item_id = event.correlation.item_id.as_ref().map(ToString::to_string);
        let reply_id = event
            .correlation
            .message_id
            .as_ref()
            .or(event.correlation.item_id.as_ref());
        let event_id = event.event_id.to_string();
        let observed_at = event.timestamp.to_rfc3339();

        self.recording
            .forward(crate::worktree_delta::ForwardedEvent {
                payload: &event.payload,
                semantics: event.semantics,
                is_root_stream,
                parent_tool_id: parent_tool_use_id.as_deref(),
                turn_id: turn_id.as_deref(),
                reply: thread_id
                    .as_deref()
                    .zip(reply_id.map(|id| id.as_str()))
                    .filter(|(thread, item)| !thread.is_empty() && !item.is_empty()),
            })
            .await;

        let ctx = Context {
            backend_session_id,
            harness,
            turn_id,
            thread_id,
            item_id,
            parent_tool_use_id,
            observed_at,
            is_root_stream,
            event_id,
            partial: event.semantics == UpdateSemantics::Delta,
        };
        self.dispatch(ctx, event.payload)
    }
}

impl LocalChatHarnessEventSink {
    fn dispatch(&self, ctx: Context, payload: HarnessEventPayloadV1) -> Delivery {
        use HarnessEventPayloadV1 as P;

        match payload {
            P::SessionStarted(v) => self.session_started(ctx, v),
            P::SessionTitle(v) => self.session_title(ctx, v),
            P::TurnStarted(v) => self.turn_started(ctx, v),
            P::TurnInput(v) => self.turn_input(ctx, v),
            P::Text(v) => self.text(ctx, v),
            P::ToolCall(v) => self.tool_call(ctx, v),
            P::ToolOutput(v) => self.tool_output(ctx, v),
            P::FileChange(v) => self.file_change(ctx, v),
            P::Usage(v) => self.usage(ctx, v),
            P::TurnFinished(v) => self.turn_finished(ctx, v),
            P::RunFinished(v) if ctx.is_root_stream => {
                self.emit_end(ctx, v.status, v.result_text.or(v.error), &v.metrics)
            }
            P::RunFinished(_) => Ok(()),
            P::Compaction(v) => self.compaction(ctx, v),
            P::Warning(v) => self.warning(ctx, v),
            P::BackgroundWork(v) => self.background_work(ctx, v),
            P::BackgroundRoster(v) => self.background_roster(ctx, v),
            P::Error(v) => self.error(ctx, v),
            P::SessionClosed(outcome) => {
                if let Some(session) = self.session.upgrade() {
                    if outcome.status != SessionCloseStatus::Closed {
                        let _ = self.emit_error(
                            outcome
                                .error
                                .unwrap_or_else(|| "Session process was lost".into()),
                        );
                    }
                    session.terminal();
                }
                Ok(())
            }
            P::ThreadDeclared(_)
            | P::Reasoning(_)
            | P::Plan(_)
            | P::ControlRequested(_)
            | P::ControlResolved(_)
            | P::Unknown { .. } => Ok(()),
        }
    }
}

struct Context {
    backend_session_id: String,
    harness: LocalChatHarnessKind,
    turn_id: Option<String>,
    thread_id: Option<String>,
    item_id: Option<String>,
    parent_tool_use_id: Option<String>,
    observed_at: String,
    is_root_stream: bool,
    event_id: String,
    partial: bool,
}

impl LocalChatHarnessEventSink {
    fn session_started(&self, ctx: Context, started: session::SessionStarted) -> Delivery {
        let mut stats = self.stats()?;
        if let Some(model) = started.model {
            stats.model = model;
        }

        let model = if stats.model.is_empty() {
            self.policy.default_model.to_owned()
        } else {
            stats.model.clone()
        };
        stats.model = model.clone();
        drop(stats);

        self.emit_local(LocalChatEvent::Init(LocalChatSessionInitEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            provider_resume_id: started.provider_resume_id.map(|value| value.to_string()),
            model,
            tools: started.tools,
            speed_tier_status: started
                .speed_tier_status
                .map(|status| LocalChatSpeedTierStatus {
                    requested: status.requested.map(|tier| tier.as_str().to_string()),
                    active: status.active.map(|tier| tier.as_str().to_string()),
                    eligible: status.eligible,
                    available: status.available,
                    diagnostic: status.diagnostic,
                }),
        }))
    }

    fn session_title(&self, ctx: Context, value: session::SessionTitle) -> Delivery {
        if !ctx.is_root_stream {
            return Ok(());
        }

        self.emit_local(LocalChatEvent::Title(LocalChatSessionTitleEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            title: value.title,
        }))
    }

    fn turn_started(&self, ctx: Context, _: session::TurnStarted) -> Delivery {
        let Some(turn_id) = ctx.turn_id else {
            return Ok(());
        };

        self.emit_local(LocalChatEvent::TurnStarted(LocalChatTurnStartedEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id,
            thread_id: ctx.thread_id,
            is_root: ctx.is_root_stream,
        }))
    }

    fn turn_input(&self, ctx: Context, input: session::TurnInput) -> Delivery {
        if !ctx.is_root_stream {
            return Ok(());
        }

        if let (Some(turn_id), Some(input_id)) = (
            ctx.turn_id,
            ctx.item_id.filter(|id| id.starts_with("steer:")),
        ) {
            self.emit_local(LocalChatEvent::SteeringInput(
                crate::LocalChatSteeringInputEvent {
                    backend_session_id: ctx.backend_session_id,
                    turn_id,
                    input_id,
                    content: input.content,
                    observed_at: ctx.observed_at,
                },
            ))?;
        }

        Ok(())
    }

    fn text(&self, ctx: Context, value: session::TextEvent) -> Delivery {
        self.emit_local(LocalChatEvent::Text(LocalChatTextEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id: ctx.turn_id,
            thread_id: ctx.thread_id,
            is_root: ctx.is_root_stream,
            text: value.text,
            is_partial: ctx.partial,
            completion_status: value
                .completion_status
                .as_ref()
                .map(|status| completion_status_name(status).to_string()),
            parent_tool_use_id: ctx.parent_tool_use_id,
            item_id: ctx.item_id,
        }))
    }

    fn tool_call(&self, ctx: Context, value: session::ToolCallEvent) -> Delivery {
        if value.name == crate::permissions::ASK_USER_QUESTION_TOOL {
            return Ok(());
        }

        self.emit_local(LocalChatEvent::ToolCall(LocalChatToolCallEvent {
            summary: value.summary,
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id: ctx.turn_id,
            thread_id: ctx.thread_id,
            is_root: ctx.is_root_stream,
            tool_id: value.tool_call_id.to_string(),
            tool_name: value.name,
            input: serde_json::to_string(&value.input).unwrap_or_default(),
            parent_tool_use_id: ctx.parent_tool_use_id,
        }))
    }

    fn tool_output(&self, ctx: Context, value: session::ToolOutputEvent) -> Delivery {
        self.emit_local(LocalChatEvent::ToolResult(LocalChatToolResultEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id: ctx.turn_id,
            thread_id: ctx.thread_id,
            is_root: ctx.is_root_stream,
            tool_id: value.tool_call_id.to_string(),
            result: Self::value_text(&value.output),
            is_error: matches!(
                value.status,
                ToolStatus::Failed | ToolStatus::Declined | ToolStatus::Cancelled
            ),
            parent_tool_use_id: ctx.parent_tool_use_id,
        }))
    }

    fn file_change(&self, ctx: Context, value: session::FileChangeEvent) -> Delivery {
        self.emit_local(LocalChatEvent::FileChange(LocalChatFileChangeEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id: ctx.turn_id,
            thread_id: ctx.thread_id,
            is_root: ctx.is_root_stream,
            tool_id: value
                .tool_call_id
                .map(|tool_id| tool_id.to_string())
                .unwrap_or_default(),
            status: file_change_status(value.status),
            changes: value
                .changes
                .into_iter()
                .map(|change| LocalChatFileChange {
                    path: change.path,
                    kind: file_change_kind(change.kind),
                    diff: change.patch,
                })
                .collect(),
            parent_tool_use_id: ctx.parent_tool_use_id,
        }))
    }

    fn usage(&self, ctx: Context, value: session::UsageEvent) -> Delivery {
        if !ctx.is_root_stream {
            return Ok(());
        }

        if let Some(snapshot) = value.session_snapshot {
            let mut stats = self.stats()?;
            stats.context_tokens = narrow(snapshot.context_tokens.unwrap_or_default());
            stats.context_window = narrow(snapshot.context_window.unwrap_or_default());
            let thread_total_tokens = snapshot
                .tokens
                .input_tokens
                .saturating_add(snapshot.tokens.output_tokens)
                .min(u64::from(u32::MAX)) as u32;
            let model = stats.model.clone();
            let context_tokens = stats.context_tokens;
            let context_window = stats.context_window;

            drop(stats);
            self.emit_local(LocalChatEvent::Usage(LocalChatSessionUsageEvent {
                backend_session_id: ctx.backend_session_id,
                harness: ctx.harness,
                turn_id: ctx.turn_id,
                thread_id: ctx.thread_id,
                is_root: true,
                model,
                context_tokens,
                context_window,
                thread_total_tokens,
            }))?;
        }

        Ok(())
    }

    fn turn_finished(&self, ctx: Context, outcome: session::TurnOutcome) -> Delivery {
        if ctx.is_root_stream && outcome.status == CompletionStatus::Interrupted {
            if let Some(session) = self.session.upgrade() {
                session.interrupted();
            }
        }

        let result = if ctx.is_root_stream {
            outcome.result_text.or(outcome.error)
        } else {
            outcome.result_text
        };
        self.emit_end(ctx, outcome.status, result, &outcome.metrics)
    }

    fn compaction(&self, ctx: Context, value: session::CompactionEvent) -> Delivery {
        self.emit_local(LocalChatEvent::Compaction(LocalChatCompactionEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id: ctx.turn_id,
            thread_id: ctx.thread_id,
            is_root: ctx.is_root_stream,
            state: compaction_state(value.state).into(),
            trigger: value.trigger,
            pre_tokens: value
                .pre_tokens
                .map(|tokens| tokens.min(u64::from(u32::MAX)) as u32),
        }))
    }

    fn warning(&self, ctx: Context, value: session::DiagnosticEvent) -> Delivery {
        self.emit_local(LocalChatEvent::Warning(LocalChatSessionWarningEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id: ctx.turn_id,
            thread_id: ctx.thread_id,
            is_root: ctx.is_root_stream,
            warning: value.message,
        }))
    }

    fn background_work(&self, ctx: Context, work: session::BackgroundWorkEvent) -> Delivery {
        self.emit_local(LocalChatEvent::BackgroundWork(Box::new(
            LocalChatBackgroundWorkEvent {
                backend_session_id: ctx.backend_session_id,
                harness: ctx.harness,
                event_id: ctx.event_id,
                turn_id: ctx.turn_id,
                thread_id: ctx.thread_id,
                work_id: work.work_id.to_string(),
                generation: work.generation,
                kind: work_kind(work.kind).into(),
                provider_kind: work.provider_kind,
                status: work_status(work.status).into(),
                description: work.description,
                progress: work.progress,
                launch_tool_id: work.launch_tool_call_id.map(|id| id.to_string()),
                started_at: work.started_at.map(|at| at.to_rfc3339()),
                finished_at: work.finished_at.map(|at| at.to_rfc3339()),
                error: work.error,
                observed_at: ctx.observed_at,
            },
        )))
    }

    fn background_roster(&self, ctx: Context, roster: session::BackgroundRosterEvent) -> Delivery {
        self.emit_local(LocalChatEvent::BackgroundRoster(
            LocalChatBackgroundRosterEvent {
                backend_session_id: ctx.backend_session_id,
                harness: ctx.harness,
                event_id: ctx.event_id,
                turn_id: ctx.turn_id,
                work: roster
                    .work
                    .into_iter()
                    .map(|entry| LocalChatBackgroundRosterEntry {
                        work_id: entry.work_id.to_string(),
                        kind: work_kind(entry.kind).into(),
                        provider_kind: entry.provider_kind,
                        description: entry.description,
                    })
                    .collect(),
                observed_at: ctx.observed_at,
            },
        ))
    }

    fn error(&self, ctx: Context, value: session::DiagnosticEvent) -> Delivery {
        self.emit_local(LocalChatEvent::Error(LocalChatSessionErrorEvent {
            backend_session_id: ctx.backend_session_id,
            harness: ctx.harness,
            turn_id: ctx.turn_id,
            thread_id: ctx.thread_id,
            is_root: ctx.is_root_stream,
            error: value.message,
            item_id: ctx.item_id,
        }))
    }
}

fn work_kind(kind: session::BackgroundWorkKind) -> &'static str {
    use session::BackgroundWorkKind;
    match kind {
        BackgroundWorkKind::Command => "command",
        BackgroundWorkKind::Other => "other",
    }
}

fn work_status(status: session::BackgroundWorkStatus) -> &'static str {
    use session::BackgroundWorkStatus as Status;
    match status {
        Status::Running => "running",
        Status::Completed => "completed",
        Status::Failed => "failed",
        Status::Cancelled => "cancelled",
        Status::Unknown => "unknown",
    }
}

fn file_change_status(status: ToolStatus) -> String {
    match status {
        ToolStatus::Started | ToolStatus::Running => "started",
        ToolStatus::Completed => "completed",
        ToolStatus::Failed => "failed",
        ToolStatus::Declined => "declined",
        ToolStatus::Cancelled => "cancelled",
    }
    .into()
}

fn compaction_state(state: CompactionState) -> &'static str {
    match state {
        CompactionState::Active => "active",
        CompactionState::Completed => "completed",
        CompactionState::Cleared => "cleared",
    }
}

fn file_change_kind(kind: FileChangeKind) -> String {
    match kind {
        FileChangeKind::Added => "add",
        FileChangeKind::Modified => "update",
        FileChangeKind::Deleted => "delete",
        FileChangeKind::Renamed => "rename",
    }
    .into()
}

pub(super) struct LocalChatControlSink(
    pub(super) Weak<InteractiveSession>,
    pub(super) LocalChatRuntime,
);

#[async_trait]
impl ControlSink for LocalChatControlSink {
    async fn request(
        &self,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        let session = self
            .0
            .upgrade()
            .filter(|s| !s.closed())
            .ok_or_else(|| HarnessError::Control("Session closed".into()))?;

        self.1
            .permission_bridge()
            .request_harness_control(session.id(), self.1.permission_emitter(), request)
            .await
    }
}

#[test]
fn delivery_errors_reach_the_harness() {
    let runtime = LocalChatRuntime::for_tests(
        LocalChatEventSink::failing_for_tests("unavailable"),
        RecordingTap::default(),
    );
    let session = InteractiveSession::for_tests(&runtime, "test");

    assert!(matches!(
        session.events.emit_error("failed"),
        Err(HarnessError::EventSink(_))
    ));
}
