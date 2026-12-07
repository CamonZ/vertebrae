//! Local code-unit scoring. Each application owns one service and all callers share its queue.
mod model;
mod unit;
use std::{
    path::PathBuf,
    sync::{mpsc, Arc, OnceLock},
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
    lang: String,
    unit: Unit,
    reply: oneshot::Sender<Outcome>,
    _permit: OwnedSemaphorePermit,
}
pub struct Scorer {
    gate: Arc<Semaphore>,
    worker: OnceLock<Result<mpsc::Sender<Request>, String>>,
    idle: Duration,
}
impl Default for Scorer {
    fn default() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(1)),
            worker: OnceLock::new(),
            idle: Duration::from_secs(300),
        }
    }
}
impl Scorer {
    pub async fn score(&self, dir: Option<PathBuf>, lang: String, unit: Unit) -> Outcome {
        let Some(dir) = dir else {
            return Outcome::Unavailable("no model directory configured".into());
        };
        // The FIFO semaphore is the cancellable queue. Only the running request owns a permit.
        let Ok(permit) = self.gate.clone().acquire_owned().await else {
            return Outcome::Unavailable("scorer closed".into());
        };
        let sender = self.worker.get_or_init(|| {
            let (sender, receiver) = mpsc::channel();
            let idle = self.idle;
            std::thread::Builder::new()
                .name("code-scoring".into())
                .spawn(move || worker(receiver, idle))
                .map(|_| sender)
                .map_err(|error| error.to_string())
        });
        let sender = match sender {
            Ok(tx) => tx,
            Err(reason) => return Outcome::Unavailable(reason.clone()),
        };
        let (reply, result) = oneshot::channel();
        if sender
            .send(Request {
                dir,
                lang,
                unit,
                reply,
                _permit: permit,
            })
            .is_err()
        {
            return Outcome::Unavailable("scoring worker stopped".into());
        }
        result
            .await
            .unwrap_or_else(|_| Outcome::Unavailable("scoring worker stopped".into()))
    }
}
fn worker(rx: mpsc::Receiver<Request>, idle: Duration) {
    let mut loaded: Option<(PathBuf, model::Model)> = None;
    loop {
        let job = if loaded.is_some() {
            match rx.recv_timeout(idle) {
                Ok(job) => job,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    loaded = None;
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else if let Ok(job) = rx.recv() {
            job
        } else {
            return;
        };
        if job.reply.is_closed() {
            continue;
        }
        let result = (|| {
            if loaded.as_ref().is_none_or(|(dir, _)| *dir != job.dir) {
                loaded.take();
                loaded = Some((job.dir.clone(), model::Model::load(&job.dir)?));
            }
            let (_, model) = loaded.as_ref().expect("loaded above");
            model.score(&job.lang, job.unit)
        })();
        let outcome = match result {
            Ok(scores) => Outcome::Scored(scores),
            Err(e) => {
                tracing::warn!(directory=?job.dir,error=%e,"code scoring unavailable");
                Outcome::Unavailable(format!("{e:#}"))
            }
        };
        let _ = job.reply.send(outcome);
    }
}

#[cfg(test)]
mod tests;
