use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use uuid::Uuid;

use vertebrae_core::session::{
    DiagnosticEvent, EventCorrelation, EventId, EventSink, HarnessError, HarnessEventDraftV1,
    HarnessEventPayloadV1, HarnessEventV1, StreamId, UpdateSemantics,
};

pub trait EventIdGenerator: Send + Sync {
    fn next_id(&self) -> EventId;
}

#[derive(Debug, Default)]
pub struct UuidEventIdGenerator;

impl EventIdGenerator for UuidEventIdGenerator {
    fn next_id(&self) -> EventId {
        EventId::new(Uuid::new_v4().to_string())
    }
}

/// Assigns canonical, per-stream sequence numbers to neutral event drafts.
pub struct EventSequencer {
    next_sequences: Mutex<HashMap<StreamId, u64>>,
    failed_streams: Mutex<HashSet<StreamId>>,
    id_generator: Arc<dyn EventIdGenerator>,
    dispatch_lock: tokio::sync::Mutex<()>,
}

impl Default for EventSequencer {
    fn default() -> Self {
        Self::new(Arc::new(UuidEventIdGenerator))
    }
}

impl EventSequencer {
    pub fn new(id_generator: Arc<dyn EventIdGenerator>) -> Self {
        Self {
            next_sequences: Mutex::new(HashMap::new()),
            failed_streams: Mutex::new(HashSet::new()),
            id_generator,
            dispatch_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Assign canonical identity and ordering to one event draft.
    pub fn sequence_draft(&self, draft: HarnessEventDraftV1) -> HarnessEventV1 {
        let mut sequences = self
            .next_sequences
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let sequence = sequences.entry(draft.stream_id.clone()).or_insert(1);
        let event = HarnessEventV1 {
            event_id: self.id_generator.next_id(),
            stream_id: draft.stream_id,
            sequence: *sequence,
            correlation: draft.correlation,
            timestamp: draft.timestamp,
            semantics: draft.semantics,
            provider_sequence: draft.provider_sequence,
            payload: draft.payload,
        };
        *sequence = sequence.saturating_add(1);
        event
    }

    /// Sequence a complete replay in provider-file order.
    pub fn sequence_drafts(
        &self,
        drafts: impl IntoIterator<Item = HarnessEventDraftV1>,
    ) -> Vec<HarnessEventV1> {
        drafts
            .into_iter()
            .map(|draft| self.sequence_draft(draft))
            .collect()
    }

    fn stream_failed(&self, stream_id: &StreamId) -> bool {
        self.failed_streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(stream_id)
    }

    fn mark_stream_failed(&self, stream_id: StreamId) {
        self.failed_streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(stream_id);
    }

    async fn dispatch(
        &self,
        sink: &dyn EventSink,
        draft: HarnessEventDraftV1,
    ) -> Result<HarnessEventV1, HarnessError> {
        let _guard = self.dispatch_lock.lock().await;
        if self.stream_failed(&draft.stream_id) {
            return Err(HarnessError::EventSink(format!(
                "stream {} is closed after a prior dispatch failure",
                draft.stream_id
            )));
        }
        let terminal = draft.payload.is_lifecycle_terminal();
        let event = self.sequence_draft(draft);
        // Delivery errors are not transactional: the sink may have accepted
        // the event before reporting failure. The guard also handles task
        // cancellation or panic while dispatch is awaiting the sink.
        let failure_guard = DispatchFailureGuard {
            sequencer: self,
            stream_id: Some(event.stream_id.clone()),
        };
        sink.emit(event.clone()).await?;
        failure_guard.complete();

        if terminal {
            sink.flush().await?;
        }
        Ok(event)
    }

    async fn flush(&self, sink: &dyn EventSink) -> Result<(), HarnessError> {
        let _guard = self.dispatch_lock.lock().await;
        sink.flush().await
    }
}

/// Serializes sequencing and downstream dispatch so provider callback races do
/// not determine canonical order.
pub struct SequencedEventSink {
    sequencer: Arc<EventSequencer>,
    sink: Arc<dyn EventSink>,
}

struct DispatchFailureGuard<'a> {
    sequencer: &'a EventSequencer,
    stream_id: Option<StreamId>,
}

impl DispatchFailureGuard<'_> {
    fn complete(mut self) {
        self.stream_id = None;
    }
}

impl Drop for DispatchFailureGuard<'_> {
    fn drop(&mut self) {
        if let Some(stream_id) = self.stream_id.take() {
            self.sequencer.mark_stream_failed(stream_id);
        }
    }
}

impl SequencedEventSink {
    pub(crate) async fn emit_snapshot(
        &self,
        stream_id: StreamId,
        correlation: EventCorrelation,
        payload: HarnessEventPayloadV1,
    ) -> Result<(), HarnessError> {
        self.emit_payload(stream_id, correlation, payload, UpdateSemantics::Snapshot)
            .await
    }

    pub(crate) async fn emit_payload(
        &self,
        stream_id: StreamId,
        correlation: EventCorrelation,
        payload: HarnessEventPayloadV1,
        semantics: UpdateSemantics,
    ) -> Result<(), HarnessError> {
        let mut draft = HarnessEventDraftV1::new(stream_id, semantics, payload);
        draft.correlation = correlation;
        self.emit(draft).await.map(|_| ())
    }

    pub(crate) async fn emit_diagnostic(
        &self,
        stream_id: StreamId,
        correlation: EventCorrelation,
        diagnostic: DiagnosticEvent,
        error: bool,
    ) -> Result<(), HarnessError> {
        let payload = if error {
            HarnessEventPayloadV1::Error(diagnostic)
        } else {
            HarnessEventPayloadV1::Warning(diagnostic)
        };
        self.emit_snapshot(stream_id, correlation, payload).await
    }

    pub fn new(sequencer: Arc<EventSequencer>, sink: Arc<dyn EventSink>) -> Self {
        Self { sequencer, sink }
    }

    pub async fn emit(&self, draft: HarnessEventDraftV1) -> Result<HarnessEventV1, HarnessError> {
        self.sequencer.dispatch(self.sink.as_ref(), draft).await
    }

    /// Drain the downstream sink after all sequencing currently in flight.
    pub async fn flush(&self) -> Result<(), HarnessError> {
        self.sequencer.flush(self.sink.as_ref()).await
    }
}
