use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

use vertebrae_core::session::HarnessError;

pub(crate) mod controls;
pub(crate) mod outcome;
pub(crate) mod process;
mod replay;
mod schema;
mod sequencing;
mod shutdown;
mod trace;

pub(crate) use outcome::{ChannelRunHandle, OutcomeState, RunCancel, await_state};
pub use process::{ReapMode, reap_process_tree, signal_process_group};
pub(crate) use replay::{
    MAX_TAIL_READ_BYTES, TranscriptDirectorySnapshot, TranscriptDiscoveryIndex,
    TranscriptDiscoveryPaths, TranscriptReplay, TranscriptReplayCache, TranscriptReplayCacheKey,
    TranscriptRevision, TranscriptTailLines, load_transcript_page, record_timestamp, safe_filename,
    tail_read_budget, validated_file,
};
pub(crate) use schema::SchemaValidator;
pub use sequencing::{EventSequencer, SequencedEventSink};
pub use shutdown::interrupt_close_and_await;
pub(crate) use trace::{TraceRecord, TraceSource, trace};

pub(crate) fn validate_directory(path: Option<&Path>) -> Result<(), HarnessError> {
    if let Some(directory) = path
        && !directory.is_dir()
    {
        return Err(HarnessError::InvalidRequest(format!(
            "working directory is not a directory: {}",
            directory.display()
        )));
    }
    Ok(())
}

pub(crate) enum ExecutableCheck {
    File,
    AbsoluteExecutable,
}

impl ExecutableCheck {
    pub fn accepts(&self, path: &Path) -> bool {
        if !path.is_file() {
            return false;
        }
        if matches!(self, Self::AbsoluteExecutable) {
            if !path.is_absolute() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                return path
                    .metadata()
                    .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0);
            }
        }
        true
    }

    pub fn find(&self, path: &OsStr, name: &Path) -> Option<PathBuf> {
        env::split_paths(path)
            .map(|directory| directory.join(name))
            .find(|candidate| self.accepts(candidate))
    }
}

pub(crate) struct ExecutableLookup<'a> {
    pub provider: &'static str,
    pub command: &'static str,
    pub executable: Option<&'a Path>,
    pub environment: &'a BTreeMap<String, String>,
    pub key: &'a str,
    pub search_path: Option<&'a OsStr>,
}

impl ExecutableLookup<'_> {
    pub fn resolve(self) -> Result<PathBuf, HarnessError> {
        let Self {
            provider,
            command,
            executable,
            environment,
            key,
            search_path,
        } = self;
        let configured = executable
            .map(Path::to_path_buf)
            .or_else(|| environment.get(key).map(PathBuf::from))
            .or_else(|| env::var_os(key).map(PathBuf::from));

        if let Some(path) = configured {
            if path.is_file() {
                return Ok(path);
            }
            return Err(HarnessError::Unavailable(format!(
                "{provider} executable does not exist: {}",
                path.display()
            )));
        }

        let name = format!("{command}{}", env::consts::EXE_SUFFIX);
        ExecutableCheck::File
            .find(search_path.unwrap_or_default(), Path::new(&name))
            .ok_or_else(|| {
                HarnessError::Unavailable(format!(
                    "{provider} executable was not found; set {key} or install {command} in PATH"
                ))
            })
    }
}
#[cfg(test)]
mod tests;
