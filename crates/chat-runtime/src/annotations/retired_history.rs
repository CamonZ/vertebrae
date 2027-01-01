//! Removal of the retired per-turn file history: its annotations, and the Git
//! refs that kept its baseline commits alive. Nothing writes these any more.

use super::*;

/// What the retired history wrote, in the session log or as keyed records.
pub(crate) const RETIRED_KINDS: [&str; 3] =
    ["worktree_history", "worktree_origin", "worktree_retention"];

const RECORDS_EXTENSION: &str = "records";
const HEADER_SUFFIX: &str = ".header.json";
/// Written once every session log is free of retired entries.
const LOGS_DONE: &str = "turn-history-retired";

pub(crate) fn is_retired(kind: &str) -> bool {
    RETIRED_KINDS.contains(&kind)
}

#[derive(Debug, Serialize, Deserialize)]
struct RetiredEntry {
    session_id: String,
    kind: String,
    #[serde(default)]
    subject: Option<serde_json::Value>,
    payload: serde_json::Value,
}

/// A baseline commit that an association kept alive.
#[derive(Deserialize)]
struct Baseline {
    epoch: uuid::Uuid,
    repository: PathBuf,
    base_head: Option<String>,
}

impl RetiredEntry {
    fn baseline(&self) -> Option<Baseline> {
        let owns_ref = self
            .subject
            .as_ref()
            .is_some_and(|subject| subject["kind"] == "association");
        owns_ref
            .then(|| serde_json::from_value(self.payload.clone()).ok())
            .flatten()
    }

    /// Release the entry's ref, if it has one. An error means that the
    /// repository could not answer, so a later start should try again.
    fn release(&self) -> Result<(), git2::Error> {
        self.baseline()
            .map_or(Ok(()), |baseline| baseline.release())
    }
}

impl Baseline {
    /// Delete the ref only while it still points at the recorded commit.
    fn release(&self) -> Result<(), git2::Error> {
        let Some(base_head) = &self.base_head else {
            return Ok(());
        };
        let repo = git2::Repository::open(&self.repository)?;
        let name = format!("refs/vertebrae/chat-history/{}", self.epoch);
        let mut reference = match repo.find_reference(&name) {
            Ok(reference) => reference,
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };

        if reference.target().map(|id| id.to_string()).as_ref() == Some(base_head) {
            reference.delete()?;
        }
        Ok(())
    }
}

impl LocalChatAnnotationStore {
    /// Remove the retired history of every session, and nothing else. Safe to
    /// repeat: refs whose repository is away are tried again the next time.
    pub fn retire_turn_history(&self) -> Result<(), AnnotationStoreError> {
        let directory = self.directory()?;
        let logs_done = directory.join(LOGS_DONE);
        let skip_logs = logs_done.try_exists().map_err(io_error)?;
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_error(error)),
        };

        let mut complete = true;
        for entry in entries {
            let path = entry.map_err(io_error)?.path();
            let Some(session) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if validate_session_id(session).is_err() {
                continue;
            }

            let lock = self.session_lock(session);
            let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let retired = match path.extension().and_then(|extension| extension.to_str()) {
                Some(ANNOTATIONS_EXTENSION) if !skip_logs => self.retire_log(session, &path),
                Some(RECORDS_EXTENSION) => retire_records(&path),
                _ => continue,
            };
            if let Err(error) = retired {
                complete = false;
                log::warn!(
                    "[LOCAL_CHAT] could not remove retired history in {}: {error}",
                    path.display()
                );
            }
        }

        if complete && !skip_logs {
            File::create(logs_done).map_err(io_error)?;
        }
        Ok(())
    }

    /// Release a session's refs before its annotations are deleted.
    pub(super) fn release_retired_refs(&self, session: &str) -> Result<(), AnnotationStoreError> {
        let mut entries = retired_headers(&self.records_directory(session)?)
            .unwrap_or_else(|error| {
                log::warn!("[LOCAL_CHAT] could not read retired history records: {error}");
                Vec::new()
            })
            .into_iter()
            .filter_map(|(_, entry)| entry)
            .collect::<Vec<_>>();
        let logged = File::open(self.session_path(session)?).and_then(|log| {
            copy_current_lines(BufReader::new(log), &mut std::io::sink(), |entry| {
                entries.push(entry);
                Ok(())
            })
        });
        if let Err(error) = logged {
            if error.kind() != ErrorKind::NotFound {
                log::warn!("[LOCAL_CHAT] could not read retired history entries: {error}");
            }
        }

        for entry in entries.iter().filter(|entry| entry.session_id == session) {
            if let Err(error) = entry.release() {
                log::warn!("[LOCAL_CHAT] could not release a retired history ref: {error}");
            }
        }
        Ok(())
    }

    fn records_directory(&self, session: &str) -> Result<PathBuf, AnnotationStoreError> {
        Ok(self
            .session_path(session)?
            .with_extension(RECORDS_EXTENSION))
    }

    pub(super) fn remove_records(&self, session: &str) -> Result<(), AnnotationStoreError> {
        match fs::remove_dir_all(self.records_directory(session)?) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(io_error(error)),
            _ => Ok(()),
        }
    }

    /// Rewrite one session log without its retired lines; every other byte,
    /// damaged lines included, stays as it was.
    fn retire_log(&self, session: &str, path: &Path) -> Result<(), AnnotationStoreError> {
        let records = self.records_directory(session)?;
        let mut log = File::open(path).map_err(io_error)?;
        let staged = Staged(path.with_extension("pending"));
        let mut output = File::create(&staged.0).map_err(io_error)?;
        let permissions = log.metadata().map_err(io_error)?.permissions();
        output.set_permissions(permissions).map_err(io_error)?;

        let mut found = false;
        copy_current_lines(BufReader::new(&mut log), &mut output, |entry| {
            found = true;
            if entry.session_id == session && entry.release().is_err() {
                keep_for_retry(&records, &entry)?;
            }
            Ok(())
        })
        .and_then(|()| output.flush())
        .map_err(io_error)?;

        if found {
            fs::rename(&staged.0, path).map_err(io_error)?;
        }
        Ok(())
    }
}

/// A file that is removed again unless it was renamed into place.
struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn keep_for_retry(records: &Path, entry: &RetiredEntry) -> std::io::Result<()> {
    fs::create_dir_all(records)?;
    let name = format!("{}{HEADER_SUFFIX}", uuid::Uuid::new_v4());
    let header = RetiredEntry {
        session_id: entry.session_id.clone(),
        kind: entry.kind.clone(),
        subject: entry.subject.clone(),
        payload: serde_json::json!({
            "epoch": entry.payload["epoch"],
            "repository": entry.payload["repository"],
            "base_head": entry.payload["base_head"],
        }),
    };
    fs::write(records.join(name), serde_json::to_vec(&header)?)
}

/// Delete a session's keyed records, which only the retired history wrote.
/// Headers whose ref could not be released yet are kept.
fn retire_records(records: &Path) -> Result<(), AnnotationStoreError> {
    let kept: HashSet<_> = retired_headers(records)
        .map_err(io_error)?
        .into_iter()
        .filter(|(_, entry)| entry.as_ref().is_some_and(|entry| entry.release().is_err()))
        .map(|(path, _)| path)
        .collect();
    if kept.is_empty() {
        return fs::remove_dir_all(records).map_err(io_error);
    }

    for entry in fs::read_dir(records).map_err(io_error)? {
        let path = entry.map_err(io_error)?.path();
        if !kept.contains(&path) {
            remove_if_present(&path).map_err(io_error)?;
        }
    }
    Ok(())
}

/// Every record header, with no entry for a damaged one.
fn retired_headers(records: &Path) -> std::io::Result<Vec<(PathBuf, Option<RetiredEntry>)>> {
    let files = match fs::read_dir(records) {
        Ok(files) => files,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut headers = Vec::new();
    for file in files {
        let path = file?.path();
        if path.to_string_lossy().ends_with(HEADER_SUFFIX) {
            let entry = serde_json::from_slice(&fs::read(&path)?).ok();
            headers.push((path, entry));
        }
    }
    Ok(headers)
}

/// Copy a session log line by line, handing retired entries to `retired`
/// instead. Lines over the limit are copied unread.
fn copy_current_lines(
    mut log: impl BufRead,
    output: &mut impl Write,
    mut retired: impl FnMut(RetiredEntry) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut line = Vec::new();
    let mut continues = false;
    loop {
        line.clear();
        let read = log
            .by_ref()
            .take(MAX_ANNOTATION_LINE_BYTES as u64)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }

        let starts = !continues;
        continues = !line.ends_with(b"\n") && line.len() == MAX_ANNOTATION_LINE_BYTES;
        let entry = (starts && !continues)
            .then(|| serde_json::from_slice::<RetiredEntry>(&line).ok())
            .flatten()
            .filter(|entry| is_retired(&entry.kind));
        match entry {
            Some(entry) => retired(entry)?,
            None => output.write_all(&line)?,
        }
    }
}

fn io_error(error: std::io::Error) -> AnnotationStoreError {
    AnnotationStoreError::Io(error.to_string())
}

#[cfg(test)]
mod tests;
