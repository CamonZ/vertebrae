use std::io::{self, Write};

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use vertebrae_core::session::{
    AgentMetadata, DiagnosticEvent, HarnessEventDraftV1, HarnessEventPayloadV1, ProviderThreadRef,
    ThreadDeclared, ThreadId, ThreadKind, ToolCallId, UpdateSemantics,
};

use super::drafts::{agent_metadata, provider_thread_ref, string};
use super::{ClaudeDecodeError, ClaudeStreamDecoder, MAX_PENDING_BYTES, PendingRecord};

/// Opaque live root identity when Claude does not provide a transcript path.
pub(crate) fn opaque_claude_root_locator(session_id: &super::SessionId) -> ProviderThreadRef {
    ProviderThreadRef::new(format!("claude://session/{}", session_id.as_str()))
}

const PENDING_RECORD_OVERHEAD: usize = 256;

// Keep the serialized copy within the remaining budget even when one input
// record is larger than the entire queue.
struct PendingJson {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for PendingJson {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other(
                "Claude pending record exceeds its byte budget",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl PendingRecord {
    fn bytes(&self) -> usize {
        // Allow for queue capacity and the pending agent's lookup metadata.
        self.json.len() * 2 + PENDING_RECORD_OVERHEAD
    }
}

impl ClaudeStreamDecoder {
    pub(super) fn observe_root_locator(
        &mut self,
        object: &Map<String, Value>,
    ) -> Result<(), ClaudeDecodeError> {
        if self.root_declared {
            return Ok(());
        }
        let is_init =
            string(object, "type") == Some("system") && string(object, "subtype") == Some("init");
        if is_init {
            let conversation_id = string(object, "session_id")
                .or_else(|| string(object, "uuid"))
                .ok_or_else(|| {
                    ClaudeDecodeError::Malformed(
                        "Claude init has no canonical session_id or uuid".into(),
                    )
                })?
                .to_owned();
            let session_id = super::SessionId::new(conversation_id.clone());
            self.context.session_id = Some(session_id.clone());
            self.context.root_thread_id = ThreadId::new(conversation_id.clone());
            self.context.provider_resume_id = Some(super::ProviderResumeId::new(conversation_id));
            self.root_init_seen = true;
            self.root_locator = provider_thread_ref(object).or_else(|| self.root_locator.clone());
            if self.root_locator.is_none() {
                self.root_locator = match &self.root_locator_resolver {
                    Some(resolver) => resolver
                        .resolve(&session_id)
                        .map_err(ClaudeDecodeError::RootLocator)?,
                    None => Some(opaque_claude_root_locator(&session_id)),
                };
            }
        } else if self.root_init_seen
            && let Some(locator) = provider_thread_ref(object)
        {
            self.root_locator = Some(locator);
        }
        Ok(())
    }

    pub(super) fn admit_pending(
        &mut self,
        value: &Value,
        provider_sequence: u64,
    ) -> Option<PendingRecord> {
        let remaining = MAX_PENDING_BYTES - self.pending_bytes;
        let mut output = PendingJson {
            bytes: Vec::new(),
            limit: remaining.checked_sub(PENDING_RECORD_OVERHEAD)? / 2,
        };
        // Serialization of a Value can only fail here if the writer refuses bytes.
        serde_json::to_writer(&mut output, value).ok()?;
        let record = PendingRecord {
            json: output.bytes.into_boxed_slice(),
            provider_sequence,
            timestamp: self.event_timestamp,
        };
        self.pending_bytes += record.bytes();
        Some(record)
    }

    pub(super) fn pending_overflow(&mut self) -> Vec<HarnessEventDraftV1> {
        if std::mem::replace(&mut self.pending_overflow_warned, true) {
            return Vec::new();
        }
        vec![self.lineage_warning(
            format!("Claude's unresolved thread buffer reached its {MAX_PENDING_BYTES}-byte budget; fallback root identity or incomplete child transcripts may result"),
            "claude_pending_buffer_overflow",
        )]
    }

    pub(super) fn flush_root_records(
        &mut self,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        let records = std::mem::take(&mut self.pending_root_records);
        self.decode_pending(records)
    }

    pub(super) fn agent_is_resolvable(&self, spawn: Option<&ToolCallId>) -> bool {
        self.root_declared && spawn.is_some_and(|id| self.spawn_tools.contains_key(id))
    }

    pub(super) fn flush_resolvable_agents(
        &mut self,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        let mut drafts = Vec::new();
        loop {
            let mut ready = self
                .pending_agents
                .iter()
                .filter(|(_, agent)| self.agent_is_resolvable(agent.spawn.as_ref()))
                .map(|(id, agent)| {
                    (
                        agent.records.first().map(|record| record.provider_sequence),
                        id.clone(),
                    )
                })
                .collect::<Vec<_>>();
            if ready.is_empty() {
                break;
            }
            ready.sort_unstable();
            for (_, agent_id) in ready {
                let result = self.flush_agent(&agent_id);
                self.pending_agents.remove(&agent_id);
                drafts.extend(result?);
            }
        }
        Ok(drafts)
    }

    pub(super) fn flush_agent(
        &mut self,
        agent_id: &str,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        let Some(agent) = self.pending_agents.get_mut(agent_id) else {
            return Ok(Vec::new());
        };
        let records = std::mem::take(&mut agent.records);
        self.decode_pending(records)
    }

    fn decode_pending(
        &mut self,
        mut records: Vec<PendingRecord>,
    ) -> Result<Vec<HarnessEventDraftV1>, ClaudeDecodeError> {
        self.pending_bytes -= records.iter().map(PendingRecord::bytes).sum::<usize>();
        records.sort_by_key(|record| record.provider_sequence);
        let timestamp = self.event_timestamp;
        let result = records
            .into_iter()
            .try_fold(Vec::new(), |mut drafts, record| {
                self.event_timestamp = record.timestamp;
                let value = serde_json::from_slice(&record.json)
                    .map_err(|error| ClaudeDecodeError::Malformed(error.to_string()))?;
                drafts.extend(self.decode_canonical_value(value, record.provider_sequence)?);
                Ok(drafts)
            });
        self.event_timestamp = timestamp;
        result
    }

    /// Source position and timestamp of the newest record still waiting for its
    /// thread, so replay can report it where it occurred.
    pub fn last_unresolved_record(&self) -> Option<(u64, Option<DateTime<Utc>>)> {
        self.pending_agents
            .values()
            .flat_map(|agent| &agent.records)
            .chain(&self.pending_root_records)
            .map(|record| (record.provider_sequence, record.timestamp))
            .max_by_key(|(sequence, _)| *sequence)
    }

    pub fn unresolved_agent_diagnostics(&mut self) -> Vec<HarnessEventDraftV1> {
        let agents = std::mem::take(&mut self.pending_agents);
        let mut count = 0;
        for record in agents.into_values().flat_map(|agent| agent.records) {
            self.pending_bytes -= record.bytes();
            count += 1;
        }
        if count == 0 || self.pending_overflow_warned {
            return Vec::new();
        }
        vec![self.lineage_warning(
            format!("{count} Claude agent record(s) could not be assigned to a spawn tool call"),
            "claude_unresolved_agent",
        )]
    }

    pub fn unresolved_diagnostics(&mut self) -> Vec<HarnessEventDraftV1> {
        let records = std::mem::take(&mut self.pending_root_records);
        self.pending_bytes -= records.iter().map(PendingRecord::bytes).sum::<usize>();
        let mut drafts = Vec::new();
        if !records.is_empty() && !self.pending_overflow_warned {
            drafts.push(self.lineage_warning(
                format!(
                    "{} Claude root record(s) could not be assigned a provider locator",
                    records.len()
                ),
                "claude_unresolved_root_locator",
            ));
        }
        drafts.extend(self.unresolved_agent_diagnostics());
        drafts
    }

    fn lineage_warning(&self, message: String, code: &str) -> HarnessEventDraftV1 {
        self.draft(
            super::DraftTarget {
                stream_id: &self.context.root_stream_id,
                thread_id: &self.context.root_thread_id,
                parent: None,
            },
            UpdateSemantics::Snapshot,
            HarnessEventPayloadV1::Warning(DiagnosticEvent {
                message,
                code: Some(code.into()),
            }),
        )
    }

    pub(super) fn resolve_thread(
        &mut self,
        object: &Map<String, Value>,
        agent_id: Option<&str>,
    ) -> (ThreadId, super::StreamId, Option<ThreadDeclared>) {
        let Some(agent_id) = agent_id else {
            return (
                self.context.root_thread_id.clone(),
                self.context.root_stream_id.clone(),
                None,
            );
        };
        let thread_id = ThreadId::new(agent_id);
        let stream_id = super::StreamId::new(format!(
            "{}/agent/{agent_id}",
            self.context.root_stream_id.as_str()
        ));
        if !self.declared_threads.insert(thread_id.clone()) {
            return (thread_id, stream_id, None);
        }
        let Some(agent) = self.pending_agents.get(agent_id) else {
            return (thread_id, stream_id, None);
        };
        let Some(spawn) = agent
            .spawn
            .as_ref()
            .and_then(|spawn_id| self.spawn_tools.get(spawn_id))
        else {
            return (thread_id, stream_id, None);
        };
        let parent_thread_id = spawn.parent_thread_id.clone();
        let metadata = if spawn.metadata != AgentMetadata::default() {
            Some(spawn.metadata.clone())
        } else {
            Some(agent_metadata(object)).filter(|metadata| metadata != &AgentMetadata::default())
        };
        (
            thread_id.clone(),
            stream_id,
            Some(ThreadDeclared {
                thread_id,
                parent_thread_id: Some(parent_thread_id),
                kind: ThreadKind::Subagent,
                caused_by_tool_call_id: Some(spawn.tool_call_id.clone()),
                provider_thread_ref: Some(agent.locator.clone().unwrap_or_else(|| {
                    ProviderThreadRef::new(format!("claude://agent/{agent_id}"))
                })),
                agent_metadata: metadata,
            }),
        )
    }
}
