use std::{collections::HashMap, sync::Arc, time::Duration};

use tokio::task::{AbortHandle, Id, JoinSet};
use vertebrae_core::session::{
    ControlDecision, ControlRequestEnvelope, ControlRequestId, ControlResolution, ControlSink,
    EventCorrelation, HarnessError, HarnessEventPayloadV1, ResolutionSource, StreamId,
};

use super::SequencedEventSink;

type Answer = Result<ControlResolution, HarnessError>;

pub(crate) struct ControlBroker<Meta> {
    provider: &'static str,
    sink: Arc<dyn ControlSink>,
    tasks: JoinSet<Answer>,
    pending: HashMap<Id, Pending<Meta>>,
}

pub(crate) struct Pending<Meta> {
    pub request: ControlRequestEnvelope,
    pub meta: Meta,
    abort: AbortHandle,
}

pub(crate) struct Completion<Meta> {
    pub pending: Pending<Meta>,
    pub result: Answer,
}

impl<Meta> ControlBroker<Meta> {
    pub fn new(provider: &'static str, sink: Arc<dyn ControlSink>) -> Self {
        Self {
            provider,
            sink,
            tasks: JoinSet::new(),
            pending: HashMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn start(&mut self, request: ControlRequestEnvelope, meta: Meta) {
        let abort = self
            .tasks
            .spawn(resolve(self.provider, self.sink.clone(), request.clone()));
        self.pending.insert(
            abort.id(),
            Pending {
                request,
                meta,
                abort,
            },
        );
    }

    pub async fn next(&mut self) -> Option<Completion<Meta>> {
        while let Some(joined) = self.tasks.join_next_with_id().await {
            let (id, result) = joined.unwrap_or_else(|error| {
                (error.id(), Err(HarnessError::Control(error.to_string())))
            });
            if let Some(pending) = self.pending.remove(&id) {
                return Some(Completion { pending, result });
            }
        }
        None
    }

    pub fn drain(&mut self) -> impl Iterator<Item = Pending<Meta>> {
        self.tasks.abort_all();
        self.pending.drain().map(|(_, pending)| pending)
    }
}

async fn resolve(
    provider: &str,
    sink: Arc<dyn ControlSink>,
    request: ControlRequestEnvelope,
) -> Answer {
    let Some(ms) = request.timeout_ms else {
        return sink.request(request).await;
    };
    let request_id = request.request_id.clone();
    let automatic = request.automatic_resolution.clone();
    tokio::time::timeout(Duration::from_millis(ms), sink.request(request))
        .await
        .unwrap_or_else(|_| {
            Ok(ControlResolution {
                request_id,
                source: ResolutionSource::Timeout,
                decision: Some(automatic.unwrap_or(ControlDecision::Deny)),
                message: Some(format!(
                    "{provider} control request timed out after {ms} ms"
                )),
            })
        })
}

pub(crate) struct Observed<Meta> {
    pub stream_id: StreamId,
    pub correlation: EventCorrelation,
    pub input: Meta,
}

impl<Meta> ControlBroker<Observed<Meta>> {
    fn task_id(&self, id: &ControlRequestId) -> Option<Id> {
        self.pending
            .iter()
            .find_map(|(task, pending)| (&pending.request.request_id == id).then_some(*task))
    }

    pub fn cancel(&mut self, id: &ControlRequestId) -> Option<Observed<Meta>> {
        let pending = self.pending.remove(&self.task_id(id)?)?;
        pending.abort.abort();
        Some(pending.meta)
    }

    pub fn submit(
        &mut self,
        request: ControlRequestEnvelope,
        meta: Observed<Meta>,
    ) -> Result<(), HarnessError> {
        if self.task_id(&request.request_id).is_some() {
            return Err(HarnessError::Control(format!(
                "duplicate {} control request {}",
                self.provider, request.request_id
            )));
        }
        self.start(request, meta);
        Ok(())
    }

    pub async fn settle(
        &mut self,
        sink: &SequencedEventSink,
        source: ResolutionSource,
        message: &str,
    ) -> Result<(), HarnessError> {
        let mut result = Ok(());
        for pending in self.drain() {
            let resolution = ControlResolution {
                request_id: pending.request.request_id,
                source,
                decision: None,
                message: Some(message.into()),
            };
            result = result.and(pending.meta.emit(sink, resolution).await);
        }
        result
    }
}

impl<Meta> Observed<Meta> {
    async fn emit(
        &self,
        sink: &SequencedEventSink,
        resolution: ControlResolution,
    ) -> Result<(), HarnessError> {
        sink.emit_snapshot(
            self.stream_id.clone(),
            self.correlation.clone(),
            HarnessEventPayloadV1::ControlResolved(resolution),
        )
        .await
    }
}

impl<Meta> Completion<Observed<Meta>> {
    pub async fn publish(
        self,
        sink: &SequencedEventSink,
        provider: &str,
    ) -> Result<(Pending<Observed<Meta>>, ControlResolution), String> {
        let pending = self.pending;
        match self.result {
            Ok(resolution) => {
                pending
                    .meta
                    .emit(sink, resolution.clone())
                    .await
                    .map_err(|_| format!("event sink failed while resolving {provider} control"))?;
                Ok((pending, resolution))
            }
            Err(error) => {
                let message = format!("{provider} control request failed: {error}");
                pending
                    .meta
                    .emit(
                        sink,
                        ControlResolution {
                            request_id: pending.request.request_id,
                            source: ResolutionSource::Fallback,
                            decision: None,
                            message: Some(message.clone()),
                        },
                    )
                    .await
                    .map_err(|_| {
                        format!("event sink failed while reporting {provider} control failure")
                    })?;
                Err(message)
            }
        }
    }
}
