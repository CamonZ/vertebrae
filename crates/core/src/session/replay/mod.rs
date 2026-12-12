mod cursor;

use super::{HarnessEventDraftV1, HarnessEventV1, ProviderResumeId, StreamId};
pub use cursor::*;
use std::{collections::HashMap, path::PathBuf};
use uuid::Uuid;

pub const DEFAULT_TRANSCRIPT_REPLAY_PAGE_SIZE: usize = 200;

pub const MAX_TRANSCRIPT_REPLAY_PAGE_SIZE: usize = 1_000;

/// Provider-neutral inputs needed to locate one durable provider transcript.
///
/// The adapter owns the meaning of `project_path` and `created_at`; they are
/// deliberately opaque to the shared contract so provider-specific directory
/// layouts do not leak into surfaces or the reducer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptReplayRequest {
    pub provider_resume_id: ProviderResumeId,
    pub stream_id: StreamId,
    pub project_path: Option<PathBuf>,
    pub created_at: Option<String>,
}

/// One directly spawned conversation, discovered by its provider adapter.
/// Activity is provider-reported; `None` means no lifecycle evidence is available.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TranscriptChildSession {
    pub provider_resume_id: ProviderResumeId,
    pub spawn_tool_call_id: Option<crate::session::ToolCallId>,
    pub label: String,
    pub is_active: Option<bool>,
}

/// Provider-neutral page request for a durable transcript replay.
///
/// `cursor` is opaque outside the harness boundary. Omitting it requests the
/// newest page. A returned cursor requests the page immediately preceding the
/// current one. Events within every page remain in chronological order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptReplayPageRequest {
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptReplayPage {
    /// Opaque identity for the provider transcript revision used by this page.
    pub cache_key: String,
    pub events: Vec<HarnessEventV1>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

/// One bounded cold tail read of provider records, in provider-decoded draft
/// form. Providers implement the decode step; the driver below owns paging.
pub struct TailReadOutcome {
    /// Normalized drafts from the bounded tail, in order.
    pub drafts: Vec<HarnessEventDraftV1>,
    /// True when the transcript has records before the read window.
    pub older_records_exist: bool,
    /// Bytes actually read from the transcript, for bounded-read assertions.
    pub bytes_read: usize,
}

/// Assign replay-only deterministic IDs and source-position ordering.
/// Provider sequence is the durable JSONL byte position, and the low bits
/// distinguish multiple normalized events emitted from the same record.
pub fn sequence_replay_drafts(
    projection_key: &str,
    drafts: impl IntoIterator<Item = HarnessEventDraftV1>,
) -> Vec<HarnessEventV1> {
    let mut occurrences = HashMap::<u64, u64>::new();
    drafts
        .into_iter()
        .map(|draft| {
            let source = draft.provider_sequence.unwrap_or_default();
            let occurrence = occurrences.entry(source).or_default();
            *occurrence = occurrence.saturating_add(1);
            let sequence = source.saturating_mul(65_536).saturating_add(*occurrence);
            let event_id = crate::session::EventId::new(format!(
                "replay-{}",
                Uuid::new_v5(
                    &Uuid::NAMESPACE_OID,
                    format!("{projection_key}:{sequence}").as_bytes(),
                )
            ));
            HarnessEventV1 {
                event_id,
                stream_id: draft.stream_id,
                sequence,
                correlation: draft.correlation,
                timestamp: draft.timestamp,
                semantics: draft.semantics,
                provider_sequence: draft.provider_sequence,
                payload: draft.payload,
            }
        })
        .collect()
}
