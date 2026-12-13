use std::path::Path;
use std::sync::Arc;

use rhai::{Dynamic, Module};

use vertebrae_core::session::{
    EventSink, HarnessEventDraftV1, HarnessEventPayloadV1, HarnessEventV1, StreamId, TextEvent,
    ToolCallEvent, ToolCallId, ToolStatus, UpdateSemantics,
};
use vertebrae_harness::runtime::EventSequencer;
use vertebrae_sacrum_client::GraphqlClient;

use super::{set_host_fn, string_argument};
use crate::script_worker::{HostContext, HostError, HostErrorKind};
use crate::session_log_event_sink::SessionLogEventSink;

pub(super) const NAMESPACE: &str = "vtb::log";
const MAX_LOG_BYTES: usize = 8 * 1024;

pub(crate) struct ScriptLog {
    stream_id: StreamId,
    sequencer: EventSequencer,
    sink: SessionLogEventSink,
}

impl ScriptLog {
    pub(crate) fn new(execution_id: &str, service: Arc<GraphqlClient>) -> Self {
        Self {
            stream_id: StreamId::new(execution_id.to_owned()),
            sequencer: EventSequencer::default(),
            sink: SessionLogEventSink::new(execution_id, service),
        }
    }

    fn record(&self, payload: HarnessEventPayloadV1) -> HarnessEventV1 {
        let mut record = self.sequencer.sequence_draft(HarnessEventDraftV1::new(
            self.stream_id.clone(),
            UpdateSemantics::Snapshot,
            payload,
        ));
        record.correlation.item_id = Some(record.event_id.as_str().into());
        record
    }

    #[cfg(test)]
    pub(super) fn delivery_state(&self) -> (usize, bool) {
        self.sink.delivery_state()
    }

    pub(crate) async fn flush(&self) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.sink.flush()).await;
    }

    pub(crate) async fn stop(&self) {
        let unconfirmed = self.sink.stop().await;
        if unconfirmed > 0 {
            tracing::warn!(execution_id = %self.stream_id.as_str(), unconfirmed, "Execute session log records were not acknowledged");
        }
    }

    pub(super) async fn record_launch(&self, program: &Path, args: &[String]) {
        let tool_call_id = ToolCallId::new(uuid::Uuid::new_v4().to_string());
        let args = trace_arguments(args);
        let mut summary = program.display().to_string();
        for arg in &args {
            summary.push_str(&format!(" {arg:?}"));
        }

        let mut record = self.record(HarnessEventPayloadV1::ToolCall(ToolCallEvent {
            summary: Some(summary),
            tool_call_id: tool_call_id.clone(),
            name: "vtb::cmd::run".into(),
            input: serde_json::json!({"program": program, "args": args}),
            status: ToolStatus::Completed,
        }));
        record.correlation.tool_call_id = Some(tool_call_id);
        if let Err(error) = self.sink.enqueue(record).await {
            tracing::warn!(%error, "Could not queue command invocation");
        }
    }
}

fn trace_arguments(args: &[String]) -> Vec<String> {
    let mut visible = args.to_vec();
    let mut iter = visible.iter_mut();
    while let Some(arg) = iter.next() {
        if !arg.starts_with('-') && !arg.contains('=') {
            continue;
        }
        let key = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        let normalized = key
            .trim_start_matches('-')
            .replace('-', "_")
            .to_ascii_uppercase();
        if ["TOKEN", "PASSWORD", "SECRET", "API_KEY", "AUTHORIZATION"]
            .iter()
            .any(|suffix| {
                normalized
                    .strip_suffix(suffix)
                    .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('_'))
            })
        {
            if key.len() != arg.len() {
                *arg = format!("{key}=<redacted>");
            } else if let Some(value) = iter.next() {
                *value = "<redacted>".into();
            }
        }
    }
    visible
}

pub(super) fn module(host: &HostContext) -> Module {
    let mut module = Module::new();
    set_host_fn(&mut module, host, NAMESPACE, "info", info);
    module
}

fn info(host: &HostContext, message: Dynamic) -> Result<Dynamic, HostError> {
    let text = string_argument(message, "Log message")?;
    if text.len() > MAX_LOG_BYTES {
        return Err(HostError::invalid(format!(
            "Log message exceeds {MAX_LOG_BYTES} UTF-8 bytes"
        )));
    }
    let record = host.log.record(HarnessEventPayloadV1::Text(TextEvent {
        text,
        completion_status: None,
    }));
    host.block_on_owned(|mut cancel| async move {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(HostError::cancelled()),
            result = host.log.sink.emit(record) => {
                result.map(|()| Dynamic::UNIT).map_err(|error| {
                    HostError::new(HostErrorKind::Transport, error.to_string())
                })
            }
        }
    })
}
