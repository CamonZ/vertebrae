//! The scorer with a fake model, for lifecycle tests. Each scored unit
//! answers with its key as the model digest. A prompt containing `fake-hold:<name>;`
//! creates `<data dir>/<name>.running` and keeps the model busy until
//! `<data dir>/<name>.release` exists. The instance that serves appends its
//! process id to `<data dir>/served`; it exits after a short idle timeout.

use std::{
    io::Write,
    path::Path,
    time::{Duration, Instant},
};
use vertebrae_code_scoring::{
    wire::{self, ModelVersion, Priority, Request, Units},
    Job, Outcome, Scores,
};

/// Ends a held unit whose test was killed before it could release it.
const HOLD_LIMIT: Duration = Duration::from_secs(120);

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
            if let Some(name) = hold_marker(&job) {
                if let Err(error) = hold(&data_dir, &name) {
                    eprintln!("fake-scorer: failed to hold {name}: {error}");
                    return;
                }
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

/// Reports that the unit runs and waits for its release. A failed test removes
/// the data directory, which ends the wait too.
fn hold(data_dir: &Path, name: &str) -> std::io::Result<()> {
    std::fs::write(data_dir.join(format!("{name}.running")), "")?;

    let release = data_dir.join(format!("{name}.release"));
    let start = Instant::now();
    while !release.exists() && data_dir.exists() && start.elapsed() < HOLD_LIMIT {
        std::thread::sleep(Duration::from_millis(5));
    }

    Ok(())
}

/// Searches the job as the wire carries it, so the marker is found in any
/// of its prompts.
fn hold_marker(job: &Job) -> Option<String> {
    let submit = Request::Submit {
        job: "fake".into(),
        priority: Priority::Background,
        model: ModelVersion::pinned(),
        units: Units::one(job.clone()),
    };
    let encoded = wire::encode_request(&submit).ok()?;
    let text = String::from_utf8_lossy(&encoded);

    let name = text.split("fake-hold:").nth(1)?.split(';').next()?;

    Some(name.to_owned())
}
