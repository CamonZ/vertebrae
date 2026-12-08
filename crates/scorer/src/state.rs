//! The scorer between events: the shared queue and the clients it answers.
//! Requests, disconnects and the model's results arrive here one at a time,
//! in the order the scorer received them, so a cancel acknowledged here
//! precedes any start it forbids.

use crate::queue::{ClientId, JobId, Queue, Refusal};
use std::collections::HashMap;
use tokio::sync::mpsc::{self, error::TrySendError};
use vertebrae_code_scoring::{
    wire::{JobName, ModelVersion, Priority, Rejection, Request, Response, Units},
    Job, Outcome,
};

/// Where a client's responses go; its connection writes them in order. It
/// is bounded: a client that leaves it full is not reading, and is
/// disconnected rather than buffered for.
pub(crate) type Outbox = mpsc::Sender<Response>;

pub(crate) struct State {
    queue: Queue,
    capacity: usize,
    clients: HashMap<ClientId, Outbox>,
}

impl State {
    pub fn new(capacity: usize) -> Self {
        Self {
            queue: Queue::new(capacity),
            capacity,
            clients: HashMap::new(),
        }
    }

    pub fn connect(&mut self, client: ClientId, outbox: Outbox) {
        self.clients.insert(client, outbox);
    }

    /// A gone client's jobs are cancelled. Dropping its outbox lets its
    /// connection finish writing and close.
    pub fn disconnect(&mut self, client: ClientId) {
        self.clients.remove(&client);
        self.queue.disconnect(client);
    }

    pub fn request(&mut self, client: ClientId, request: Request) {
        // A client already let go reads no answers; it queues nothing.
        if !self.clients.contains_key(&client) {
            return;
        }

        match request {
            Request::Submit {
                job,
                priority,
                model,
                units,
            } => {
                if let Err(rejection) = self.submit(client, job, priority, model, units) {
                    self.refuse(client, rejection);
                }
            }
            Request::Cancel { job } => {
                let id = JobId {
                    client,
                    name: job.clone(),
                };
                self.queue.cancel(&id);

                self.send(client, Response::Cancelled { job });
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    fn submit(
        &mut self,
        client: ClientId,
        job: JobName,
        priority: Priority,
        model: ModelVersion,
        units: Units,
    ) -> Result<(), Rejection> {
        let expected = ModelVersion::pinned();
        if model != expected {
            return Err(Rejection::ModelMismatch {
                job,
                expected,
                actual: model,
            });
        }

        let id = JobId {
            client,
            name: job.clone(),
        };
        self.queue
            .submit(id, priority, units.into_vec())
            .map_err(|refusal| match refusal {
                Refusal::Full => Rejection::QueueFull {
                    job,
                    capacity: self.capacity,
                },
                Refusal::Duplicate => Rejection::DuplicateJob { job },
            })
    }

    pub fn refuse(&mut self, client: ClientId, rejection: Rejection) {
        self.send(client, Response::Error(rejection));
    }

    pub fn start(&mut self) -> Option<Job> {
        self.queue.start()
    }

    /// The running unit's outcome, sent to every unit waiting on it.
    pub fn finish(&mut self, outcome: Outcome) {
        for unit in self.queue.finish() {
            self.send(
                unit.job.client,
                Response::Result {
                    job: unit.job.name,
                    unit: unit.unit,
                    outcome: outcome.clone(),
                },
            );
        }
    }

    pub fn is_idle(&self) -> bool {
        self.clients.is_empty() && self.queue.is_empty()
    }

    fn send(&mut self, client: ClientId, response: Response) {
        let Some(outbox) = self.clients.get(&client) else {
            return;
        };

        match outbox.try_send(response) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                tracing::warn!(%client, "scorer client is not reading; disconnecting it");
                self.disconnect(client);
            }
            // Its connection stopped writing: it is disconnecting.
            Err(TrySendError::Closed(_)) => {}
        }
    }
}
