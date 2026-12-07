//! Local code-unit scoring. Each application owns one service and all
//! callers share its queue and its head routing: callers cut a file into
//! units through [`Source`], which decides the heads each unit gets.
pub mod catalog;
mod head;
mod model;
mod route;
mod unit;
pub use catalog::{Signal, CATALOG};
pub use route::{Job, Source};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
pub use unit::{HunkLines, Unit};

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, specta::Type)]
pub struct Scores {
    pub gguf_sha256: String,
    pub heads: indexmap::IndexMap<String, indexmap::IndexMap<String, f32>>,
    pub ui_hidden_probes: Vec<String>,
}
#[derive(Debug)]
pub enum Outcome {
    Scored(Scores),
    Unavailable(String),
}
struct Request {
    dir: PathBuf,
    job: Job,
    reply: oneshot::Sender<Outcome>,
    _permit: OwnedSemaphorePermit,
}

struct Worker {
    sender: mpsc::Sender<Request>,
    thread: JoinHandle<()>,
}

pub struct Scorer {
    gate: Arc<Semaphore>,
    worker: Mutex<Option<Result<Worker, String>>>,
    idle: Duration,
}

impl Default for Scorer {
    fn default() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(1)),
            worker: Mutex::new(None),
            idle: Duration::from_secs(300),
        }
    }
}

impl Scorer {
    pub async fn score(&self, dir: Option<PathBuf>, job: Job) -> Outcome {
        let Some(dir) = dir else {
            return Outcome::Unavailable("no model directory configured".into());
        };

        // The FIFO semaphore is the cancellable queue. Only the running request owns a permit.
        let Ok(permit) = self.gate.clone().acquire_owned().await else {
            return Outcome::Unavailable("scorer closed".into());
        };

        let (reply, result) = oneshot::channel();
        if let Err(reason) = self.submit(Request {
            dir,
            job,
            reply,
            _permit: permit,
        }) {
            return Outcome::Unavailable(reason);
        }

        result
            .await
            .unwrap_or_else(|_| Outcome::Unavailable("scoring worker stopped".into()))
    }

    fn submit(&self, job: Request) -> Result<(), String> {
        let mut slot = self.worker.lock().unwrap();
        if self.gate.is_closed() {
            return Err("scorer closed".into());
        }

        let worker = slot.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel();
            let idle = self.idle;
            thread::Builder::new()
                .name("code-scoring".into())
                .spawn(move || worker(receiver, idle))
                .map(|thread| Worker { sender, thread })
                .map_err(|error| error.to_string())
        });

        worker
            .as_ref()
            .map_err(Clone::clone)?
            .sender
            .send(job)
            .map_err(|_| "scoring worker stopped".into())
    }

    /// Stop accepting requests and wait for the worker to release native resources.
    pub fn shutdown(&self) {
        self.gate.close();
        let mut slot = self.worker.lock().unwrap();
        if let Some(Ok(Worker { sender, thread })) = slot.take() {
            drop(sender);
            if thread.join().is_err() {
                tracing::warn!("code scoring worker panicked");
            }
        }
    }
}

impl Request {
    fn complete(self, result: anyhow::Result<Scores>) {
        let outcome = match result {
            Ok(scores) => Outcome::Scored(scores),
            Err(error) => {
                tracing::warn!(directory=?self.dir,%error,"code scoring unavailable");
                Outcome::Unavailable(format!("{error:#}"))
            }
        };

        let _ = self.reply.send(outcome);
    }
}

fn worker(rx: mpsc::Receiver<Request>, idle: Duration) {
    let mut pending = None;

    while let Ok(job) = pending.take().map_or_else(|| rx.recv(), Ok) {
        if job.reply.is_closed() {
            continue;
        }

        let model = match model::Model::load(&job.dir) {
            Ok(model) => model,
            Err(error) => {
                job.complete(Err(error));
                continue;
            }
        };
        let mut gates = model::Gates::default();
        let mut context = match model.new_context() {
            Ok(context) => context,
            Err(error) => {
                job.complete(Err(error));
                continue;
            }
        };

        let dir = job.dir.clone();
        let jobs = std::iter::once(job).chain(std::iter::from_fn(|| rx.recv_timeout(idle).ok()));
        for job in jobs {
            if job.reply.is_closed() {
                continue;
            }
            if job.dir != dir {
                pending = Some(job);
                break;
            }

            let result = model.score(&mut context, &job.job, &mut gates);
            job.complete(result);
        }
    }
}

#[cfg(test)]
mod tests;
