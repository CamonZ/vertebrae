//! A project actor owns the journal for its lifetime. The permanent receipt
//! prevents redelivery from authorizing another external effect.
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use vertebrae_core::execution_service::UpdateExecutionStatusParams;

#[derive(Serialize, Deserialize)]
pub(super) enum Receipt {
    Received {
        task_id: String,
        step_config: Box<super::step_executor::StepConfig>,
        worktree: Option<PathBuf>,
    },
    Started,
    Pending(UpdateExecutionStatusParams),
    Acknowledged,
}

pub(super) struct Receipts {
    directory: PathBuf,
    lock: File,
    pub recovery: BTreeSet<String>,
}

impl Drop for Receipts {
    fn drop(&mut self) {
        // A forked worker can briefly inherit the open file description
        // before exec. Release ownership when the supervisor itself stops.
        if let Err(error) = self.lock.unlock() {
            tracing::warn!(%error, "Could not release execution journal lock");
        }
    }
}

impl Receipts {
    pub fn open(directory: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join(".lock"))?;
        lock.try_lock()?;
        let mut receipts = Self {
            directory,
            lock,
            recovery: BTreeSet::new(),
        };
        for entry in fs::read_dir(&receipts.directory)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                let id = path
                    .file_stem()
                    .and_then(|id| id.to_str())
                    .ok_or(io::ErrorKind::InvalidData)?;
                match receipts.read(id)? {
                    Some(Receipt::Started) => tracing::error!(
                        execution_id = id,
                        "Unresolved execution after restart; inspect external effects before authorizing a new attempt"
                    ),
                    Some(Receipt::Received { .. } | Receipt::Pending(_)) => (),
                    _ => continue,
                }
                receipts.recovery.insert(id.to_owned());
            }
        }
        Ok(receipts)
    }

    fn path(&self, id: &str) -> io::Result<PathBuf> {
        if !matches!(Path::new(id).components().next(), Some(Component::Normal(name)) if name == id)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(self.directory.join(format!("{id}.json")))
    }

    pub fn read(&self, id: &str) -> io::Result<Option<Receipt>> {
        match File::open(self.path(id)?) {
            Ok(file) => Ok(Some(serde_json::from_reader(file)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn receive(
        &mut self,
        id: &str,
        task_id: String,
        step_config: Box<super::step_executor::StepConfig>,
        worktree: Option<PathBuf>,
    ) -> io::Result<()> {
        if self.read(id)?.is_none() {
            self.save(
                id,
                &Receipt::Received {
                    task_id,
                    step_config,
                    worktree,
                },
            )?;
            self.recovery.insert(id.to_owned());
        }
        Ok(())
    }

    pub fn begin(&mut self, id: &str) -> io::Result<bool> {
        if !matches!(self.read(id)?, Some(Receipt::Received { .. })) {
            return Ok(false);
        }
        self.save(id, &Receipt::Started)?;
        self.recovery.remove(id);
        Ok(true)
    }

    pub fn record(&mut self, id: &str, params: &UpdateExecutionStatusParams) -> io::Result<bool> {
        if matches!(
            self.read(id)?,
            Some(Receipt::Pending(_) | Receipt::Acknowledged)
        ) {
            return Ok(false);
        }
        self.save(id, &Receipt::Pending(params.clone()))?;
        self.recovery.insert(id.to_owned());
        Ok(true)
    }

    pub fn acknowledge(&mut self, id: &str) -> io::Result<()> {
        self.save(id, &Receipt::Acknowledged)?;
        self.recovery.remove(id);
        Ok(())
    }

    fn save(&self, id: &str, receipt: &Receipt) -> io::Result<()> {
        let path = self.path(id)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(&mut file, receipt)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        File::open(&self.directory)?.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use vertebrae_core::models::ExecutionStatus;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]
        #[test]
        fn dispatch_finish_ack_and_restart_preserve_first_result(events in prop::collection::vec(0u8..5, 1..30)) {
            let temp = tempfile::tempdir().unwrap();
            let open = || Receipts::open(temp.path().to_owned()).unwrap();
            let mut journal = open();
            let mut received = false;
            let mut launched = false;
            let mut first_result = None;
            let mut acknowledged = false;
            let mut markers = 0;
            for (index, event) in events.into_iter().enumerate() {
                match event {
                    0 => {
                        let payload = serde_json::json!({"id":"attempt","task_id":"task","step_type":"llm_inference","prompt":index.to_string()});
                        let dispatch = super::super::project_supervisor::parse_run_step_payload(&payload).unwrap();
                        let config = super::super::project_supervisor::build_step_config_from_payload(&dispatch).unwrap();
                        journal.receive("attempt","task".into(),Box::new(config),None).unwrap();
                        received = true;
                    }
                    1 => {
                        if journal.begin("attempt").unwrap() { markers += 1; }
                        launched |= received;
                    }
                    2 if launched => {
                        let output = index.to_string();
                        let params = UpdateExecutionStatusParams::new(ExecutionStatus::Completed).with_output(&output);
                        prop_assert_eq!(journal.record("attempt", &params).unwrap(), first_result.is_none());
                        first_result.get_or_insert(output);
                    }
                    3 if first_result.is_some() => {
                        journal.acknowledge("attempt").unwrap();
                        acknowledged = true;
                    }
                    4 => {
                        drop(journal);
                        journal = open();
                        prop_assert_eq!(journal.recovery.contains("attempt"), received && !acknowledged);
                    }
                    _ => (),
                }
                prop_assert_eq!(markers, usize::from(launched));
                match journal.read("attempt").unwrap() {
                    Some(Receipt::Received { .. }) => prop_assert!(received && !launched),
                    None => prop_assert!(!received),
                    Some(Receipt::Started) => prop_assert!(launched && first_result.is_none()),
                    Some(Receipt::Pending(params)) => {
                        prop_assert!(!acknowledged);
                        prop_assert_eq!(&params.output, &first_result);
                    }
                    Some(Receipt::Acknowledged) => prop_assert!(acknowledged),
                }
            }
        }
    }
}
