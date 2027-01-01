//! `vtb-scorer`: the one process that loads the code-scoring model. Clients
//! (`vertebrae_code_scoring::scorer::Client`) start it on demand as
//! `vtb-scorer --data-dir <dir>`; it serves their shared queue on the
//! data directory's socket and exits once idle. It loads the model the
//! pinned version names under the data directory: the user's chosen folder
//! or the complete download.

use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Mutex,
};
use vertebrae_code_scoring::{pinned, scorer};
use vertebrae_scorer::{Config, Exit};

/// A log past this size is set aside when a scorer starts.
const LOG_LIMIT: u64 = 1024 * 1024;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version")
    {
        println!("vtb-scorer {}", vertebrae_installer::release_version!());
        return ExitCode::SUCCESS;
    }

    let data_dir = match data_dir() {
        Ok(data_dir) => data_dir,
        Err(code) => return code,
    };

    if let Err(error) = log_to(&scorer::directory(&data_dir)) {
        eprintln!("vtb-scorer: no log: {error}");
    }

    let root = pinned::models_root(&data_dir);
    let exit = vertebrae_scorer::run(Config::new(&data_dir), move |jobs, done| {
        vertebrae_code_scoring_runtime::serve(jobs, || pinned::installed_directory(&root), done)
    })
    .await;

    match exit {
        Ok(Exit::Idle | Exit::AlreadyRunning) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "scorer failed");
            ExitCode::FAILURE
        }
    }
}

/// `--data-dir`, or the installer's data directory when it is absent.
fn data_dir() -> Result<PathBuf, ExitCode> {
    match vertebrae_scorer::data_dir_argument(std::env::args_os().skip(1)) {
        Ok(Some(data_dir)) => Ok(data_dir),
        Ok(None) => vertebrae_installer::data_dir().map_err(|error| {
            eprintln!("vtb-scorer: {error}");
            ExitCode::FAILURE
        }),
        Err(usage) => {
            eprintln!("{usage}");
            Err(ExitCode::from(2))
        }
    }
}

/// Logs to `scorer.log` in the scorer's directory, appending, after
/// setting aside a log over [`LOG_LIMIT`].
fn log_to(directory: &Path) -> std::io::Result<()> {
    fs::create_dir_all(directory)?;

    let path = directory.join("scorer.log");
    if fs::metadata(&path).is_ok_and(|log| log.len() > LOG_LIMIT) {
        fs::rename(&path, directory.join("scorer.log.1"))?;
    }

    let file = OpenOptions::new().create(true).append(true).open(path)?;
    tracing_subscriber::fmt()
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,llama_cpp_2=warn".into()),
        )
        .init();

    Ok(())
}
