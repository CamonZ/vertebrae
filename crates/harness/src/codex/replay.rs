use std::{fs, path::PathBuf, sync::OnceLock};

use crate::runtime::{
    TranscriptReplay, TranscriptReplayCache, TranscriptReplayCacheKey, TranscriptRevision,
    load_transcript_page, safe_filename, tail_read_budget,
};
use vertebrae_core::session::{
    HarnessError, TranscriptReplayPage, TranscriptReplayPageRequest, TranscriptReplayRequest,
    sequence_replay_drafts,
};

use crate::codex::rollout::{read_rollout, read_rollout_tail};

/// Reader for Codex rollout JSONL files in `~/.codex/sessions` and
/// `~/.codex/archived_sessions`.
#[derive(Debug, Clone, Default)]
pub(crate) struct CodexTranscriptReplay {
    pub home_dir: Option<PathBuf>,
}

impl CodexTranscriptReplay {
    pub fn new(home_dir: Option<PathBuf>) -> Self {
        Self { home_dir }
    }

    /// Read lineage from the bounded session header without replaying messages.
    pub fn parent_session(
        &self,
        request: &TranscriptReplayRequest,
    ) -> Result<Option<vertebrae_core::session::ProviderResumeId>, HarnessError> {
        use std::io::{BufRead, Read};

        let Some(path) = self.discover(request)? else {
            return Ok(None);
        };

        let file =
            fs::File::open(&path).map_err(|error| HarnessError::Operation(error.to_string()))?;
        let mut header = Vec::new();
        std::io::BufReader::new(file.take(64 * 1024))
            .read_until(b'\n', &mut header)
            .map_err(|error| HarnessError::Operation(error.to_string()))?;

        let raw: serde_json::Value = serde_json::from_slice(&header).map_err(|error| {
            HarnessError::Operation(format!("invalid Codex session header: {error}"))
        })?;
        if raw["type"] != "session_meta" {
            return Ok(None);
        }

        Ok(raw
            .pointer("/payload/parent_thread_id")
            .or_else(|| raw.pointer("/payload/source/subagent/thread_spawn/parent_thread_id"))
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty() && *id != request.provider_resume_id.as_str())
            .map(vertebrae_core::session::ProviderResumeId::new))
    }

    pub fn replay(
        &self,
        request: &TranscriptReplayRequest,
    ) -> Result<Option<TranscriptReplay>, HarnessError> {
        let Some(path) = self.discover(request)? else {
            return Ok(None);
        };

        let revision = TranscriptRevision::capture(&path)?;
        let projection_key = codex_projection_key(request);
        let replay = codex_replay_cache().get_or_try_insert_with(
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
        let projection_key = codex_projection_key(request);
        let tail_path = path.clone();
        let budget = tail_read_budget(page.limit.unwrap_or_default());
        let normalized_path = path.clone();
        let normalized_revision = revision.clone();

        load_transcript_page(
            page,
            codex_replay_cache(),
            TranscriptReplayCacheKey {
                transcript_path: path,
                revision,
                projection_key,
            },
            move || {
                let mut tail = read_rollout_tail(&tail_path, request, budget)?;
                if let Err(error) = self.restore_initial_prompt(request, &mut tail.drafts) {
                    log::debug!("Codex initial prompt is unavailable: {error}");
                }
                Ok(tail)
            },
            || self.normalize(normalized_path, normalized_revision, request),
        )
    }

    fn normalize(
        &self,
        path: PathBuf,
        revision: TranscriptRevision,
        request: &TranscriptReplayRequest,
    ) -> Result<TranscriptReplay, HarnessError> {
        let mut drafts = read_rollout(&path, request)?;
        if let Err(error) = self.restore_initial_prompt(request, &mut drafts) {
            log::warn!("Codex initial prompt is unavailable: {error}");
        }
        revision.verify(&path)?;
        let projection_key = codex_projection_key(request);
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
        static PATHS: OnceLock<crate::runtime::TranscriptDiscoveryPaths> = OnceLock::new();
        let root = self.provider_root()?;
        PATHS
            .get_or_init(Default::default)
            .find(&root, request.provider_resume_id.as_str(), || {
                self.discover_uncached(request)
            })
    }

    fn discover_uncached(
        &self,
        request: &TranscriptReplayRequest,
    ) -> Result<Option<PathBuf>, HarnessError> {
        if !safe_filename(request.provider_resume_id.as_str()) {
            return Ok(None);
        }
        let root = self.provider_root()?;
        static DIRECTORY: OnceLock<crate::runtime::TranscriptDirectorySnapshot> = OnceLock::new();
        for name in ["sessions", "archived_sessions"] {
            let found = DIRECTORY
                .get_or_init(Default::default)
                .find(&root.join(name), |path| {
                    let id = request.provider_resume_id.as_str();
                    path.extension().is_some_and(|ext| ext == "jsonl")
                        && path
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .is_some_and(|stem| {
                                stem == id || stem == format!("rollout-{id}") || stem.ends_with(id)
                            })
                })?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    fn provider_root(&self) -> Result<PathBuf, HarnessError> {
        if let Some(home) = &self.home_dir {
            return Ok(home.join(".codex"));
        }
        if let Some(codex_home) = std::env::var_os("CODEX_HOME").filter(|value| !value.is_empty()) {
            return Ok(PathBuf::from(codex_home));
        }
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                HarnessError::Unavailable("could not determine the Codex home directory".into())
            })?;
        Ok(home.join(".codex"))
    }
}

const NORMALIZED_REPLAY_CACHE_CAPACITY: usize = 8;

fn codex_replay_cache() -> &'static TranscriptReplayCache {
    static CACHE: OnceLock<TranscriptReplayCache> = OnceLock::new();
    CACHE.get_or_init(|| TranscriptReplayCache::new(NORMALIZED_REPLAY_CACHE_CAPACITY))
}

fn codex_projection_key(request: &TranscriptReplayRequest) -> String {
    format!(
        "codex-v8:resume={:?}:stream={:?}:project={:?}:created={:?}",
        request.provider_resume_id.as_str(),
        request.stream_id.as_str(),
        request.project_path,
        request.created_at
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::DateTime;
    use tempfile::tempdir;
    use vertebrae_core::session::{
        HarnessEventPayloadV1, HarnessEventV1, ProviderResumeId, StreamId, TranscriptReplayRequest,
    };

    use super::*;

    #[test]
    fn history_lineage_reads_only_the_header_and_supports_nested_source_metadata() {
        let home = tempdir().unwrap();
        let directory = home.path().join(".codex/sessions");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("rollout-history-child.jsonl");
        let request = TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("history-child"),
            stream_id: StreamId::new("history"),
            project_path: None,
            created_at: None,
        };
        let adapter = CodexTranscriptReplay::new(Some(home.path().to_path_buf()));
        for payload in [
            serde_json::json!({"parent_thread_id":"parent"}),
            serde_json::json!({"source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}}}),
        ] {
            fs::write(
                &path,
                format!(
                    "{}\nnot valid replay data\n",
                    serde_json::json!({"type":"session_meta","payload":payload})
                ),
            )
            .unwrap();
            assert_eq!(
                adapter.parent_session(&request).unwrap().unwrap().as_str(),
                "parent"
            );
        }
        fs::write(&path, "{\"type\":\"session_meta\",\"payload\":{}}\n").unwrap();
        assert!(adapter.parent_session(&request).unwrap().is_none());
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
        let directory = home.path().join(".codex/sessions/2026/01/01");
        fs::create_dir_all(&directory).unwrap();
        let transcript = directory.join("rollout-long-codex.jsonl");
        let mut body = String::new();
        for index in 0..20_000 {
            body.push_str(&format!(
                "{{\"timestamp\":\"2026-01-01T00:00:00Z\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"message-{index}\"}}]}}}}\n"
            ));
        }
        fs::write(&transcript, body).unwrap();
        let adapter = CodexTranscriptReplay::new(Some(home.path().to_path_buf()));
        let page = adapter
            .replay_page(
                &TranscriptReplayRequest {
                    provider_resume_id: ProviderResumeId::new("long-codex"),
                    stream_id: StreamId::new("replay/long-codex"),
                    project_path: None,
                    created_at: Some("2026-01-01T00:00:00Z".into()),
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
        let tail = read_rollout_tail(
            &transcript,
            &TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new("long-codex"),
                stream_id: StreamId::new("replay/long-codex"),
                project_path: None,
                created_at: Some("2026-01-01T00:00:00Z".into()),
            },
            tail_read_budget(10),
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
                    provider_resume_id: ProviderResumeId::new("long-codex"),
                    stream_id: StreamId::new("replay/long-codex"),
                    project_path: None,
                    created_at: Some("2026-01-01T00:00:00Z".into()),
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
                provider_resume_id: ProviderResumeId::new("long-codex"),
                stream_id: StreamId::new("replay/long-codex"),
                project_path: None,
                created_at: Some("2026-01-01T00:00:00Z".into()),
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
        let variants = [
            TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new("resume-b"),
                ..base.clone()
            },
            TranscriptReplayRequest {
                stream_id: StreamId::new("stream-b"),
                ..base.clone()
            },
            TranscriptReplayRequest {
                project_path: Some(PathBuf::from("/project/b")),
                ..base.clone()
            },
            TranscriptReplayRequest {
                created_at: Some("2026-01-02".into()),
                ..base.clone()
            },
        ];
        for variant in variants {
            assert_ne!(codex_projection_key(&base), codex_projection_key(&variant));
        }
    }

    #[test]
    fn oversized_newest_record_defers_without_unbounded_cold_normalization() {
        let home = tempdir().unwrap();
        let directory = home.path().join(".codex/sessions/2026/01/01");
        fs::create_dir_all(&directory).unwrap();
        let transcript = directory.join("rollout-oversized-tail.jsonl");
        let huge = "x".repeat(tail_read_budget(usize::MAX) + 128 * 1024);
        fs::write(
            &transcript,
            format!(
                "{{\"timestamp\":\"2026-01-01T00:00:00Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"oversized-tail\"}}}}\n{{\"timestamp\":\"2026-01-01T00:00:01Z\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{huge}\"}}]}}}}\n"
            ),
        )
        .unwrap();
        let page = CodexTranscriptReplay::new(Some(home.path().to_path_buf()))
            .replay_page(
                &TranscriptReplayRequest {
                    provider_resume_id: ProviderResumeId::new("oversized-tail"),
                    stream_id: StreamId::new("replay/oversized-tail"),
                    project_path: None,
                    created_at: Some("2026-01-01T00:00:00Z".into()),
                },
                &TranscriptReplayPageRequest {
                    cursor: None,
                    limit: Some(10),
                },
            )
            .unwrap()
            .unwrap();
        assert!(page.events.is_empty());
        assert!(page.has_more);
        assert!(page.next_cursor.is_some());
        let tail = read_rollout_tail(
            &transcript,
            &TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new("oversized-tail"),
                stream_id: StreamId::new("replay/oversized-tail"),
                project_path: None,
                created_at: Some("2026-01-01T00:00:00Z".into()),
            },
            tail_read_budget(10),
        )
        .unwrap();
        assert_eq!(tail.bytes_read, tail_read_budget(10));
        assert!(tail.drafts.is_empty());
    }

    #[test]
    fn discovers_date_partitioned_rollout_and_replays_core_events() {
        let home = tempdir().unwrap();
        let directory = home.path().join(".codex/sessions/2026/01/01");
        fs::create_dir_all(&directory).unwrap();
        let transcript = directory.join("rollout-session-1.jsonl");
        fs::write(
            &transcript,
            concat!(
                "{\"timestamp\":\"2026-01-01T00:00:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"session-1\"}}\n",
                "{\"timestamp\":\"2026-01-01T00:00:01Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"hello\"}]}}\n",
                "{\"timestamp\":\"invalid\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"hi\"}]}}\n"
            ),
        )
        .unwrap();
        let adapter = CodexTranscriptReplay::new(Some(home.path().to_path_buf()));
        let request = TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("session-1"),
            stream_id: StreamId::new("replay/session-1"),
            project_path: None,
            created_at: Some("2026-01-01T00:00:00Z".into()),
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
    fn empty_transcript_pages_match_full_replay_with_a_stable_timestamp() {
        let home = tempdir().unwrap();
        let directory = home.path().join(".codex/sessions/2026/01/01");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("rollout-empty-session.jsonl"), "").unwrap();
        let adapter = CodexTranscriptReplay::new(Some(home.path().to_path_buf()));
        let request = TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("empty-session"),
            stream_id: StreamId::new("replay/empty-session"),
            project_path: None,
            created_at: Some("2026-01-01T00:00:00Z".into()),
        };

        let replay = adapter.replay(&request).unwrap().unwrap();
        let mut cursor = None;
        let mut paged = Vec::new();
        loop {
            let page = adapter
                .replay_page(
                    &request,
                    &TranscriptReplayPageRequest {
                        cursor,
                        limit: Some(1),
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

        assert_eq!(replay.events.len(), 2);
        assert!(
            replay
                .events
                .iter()
                .all(|event| event.timestamp == DateTime::UNIX_EPOCH)
        );
        assert_stable_events_equal(&paged, &replay.events);
    }

    #[test]
    fn id_less_file_change_has_stable_identity_across_full_and_paged_replay() {
        let home = tempdir().unwrap();
        let directory = home.path().join(".codex/sessions/2026/01/01");
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("rollout-file-change.jsonl"),
            concat!(
                "{\"timestamp\":\"2026-01-01T00:00:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"file-change\"}}\n",
                "{\"timestamp\":\"2026-01-01T00:00:01Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"patch_apply_end\",\"changes\":{\"src/lib.rs\":{\"type\":\"update\",\"diff\":\"+changed\"}}}}\n"
            ),
        )
        .unwrap();
        let adapter = CodexTranscriptReplay::new(Some(home.path().to_path_buf()));
        let request = TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("file-change"),
            stream_id: StreamId::new("replay/file-change"),
            project_path: None,
            created_at: Some("2026-01-01T00:00:00Z".into()),
        };

        let first_full = adapter.replay(&request).unwrap().unwrap();
        let second_full = adapter.replay(&request).unwrap().unwrap();
        let page = adapter
            .replay_page(
                &request,
                &TranscriptReplayPageRequest {
                    cursor: None,
                    limit: Some(10),
                },
            )
            .unwrap()
            .unwrap();
        let full_change = first_full
            .events
            .iter()
            .find(|event| matches!(event.payload, HarnessEventPayloadV1::FileChange(_)))
            .unwrap();
        let second_change = second_full
            .events
            .iter()
            .find(|event| matches!(event.payload, HarnessEventPayloadV1::FileChange(_)))
            .unwrap();
        let paged_change = page
            .events
            .iter()
            .find(|event| matches!(event.payload, HarnessEventPayloadV1::FileChange(_)))
            .unwrap();

        assert_eq!(full_change.event_id, second_change.event_id);
        assert_eq!(full_change.event_id, paged_change.event_id);
        assert_eq!(full_change.sequence, paged_change.sequence);
        assert_eq!(full_change.payload, paged_change.payload);
    }

    #[test]
    fn skips_provider_injected_developer_context() {
        let home = tempdir().unwrap();
        let directory = home.path().join(".codex/sessions/2026/01/01");
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("rollout-session-2.jsonl"),
            concat!(
                "{\"timestamp\":\"2026-01-01T00:00:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"session-2\"}}\n",
                "{\"timestamp\":\"2026-01-01T00:00:01Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"developer\",\"content\":[{\"type\":\"input_text\",\"text\":\"<permissions instructions>\\nsandbox_mode is danger-full-access.\\n</permissions instructions>\"}]}}\n",
                "{\"timestamp\":\"2026-01-01T00:00:02Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"hi\"}]}}\n"
            ),
        )
        .unwrap();
        let replay = CodexTranscriptReplay::new(Some(home.path().to_path_buf()))
            .replay(&TranscriptReplayRequest {
                provider_resume_id: ProviderResumeId::new("session-2"),
                stream_id: StreamId::new("replay/session-2"),
                project_path: None,
                created_at: Some("2026-01-01T00:00:00Z".into()),
            })
            .unwrap()
            .unwrap();
        let texts = replay
            .events
            .iter()
            .filter_map(|event| match &event.payload {
                HarnessEventPayloadV1::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(texts, vec!["hi"]);
    }

    #[test]
    fn discovers_transcripts_under_custom_codex_home() {
        let custom_codex_home = tempdir().unwrap();
        let directory = custom_codex_home.path().join("sessions/2026/01/02");
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("rollout-custom-codex-home-session.jsonl"),
            concat!(
                "{\"timestamp\":\"2026-01-02T00:00:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"custom-codex-home-session\"}}\n",
                "{\"timestamp\":\"2026-01-02T00:00:01Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"from custom CODEX_HOME\"}]}}\n"
            ),
        )
        .unwrap();

        let previous = std::env::var_os("CODEX_HOME");
        // SAFETY: test-only environment override restored immediately after replay().
        unsafe {
            std::env::set_var("CODEX_HOME", custom_codex_home.path());
        }
        let result = CodexTranscriptReplay::new(None).replay(&TranscriptReplayRequest {
            provider_resume_id: ProviderResumeId::new("custom-codex-home-session"),
            stream_id: StreamId::new("replay/custom-codex-home-session"),
            project_path: None,
            created_at: Some("2026-01-02T00:00:00Z".into()),
        });
        // SAFETY: restoring previous CODEX_HOME value after test.
        unsafe {
            match previous {
                Some(value) => std::env::set_var("CODEX_HOME", value),
                None => std::env::remove_var("CODEX_HOME"),
            }
        }

        let replay = result.unwrap().expect("transcript found under CODEX_HOME");
        let texts = replay
            .events
            .iter()
            .filter_map(|event| match &event.payload {
                HarnessEventPayloadV1::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(texts, vec!["from custom CODEX_HOME"]);
    }
}
