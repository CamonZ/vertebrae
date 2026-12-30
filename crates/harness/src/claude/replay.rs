use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use crate::runtime::{
    MAX_TAIL_READ_BYTES, TranscriptReplay, TranscriptReplayCache, TranscriptReplayCacheKey,
    TranscriptRevision, TranscriptTailLines, load_transcript_page, record_timestamp, safe_filename,
    tail_read_budget, validated_file,
};
use serde_json::Value;
use vertebrae_core::session::{
    DEFAULT_TRANSCRIPT_REPLAY_PAGE_SIZE, HarnessError, HarnessEventDraftV1, HarnessEventPayloadV1,
    MAX_TRANSCRIPT_REPLAY_PAGE_SIZE, ProviderThreadRef, SessionId, TailReadOutcome,
    TranscriptReplayPage, TranscriptReplayPageRequest, TranscriptReplayRequest, TurnStarted,
    sequence_replay_drafts,
};

use crate::claude::{ClaudeDecodeContext, ClaudeStreamDecoder};

mod tail_context;
use tail_context::{TailContext, TailRecord};

/// Reader for Claude Code's durable project JSONL transcripts.
///
/// `home_dir` is injectable so callers and tests can use a specific Claude
/// home. When omitted, the adapter follows the current process' `HOME`.
#[derive(Debug, Clone, Default)]
pub(crate) struct ClaudeTranscriptReplay {
    pub home_dir: Option<PathBuf>,
}

pub(crate) fn discovery_paths() -> &'static crate::runtime::TranscriptDiscoveryPaths {
    static PATHS: OnceLock<crate::runtime::TranscriptDiscoveryPaths> = OnceLock::new();
    PATHS.get_or_init(Default::default)
}

impl ClaudeTranscriptReplay {
    pub fn new(home_dir: Option<PathBuf>) -> Self {
        Self { home_dir }
    }

    pub fn replay(
        &self,
        request: &TranscriptReplayRequest,
    ) -> Result<Option<TranscriptReplay>, HarnessError> {
        let Some(path) = self.discover(request)? else {
            return Ok(None);
        };
        let revision = TranscriptRevision::capture(&path)?;
        let projection_key = claude_projection_key(request);
        let replay = claude_replay_cache().get_or_try_insert_with(
            &path,
            &revision,
            &projection_key,
            || self.normalize(path.clone(), revision.clone(), request),
        )?;
        revision.verify(&path)?;
        Ok(Some(std::sync::Arc::unwrap_or_clone(replay)))
    }

    pub fn replay_page(
        &self,
        request: &TranscriptReplayRequest,
        page: &TranscriptReplayPageRequest,
    ) -> Result<Option<TranscriptReplayPage>, HarnessError> {
        let Some(path) = self.discover(request)? else {
            return Ok(None);
        };
        let revision = TranscriptRevision::capture(&path)?;
        let projection_key = claude_projection_key(request);
        let normalized_path = path.clone();
        let normalized_revision = revision.clone();
        load_transcript_page(
            page,
            claude_replay_cache(),
            TranscriptReplayCacheKey {
                transcript_path: path,
                revision,
                projection_key,
            },
            || self.read_tail(request, page.limit),
            || self.normalize(normalized_path, normalized_revision, request),
        )
    }

    fn normalize(
        &self,
        path: PathBuf,
        revision: TranscriptRevision,
        request: &TranscriptReplayRequest,
    ) -> Result<TranscriptReplay, HarnessError> {
        let drafts = self.read_drafts(&path, request)?;
        revision.verify(&path)?;
        let projection_key = claude_projection_key(request);
        Ok(TranscriptReplay {
            transcript_path: path,
            revision,
            projection_key: projection_key.clone(),
            events: sequence_replay_drafts(&projection_key, drafts),
        })
    }

    pub fn discover(
        &self,
        request: &TranscriptReplayRequest,
    ) -> Result<Option<PathBuf>, HarnessError> {
        let root = self.provider_root()?;
        discovery_paths().find(&root, request.provider_resume_id.as_str(), || {
            self.discover_uncached(request)
        })
    }

    fn discover_uncached(
        &self,
        request: &TranscriptReplayRequest,
    ) -> Result<Option<PathBuf>, HarnessError> {
        let root = self.provider_root()?;
        let projects = root.join("projects");
        if !projects.is_dir() || !safe_filename(request.provider_resume_id.as_str()) {
            return Ok(None);
        }

        if let Some(project_path) = request.project_path.as_deref() {
            let candidate = projects
                .join(claude_project_dir_name(project_path))
                .join(format!("{}.jsonl", request.provider_resume_id));
            if let Some(path) = validated_file(&projects, &candidate) {
                return Ok(Some(path));
            }
        }

        static DIRECTORY: OnceLock<crate::runtime::TranscriptDirectorySnapshot> = OnceLock::new();
        DIRECTORY
            .get_or_init(Default::default)
            .find(&projects, |path| {
                path.extension().is_some_and(|ext| ext == "jsonl")
                    && path.file_stem().and_then(|stem| stem.to_str())
                        == Some(request.provider_resume_id.as_str())
            })
    }

    pub(crate) fn provider_root(&self) -> Result<PathBuf, HarnessError> {
        let home = self
            .home_dir
            .clone()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .ok_or_else(|| {
                HarnessError::Unavailable("could not determine the Claude home directory".into())
            })?;
        Ok(home.join(".claude"))
    }

    fn read_drafts(
        &self,
        path: &Path,
        request: &TranscriptReplayRequest,
    ) -> Result<Vec<HarnessEventDraftV1>, HarnessError> {
        let file = File::open(path).map_err(|error| {
            HarnessError::Operation(format!(
                "failed to open Claude transcript {}: {error}",
                path.display()
            ))
        })?;
        let mut decoder = new_replay_decoder(path, request, false)?;
        let mut reader = BufReader::new(file);
        let mut drafts = Vec::new();
        let mut offset = 0_u64;
        let mut bytes = Vec::new();

        loop {
            bytes.clear();
            let read = reader.read_until(b'\n', &mut bytes).map_err(|error| {
                HarnessError::Operation(format!(
                    "failed to read Claude transcript {} at byte {offset}: {error}",
                    path.display()
                ))
            })?;
            if read == 0 {
                break;
            }
            #[cfg(test)]
            mixed_tests::count_work(read, 1);
            let source = offset.saturating_add(1);
            offset = offset.saturating_add(read as u64);
            let line = String::from_utf8_lossy(&bytes);
            if line.trim().is_empty() {
                continue;
            }
            let Some(value) =
                parse_replay_line(path, request, &line, source, bytes.ends_with(b"\n"))?
            else {
                break;
            };
            decode_claude_line(
                &mut decoder,
                selected_session_record(value, request),
                source,
                &mut drafts,
            );
        }
        push_unresolved_diagnostics(&mut decoder, &mut drafts);
        Ok(drafts)
    }

    /// Read the newest records that decode as they would in a full replay.
    ///
    /// A tail without a visible message is read once more at the largest
    /// budget. If that has none either, the empty outcome defers to full
    /// normalization.
    fn read_tail(
        &self,
        request: &TranscriptReplayRequest,
        limit: Option<usize>,
    ) -> Result<TailReadOutcome, HarnessError> {
        let mut outcome = TailReadOutcome {
            drafts: Vec::new(),
            older_records_exist: false,
            bytes_read: 0,
        };
        let Some(path) = self.discover(request)? else {
            return Ok(outcome);
        };
        let page_size = limit
            .unwrap_or(DEFAULT_TRANSCRIPT_REPLAY_PAGE_SIZE)
            .clamp(1, MAX_TRANSCRIPT_REPLAY_PAGE_SIZE);
        let mut budget = tail_read_budget(limit.unwrap_or_default());
        loop {
            let tail = TranscriptTailLines::read(&path, budget, "Claude")?;
            #[cfg(test)]
            mixed_tests::count_work(tail.bytes_read, 0);
            outcome.bytes_read += tail.bytes_read;
            outcome.older_records_exist = tail.older_records_exist;
            let drafts = decode_tail(&path, request, &tail)?;
            if !tail.older_records_exist || fills_first_page(&drafts, page_size) {
                outcome.drafts = drafts;
                return Ok(outcome);
            }
            if budget >= MAX_TAIL_READ_BYTES {
                return Ok(outcome);
            }
            budget = MAX_TAIL_READ_BYTES;
        }
    }
}

/// Whether a bounded tail is worth showing: its newest page has a message, or
/// is full and so matches what a full replay would return.
fn fills_first_page(drafts: &[HarnessEventDraftV1], page_size: usize) -> bool {
    drafts.len() >= page_size
        || drafts.iter().any(|draft| {
            matches!(
                draft.payload,
                HarnessEventPayloadV1::Text(_) | HarnessEventPayloadV1::TurnInput(_)
            )
        })
}

/// Decode a bounded tail, keeping only the drafts after its last record that
/// depends on something before the window.
fn decode_tail(
    path: &Path,
    request: &TranscriptReplayRequest,
    tail: &TranscriptTailLines,
) -> Result<Vec<HarnessEventDraftV1>, HarnessError> {
    let mut decoder = new_replay_decoder(path, request, tail.older_records_exist)?;
    let mut context = tail.older_records_exist.then(TailContext::default);
    let mut drafts = Vec::new();
    let mut first_safe = 0;
    for (source, line) in &tail.lines {
        if line.trim().is_empty() {
            continue;
        }
        #[cfg(test)]
        mixed_tests::count_work(0, 1);
        let Some(value) = parse_replay_line(path, request, line, *source, line.ends_with('\n'))?
        else {
            break;
        };
        let value = selected_session_record(value, request);
        let record = context
            .as_mut()
            .map_or(TailRecord::SelfContained, |context| {
                context.observe(&value, human_input_text(&value).is_some())
            });
        if record == TailRecord::NeedsWholeTranscript {
            return Ok(Vec::new());
        }
        decode_claude_line(&mut decoder, value, *source, &mut drafts);
        if record == TailRecord::NeedsEarlierRecords {
            first_safe = drafts.len();
        }
    }
    if context.is_none() {
        push_unresolved_diagnostics(&mut decoder, &mut drafts);
    }
    Ok(drafts.split_off(first_safe))
}

/// Report unresolved records where the newest of them occurred. A bounded tail
/// that starts later can then omit the report without losing an event.
fn push_unresolved_diagnostics(
    decoder: &mut ClaudeStreamDecoder,
    drafts: &mut Vec<HarnessEventDraftV1>,
) {
    let Some((source, timestamp)) = decoder.last_unresolved_record() else {
        return;
    };
    let index = drafts
        .iter()
        .rposition(|draft| draft.provider_sequence.is_some_and(|at| at <= source))
        .map_or(0, |index| index + 1);
    let diagnostics = decoder
        .unresolved_diagnostics()
        .into_iter()
        .map(|mut draft| {
            draft.provider_sequence = Some(source);
            draft.timestamp = timestamp.unwrap_or(draft.timestamp);
            draft
        });
    drafts.splice(index..index, diagnostics);
}

fn new_replay_decoder(
    path: &Path,
    request: &TranscriptReplayRequest,
    bounded_tail: bool,
) -> Result<ClaudeStreamDecoder, HarnessError> {
    let mut decoder = ClaudeStreamDecoder::new(ClaudeDecodeContext::interactive(
        SessionId::new(request.provider_resume_id.as_str()),
        request.stream_id.clone(),
    ));
    decoder.context_mut().provider_resume_id = Some(request.provider_resume_id.clone());
    let locator = ProviderThreadRef::new(path.to_string_lossy());
    decoder
        .resolve_root_locator(locator.clone())
        .map_err(|error| HarnessError::Operation(error.to_string()))?;
    if bounded_tail {
        decoder.prepare_bounded_replay_tail(locator);
    }
    Ok(decoder)
}

fn parse_replay_line(
    path: &Path,
    request: &TranscriptReplayRequest,
    line: &str,
    source: u64,
    terminated: bool,
) -> Result<Option<Value>, HarnessError> {
    match serde_json::from_str::<Value>(line) {
        Ok(value) => Ok(Some(value)),
        Err(_) if request.provider_resume_id.as_str().starts_with("agent-") && !terminated => {
            log::warn!(
                "ignoring truncated Claude child transcript record {} at byte {}",
                path.display(),
                source - 1
            );
            Ok(None)
        }
        Err(error) => Err(HarnessError::Operation(format!(
            "malformed Claude transcript {} at byte {}: {error}",
            path.display(),
            source - 1
        ))),
    }
}

/// Decode one Claude record into drafts: the shared decoder owns tools, tool
/// results, and child-thread lineage; replay re-inserts the human input before
/// the provider's echoed `user` record to preserve live-runtime order.
fn decode_claude_line(
    decoder: &mut ClaudeStreamDecoder,
    value: Value,
    source: u64,
    drafts: &mut Vec<HarnessEventDraftV1>,
) {
    let timestamp = record_timestamp(&value);
    let replay_user_text = human_input_text(&value);
    let steered = value.get("type").and_then(Value::as_str) == Some("attachment");
    let user_id = value
        .pointer(if steered {
            "/attachment/source_uuid"
        } else {
            "/uuid"
        })
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut line_drafts = decoder
        .decode_value_at_sequence(value, timestamp, source)
        .unwrap_or_default();
    // Durable turns are delimited by their boundary events. An ID opened by a
    // task notification would otherwise label every later turn as well.
    decoder.context_mut().turn_id = None;
    if let Some(text) = replay_user_text {
        let mut input = decoder.replay_user_input_draft(text, timestamp);
        input.correlation.item_id =
            user_id.map(|id| vertebrae_core::session::ItemId::new(format!("steer:{id}")));
        // The durable human input is a boundary even when Claude's JSONL
        // has no corresponding result record or normalized turn ID. One that
        // Claude took up within a turn is not: that turn goes on.
        if !steered {
            drafts.push(HarnessEventDraftV1 {
                payload: HarnessEventPayloadV1::TurnStarted(TurnStarted {
                    input_summary: None,
                }),
                ..input.clone()
            });
        }
        drafts.push(input);
    }
    for draft in &mut line_drafts {
        if let HarnessEventPayloadV1::TurnFinished(outcome) = &mut draft.payload
            && outcome
                .result_text
                .as_deref()
                .is_some_and(|result| result_repeats_reply(drafts, &draft.stream_id, result))
        {
            outcome.result_text = None;
        }
    }
    let context = decoder.context();
    drafts.extend(line_drafts.into_iter().map(|mut draft| {
        // Persisted project JSONL often omits the live system/init record.
        // The adapter has already selected the root thread by transcript ID.
        let correlation = &mut draft.correlation;
        correlation.turn_id = None;
        if draft.stream_id == context.root_stream_id && correlation.parent_tool_call_id.is_none() {
            if correlation.session_id.is_none() {
                correlation.session_id.clone_from(&context.session_id);
            }
            if correlation.provider_resume_id.is_none() {
                correlation
                    .provider_resume_id
                    .clone_from(&context.provider_resume_id);
            }
            correlation
                .thread_id
                .get_or_insert_with(|| context.root_thread_id.clone());
        }
        draft
    }));
}

fn result_repeats_reply(
    drafts: &[HarnessEventDraftV1],
    stream: &vertebrae_core::session::StreamId,
    result: &str,
) -> bool {
    let mut repeated = false;
    for draft in drafts
        .iter()
        .rev()
        .filter(|draft| &draft.stream_id == stream)
    {
        if matches!(draft.payload, HarnessEventPayloadV1::TurnStarted(_)) {
            return repeated;
        }
        if matches!(draft.payload, HarnessEventPayloadV1::TurnFinished(_)) {
            return false;
        }
        if let HarnessEventPayloadV1::Text(text) = &draft.payload {
            repeated |= text.text.trim() == result.trim();
        }
    }
    false
}

// A standalone child transcript carries its parent's sessionId and its own
// agentId. Within this selected conversation it is the root, not an unresolved
// child of a spawn that lives in another file. Provider tool IDs stay intact.
fn selected_session_record(mut value: Value, request: &TranscriptReplayRequest) -> Value {
    if let Some(agent_id) = request.provider_resume_id.as_str().strip_prefix("agent-")
        && let Some(object) = value.as_object_mut()
        && object
            .get("agentId")
            .or_else(|| object.get("agent_id"))
            .and_then(Value::as_str)
            == Some(agent_id)
    {
        object.remove("agentId");
        object.remove("agent_id");
        object.remove("parent_tool_use_id");
        object.insert(
            "session_id".into(),
            Value::String(request.provider_resume_id.to_string()),
        );
    }
    value
}

const NORMALIZED_REPLAY_CACHE_CAPACITY: usize = 8;

fn claude_replay_cache() -> &'static TranscriptReplayCache {
    static CACHE: OnceLock<TranscriptReplayCache> = OnceLock::new();
    CACHE.get_or_init(|| TranscriptReplayCache::new(NORMALIZED_REPLAY_CACHE_CAPACITY))
}

fn claude_projection_key(request: &TranscriptReplayRequest) -> String {
    format!(
        "claude-v7:resume={:?}:stream={:?}:project={:?}:created={:?}",
        request.provider_resume_id.as_str(),
        request.stream_id.as_str(),
        request.project_path,
        request.created_at
    )
}

/// Text of a record that replay presents as a human turn.
fn human_input_text(value: &Value) -> Option<String> {
    let flag = |key| value.get(key).and_then(Value::as_bool) == Some(true);
    let kind = value.get("type").and_then(Value::as_str);
    let human = matches!(kind, Some("user" | "attachment"))
        && value.get("agentId").is_none()
        && value.get("agent_id").is_none()
        && value.get("parent_tool_use_id").is_none()
        && !flag("isSidechain")
        && !flag("isMeta")
        && !flag("isCompactSummary");
    if !human {
        return None;
    }
    if kind == Some("attachment") {
        steered_text(&value["attachment"])
    } else {
        user_text(value)
    }
}

/// Input Claude took up in the middle of a turn. It queues task notifications
/// and messages from other agents the same way, which nobody typed.
fn steered_text(attachment: &Value) -> Option<String> {
    let typed = attachment["type"] == "queued_command"
        && attachment["commandMode"] == "prompt"
        && attachment["isMeta"] != true
        && matches!(attachment["origin"]["kind"].as_str(), None | Some("human"));
    typed.then(|| content_text(&attachment["prompt"])).flatten()
}

fn user_text(value: &Value) -> Option<String> {
    content_text(value.pointer("/message/content")?)
}

fn content_text(content: &Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return (!text.trim().is_empty()).then(|| text.to_owned());
    }
    let text = content
        .as_array()?
        .iter()
        .filter_map(|item| {
            let item = item.as_object()?;
            (item.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| item.get("text").and_then(Value::as_str))
                .flatten()
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

fn claude_project_dir_name(project_path: &Path) -> String {
    project_path
        .to_string_lossy()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
mod mixed_tests;

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::DateTime;
    use tempfile::tempdir;
    use vertebrae_core::session::{
        CompactionState, HarnessEventPayloadV1, HarnessEventV1, HarnessProjection,
        ProviderResumeId, StreamId, ToolCallId, ToolStatus, TranscriptReplayRequest,
        UpdateSemantics,
    };

    use super::*;

    #[test]
    fn replay_filters_non_root_user_records_and_suppresses_only_repeated_results() {
        use serde_json::json;

        let mut decoder = ClaudeStreamDecoder::new(ClaudeDecodeContext::interactive(
            SessionId::new("session"),
            StreamId::new("replay"),
        ));
        let mut drafts = Vec::new();
        let records = [
            json!({"type":"user", "message":{"content":"root prompt"}}),
            json!({"type":"user", "agentId":"agent", "message":{"content":"agent prompt"}}),
            json!({"type":"user", "agent_id":"agent", "message":{"content":"agent prompt"}}),
            json!({"type":"user", "isSidechain":true, "message":{"content":"sidechain prompt"}}),
            json!({"type":"user", "parent_tool_use_id":"tool", "message":{"content":"tool prompt"}}),
            json!({"type":"assistant", "message":{"id":"reply","content":[{"type":"text","text":"answer"}]}}),
            json!({"type":"result", "result":"answer", "duration_ms":25}),
            json!({"type":"user", "message":{"content":"next prompt"}}),
            json!({"type":"result", "result":"answer"}),
        ];
        for (index, record) in records.into_iter().enumerate() {
            decode_claude_line(&mut decoder, record, index as u64 + 1, &mut drafts);
        }
        let prompts: Vec<_> = drafts
            .iter()
            .filter_map(|draft| match &draft.payload {
                HarnessEventPayloadV1::TurnInput(input) => Some(input.content.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(prompts, ["root prompt", "next prompt"]);
        assert_eq!(
            drafts
                .iter()
                .filter(|draft| matches!(draft.payload, HarnessEventPayloadV1::TurnStarted(_)))
                .count(),
            2
        );
        let results: Vec<_> = drafts
            .iter()
            .filter_map(|draft| match &draft.payload {
                HarnessEventPayloadV1::TurnFinished(result) => Some(result),
                _ => None,
            })
            .collect();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].result_text, None);
        assert_eq!(results[0].metrics.duration_ms, Some(25));
        assert_eq!(results[1].result_text.as_deref(), Some("answer"));
    }

    #[test]
    fn replay_places_steering_where_claude_took_it_up() {
        use serde_json::json;

        let mut decoder = ClaudeStreamDecoder::new(ClaudeDecodeContext::interactive(
            SessionId::new("session"),
            StreamId::new("replay"),
        ));
        let queued = |id: &str, prompt: &str, extra: serde_json::Value| {
            let mut attachment = json!({"type":"queued_command", "commandMode":"prompt", "source_uuid":id, "prompt":prompt});
            attachment
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            json!({"type":"attachment", "uuid":"row", "attachment":attachment})
        };
        let records = [
            json!({"type":"user", "uuid":"first", "message":{"content":"look around"}}),
            json!({"type":"assistant", "message":{"id":"call","content":[{"type":"tool_use","id":"tool","name":"Bash","input":{}}]}}),
            json!({"type":"user", "message":{"content":[{"type":"tool_result","tool_use_id":"tool","content":"done"}]}}),
            queued("steer", "same words", json!({})),
            queued("typed", "same words", json!({"origin":{"kind":"human"}})),
            queued(
                "peer",
                "from a peer",
                json!({"origin":{"kind":"peer"}, "isMeta":true}),
            ),
            queued(
                "task",
                "a task ended",
                json!({"commandMode":"task-notification"}),
            ),
            json!({"type":"assistant", "message":{"id":"reply","content":[{"type":"text","text":"answer"}]}}),
        ];
        let mut drafts = Vec::new();
        for (index, record) in records.into_iter().enumerate() {
            decode_claude_line(&mut decoder, record, index as u64 + 1, &mut drafts);
        }
        let order: Vec<_> = drafts
            .iter()
            .filter_map(|draft| match &draft.payload {
                HarnessEventPayloadV1::TurnStarted(_) => Some("turn".to_owned()),
                HarnessEventPayloadV1::TurnInput(input) => Some(format!(
                    "{} {}",
                    draft.correlation.item_id.as_ref().unwrap(),
                    input.content
                )),
                HarnessEventPayloadV1::ToolOutput(_) => Some("tool ended".to_owned()),
                HarnessEventPayloadV1::Text(text) => Some(text.text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            order,
            [
                "turn",
                "steer:first look around",
                "tool ended",
                "steer:steer same words",
                "steer:typed same words",
                "answer",
            ]
        );
    }

    fn assert_stable_events_equal(actual: &[HarnessEventV1], expected: &[HarnessEventV1]) {
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.iter().zip(expected) {
            assert_eq!(actual.event_id, expected.event_id);
            assert_eq!(actual.stream_id, expected.stream_id);
            assert_eq!(actual.sequence, expected.sequence);
            assert_eq!(actual.correlation, expected.correlation);
            assert_eq!(actual.timestamp, expected.timestamp);
            assert_eq!(actual.semantics, expected.semantics);
            assert_eq!(actual.provider_sequence, expected.provider_sequence);
            assert_eq!(actual.payload, expected.payload);
        }
    }

    #[test]
    fn cold_newest_page_reads_and_decodes_only_a_bounded_tail() {
        let home = tempdir().unwrap();
        let project = PathBuf::from("/workspace/long-claude");
        let directory = home
            .path()
            .join(".claude/projects")
            .join(claude_project_dir_name(&project));
        fs::create_dir_all(&directory).unwrap();
        let transcript = directory.join("long-claude.jsonl");
        let mut body = String::from(
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"long-claude\",\"timestamp\":\"2026-01-01T00:00:00Z\"}\n",
        );
        for index in 0..20_000 {
            body.push_str(&format!(
                "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"message-{index}\"}}]}},\"timestamp\":\"2026-01-01T00:00:00Z\"}}\n"
            ));
        }
        fs::write(&transcript, body).unwrap();
        let adapter = ClaudeTranscriptReplay::new(Some(home.path().to_path_buf()));
        let page = adapter
            .replay_page(
                &TranscriptReplayRequest {
                    provider_resume_id: ProviderResumeId::new("long-claude"),
                    stream_id: StreamId::new("replay/long-claude"),
                    project_path: Some(project),
                    created_at: None,
                },
                &TranscriptReplayPageRequest {
                    cursor: None,
                    limit: Some(10),
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(page.events.len(), 10);
        assert!(page.has_more);
        let tail = adapter
            .read_tail(
                &TranscriptReplayRequest {
                    provider_resume_id: ProviderResumeId::new("long-claude"),
                    stream_id: StreamId::new("replay/long-claude"),
                    project_path: Some(PathBuf::from("/workspace/long-claude")),
                    created_at: None,
                },
                Some(10),
            )
            .unwrap();
        assert!(tail.bytes_read <= tail_read_budget(10));
        assert!(
            tail.bytes_read < fs::metadata(&transcript).unwrap().len() as usize / 10,
            "cold tail read {} bytes of a {} byte transcript",
            tail.bytes_read,
            fs::metadata(&transcript).unwrap().len()
        );
        assert!(tail.drafts.len() < 1_000);
        assert!(matches!(
            &page.events.last().unwrap().payload,
            HarnessEventPayloadV1::Text(text) if text.text == "message-19999"
        ));
        let older = adapter
            .replay_page(
                &TranscriptReplayRequest {
                    provider_resume_id: ProviderResumeId::new("long-claude"),
                    stream_id: StreamId::new("replay/long-claude"),
                    project_path: Some(PathBuf::from("/workspace/long-claude")),
                    created_at: None,
                },
                &TranscriptReplayPageRequest {
                    cursor: page.next_cursor.clone(),
                    limit: Some(10),
                },
            )
            .unwrap()
            .unwrap();
        let full = adapter
            .replay(&TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new("long-claude"),
                stream_id: StreamId::new("replay/long-claude"),
                project_path: Some(PathBuf::from("/workspace/long-claude")),
                created_at: None,
            })
            .unwrap()
            .unwrap();
        let reconstructed = older
            .events
            .iter()
            .chain(&page.events)
            .cloned()
            .collect::<Vec<_>>();
        assert_stable_events_equal(
            &reconstructed,
            &full.events[full.events.len() - reconstructed.len()..],
        );
    }

    #[test]
    fn projection_identity_includes_every_replay_request_input() {
        let base = TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("resume-a"),
            stream_id: StreamId::new("stream-a"),
            project_path: Some(PathBuf::from("/project/a")),
            created_at: Some("2026-01-01".into()),
        };
        let mut variants = Vec::new();
        variants.push(TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("resume-b"),
            ..base.clone()
        });
        variants.push(TranscriptReplayRequest {
            stream_id: StreamId::new("stream-b"),
            ..base.clone()
        });
        variants.push(TranscriptReplayRequest {
            project_path: Some(PathBuf::from("/project/b")),
            ..base.clone()
        });
        variants.push(TranscriptReplayRequest {
            created_at: Some("2026-01-02".into()),
            ..base.clone()
        });
        for variant in variants {
            assert_ne!(
                claude_projection_key(&base),
                claude_projection_key(&variant)
            );
        }
    }

    #[test]
    fn bounded_tail_defers_when_subagent_lineage_is_outside_the_window() {
        let home = tempdir().unwrap();
        let project = PathBuf::from("/workspace/lineage-tail");
        let directory = home
            .path()
            .join(".claude/projects")
            .join(claude_project_dir_name(&project));
        fs::create_dir_all(&directory).unwrap();
        let transcript = directory.join("lineage-tail.jsonl");
        let mut body = String::from(concat!(
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"lineage-tail\",\"timestamp\":\"2026-01-01T00:00:00Z\"}\n",
            "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"id\":\"spawn\",\"name\":\"Task\",\"input\":{\"prompt\":\"research\"}}]},\"timestamp\":\"2026-01-01T00:00:01Z\"}\n"
        ));
        for index in 0..10_000 {
            body.push_str(&format!(
                "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"padding-{index}\"}}]}},\"timestamp\":\"2026-01-01T00:00:02Z\"}}\n"
            ));
        }
        body.push_str("{\"type\":\"assistant\",\"agent_id\":\"child\",\"parent_tool_use_id\":\"spawn\",\"transcript_path\":\"subagents/child.jsonl\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"child newest\"}]},\"timestamp\":\"2026-01-01T00:00:03Z\"}\n");
        fs::write(&transcript, body).unwrap();
        let adapter = ClaudeTranscriptReplay::new(Some(home.path().to_path_buf()));
        let request = TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("lineage-tail"),
            stream_id: StreamId::new("replay/lineage-tail"),
            project_path: Some(project),
            created_at: None,
        };

        let head = adapter
            .replay_page(
                &request,
                &TranscriptReplayPageRequest {
                    cursor: None,
                    limit: Some(10),
                },
            )
            .unwrap()
            .unwrap();
        assert!(head.events.is_empty());
        assert!(head.has_more);

        let newest = adapter
            .replay_page(
                &request,
                &TranscriptReplayPageRequest {
                    cursor: head.next_cursor,
                    limit: Some(10),
                },
            )
            .unwrap()
            .unwrap();
        assert!(newest.events.iter().any(|event| {
            matches!(&event.payload, HarnessEventPayloadV1::Text(text) if text.text == "child newest")
                && event.correlation.thread_id.as_ref().is_some_and(|id| id.as_str() == "child")
        }));
        assert!(newest.events.iter().all(|event| !matches!(
            &event.payload,
            HarnessEventPayloadV1::Warning(warning)
                if warning.code.as_deref() == Some("claude_unresolved_agent")
        )));
    }

    #[test]
    fn discovers_project_transcript_and_replays_human_and_assistant_events() {
        let home = tempdir().unwrap();
        let project = PathBuf::from("/workspace/demo");
        let directory = home
            .path()
            .join(".claude/projects")
            .join(claude_project_dir_name(&project));
        fs::create_dir_all(&directory).unwrap();
        let transcript = directory.join("session-1.jsonl");
        fs::write(
            &transcript,
            concat!(
                "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"session-1\",\"model\":\"sonnet\",\"timestamp\":\"2026-01-01T00:00:00Z\"}\n",
                "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"hello\"}]},\"timestamp\":\"2026-01-01T00:00:01Z\"}\n",
                "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]},\"timestamp\":\"invalid\"}\n"
            ),
        )
        .unwrap();

        let adapter = ClaudeTranscriptReplay::new(Some(home.path().to_path_buf()));
        let request = TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("session-1"),
            stream_id: StreamId::new("replay/session-1"),
            project_path: Some(project),
            created_at: None,
        };
        let replay = adapter.replay(&request).unwrap().unwrap();

        assert_eq!(
            replay.transcript_path,
            fs::canonicalize(transcript).unwrap()
        );
        assert!(replay.events.iter().any(|event| matches!(
            event.payload,
            HarnessEventPayloadV1::TurnInput(ref input) if input.content == "hello"
        )));
        assert!(replay.events.iter().any(|event| matches!(
            event.payload,
            HarnessEventPayloadV1::Text(ref text) if text.text == "hi"
        )));
        assert!(replay.events.iter().any(|event| {
            matches!(event.payload, HarnessEventPayloadV1::Text(ref text) if text.text == "hi")
                && event.timestamp == DateTime::UNIX_EPOCH
        }));

        let mut cursor = None;
        let mut paged = Vec::new();
        loop {
            let page = adapter
                .replay_page(
                    &request,
                    &TranscriptReplayPageRequest {
                        cursor,
                        limit: Some(2),
                    },
                )
                .unwrap()
                .unwrap();
            paged.splice(0..0, page.events);
            if !page.has_more {
                break;
            }
            cursor = page.next_cursor;
        }
        assert_stable_events_equal(&paged, &replay.events);
    }

    #[test]
    fn replays_tool_progress_as_ordered_running_deltas_before_terminal_result() {
        let home = tempdir().unwrap();
        let project = PathBuf::from("/workspace/progress");
        let directory = home
            .path()
            .join(".claude/projects")
            .join(claude_project_dir_name(&project));
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("session-progress.jsonl"),
            concat!(
                "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"session-progress\",\"timestamp\":\"2026-01-01T00:00:00Z\"}\n",
                "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"id\":\"tool-1\",\"name\":\"Bash\",\"input\":{\"command\":\"sleep 2\"}}]},\"timestamp\":\"2026-01-01T00:00:01Z\"}\n",
                "{\"type\":\"tool_progress\",\"tool_use_id\":\"tool-1\",\"tool_name\":\"Bash\",\"elapsed_time_seconds\":1.25,\"task_id\":\"task-1\",\"timestamp\":\"2026-01-01T00:00:02Z\"}\n",
                "{\"type\":\"tool_progress\",\"tool_use_id\":\"tool-1\",\"tool_name\":\"Bash\",\"elapsed_time_seconds\":2.5,\"task_id\":\"task-1\",\"timestamp\":\"2026-01-01T00:00:03Z\"}\n",
                "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"tool-1\",\"content\":\"done\"}]},\"timestamp\":\"2026-01-01T00:00:04Z\"}\n"
            ),
        )
        .unwrap();

        let replay = ClaudeTranscriptReplay::new(Some(home.path().to_path_buf()))
            .replay(&TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new("session-progress"),
                stream_id: StreamId::new("replay/progress"),
                project_path: Some(project),
                created_at: None,
            })
            .unwrap()
            .unwrap();

        let progress = replay
            .events
            .iter()
            .filter_map(|event| match &event.payload {
                HarnessEventPayloadV1::ToolOutput(output)
                    if output.status == ToolStatus::Running =>
                {
                    Some((event, output))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(progress.len(), 2);
        assert!(progress[0].0.sequence < progress[1].0.sequence);
        assert_eq!(progress[0].1.output["elapsed_seconds"], 1.25);
        assert_eq!(progress[1].1.output["elapsed_seconds"], 2.5);
        let terminal = replay
            .events
            .iter()
            .find_map(|event| match &event.payload {
                HarnessEventPayloadV1::ToolOutput(output)
                    if output.status == ToolStatus::Completed =>
                {
                    Some((event, output))
                }
                _ => None,
            })
            .unwrap();
        assert!(progress[1].0.sequence < terminal.0.sequence);
        assert_eq!(terminal.1.content_semantics, UpdateSemantics::Snapshot);
        assert_eq!(terminal.1.output, "done");
        assert!(replay.events.iter().all(|event| !matches!(
            &event.payload,
            HarnessEventPayloadV1::Warning(warning)
                if warning.code.as_deref() == Some("claude_unknown_record")
        )));

        let mut projection = HarnessProjection::new(16);
        for event in replay.events.clone() {
            projection.ingest_replay(event).unwrap();
        }
        let tool = &projection
            .stream(&StreamId::new("replay/progress"))
            .unwrap()
            .tools[&ToolCallId::new("tool-1")];
        assert_eq!(tool.output_deltas.len(), 2);
        assert_eq!(
            tool.output_snapshot.as_ref().unwrap().status,
            ToolStatus::Completed
        );
    }

    #[test]
    fn replays_compaction_lifecycle_through_the_shared_decoder() {
        let home = tempdir().unwrap();
        let project = PathBuf::from("/workspace/compaction");
        let directory = home
            .path()
            .join(".claude/projects")
            .join(claude_project_dir_name(&project));
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("session-compaction.jsonl"),
            concat!(
                "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"session-compaction\",\"timestamp\":\"2026-01-01T00:00:00Z\"}\n",
                "{\"type\":\"system\",\"subtype\":\"status\",\"status\":\"compacting\",\"timestamp\":\"2026-01-01T00:00:01Z\"}\n",
                "{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"compact_metadata\":{\"trigger\":\"auto\",\"pre_tokens\":4096},\"timestamp\":\"2026-01-01T00:00:02Z\"}\n",
                "{\"type\":\"user\",\"isCompactSummary\":true,\"message\":{\"content\":\"continued\"},\"timestamp\":\"2026-01-01T00:00:03Z\"}\n"
            ),
        )
        .unwrap();

        let replay = ClaudeTranscriptReplay::new(Some(home.path().to_path_buf()))
            .replay(&TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new("session-compaction"),
                stream_id: StreamId::new("replay/compaction"),
                project_path: Some(project),
                created_at: None,
            })
            .unwrap()
            .unwrap();
        let compactions = replay
            .events
            .iter()
            .filter_map(|event| match &event.payload {
                HarnessEventPayloadV1::Compaction(value) => Some((event, value)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(compactions.len(), 2);
        assert_eq!(compactions[0].1.state, CompactionState::Active);
        assert_eq!(compactions[1].1.state, CompactionState::Completed);
        assert_eq!(compactions[1].1.trigger.as_deref(), Some("auto"));
        assert_eq!(compactions[1].1.pre_tokens, Some(4096));
        assert!(compactions[0].0.sequence < compactions[1].0.sequence);
        assert!(
            replay
                .events
                .iter()
                .all(|event| { !matches!(event.payload, HarnessEventPayloadV1::TurnInput(_)) })
        );
    }
}
