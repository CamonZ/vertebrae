use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use vertebrae_core::session::{
    AgentMetadata, ControlRequestId, FileChange, HarnessEventDraftV1, ItemId, ProviderResumeId,
    ProviderThreadRef, RunId, SessionId, SpeedTier, StreamId, ThreadId, ToolCallId, TurnId,
    TurnStarted,
};

use crate::claude::ClaudeRootLocatorResolver;

mod background;
mod controls;
mod drafts;
mod lineage;
mod messages;
mod outcomes;
mod records;

pub(super) use background::is_background_subtype;
pub(super) use drafts::is_spawn_tool;
pub(crate) use lineage::opaque_claude_root_locator;

use drafts::{DraftTarget, provider_thread_ref, string};

const DEFAULT_CONTEXT_WINDOW: u64 = 200_000;
// Budget for unresolved lineage in one decoder. Charge retained JSON bytes
// plus per-record bookkeeping, shared by root and child records.
const MAX_PENDING_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct ClaudeDecodeContext {
    pub session_id: Option<SessionId>,
    pub root_thread_id: ThreadId,
    pub root_stream_id: StreamId,
    pub turn_id: Option<TurnId>,
    pub run_id: Option<RunId>,
    pub provider_resume_id: Option<ProviderResumeId>,
    pub requested_speed_tier: Option<SpeedTier>,
}

impl ClaudeDecodeContext {
    pub fn interactive(session_id: SessionId, stream_id: StreamId) -> Self {
        Self {
            root_thread_id: ThreadId::new(session_id.as_str()),
            session_id: Some(session_id),
            root_stream_id: stream_id,
            turn_id: None,
            run_id: None,
            provider_resume_id: None,
            requested_speed_tier: None,
        }
    }

    pub fn one_shot(run_id: RunId, stream_id: StreamId) -> Self {
        Self {
            root_thread_id: ThreadId::new(run_id.as_str()),
            session_id: None,
            root_stream_id: stream_id,
            turn_id: None,
            run_id: Some(run_id),
            provider_resume_id: None,
            requested_speed_tier: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ClaudeDecodeError {
    #[error("malformed Claude stream-json record: {0}")]
    Malformed(String),
    #[error("failed to resolve canonical Claude root locator: {0}")]
    RootLocator(String),
}

#[derive(Debug, Clone)]
struct SpawnInfo {
    parent_thread_id: ThreadId,
    tool_call_id: ToolCallId,
    prompt: Option<String>,
    metadata: AgentMetadata,
}

struct PendingRecord {
    json: Box<[u8]>,
    provider_sequence: u64,
    timestamp: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct PendingAgent {
    spawn: Option<ToolCallId>,
    locator: Option<ProviderThreadRef>,
    records: Vec<PendingRecord>,
}

struct SnapshotBlockState {
    message_id: ItemId,
    seen_blocks: u64,
    matched_streamed_blocks: HashSet<u64>,
}

#[derive(Default)]
struct StreamMessageState {
    current_item_id: Option<ItemId>,
    streamed_text_blocks: HashMap<u64, String>,
    streamed_reasoning_blocks: HashMap<u64, String>,
    /// Content blocks and consumed streamed indices already seen in completed
    /// snapshots of the current message on this stream.
    snapshot_state: Option<SnapshotBlockState>,
}

/// Stateful live decoder. State is scoped to one process invocation so spawn
/// tool calls can be resolved into immediate child lineage without GUI state.
/// Init establishes the root identity. A child waits until both the root and
/// its spawn tool are known, then declares once and drains in source order.
/// Only waiting records occupy the shared byte budget.
pub(crate) struct ClaudeStreamDecoder {
    context: ClaudeDecodeContext,
    declared_threads: HashSet<ThreadId>,
    spawn_tools: HashMap<ToolCallId, SpawnInfo>,
    provider_sequence: u64,
    root_declared: bool,
    root_init_seen: bool,
    root_locator: Option<ProviderThreadRef>,
    root_locator_resolver: Option<Arc<dyn ClaudeRootLocatorResolver>>,
    pending_root_records: Vec<PendingRecord>,
    pending_agents: HashMap<String, PendingAgent>,
    pending_bytes: usize,
    pending_overflow_warned: bool,
    pending_background_turn: Option<TurnId>,
    background_tasks: HashMap<String, background::TaskTrack>,
    provider_control_inputs: HashMap<ControlRequestId, Value>,
    pending_file_changes: HashMap<ToolCallId, Vec<FileChange>>,
    compaction_active: bool,
    compaction_boundary_emitted: bool,
    event_timestamp: Option<DateTime<Utc>>,
    fast_mode_state: Option<String>,
    /// Per-stream message identity, streamed block text, and snapshot progress
    /// so interleaved subagent records cannot clobber another stream's state.
    stream_messages: HashMap<StreamId, StreamMessageState>,
}

impl ClaudeStreamDecoder {
    pub fn new(context: ClaudeDecodeContext) -> Self {
        Self::with_root_locator_resolver(context, None)
    }

    pub fn with_root_locator_resolver(
        context: ClaudeDecodeContext,
        root_locator_resolver: Option<Arc<dyn ClaudeRootLocatorResolver>>,
    ) -> Self {
        Self {
            context,
            declared_threads: HashSet::new(),
            spawn_tools: HashMap::new(),
            provider_sequence: 0,
            root_declared: false,
            root_init_seen: false,
            root_locator: None,
            root_locator_resolver,
            pending_root_records: Vec::new(),
            pending_agents: HashMap::new(),
            pending_bytes: 0,
            pending_overflow_warned: false,
            pending_background_turn: None,
            background_tasks: HashMap::new(),
            provider_control_inputs: HashMap::new(),
            pending_file_changes: HashMap::new(),
            compaction_active: false,
            compaction_boundary_emitted: false,
            event_timestamp: None,
            fast_mode_state: None,
            stream_messages: HashMap::new(),
        }
    }

    pub fn context_mut(&mut self) -> &mut ClaudeDecodeContext {
        &mut self.context
    }

    pub fn context(&self) -> &ClaudeDecodeContext {
        &self.context
    }

    /// A task-notification continuation is provider-owned work that can begin
    /// after the interactive turn has settled. A real user turn takes
    /// precedence if it starts before that continuation produces content.
    pub(crate) fn clear_pending_background_turn(&mut self) {
        self.pending_background_turn = None;
    }

    /// Seed the canonical root identity for a bounded durable tail. The init
    /// record is necessarily outside that window, but replay requests already
    /// carry its durable session identity and validated transcript locator.
    pub fn prepare_bounded_replay_tail(&mut self, locator: ProviderThreadRef) {
        self.root_init_seen = true;
        self.root_declared = true;
        self.root_locator = Some(locator);
        self.declared_threads
            .insert(self.context.root_thread_id.clone());
    }

    pub fn root_declared(&self) -> bool {
        self.root_declared
    }

    pub fn take_provider_control_input(&mut self, request_id: &ControlRequestId) -> Option<Value> {
        self.provider_control_inputs.remove(request_id)
    }

    /// Supplies a canonical locator discovered after Claude's init record.
    /// A declaration already emitted is immutable and cannot be amended.
    pub fn resolve_root_locator(
        &mut self,
        locator: ProviderThreadRef,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        if self.root_declared {
            return match self.root_locator.as_ref() {
                Some(existing) if existing == &locator => Ok(Vec::new()),
                _ => Err(ClaudeDecodeError::RootLocator(
                    "root thread was already declared with a different locator".into(),
                )),
            };
        }
        self.root_locator = Some(locator);
        if self.root_init_seen {
            let sequence = self.provider_sequence;
            let result = self.flush_root_records().and_then(|mut drafts| {
                drafts.extend(self.flush_resolvable_agents()?);
                Ok(drafts)
            });
            self.provider_sequence = sequence;
            result
        } else {
            Ok(Vec::new())
        }
    }

    pub fn decode_line(
        &mut self,
        line: &str,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        self.decode_line_at(line, Utc::now())
    }

    /// Decode one transcript line while preserving its durable timestamp.
    /// Live callers use `decode_line`, which timestamps events at receipt.
    pub fn decode_line_at(
        &mut self,
        line: &str,
        timestamp: DateTime<Utc>,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        let value: Value = serde_json::from_str(line)
            .map_err(|error| ClaudeDecodeError::Malformed(error.to_string()))?;
        let provider_sequence = self.provider_sequence.saturating_add(1);
        self.decode_value_at_sequence(value, timestamp, provider_sequence)
    }

    /// Decode a pre-parsed durable record with a caller-supplied stable source
    /// position. Replay uses byte offsets so tail pages and full reads produce
    /// identical ordering without parsing each JSON line twice.
    pub fn decode_value_at_sequence(
        &mut self,
        value: Value,
        timestamp: DateTime<Utc>,
        provider_sequence: u64,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        self.provider_sequence = provider_sequence;
        self.event_timestamp = Some(timestamp);
        let result = self.decode_value(value, self.provider_sequence);
        self.event_timestamp = None;
        self.provider_sequence = provider_sequence;
        result
    }

    pub(crate) fn replay_user_input_draft(
        &self,
        content: String,
        timestamp: DateTime<Utc>,
    ) -> HarnessEventDraftV1 {
        let thread_id = self.context.root_thread_id.clone();
        HarnessEventDraftV1 {
            stream_id: self.context.root_stream_id.clone(),
            correlation: vertebrae_core::session::EventCorrelation {
                session_id: self.context.session_id.clone(),
                thread_id: Some(thread_id.clone()),
                provider_resume_id: self.context.provider_resume_id.clone(),
                ..Default::default()
            },
            timestamp,
            semantics: vertebrae_core::session::UpdateSemantics::Snapshot,
            provider_sequence: Some(self.provider_sequence),
            payload: vertebrae_core::session::HarnessEventPayloadV1::TurnInput(
                vertebrae_core::session::TurnInput {
                    thread_id,
                    run_id: self.context.run_id.clone(),
                    content,
                    provenance: vertebrae_core::session::TurnInputProvenance::Human,
                },
            ),
        }
    }

    fn decode_value(
        &mut self,
        value: Value,
        provider_sequence: u64,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        let object = value
            .as_object()
            .ok_or_else(|| ClaudeDecodeError::Malformed("record is not an object".into()))?;
        string(object, "type")
            .ok_or_else(|| ClaudeDecodeError::Malformed("record has no string type".into()))?;

        let parent_tool_call = string(object, "parent_tool_use_id").map(ToolCallId::new);
        let agent_id = string(object, "agent_id")
            .or_else(|| string(object, "agentId"))
            .map(str::to_owned);
        let previous_spawn_count = self.spawn_tools.len();
        let was_root_declared = self.root_declared;
        let mut drafts = Vec::new();

        if let Some(agent_id) = agent_id.as_deref() {
            if !self.declared_threads.contains(&ThreadId::new(agent_id)) {
                return self.decode_undeclared_agent(
                    agent_id,
                    parent_tool_call,
                    value,
                    provider_sequence,
                );
            }
        } else if let Some(buffered) =
            self.observe_or_buffer_root(object, &value, provider_sequence, &mut drafts)?
        {
            return Ok(buffered);
        }

        self.provider_sequence = provider_sequence;
        drafts.extend(self.begin_pending_background_turn(
            object,
            parent_tool_call,
            agent_id.is_none(),
        ));
        drafts.extend(self.decode_canonical_value(value, provider_sequence)?);
        if self.spawn_tools.len() != previous_spawn_count || self.root_declared != was_root_declared
        {
            drafts.extend(self.flush_resolvable_agents()?);
        }
        Ok(drafts)
    }

    fn decode_undeclared_agent(
        &mut self,
        agent_id: &str,
        parent_tool_call: Option<ToolCallId>,
        value: Value,
        provider_sequence: u64,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        let pending = self.pending_agents.get(agent_id);
        let spawn = parent_tool_call.or_else(|| pending.and_then(|agent| agent.spawn.clone()));
        let locator = value
            .as_object()
            .and_then(provider_thread_ref)
            .or_else(|| pending.and_then(|agent| agent.locator.clone()));
        if !self.agent_is_resolvable(spawn.as_ref()) {
            let Some(record) = self.admit_pending(&value, provider_sequence) else {
                return Ok(self.pending_overflow());
            };
            let agent = self.pending_agents.entry(agent_id.to_owned()).or_default();
            agent.spawn = spawn;
            agent.locator = locator;
            agent.records.push(record);
            return Ok(Vec::new());
        }

        let agent = self.pending_agents.entry(agent_id.to_owned()).or_default();
        agent.spawn = spawn;
        agent.locator = locator;
        let result = self.flush_agent(agent_id).and_then(|mut events| {
            events.extend(self.decode_canonical_value(value, provider_sequence)?);
            Ok(events)
        });
        self.pending_agents.remove(agent_id);
        let mut drafts = result?;
        drafts.extend(self.flush_resolvable_agents()?);
        Ok(drafts)
    }

    fn observe_or_buffer_root(
        &mut self,
        object: &Map<String, Value>,
        value: &Value,
        provider_sequence: u64,
        drafts: &mut Vec<HarnessEventDraftV1>,
    ) -> Result<Option<Vec<HarnessEventDraftV1>>, ClaudeDecodeError> {
        self.observe_root_locator(object)?;
        if !self.root_init_seen || self.root_declared {
            return Ok(None);
        }
        if self.root_locator.is_none() {
            if let Some(record) = self.admit_pending(value, provider_sequence) {
                self.pending_root_records.push(record);
                return Ok(Some(Vec::new()));
            }
            let Some(session_id) = self.context.session_id.as_ref() else {
                return Err(ClaudeDecodeError::Malformed(
                    "Claude init did not establish a session_id".into(),
                ));
            };
            self.root_locator = Some(opaque_claude_root_locator(session_id));
            drafts.extend(self.pending_overflow());
        }
        drafts.extend(self.flush_root_records()?);
        Ok(None)
    }

    fn begin_pending_background_turn(
        &mut self,
        object: &Map<String, Value>,
        parent_tool_call: Option<ToolCallId>,
        is_root: bool,
    ) -> Vec<HarnessEventDraftV1> {
        let record_type = string(object, "type");
        let begins_continuation = matches!(record_type, Some("assistant" | "stream_event"));
        if !is_root
            || !begins_continuation
            || self.context.turn_id.is_some()
            || self.context.run_id.is_some()
            || !self.root_declared
        {
            return Vec::new();
        }
        let Some(turn_id) = self.pending_background_turn.take() else {
            return Vec::new();
        };
        self.context.turn_id = Some(turn_id);
        let target = DraftTarget {
            stream_id: &self.context.root_stream_id,
            thread_id: &self.context.root_thread_id,
            parent: parent_tool_call.as_ref(),
        };
        vec![self.draft(
            target,
            vertebrae_core::session::UpdateSemantics::Snapshot,
            vertebrae_core::session::HarnessEventPayloadV1::TurnStarted(TurnStarted {
                input_summary: None,
            }),
        )]
    }
}
