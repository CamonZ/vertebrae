//! The scorer with a fake model, for lifecycle tests. Each scored unit
//! answers with its key as the model digest. A prompt containing
//! `sleep:<ms>;` keeps the model busy that long. The instance that serves
//! appends its process id to `<data dir>/served`; it exits after a short
//! idle timeout.

use std::{io::Write, path::Path, time::Duration};
use vertebrae_code_scoring::{
    wire::{self, ModelVersion, Priority, Request, Units},
    Job, Outcome, Scores,
};

#[tokio::main(flavor = "current_thread")]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
async fn main() {
    let data_dir = vertebrae_scorer::data_dir_argument(std::env::args_os().skip(1))
        .unwrap()
        .expect("--data-dir is required");
    let served = data_dir.join("served");

    let mut config = vertebrae_scorer::Config::new(&data_dir);
    config.idle = Duration::from_millis(400);

    vertebrae_scorer::run(config, move |units, mut done| {
        record_serving(&served);

        for job in units {
            if let Some(busy) = sleep_marker(&job) {
                std::thread::sleep(busy);
            }

            done(Outcome::Scored(Scores {
                gguf_sha256: job.key(),
                heads: Default::default(),
                ui_hidden_probes: vec![],
            }));
        }
    })
    .await
    .unwrap();
}

#[expect(
    clippy::unwrap_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn record_serving(served: &Path) {
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(served)
        .unwrap();

    writeln!(log, "{}", std::process::id()).unwrap();
}

/// Searches the job as the wire carries it, so the marker is found in any
/// of its prompts.
#[expect(
    clippy::unwrap_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn sleep_marker(job: &Job) -> Option<Duration> {
    let submit = Request::Submit {
        job: "fake".into(),
        priority: Priority::Background,
        model: ModelVersion::pinned(),
        units: Units::one(job.clone()),
    };
    let text = String::from_utf8_lossy(&wire::encode_request(&submit).unwrap()).into_owned();

    let ms = text.split("sleep:").nth(1)?.split(';').next()?;

    Some(Duration::from_millis(ms.parse().unwrap()))
}
