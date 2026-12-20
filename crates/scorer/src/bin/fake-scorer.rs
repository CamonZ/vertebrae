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
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = vertebrae_scorer::data_dir_argument(std::env::args_os().skip(1))?
        .ok_or("--data-dir is required")?;
    let served = data_dir.join("served");

    let mut config = vertebrae_scorer::Config::new(&data_dir);
    config.idle = Duration::from_millis(400);

    vertebrae_scorer::run(config, move |units, mut done| {
        if let Err(error) = record_serving(&served) {
            eprintln!("fake-scorer: failed to record serving pid: {error}");
            return;
        }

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
    .await?;

    Ok(())
}

fn record_serving(served: &Path) -> std::io::Result<()> {
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(served)?;

    writeln!(log, "{}", std::process::id())
}

/// Searches the job as the wire carries it, so the marker is found in any
/// of its prompts.
fn sleep_marker(job: &Job) -> Option<Duration> {
    let submit = Request::Submit {
        job: "fake".into(),
        priority: Priority::Background,
        model: ModelVersion::pinned(),
        units: Units::one(job.clone()),
    };
    let encoded = wire::encode_request(&submit).ok()?;
    let text = String::from_utf8_lossy(&encoded);

    let ms = text.split("sleep:").nth(1)?.split(';').next()?;

    Some(Duration::from_millis(ms.parse().ok()?))
}
