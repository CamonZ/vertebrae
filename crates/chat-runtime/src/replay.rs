use super::{LocalChatAnnotationStore, LocalChatHarnessKind};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use vertebrae_core::session::{
    HarnessError, HarnessEventPayloadV1, ProviderResumeId, StreamId, TranscriptReplayPage,
    TranscriptReplayPageRequest, TranscriptReplayRequest, TurnInputProvenance,
};
use vertebrae_core::StepHarness;
use vertebrae_harness::{HarnessFactoryConfig, HarnessRuntimeFactory};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LoadLocalChatSessionReplayInput {
    pub session_id: String,
    pub harness: LocalChatHarnessKind,
    pub provider_resume_id: Option<String>,
    pub project_path: Option<String>,
    pub created_at: Option<String>,
    /// Opaque cursor returned by the previous (newer) replay page.
    pub cursor: Option<String>,
    /// Requested normalized event count; the harness applies a safe maximum.
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LoadLocalChatSessionReplayOutput {
    /// Each entry is one serialized, normalized HarnessEventV1 JSON object.
    pub events: Vec<String>,
    pub cache_key: Option<String>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

/// A provider-owned child conversation available in the Chat Sessions panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatChildSession {
    pub provider_resume_id: String,
    pub spawn_tool_call_id: Option<String>,
    pub label: String,
    pub is_active: Option<bool>,
}

impl LoadLocalChatSessionReplayInput {
    fn replay_request(&self) -> Option<(StepHarness, TranscriptReplayRequest)> {
        let resume_id = self
            .provider_resume_id
            .as_ref()
            .filter(|id| !id.trim().is_empty())?;
        let harness = match self.harness {
            LocalChatHarnessKind::Claude => StepHarness::Claude,
            LocalChatHarnessKind::Codex => StepHarness::Codex,
            LocalChatHarnessKind::Acp => return None,
        };
        let request = TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new(resume_id.clone()),
            stream_id: StreamId::new(format!("local-replay/{}", self.session_id)),
            project_path: self.project_path.as_ref().map(PathBuf::from),
            created_at: self.created_at.clone(),
        };
        Some((harness, request))
    }
}

pub async fn discover(
    input: LoadLocalChatSessionReplayInput,
) -> Result<Vec<LocalChatChildSession>, String> {
    let Some((harness, request)) = input.replay_request() else {
        return Ok(Vec::new());
    };
    tokio::task::spawn_blocking(move || {
        HarnessRuntimeFactory::new(HarnessFactoryConfig::default())
            .discover_child_sessions(harness, &request)
            .map(|children| {
                children
                    .into_iter()
                    .map(|child| LocalChatChildSession {
                        provider_resume_id: child.provider_resume_id.to_string(),
                        spawn_tool_call_id: child.spawn_tool_call_id.map(|id| id.to_string()),
                        label: child.label,
                        is_active: child.is_active,
                    })
                    .collect()
            })
    })
    .await
    .map_err(|error| format!("Failed to join child-session discovery: {error}"))?
    .map_err(|error| format!("Failed to discover child sessions: {error}"))
}

pub async fn load(
    annotation_store: &LocalChatAnnotationStore,
    input: LoadLocalChatSessionReplayInput,
) -> Result<LoadLocalChatSessionReplayOutput, String> {
    let Some((harness, request)) = input.replay_request() else {
        return Ok(LoadLocalChatSessionReplayOutput::default());
    };
    let session_id = input.session_id;
    let page_request = TranscriptReplayPageRequest {
        cursor: input.cursor,
        limit: input.limit.map(|limit| limit as usize),
    };
    let store = annotation_store.clone();

    let replay = tokio::task::spawn_blocking(move || {
        let page = replay_page(harness, &request, &page_request, &store, &session_id)?;
        if let Some(page) = page.as_ref().filter(|_| harness == StepHarness::Claude) {
            record_replay_inputs(page, &session_id);
        }
        Ok::<_, HarnessError>(page)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;
    let Some(page) = replay else {
        return Ok(LoadLocalChatSessionReplayOutput::default());
    };

    let events = page
        .events
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;

    Ok(LoadLocalChatSessionReplayOutput {
        events,
        cache_key: Some(page.cache_key),
        next_cursor: page.next_cursor,
        has_more: page.has_more,
    })
}

fn record_replay_inputs(page: &TranscriptReplayPage, session_id: &str) {
    for event in &page.events {
        let HarnessEventPayloadV1::TurnInput(input) = &event.payload else {
            continue;
        };
        if input.provenance != TurnInputProvenance::Human {
            continue;
        }

        let correlation = &event.correlation;
        crate::telemetry::record_message_received(
            "persisted_jsonl",
            correlation
                .session_id
                .as_ref()
                .map_or(session_id, |id| id.as_str()),
            input.thread_id.as_str(),
            correlation.turn_id.as_ref().map(|id| id.as_str()),
            event.provider_sequence.or(Some(event.sequence)),
            Some(&event.timestamp.to_rfc3339()),
            &input.content,
        );
    }
}

fn replay_page(
    harness: StepHarness,
    request: &TranscriptReplayRequest,
    page_request: &TranscriptReplayPageRequest,
    store: &LocalChatAnnotationStore,
    capture_session: &str,
) -> Result<Option<TranscriptReplayPage>, HarnessError> {
    use crate::file_history::{LegacyReplayCache, ReplayCaptureIndex};
    static LEGACY_REPLAY: std::sync::LazyLock<LegacyReplayCache> =
        std::sync::LazyLock::new(LegacyReplayCache::default);

    let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig::default());
    let Some(mut page) = factory.replay_transcript_page(harness, request, page_request)? else {
        return Ok(None);
    };
    if page.events.is_empty() {
        return Ok(Some(page));
    }
    for event in &mut page.events {
        if let HarnessEventPayloadV1::TurnInput(input) = &mut event.payload {
            input.content = crate::review::as_written(&input.content).to_owned();
        }
    }

    let captures = match store.load(capture_session) {
        Ok(entries) => entries,
        Err(error) => {
            log::warn!("[CHAT_HISTORY] could not load replay captures: {error}");
            Vec::new()
        }
    };
    let captures = ReplayCaptureIndex::new(&captures);

    let legacy = LEGACY_REPLAY.get_or_build(&page.cache_key, &captures, || {
        match factory.replay_transcript(harness, request) {
            Ok(Some(transcript)) if transcript.cache_key() == page.cache_key => {
                Some(captures.legacy_replies(request, &transcript.events))
            }
            Ok(_) => None,
            Err(error) => {
                log::warn!("[CHAT_HISTORY] legacy replay context unavailable: {error}");
                None
            }
        }
    });
    captures.attach(request, &mut page.events, legacy.as_deref());
    Ok(Some(page))
}

/// Only original provider correlation is evidence. In particular, do not use
/// replay_page's legacy timestamp-based file-history associations here.
pub(crate) async fn completed_turn(
    conversation: crate::store::ConversationRecord,
    turn_id: String,
) -> bool {
    use vertebrae_core::session::CompletionStatus;
    let harness = match conversation.harness.as_str() {
        "claude" => LocalChatHarnessKind::Claude,
        "codex" => LocalChatHarnessKind::Codex,
        _ => return false,
    };
    let input = LoadLocalChatSessionReplayInput {
        session_id: conversation.id,
        harness,
        provider_resume_id: conversation.provider_resume_id,
        project_path: conversation.project_path.or(conversation.working_dir),
        created_at: Some(conversation.created_at),
        cursor: None,
        limit: None,
    };
    let Some((kind, request)) = input.replay_request() else {
        return false;
    };
    tokio::task::spawn_blocking(move || {
        let factory = HarnessRuntimeFactory::new(HarnessFactoryConfig::default());
        let page = TranscriptReplayPageRequest {
            cursor: None,
            limit: None,
        };
        let Ok(Some(page)) = factory.replay_transcript_page(kind, &request, &page) else {
            return false;
        };
        page.events.iter().any(|event| {
            event.stream_id == request.stream_id
                && event.correlation.parent_tool_call_id.is_none()
                && event
                    .correlation
                    .turn_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == turn_id)
                && matches!(&event.payload, HarnessEventPayloadV1::TurnFinished(outcome)
                    if outcome.status == CompletionStatus::Completed && outcome.error.is_none())
        })
    })
    .await
    .unwrap_or(false)
}
