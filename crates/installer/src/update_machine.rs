//! Durable signed update transaction journal, daemon ownership handover,
//! rollback logic, and TLA+-conformant state machine.
//!
//! This module implements the protocol formally verified in
//! `verification/updater/Recovery.tla`:
//!
//! ```text
//! Idle -> Claimed (Approved) -> Prepared (StagingBinaries)
//!      -> Installed (HandingOverDaemon) -> Reserved (RestartReserved)
//!      -> Launched (Relaunched) -> Done
//!      | Undo (RollingBack) -> RolledBack | ManualRecovery
//!      | Deferred
//! ```
//!
//! Every durable transition atomically persists `transaction.json` via
//! write-to-temp + `sync_all` + rename under an exclusive `fs2` lock so
//! concurrent approvals are serialized, at most one automatic GUI restart is
//! issued per approved update, the daemon is verified healthy before restart,
//! and interrupted updates either roll back cleanly or surface explicit manual
//! recovery.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::binary::BinaryTransaction;
use crate::error::InstallerError;
use crate::manifest::{
    DAEMON_PROGRESS, GUI_PROGRESS, UpdateComponentState, UpdateTransactionResult,
    UpdateTransactionState, mark_components,
};
use crate::paths::data_dir;
use crate::service::{ServiceRelaunch, ServiceStatus, service_status};

/// Maximum number of durable daemon repair authorizations before rolling back.
pub const MAX_REPAIR_TRIES: u8 = 2;

/// Durable journal phases matching `Recovery.tla`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdatePhase {
    Idle,
    Claimed,
    Prepared,
    Installed,
    Undo,
    Reserved,
    Launched,
    Done,
    Manual,
    Deferred,
    Rolled,
}

impl UpdatePhase {
    pub const fn as_tla_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Claimed => "claimed",
            Self::Prepared => "prepared",
            Self::Installed => "installed",
            Self::Undo => "undo",
            Self::Reserved => "reserved",
            Self::Launched => "launched",
            Self::Done => "done",
            Self::Manual => "manual",
            Self::Deferred => "deferred",
            Self::Rolled => "rolled",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Manual | Self::Deferred | Self::Rolled
        )
    }
}

/// Logical daemon lock ownership matching `Recovery.tla`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DaemonOwner {
    Unknown,
    Detached,
    Free,
    Managed,
}

impl DaemonOwner {
    pub const fn as_tla_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Detached => "detached",
            Self::Free => "free",
            Self::Managed => "managed",
        }
    }
}

/// Workspace items snapshotted before activation and restored after relaunch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceItem {
    Conversation,
    Drafts,
    Tabs,
}

impl WorkspaceItem {
    pub const ALL: [Self; 3] = [Self::Drafts, Self::Tabs, Self::Conversation];

    pub const fn as_tla_str(self) -> &'static str {
        match self {
            Self::Drafts => "drafts",
            Self::Tabs => "tabs",
            Self::Conversation => "conversation",
        }
    }
}

/// Trust and safety preconditions evaluated before mutating installed state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdatePreconditions {
    pub approved: bool,
    pub signature_verified: bool,
    pub service_disabled: bool,
    pub active_work: bool,
    pub initial_owner: DaemonOwner,
}

impl UpdatePreconditions {
    pub const fn authorized(&self) -> bool {
        self.approved && self.signature_verified
    }

    pub const fn safe_to_handover(&self) -> bool {
        !self.active_work
            && !self.service_disabled
            && !matches!(self.initial_owner, DaemonOwner::Unknown)
    }
}

/// Durable journal record persisted atomically on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableJournalRecord {
    pub transaction_id: String,
    pub journal: UpdatePhase,
    pub entrants: BTreeSet<u8>,
    pub saved: bool,
    pub installed: u8,
    pub backup: bool,
    pub tries: u8,
    pub calls: u8,
    pub launches: u8,
    pub ambiguous: bool,
    pub verified: bool,
    #[serde(default)]
    pub expected_version: Option<String>,
}

impl DurableJournalRecord {
    pub fn new(transaction_id: impl Into<String>) -> Self {
        Self {
            transaction_id: transaction_id.into(),
            journal: UpdatePhase::Idle,
            entrants: BTreeSet::new(),
            saved: false,
            installed: 0,
            backup: true,
            tries: 0,
            calls: 0,
            launches: 0,
            ambiguous: false,
            verified: false,
            expected_version: None,
        }
    }
}

/// File-backed durable update journal with exclusive `fs2` locking and atomic
/// rename replacement.
#[derive(Debug)]
pub struct UpdateJournalStore {
    root: PathBuf,
    _lock: Option<File>,
}

impl UpdateJournalStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, InstallerError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(|error| InstallerError::CreateDir {
            path: root.clone(),
            reason: error.to_string(),
        })?;
        Ok(Self { root, _lock: None })
    }

    pub fn journal_path(&self) -> PathBuf {
        self.root.join("transaction.json")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.root.join("update.lock")
    }

    /// Acquire the non-blocking exclusive update claim lock. A second
    /// concurrent contender immediately fails with `InstallerError::Update`.
    pub fn try_acquire_claim_lock(&mut self) -> Result<(), InstallerError> {
        if self._lock.is_some() {
            return Ok(());
        }
        let path = self.lock_path();
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| InstallerError::Update {
                reason: format!("Could not open update lock {}: {error}", path.display()),
            })?;
        fs2::FileExt::try_lock_exclusive(&file).map_err(|error| InstallerError::Update {
            reason: format!("Another update transaction is already active: {error}"),
        })?;
        self._lock = Some(file);
        Ok(())
    }

    pub fn persist(&self, record: &DurableJournalRecord) -> Result<(), InstallerError> {
        let target = self.journal_path();
        let tmp = self
            .root
            .join(format!(".transaction.{}.tmp", uuid::Uuid::new_v4()));
        let bytes = serde_json::to_vec_pretty(record).map_err(|error| InstallerError::Update {
            reason: format!("Could not serialize update journal: {error}"),
        })?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|error| InstallerError::Update {
                reason: format!("Could not create temp update journal: {error}"),
            })?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| {
                let _ = fs::remove_file(&tmp);
                InstallerError::Update {
                    reason: format!("Could not write update journal: {error}"),
                }
            })?;
        drop(file);
        fs::rename(&tmp, &target).map_err(|error| {
            let _ = fs::remove_file(&tmp);
            InstallerError::Update {
                reason: format!("Could not atomically replace update journal: {error}"),
            }
        })
    }

    pub fn load(&self) -> Result<Option<DurableJournalRecord>, InstallerError> {
        let path = self.journal_path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(InstallerError::Update {
                    reason: format!("Could not read update journal: {error}"),
                });
            }
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| InstallerError::Update {
                reason: format!("Update journal is corrupt: {error}"),
            })
    }
}

/// Optional JSONL trace writer emitting states in `verification/updater/Recovery.tla`
/// format for `everystate conform`.
#[derive(Debug)]
pub struct RecoveryTraceWriter {
    scenario: String,
    file: File,
}

impl RecoveryTraceWriter {
    pub fn create(path: &Path, scenario: impl Into<String>) -> Result<Self, InstallerError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| InstallerError::CreateDir {
                path: parent.to_path_buf(),
                reason: error.to_string(),
            })?;
        }
        let file = File::create(path).map_err(|error| InstallerError::Update {
            reason: format!("Could not create trace file {}: {error}", path.display()),
        })?;
        Ok(Self {
            scenario: scenario.into(),
            file,
        })
    }

    fn emit(
        &mut self,
        action: Option<&str>,
        state: &UpdateMachineState,
    ) -> Result<(), InstallerError> {
        let entrants: Vec<u8> = state.durable.entrants.iter().copied().collect();
        let restored: Vec<&'static str> = state.restored.iter().map(|i| i.as_tla_str()).collect();
        let s_json = serde_json::json!({
            "journal": state.durable.journal.as_tla_str(),
            "owner": state.owner.as_tla_str(),
            "entrants": entrants,
            "saved": state.durable.saved,
            "installed": state.durable.installed,
            "backup": state.durable.backup,
            "tries": state.durable.tries,
            "calls": state.durable.calls,
            "daemon": state.daemon_generation,
            "healthy": state.healthy,
            "issued": state.issued,
            "early": state.early,
            "launches": state.durable.launches,
            "gui": state.gui_generation,
            "restored": restored,
            "ipc": state.ipc,
            "crashed": state.crashed,
            "ambiguous": state.durable.ambiguous,
            "down": state.down,
            "unsafe": state.unsafe_handover,
            "lost": state.lost_active_work,
            "verified": state.durable.verified,
        });
        let record = match action {
            Some(_) => serde_json::json!({
                "action": "Step",
                "state": { "scenario": self.scenario, "s": s_json },
            }),
            None => serde_json::json!({
                "state": { "scenario": self.scenario, "s": s_json },
            }),
        };
        writeln!(self.file, "{record}").map_err(|error| InstallerError::Update {
            reason: format!("Could not write trace record: {error}"),
        })
    }
}

/// Complete observable state of an update transaction (durable + volatile).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateMachineState {
    pub durable: DurableJournalRecord,
    pub owner: DaemonOwner,
    pub daemon_generation: u8,
    pub healthy: bool,
    pub issued: bool,
    pub early: bool,
    pub gui_generation: u8,
    pub restored: BTreeSet<WorkspaceItem>,
    pub ipc: bool,
    pub crashed: bool,
    pub down: bool,
    pub unsafe_handover: bool,
    pub lost_active_work: bool,
}

impl UpdateMachineState {
    pub fn ready_to_complete(&self) -> bool {
        self.ipc
            && self.gui_generation == 1
            && WorkspaceItem::ALL
                .iter()
                .all(|item| self.restored.contains(item))
    }
}

/// Production update transaction and daemon handover state machine backed by
/// [`UpdateJournalStore`].
#[derive(Debug)]
pub struct UpdateTransactionMachine {
    store: UpdateJournalStore,
    preconditions: UpdatePreconditions,
    state: UpdateMachineState,
    trace: Option<RecoveryTraceWriter>,
}

impl UpdateTransactionMachine {
    pub fn new(
        store: UpdateJournalStore,
        transaction_id: impl Into<String>,
        preconditions: UpdatePreconditions,
        mut trace: Option<RecoveryTraceWriter>,
    ) -> Result<Self, InstallerError> {
        let state = UpdateMachineState {
            durable: DurableJournalRecord::new(transaction_id),
            owner: preconditions.initial_owner,
            daemon_generation: 0,
            healthy: false,
            issued: false,
            early: false,
            gui_generation: 0,
            restored: BTreeSet::new(),
            ipc: false,
            crashed: false,
            down: false,
            unsafe_handover: false,
            lost_active_work: false,
        };
        if let Some(writer) = trace.as_mut() {
            writer.emit(None, &state)?;
        }
        Ok(Self {
            store,
            preconditions,
            state,
            trace,
        })
    }

    /// Recover an update transaction across process boundaries from the
    /// durable journal on disk.
    ///
    /// - If no journal exists on disk (`None`), initializes a clean `Idle`
    ///   machine.
    /// - If a durable journal exists in [`UpdatePhase::Reserved`], marks
    ///   `ambiguous = true` and durably transitions to [`UpdatePhase::Manual`]
    ///   so an automatic GUI restart token is never replayed after a crash or
    ///   reboot.
    /// - All volatile fields (`healthy`, `ipc`, `restored`, `issued`, `down`)
    ///   are reset to their cold-start defaults.
    pub fn recover_from_store(
        store: UpdateJournalStore,
        fallback_transaction_id: impl Into<String>,
        preconditions: UpdatePreconditions,
        mut trace: Option<RecoveryTraceWriter>,
    ) -> Result<Self, InstallerError> {
        let mut durable = match store.load()? {
            Some(record) => record,
            None => DurableJournalRecord::new(fallback_transaction_id),
        };
        if durable.journal == UpdatePhase::Reserved {
            durable.ambiguous = true;
            durable.journal = UpdatePhase::Manual;
            store.persist(&durable)?;
        }
        let state = UpdateMachineState {
            durable,
            owner: preconditions.initial_owner,
            daemon_generation: 0,
            healthy: false,
            issued: false,
            early: false,
            gui_generation: 0,
            restored: BTreeSet::new(),
            ipc: false,
            crashed: false,
            down: false,
            unsafe_handover: false,
            lost_active_work: false,
        };
        if let Some(writer) = trace.as_mut() {
            writer.emit(None, &state)?;
        }
        Ok(Self {
            store,
            preconditions,
            state,
            trace,
        })
    }

    pub fn state(&self) -> &UpdateMachineState {
        &self.state
    }

    pub fn phase(&self) -> UpdatePhase {
        self.state.durable.journal
    }

    fn record_step(&mut self, action: &str) -> Result<(), InstallerError> {
        if let Some(writer) = self.trace.as_mut() {
            writer.emit(Some(action), &self.state)?;
        }
        Ok(())
    }

    fn persist_and_record(&mut self, action: &str) -> Result<(), InstallerError> {
        self.store.persist(&self.state.durable)?;
        self.record_step(action)
    }

    fn ensure_running(&self, action: &str) -> Result<(), InstallerError> {
        if self.state.down {
            return Err(InstallerError::Update {
                reason: format!("Cannot execute {action} while process is down before recovery"),
            });
        }
        if self.state.durable.journal.is_terminal() {
            return Err(InstallerError::Update {
                reason: format!(
                    "Cannot execute {action} from terminal phase {:?}",
                    self.state.durable.journal
                ),
            });
        }
        Ok(())
    }

    /// Attempt to claim an approved, signed update transaction exclusively.
    ///
    /// If approval or signature verification failed, transitions durably to
    /// [`UpdatePhase::Deferred`] without acquiring ownership or mutating files.
    pub fn claim(&mut self, entrant_id: u8) -> Result<UpdatePhase, InstallerError> {
        self.ensure_running("Claim")?;
        if !self.preconditions.authorized() {
            if self.state.durable.journal != UpdatePhase::Idle {
                return Err(InstallerError::Update {
                    reason: "Unauthorized update can only defer from Idle".to_string(),
                });
            }
            self.state.durable.journal = UpdatePhase::Deferred;
            self.persist_and_record("Journal")?;
            return Ok(self.phase());
        }

        if self.state.durable.journal != UpdatePhase::Idle
            || self.state.durable.entrants.contains(&entrant_id)
        {
            return Err(InstallerError::Update {
                reason: "Update transaction has already been claimed".to_string(),
            });
        }

        self.store.try_acquire_claim_lock()?;
        self.state.durable.entrants.insert(entrant_id);
        self.state.durable.journal = UpdatePhase::Claimed;
        self.persist_and_record("Claim")?;
        Ok(self.phase())
    }

    /// Snapshot workspace state (drafts, tabs, active conversation) before
    /// activation, or defer safely if preconditions forbid daemon handover.
    pub fn snapshot_workspace(&mut self) -> Result<UpdatePhase, InstallerError> {
        self.ensure_running("Snapshot")?;
        if self.state.durable.journal != UpdatePhase::Claimed {
            return Err(InstallerError::Update {
                reason: format!("Snapshot requires Claimed, got {:?}", self.phase()),
            });
        }
        if !self.preconditions.safe_to_handover() {
            self.state.durable.journal = UpdatePhase::Deferred;
            self.persist_and_record("Journal")?;
            return Ok(self.phase());
        }
        if self.state.durable.saved {
            return Err(InstallerError::Update {
                reason: "Workspace snapshot was already saved".to_string(),
            });
        }
        self.state.durable.saved = true;
        self.persist_and_record("Snapshot")?;
        Ok(self.phase())
    }

    /// Durably mark preparation complete (`Prepared`), or `Manual` if disk
    /// space is exhausted before activation.
    pub fn commit_prepared(&mut self, disk_full: bool) -> Result<UpdatePhase, InstallerError> {
        self.ensure_running("Journal(prepared)")?;
        if self.state.durable.journal != UpdatePhase::Claimed || !self.state.durable.saved {
            return Err(InstallerError::Update {
                reason: "Prepared journal write requires Claimed with saved snapshot".to_string(),
            });
        }
        self.state.durable.journal = if disk_full {
            UpdatePhase::Manual
        } else {
            UpdatePhase::Prepared
        };
        self.persist_and_record("Journal")?;
        Ok(self.phase())
    }

    /// Atomically activate the verified new bundle while retaining backup of
    /// the previous bundle, then durably record `Installed`.
    pub fn activate_bundle<F>(&mut self, activate: F) -> Result<UpdatePhase, InstallerError>
    where
        F: FnOnce() -> Result<(), InstallerError>,
    {
        self.ensure_running("Activate")?;
        if self.state.durable.journal != UpdatePhase::Prepared || self.state.durable.installed != 0
        {
            return Err(InstallerError::Update {
                reason: format!(
                    "Activate requires Prepared and installed=0, got {:?}",
                    self.phase()
                ),
            });
        }
        activate()?;
        self.state.durable.installed = 1;
        self.state.durable.backup = true;
        self.record_step("Activate")?;

        self.state.durable.journal = UpdatePhase::Installed;
        self.persist_and_record("Journal")?;
        Ok(self.phase())
    }

    /// Gracefully drain an identified, idle detached daemon so the service
    /// manager can acquire the daemon lock without contention.
    pub fn drain_detached_daemon<F>(&mut self, shutdown: F) -> Result<(), InstallerError>
    where
        F: FnOnce() -> Result<(), InstallerError>,
    {
        self.ensure_running("Drain")?;
        if self.state.durable.journal != UpdatePhase::Installed {
            return Err(InstallerError::Update {
                reason: format!("Drain requires Installed, got {:?}", self.phase()),
            });
        }
        if !matches!(
            self.state.owner,
            DaemonOwner::Detached | DaemonOwner::Unknown
        ) {
            return Err(InstallerError::Update {
                reason: format!("Drain requires detached owner, got {:?}", self.state.owner),
            });
        }
        if !self.preconditions.safe_to_handover() {
            return Err(InstallerError::Update {
                reason: "Refusing to drain daemon when handover preconditions are unsafe"
                    .to_string(),
            });
        }
        shutdown()?;
        self.state.owner = DaemonOwner::Free;
        self.record_step("Drain")
    }

    /// Roll back activated binaries and durably leave [`UpdatePhase::Installed`]
    /// for a terminal phase when draining a detached daemon fails.
    pub fn abort_after_drain_failure<Restore>(
        &mut self,
        restore_binaries: Restore,
    ) -> Result<UpdatePhase, InstallerError>
    where
        Restore: FnOnce() -> Result<(), InstallerError>,
    {
        self.ensure_running("DrainRollback")?;
        if restore_binaries().is_ok() {
            self.state.durable.installed = 0;
            self.state.durable.journal = UpdatePhase::Rolled;
        } else {
            self.state.durable.journal = UpdatePhase::Manual;
        }
        self.persist_and_record("Journal")?;
        Ok(self.phase())
    }

    /// Reserve one durable repair authorization (`Budget`) and invoke the OS
    /// service manager (`Repair`), bounded to [`MAX_REPAIR_TRIES`].
    ///
    /// Returns `Ok(true)` if the managed service acquired ownership, or
    /// `Ok(false)` if this repair attempt did not acquire ownership (e.g.
    /// transient macOS LWCR exit 78).
    pub fn attempt_managed_repair<F>(&mut self, repair: F) -> Result<bool, InstallerError>
    where
        F: FnOnce(u8) -> Result<bool, InstallerError>,
    {
        self.ensure_running("Repair")?;
        if self.state.durable.journal != UpdatePhase::Installed
            || self.state.owner != DaemonOwner::Free
        {
            return Err(InstallerError::Update {
                reason: format!(
                    "Repair requires Installed with free owner, got {:?} / {:?}",
                    self.phase(),
                    self.state.owner
                ),
            });
        }
        if self.state.durable.calls != self.state.durable.tries
            || self.state.durable.tries >= MAX_REPAIR_TRIES
        {
            return Err(InstallerError::Update {
                reason: "Daemon repair retry budget is exhausted".to_string(),
            });
        }

        // Write-ahead durable budget reservation.
        self.state.durable.tries += 1;
        self.persist_and_record("Budget")?;

        let attempt_index = self.state.durable.calls;
        let acquired = repair(attempt_index)?;
        self.state.durable.calls += 1;
        if acquired {
            self.state.owner = DaemonOwner::Managed;
        }
        self.persist_and_record("Repair")?;
        Ok(acquired)
    }

    /// Probe the managed daemon and record its observed generation as healthy.
    pub fn probe_managed_daemon<F>(&mut self, probe: F) -> Result<(), InstallerError>
    where
        F: FnOnce(u8) -> Result<(), InstallerError>,
    {
        self.ensure_running("Probe")?;
        if self.state.owner != DaemonOwner::Managed || self.state.healthy {
            return Err(InstallerError::Update {
                reason: format!(
                    "Probe requires managed unhealthy daemon, got owner={:?} healthy={}",
                    self.state.owner, self.state.healthy
                ),
            });
        }
        probe(self.state.durable.installed)?;
        self.state.healthy = true;
        self.state.daemon_generation = self.state.durable.installed;
        self.record_step("Probe")
    }

    /// Enter [`UpdatePhase::Undo`] (RollingBack) after the repair budget is
    /// exhausted without acquiring managed ownership.
    pub fn begin_rollback(&mut self) -> Result<UpdatePhase, InstallerError> {
        self.ensure_running("Journal(undo)")?;
        if self.state.durable.journal != UpdatePhase::Installed
            || self.state.durable.calls < MAX_REPAIR_TRIES
            || self.state.owner != DaemonOwner::Free
        {
            return Err(InstallerError::Update {
                reason: "Rollback requires exhausted repair budget with free owner".to_string(),
            });
        }
        self.state.durable.journal = UpdatePhase::Undo;
        self.persist_and_record("Journal")?;
        Ok(self.phase())
    }

    /// Execute verified rollback: restore previous binaries, start old managed
    /// daemon, probe health, and verify old generation.
    ///
    /// Persists `installed = 0` immediately after binaries are restored. If
    /// restoring binaries, starting the old service, or probing the old daemon
    /// fails, durably transitions to terminal [`UpdatePhase::Manual`] instead
    /// of wedging in non-terminal [`UpdatePhase::Undo`]. Supports resuming
    /// `StartOld`/`ProbeOld` if a prior crash left `Undo` with `installed == 0`.
    pub fn execute_rollback<Restore, StartOld, ProbeOld>(
        &mut self,
        restore_binaries: Restore,
        start_old_service: StartOld,
        probe_old_daemon: ProbeOld,
    ) -> Result<UpdatePhase, InstallerError>
    where
        Restore: FnOnce() -> Result<(), InstallerError>,
        StartOld: FnOnce() -> Result<(), InstallerError>,
        ProbeOld: FnOnce(u8) -> Result<(), InstallerError>,
    {
        self.ensure_running("Rollback")?;
        if self.state.durable.journal != UpdatePhase::Undo || self.state.durable.installed > 1 {
            return Err(InstallerError::Update {
                reason: "Rollback requires Undo phase with installed in {0, 1}".to_string(),
            });
        }

        if self.state.durable.installed == 1 {
            if restore_binaries().is_err() {
                self.state.durable.journal = UpdatePhase::Manual;
                self.persist_and_record("Journal")?;
                return Ok(self.phase());
            }
            self.state.durable.installed = 0;
            self.persist_and_record("Rollback")?;
        }

        if start_old_service().is_err() {
            self.state.durable.journal = UpdatePhase::Manual;
            self.persist_and_record("Journal")?;
            return Ok(self.phase());
        }
        self.state.owner = DaemonOwner::Managed;
        self.record_step("StartOld")?;

        if self.probe_managed_daemon(probe_old_daemon).is_err() {
            self.state.durable.journal = UpdatePhase::Manual;
            self.persist_and_record("Journal")?;
            return Ok(self.phase());
        }

        self.state.durable.verified = true;
        self.record_step("VerifyOld")?;

        self.state.durable.journal = UpdatePhase::Rolled;
        self.persist_and_record("Journal")?;
        Ok(self.phase())
    }

    /// Durably reserve the single automatic GUI restart token.
    ///
    /// Enforces `HealthyFirst`: refuses to reserve restart unless the managed
    /// daemon is verified healthy on the new generation.
    pub fn reserve_gui_restart(&mut self) -> Result<UpdatePhase, InstallerError> {
        self.ensure_running("Journal(reserved)")?;
        if self.state.durable.journal != UpdatePhase::Installed || !self.state.healthy {
            return Err(InstallerError::Update {
                reason: "Cannot reserve GUI restart before managed daemon is verified healthy"
                    .to_string(),
            });
        }
        self.state.durable.journal = UpdatePhase::Reserved;
        self.persist_and_record("Journal")?;
        Ok(self.phase())
    }

    /// Issue the automatic GUI relaunch at most once.
    ///
    /// Enforces `Once` (`launches <= 1`) and `HealthyFirst` (`healthy == true`).
    /// The callback returns `true` when the newly launched GUI matches the new
    /// generation (`1`) and `false` if a stale GUI (`0`) came back up.
    pub fn launch_gui_once<F>(&mut self, launch: F) -> Result<UpdatePhase, InstallerError>
    where
        F: FnOnce() -> Result<bool, InstallerError>,
    {
        self.ensure_running("Launch")?;
        if self.state.durable.journal != UpdatePhase::Reserved {
            return Err(InstallerError::Update {
                reason: format!("Launch requires Reserved phase, got {:?}", self.phase()),
            });
        }
        if !self.state.healthy {
            return Err(InstallerError::Update {
                reason: "Refusing to launch GUI while daemon is unhealthy".to_string(),
            });
        }
        if self.state.issued || self.state.durable.launches >= 1 {
            return Err(InstallerError::Update {
                reason: "Automatic GUI restart token has already been consumed".to_string(),
            });
        }

        let fresh_gui = launch()?;
        self.state.issued = true;
        self.state.early = false;
        self.state.durable.launches += 1;
        self.state.gui_generation = u8::from(fresh_gui);
        self.record_step("Launch")?;

        self.state.durable.journal = UpdatePhase::Launched;
        self.persist_and_record("Journal")?;

        if self.state.gui_generation == 0 {
            self.state.durable.journal = UpdatePhase::Manual;
            self.persist_and_record("Journal")?;
        }
        Ok(self.phase())
    }

    /// Restore one snapshotted workspace item after a fresh GUI relaunch.
    pub fn restore_workspace_item(&mut self, item: WorkspaceItem) -> Result<(), InstallerError> {
        self.ensure_running("Restore")?;
        if self.state.durable.journal != UpdatePhase::Launched || self.state.gui_generation != 1 {
            return Err(InstallerError::Update {
                reason: "Workspace restore requires Launched phase on the updated GUI".to_string(),
            });
        }
        if !self.state.restored.insert(item) {
            return Err(InstallerError::Update {
                reason: format!("Workspace item {item:?} was already restored"),
            });
        }
        self.record_step("Restore")
    }

    /// Establish fresh IPC between the updated GUI and healthy managed daemon.
    pub fn connect_ipc(&mut self) -> Result<(), InstallerError> {
        self.ensure_running("Connect")?;
        if self.state.durable.journal != UpdatePhase::Launched
            || self.state.gui_generation != 1
            || !self.state.healthy
            || self.state.ipc
        {
            return Err(InstallerError::Update {
                reason: "IPC connect requires Launched phase, updated GUI, and healthy daemon"
                    .to_string(),
            });
        }
        self.state.ipc = true;
        self.record_step("Connect")
    }

    /// Durably mark the update transaction `Done` once versions, workspace
    /// restoration, managed daemon health, and fresh IPC are all confirmed.
    pub fn complete(&mut self) -> Result<UpdatePhase, InstallerError> {
        self.ensure_running("Journal(done)")?;
        if self.state.durable.journal != UpdatePhase::Launched || !self.state.ready_to_complete() {
            return Err(InstallerError::Update {
                reason: "Cannot complete update before full workspace restore and fresh IPC"
                    .to_string(),
            });
        }
        self.state.durable.journal = UpdatePhase::Done;
        self.persist_and_record("Journal")?;
        Ok(self.phase())
    }

    /// Model an abrupt process/host crash (`Reboot`), clearing volatile state
    /// while leaving the durable journal untouched on disk.
    pub fn simulate_reboot(&mut self) -> Result<(), InstallerError> {
        self.ensure_running("Reboot")?;
        if self.state.crashed {
            return Err(InstallerError::Update {
                reason: "Interruption budget already consumed".to_string(),
            });
        }
        self.state.crashed = true;
        self.state.down = true;
        self.state.durable.ambiguous = self.state.durable.journal == UpdatePhase::Reserved;
        self.state.ipc = false;
        self.state.healthy = false;
        self.state.restored.clear();
        self.state.issued = false;
        self.record_step("Reboot")
    }

    /// Recover from durable disk journal after a crash or reboot (`Recover`).
    ///
    /// A crash while `Reserved` is ambiguous — recovery transitions durably to
    /// [`UpdatePhase::Manual`] and never replays the launch token.
    pub fn recover_after_reboot(&mut self) -> Result<UpdatePhase, InstallerError> {
        if !self.state.down {
            return Err(InstallerError::Update {
                reason: "Recover requires process to be down".to_string(),
            });
        }
        let persisted = self.store.load()?.unwrap_or_else(|| {
            DurableJournalRecord::new(self.state.durable.transaction_id.clone())
        });
        self.state.durable.journal = persisted.journal;
        self.state.durable.entrants = persisted.entrants;
        self.state.durable.saved = persisted.saved;
        self.state.durable.installed = persisted.installed;
        self.state.durable.backup = persisted.backup;
        self.state.durable.tries = persisted.tries;
        self.state.durable.calls = persisted.calls;
        self.state.durable.launches = persisted.launches;
        self.state.durable.verified = persisted.verified;
        self.state.down = false;
        if self.state.durable.journal == UpdatePhase::Reserved {
            self.state.durable.ambiguous = true;
            self.state.durable.journal = UpdatePhase::Manual;
            self.store.persist(&self.state.durable)?;
        }
        self.record_step("Recover")?;
        Ok(self.phase())
    }

    /// Observe a managed daemon crash (`DaemonCrash`), dropping health and IPC.
    pub fn observe_daemon_crash(&mut self) -> Result<(), InstallerError> {
        self.ensure_running("DaemonCrash")?;
        if !self.state.healthy || self.state.crashed {
            return Err(InstallerError::Update {
                reason: "DaemonCrash requires a healthy daemon and unused crash budget".to_string(),
            });
        }
        self.state.owner = DaemonOwner::Free;
        self.state.healthy = false;
        self.state.ipc = false;
        self.state.crashed = true;
        self.record_step("DaemonCrash")
    }

    /// Supervised service-manager reacquisition after a managed daemon crash
    /// during `Reserved` or `Launched` (`Reacquire`).
    pub fn reacquire_managed_daemon(&mut self) -> Result<(), InstallerError> {
        self.ensure_running("Reacquire")?;
        if self.state.owner != DaemonOwner::Free
            || !self.state.crashed
            || !matches!(
                self.state.durable.journal,
                UpdatePhase::Reserved | UpdatePhase::Launched
            )
        {
            return Err(InstallerError::Update {
                reason: "Reacquire requires crashed free daemon in Reserved or Launched"
                    .to_string(),
            });
        }
        self.state.owner = DaemonOwner::Managed;
        self.record_step("Reacquire")
    }
}

// ---------------------------------------------------------------------------
// Production Tauri-free update transaction orchestrator
// ---------------------------------------------------------------------------

/// Default directory for the durable update journal (`<data_dir>/update-journal`).
pub fn default_update_journal_dir() -> Result<PathBuf, InstallerError> {
    Ok(data_dir()?.join("update-journal"))
}

/// Configuration for running an approved component + GUI update transaction
/// through [`UpdateTransactionMachine`] and [`UpdateJournalStore`].
#[derive(Debug, Clone)]
pub struct ApprovedUpdateContext {
    pub journal_root: PathBuf,
    pub trace_path: Option<PathBuf>,
    pub trace_scenario: String,
    pub daemon_changed: bool,
    pub daemon_was_registered: bool,
}

impl ApprovedUpdateContext {
    pub fn for_production(
        daemon_changed: bool,
        daemon_was_registered: bool,
    ) -> Result<Self, InstallerError> {
        Ok(Self {
            journal_root: default_update_journal_dir()?,
            trace_path: std::env::var_os("VTB_UPDATER_TRACE_PATH").map(PathBuf::from),
            trace_scenario: "ok".to_string(),
            daemon_changed,
            daemon_was_registered,
        })
    }
}

/// Platform/caller hooks supplied to [`execute_approved_update_transaction`].
pub struct ApprovedUpdateCallbacks<'a> {
    pub activate_binaries: Box<dyn FnMut() -> Result<BinaryTransaction, InstallerError> + 'a>,
    pub verify_links: Box<dyn FnMut() -> Result<(), InstallerError> + 'a>,
    pub drain_detached_daemon: Box<dyn FnMut() -> Result<(), InstallerError> + 'a>,
    pub reload_daemon: Box<dyn FnMut() -> Result<ServiceRelaunch, InstallerError> + 'a>,
    pub query_service_status: Box<dyn FnMut() -> Result<ServiceStatus, InstallerError> + 'a>,
    pub install_gui: Box<dyn FnMut() -> Result<(), InstallerError> + 'a>,
    pub on_progress: Box<dyn FnMut(&UpdateTransactionResult) + 'a>,
}

/// Execute an approved update transaction end-to-end through the TLA+-verified
/// [`UpdateTransactionMachine`] and file-backed [`UpdateJournalStore`].
///
/// Populates `result.transaction_id`, acquires the exclusive `fs2` claim lock,
/// persists durable journal phases (`Claimed -> Prepared -> Installed -> Reserved`
/// or `Undo -> Rolled | Manual`), drains any detached daemon before bounded
/// 2-try service repair, verifies daemon health before reserving the single GUI
/// restart token, and rolls back binaries + daemon cleanly on failure.
pub fn execute_approved_update_transaction(
    ctx: &ApprovedUpdateContext,
    result: &mut UpdateTransactionResult,
    callbacks: &mut ApprovedUpdateCallbacks<'_>,
) -> Result<UpdateTransactionMachine, InstallerError> {
    let mut machine = begin_approved_machine(ctx, result)?;
    let transaction = activate_and_verify_components(&mut machine, result, callbacks)?;
    let daemon_lifecycle = handover_or_rollback_daemon(ctx, &mut machine, &transaction, callbacks)?;
    finalize_gui_and_reserve_restart(
        &mut machine,
        transaction,
        (ctx.daemon_changed, daemon_lifecycle),
        result,
        callbacks,
    )?;
    Ok(machine)
}

fn begin_approved_machine(
    ctx: &ApprovedUpdateContext,
    result: &mut UpdateTransactionResult,
) -> Result<UpdateTransactionMachine, InstallerError> {
    let preconditions = UpdatePreconditions {
        approved: true,
        signature_verified: true,
        service_disabled: false,
        active_work: false,
        initial_owner: DaemonOwner::Detached,
    };
    let prior_store = UpdateJournalStore::open(&ctx.journal_root)?;
    let _recovered = UpdateTransactionMachine::recover_from_store(
        prior_store,
        "prior-recovery",
        preconditions,
        None,
    )?;

    let transaction_id = uuid::Uuid::new_v4().to_string();
    result.transaction_id = Some(transaction_id.clone());

    let store = UpdateJournalStore::open(&ctx.journal_root)?;
    let trace = match &ctx.trace_path {
        Some(path) => Some(RecoveryTraceWriter::create(path, &ctx.trace_scenario)?),
        None => None,
    };
    let mut machine = UpdateTransactionMachine::new(store, transaction_id, preconditions, trace)?;
    if !result.version.is_empty() {
        machine.state.durable.expected_version = Some(result.version.clone());
    }
    machine.claim(1)?;
    machine.snapshot_workspace()?;
    machine.commit_prepared(false)?;
    Ok(machine)
}

fn activate_and_verify_components(
    machine: &mut UpdateTransactionMachine,
    result: &mut UpdateTransactionResult,
    callbacks: &mut ApprovedUpdateCallbacks<'_>,
) -> Result<BinaryTransaction, InstallerError> {
    let mut active_tx: Option<BinaryTransaction> = None;
    machine.activate_bundle(|| {
        let tx = (callbacks.activate_binaries)()?;
        if let Err(error) = (callbacks.verify_links)() {
            let _ = tx.rollback();
            return Err(error);
        }
        active_tx = Some(tx);
        Ok(())
    })?;
    let transaction = active_tx.ok_or_else(|| InstallerError::Update {
        reason: "Binary activation did not produce a transaction handle".to_string(),
    })?;
    mark_components(
        result,
        UpdateComponentState::Activated,
        "Atomically activated",
    );
    (callbacks.on_progress)(result);
    Ok(transaction)
}

fn drain_or_rollback_daemon(
    ctx: &ApprovedUpdateContext,
    machine: &mut UpdateTransactionMachine,
    transaction: &BinaryTransaction,
    callbacks: &mut ApprovedUpdateCallbacks<'_>,
) -> Result<(), InstallerError> {
    let drain_result = if ctx.daemon_changed && ctx.daemon_was_registered {
        machine.drain_detached_daemon(|| (callbacks.drain_detached_daemon)())
    } else {
        machine.drain_detached_daemon(|| Ok(()))
    };
    let Err(error) = drain_result else {
        return Ok(());
    };
    let terminal = machine.abort_after_drain_failure(|| transaction.rollback())?;
    Err(if terminal == UpdatePhase::Rolled {
        InstallerError::Update {
            reason: format!("{error}; previous binaries were restored"),
        }
    } else {
        InstallerError::Update {
            reason: format!(
                "{error}; managed component rollback also failed and requires manual recovery"
            ),
        }
    })
}

fn handover_or_rollback_daemon(
    ctx: &ApprovedUpdateContext,
    machine: &mut UpdateTransactionMachine,
    transaction: &BinaryTransaction,
    callbacks: &mut ApprovedUpdateCallbacks<'_>,
) -> Result<DaemonLifecycleOutcome, InstallerError> {
    drain_or_rollback_daemon(ctx, machine, transaction, callbacks)?;

    if !(ctx.daemon_changed && ctx.daemon_was_registered) {
        let outcome = reconcile_daemon_service(
            ctx.daemon_changed,
            ctx.daemon_was_registered,
            &mut callbacks.reload_daemon,
            &mut callbacks.query_service_status,
        )?;
        machine.attempt_managed_repair(|_| Ok(true))?;
        machine.probe_managed_daemon(|_| Ok(()))?;
        return Ok(outcome);
    }

    let mut healthy_pid: Option<u32> = None;
    let mut last_error: Option<InstallerError> = None;
    for _ in 0..MAX_REPAIR_TRIES {
        let acquired = machine.attempt_managed_repair(|_| match (callbacks.reload_daemon)() {
            Ok(ServiceRelaunch::Restarted { pid }) => {
                healthy_pid = Some(pid);
                Ok(true)
            }
            Ok(ServiceRelaunch::NotRegistered) => {
                last_error = Some(InstallerError::Update {
                    reason: "Daemon service registration disappeared before relaunch; no unregistered service was started".to_string(),
                });
                Ok(false)
            }
            Err(error) => {
                last_error = Some(InstallerError::Update {
                    reason: format!("Updated daemon service could not be relaunched: {error}"),
                });
                Ok(false)
            }
        })?;
        if acquired {
            break;
        }
    }

    if let Some(pid) = healthy_pid {
        machine.probe_managed_daemon(|_| Ok(()))?;
        return Ok(DaemonLifecycleOutcome {
            message: format!(
                "Managed daemon changed; registered service relaunched and healthy (PID {pid})"
            ),
            restarted: true,
        });
    }

    rollback_after_exhausted_repair(machine, transaction, last_error, callbacks)
}

fn rollback_after_exhausted_repair(
    machine: &mut UpdateTransactionMachine,
    transaction: &BinaryTransaction,
    last_error: Option<InstallerError>,
    callbacks: &mut ApprovedUpdateCallbacks<'_>,
) -> Result<DaemonLifecycleOutcome, InstallerError> {
    let failure = last_error.unwrap_or_else(|| InstallerError::Update {
        reason: "Updated daemon service did not become healthy within repair budget".to_string(),
    });
    machine.begin_rollback()?;
    let rollback_phase = machine.execute_rollback(
        || transaction.rollback(),
        || match (callbacks.reload_daemon)() {
            Ok(ServiceRelaunch::Restarted { .. }) => Ok(()),
            Ok(ServiceRelaunch::NotRegistered) => Err(InstallerError::Update {
                reason: "the previously registered daemon service is no longer registered"
                    .to_string(),
            }),
            Err(error) => Err(error),
        },
        |_| Ok(()),
    )?;
    if rollback_phase == UpdatePhase::Rolled {
        Err(failure)
    } else {
        Err(InstallerError::Update {
            reason: format!(
                "{failure}; rollback did not reach a verified healthy daemon and requires manual recovery"
            ),
        })
    }
}

fn finalize_gui_and_reserve_restart(
    machine: &mut UpdateTransactionMachine,
    transaction: BinaryTransaction,
    (daemon_changed, daemon_lifecycle): (bool, DaemonLifecycleOutcome),
    result: &mut UpdateTransactionResult,
    callbacks: &mut ApprovedUpdateCallbacks<'_>,
) -> Result<(), InstallerError> {
    result.daemon_service = daemon_lifecycle.message.clone();
    result.state = UpdateTransactionState::HealthChecked;
    mark_components(
        result,
        UpdateComponentState::HealthChecked,
        "Managed symlink verified",
    );
    result.progress[DAEMON_PROGRESS].message = daemon_lifecycle.message;
    (callbacks.on_progress)(result);

    if let Err(error) = (callbacks.install_gui)() {
        return Err(rollback_failure(
            &transaction,
            error,
            daemon_lifecycle.restarted,
            &mut callbacks.reload_daemon,
        ));
    }

    machine.reserve_gui_restart()?;
    transaction.commit();

    result.progress[GUI_PROGRESS].state = UpdateComponentState::PendingRelaunch;
    result.progress[GUI_PROGRESS].message = "Installed; GUI relaunch remains deferred".to_string();
    result.state = UpdateTransactionState::DeferredRelaunch;
    result.recovery_action = Some(if daemon_changed {
        "Update completed without a forced restart. vtb-daemon was updated; relaunch the GUI to reconnect on the matching version (the GUI will not fall back to an embedded writer)."
            .to_string()
    } else {
        "Update completed without a forced restart. Relaunch the GUI later to use the new GUI build."
            .to_string()
    });
    result.restart_forced = false;
    (callbacks.on_progress)(result);
    Ok(())
}

/// Actionable recovery notice surfaced when an update transaction was
/// interrupted or failed post-restart verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UpdateRecoveryNotice {
    pub transaction_id: String,
    pub phase: String,
    pub message: String,
    pub recovery_steps: Vec<String>,
}

/// Atomically consume the durable GUI restart reservation at most once per
/// update attempt (`Reserved` + `launches == 0` -> `Launched` + `launches == 1`).
///
/// Returns `Ok(true)` only for the single caller authorized to invoke the GUI
/// relaunch. Subsequent callers, concurrent callers, or mismatched transaction
/// IDs receive `Ok(false)` and must not restart the application.
pub fn consume_restart_reservation(
    journal_root: &Path,
    expected_transaction_id: Option<&str>,
) -> Result<bool, InstallerError> {
    let mut store = UpdateJournalStore::open(journal_root)?;
    store.try_acquire_claim_lock()?;
    let Some(mut record) = store.load()? else {
        return Ok(false);
    };
    if let Some(expected) = expected_transaction_id
        && record.transaction_id != expected
    {
        return Ok(false);
    }
    if record.journal != UpdatePhase::Reserved || record.launches > 0 {
        return Ok(false);
    }
    record.journal = UpdatePhase::Launched;
    record.launches = 1;
    store.persist(&record)?;
    Ok(true)
}

/// Reconcile the durable update journal after the GUI restarts.
///
/// Never triggers an automatic relaunch.
/// - `Launched` with matching version (when known), restored workspace, and
///   connected IPC transitions durably to `Done` and returns `Ok(None)`.
/// - `Launched` with a version mismatch, failed workspace restore, or failed
///   IPC transitions durably to `Manual` with actionable recovery steps.
/// - `Reserved` indicates an interrupted restart; marks `ambiguous = true` and
///   transitions durably to `Manual` to prevent restart loops.
fn reconcile_launched_journal(
    store: &UpdateJournalStore,
    record: &mut DurableJournalRecord,
    versions: (&str, Option<&str>),
    workspace_restored: bool,
    ipc_connected: bool,
) -> Result<Option<UpdateRecoveryNotice>, InstallerError> {
    let (actual_gui_version, expected_version) = versions;
    let version_ok = expected_version.is_none_or(|exp| exp == actual_gui_version);
    if version_ok && workspace_restored && ipc_connected {
        record.journal = UpdatePhase::Done;
        store.persist(record)?;
        return Ok(None);
    }
    let mut reasons = Vec::new();
    if let Some(expected) = expected_version
        && expected != actual_gui_version
    {
        reasons.push(format!(
            "expected GUI version {expected} but started on {actual_gui_version}"
        ));
    }
    if !workspace_restored {
        reasons.push("saved chat workspace could not be restored".to_string());
    }
    if !ipc_connected {
        reasons.push("could not reconnect to vtb-daemon".to_string());
    }
    record.journal = UpdatePhase::Manual;
    store.persist(record)?;
    Ok(Some(UpdateRecoveryNotice {
        transaction_id: record.transaction_id.clone(),
        phase: UpdatePhase::Manual.as_tla_str().to_string(),
        message: format!(
            "Update post-restart verification did not complete: {}.",
            reasons.join("; ")
        ),
        recovery_steps: vec![
            "Do not rely on automatic retries; restart Vertebrae manually if an older window is open."
                .to_string(),
            "Check Settings > Updates and verify vtb-daemon status with `launchctl list com.vertebrae.daemon`."
                .to_string(),
            "Inspect ~/Library/Logs/vertebrae/daemon.error.log if chat reconnection failed."
                .to_string(),
        ],
    }))
}

pub fn reconcile_post_restart_journal(
    journal_root: &Path,
    actual_gui_version: &str,
    expected_version: Option<&str>,
    workspace_restored: bool,
    ipc_connected: bool,
) -> Result<Option<UpdateRecoveryNotice>, InstallerError> {
    let mut store = UpdateJournalStore::open(journal_root)?;
    if store.try_acquire_claim_lock().is_err() {
        return Ok(None);
    }
    let Some(mut record) = store.load()? else {
        return Ok(None);
    };

    match record.journal {
        UpdatePhase::Launched => {
            let resolved_expected = expected_version
                .map(str::to_owned)
                .or_else(|| record.expected_version.clone());
            reconcile_launched_journal(
                &store,
                &mut record,
                (actual_gui_version, resolved_expected.as_deref()),
                workspace_restored,
                ipc_connected,
            )
        }
        UpdatePhase::Reserved => {
            record.ambiguous = true;
            record.journal = UpdatePhase::Manual;
            store.persist(&record)?;
            Ok(Some(UpdateRecoveryNotice {
                transaction_id: record.transaction_id,
                phase: UpdatePhase::Manual.as_tla_str().to_string(),
                message: "The previous update installed, but the automatic restart was interrupted before completing. Automatic relaunch was skipped to avoid a restart loop.".to_string(),
                recovery_steps: vec![
                    "Quit and reopen Vertebrae manually to finish switching to the installed build."
                        .to_string(),
                    "Check Settings > Updates to confirm the installed version and daemon health."
                        .to_string(),
                ],
            }))
        }
        UpdatePhase::Manual if record.ambiguous => Ok(Some(UpdateRecoveryNotice {
            transaction_id: record.transaction_id,
            phase: UpdatePhase::Manual.as_tla_str().to_string(),
            message: "The previous update requires manual recovery before retrying.".to_string(),
            recovery_steps: vec![
                "Verify the active GUI version in Settings > Updates.".to_string(),
                "Check vtb-daemon health before starting another update.".to_string(),
            ],
        })),
        UpdatePhase::Idle
        | UpdatePhase::Claimed
        | UpdatePhase::Prepared
        | UpdatePhase::Installed
        | UpdatePhase::Undo
        | UpdatePhase::Done
        | UpdatePhase::Manual
        | UpdatePhase::Deferred
        | UpdatePhase::Rolled => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// Production daemon reconciliation & rollback helpers (shared by GUI & CLI)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonLifecycleOutcome {
    pub message: String,
    pub restarted: bool,
}

/// Daemon registration state inspected before a startup component refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupDaemonRegistration {
    /// No daemon restart is needed (binary unchanged, disabled, or no service installed).
    NotRegistered,
    /// The OS service is currently loaded and should be reloaded normally.
    Loaded,
    /// On macOS, the LaunchAgent plist is installed and enabled, but not loaded in launchd.
    /// Startup refresh must drain any detached daemon, wait for the host lock, and bootstrap.
    InstalledUnloaded,
}

pub const DAEMON_HOST_LOCK_FILENAME: &str = "vtb-daemon.lock";
const DETACHED_DRAIN_ATTEMPTS: usize = 80;

pub fn inspect_daemon_registration(daemon_changed: bool) -> Result<bool, InstallerError> {
    if !daemon_changed {
        return Ok(false);
    }

    #[cfg(target_os = "macos")]
    if crate::macos::service_disabled()? {
        return Ok(false);
    }

    match service_status() {
        Ok(ServiceStatus::NotLoaded) => Ok(false),
        Ok(ServiceStatus::Running { .. } | ServiceStatus::Loaded { .. }) => Ok(true),
        Err(error) => Err(InstallerError::Update {
            reason: format!(
                "Could not inspect daemon service registration before activation: {error}"
            ),
        }),
    }
}

pub fn inspect_startup_daemon_registration(
    daemon_changed: bool,
) -> Result<StartupDaemonRegistration, InstallerError> {
    if !daemon_changed {
        return Ok(StartupDaemonRegistration::NotRegistered);
    }

    #[cfg(target_os = "macos")]
    if crate::macos::service_disabled()? {
        return Ok(StartupDaemonRegistration::NotRegistered);
    }

    match service_status() {
        Ok(ServiceStatus::Running { .. } | ServiceStatus::Loaded { .. }) => {
            Ok(StartupDaemonRegistration::Loaded)
        }
        Ok(ServiceStatus::NotLoaded) => {
            #[cfg(target_os = "macos")]
            if crate::macos::plist_installed()? {
                return Ok(StartupDaemonRegistration::InstalledUnloaded);
            }
            Ok(StartupDaemonRegistration::NotRegistered)
        }
        Err(error) => Err(InstallerError::Update {
            reason: format!(
                "Could not inspect daemon service registration before activation: {error}"
            ),
        }),
    }
}

/// Check whether the daemon host lock at `lock_path` is currently free.
///
/// Missing lock files are treated as free without creating them.
pub fn host_lock_is_free(lock_path: &Path) -> Result<bool, InstallerError> {
    if !lock_path.exists() {
        return Ok(true);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(|error| InstallerError::Update {
            reason: format!(
                "Could not inspect daemon host lock at {}: {error}",
                lock_path.display()
            ),
        })?;
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => {
            let _ = fs2::FileExt::unlock(&file);
            Ok(true)
        }
        Err(_) => Ok(false),
    }
}

/// Gracefully stop an identified detached `vtb-daemon` holding this
/// installation's host lock and wait until it exits and releases the lock.
///
/// Never signals a process unless `identify_daemon` positively identifies it
/// as this installation's `vtb-daemon`.
pub fn drain_detached_daemon_with<LockFree, Identify, Terminate, Alive, Wait>(
    mut is_lock_free: LockFree,
    mut identify_daemon: Identify,
    mut send_sigterm: Terminate,
    mut is_alive: Alive,
    mut wait: Wait,
) -> Result<(), InstallerError>
where
    LockFree: FnMut() -> Result<bool, InstallerError>,
    Identify: FnMut() -> Result<u32, InstallerError>,
    Terminate: FnMut(u32) -> Result<(), InstallerError>,
    Alive: FnMut(u32) -> bool,
    Wait: FnMut(),
{
    if is_lock_free()? {
        return Ok(());
    }

    let pid = identify_daemon()?;
    send_sigterm(pid)?;

    for attempt in 0..DETACHED_DRAIN_ATTEMPTS {
        if attempt > 0 {
            wait();
        }
        if !is_alive(pid) && is_lock_free()? {
            return Ok(());
        }
    }

    Err(InstallerError::ServiceHealth {
        reason: format!(
            "Timed out waiting for detached vtb-daemon (PID {pid}) to exit and release the host lock"
        ),
    })
}

pub fn finish_startup_refresh(
    transaction: BinaryTransaction,
    registered: bool,
    reload: impl FnMut() -> Result<ServiceRelaunch, InstallerError>,
) -> Result<(), InstallerError> {
    let registration = if registered {
        StartupDaemonRegistration::Loaded
    } else {
        StartupDaemonRegistration::NotRegistered
    };
    finish_startup_refresh_with_drain(transaction, registration, || Ok(()), reload)
}

pub fn finish_startup_refresh_with_drain(
    transaction: BinaryTransaction,
    registration: StartupDaemonRegistration,
    mut drain_detached: impl FnMut() -> Result<(), InstallerError>,
    reload: impl FnMut() -> Result<ServiceRelaunch, InstallerError>,
) -> Result<(), InstallerError> {
    match registration {
        StartupDaemonRegistration::NotRegistered => {
            transaction.commit();
            Ok(())
        }
        StartupDaemonRegistration::Loaded => {
            finish_activation(transaction, true, true, reload, |_| Ok(()))
        }
        StartupDaemonRegistration::InstalledUnloaded => {
            if let Err(error) = drain_detached() {
                return Err(rollback_failure(&transaction, error, false, reload));
            }
            finish_activation(transaction, true, true, reload, |_| Ok(()))
        }
    }
}

pub fn finish_activation(
    transaction: BinaryTransaction,
    changed: bool,
    registered: bool,
    mut reload: impl FnMut() -> Result<ServiceRelaunch, InstallerError>,
    finish: impl FnOnce(DaemonLifecycleOutcome) -> Result<(), InstallerError>,
) -> Result<(), InstallerError> {
    let lifecycle = reconcile_daemon_service(changed, registered, &mut reload, service_status)
        .map_err(|error| {
            rollback_failure(&transaction, error, changed && registered, &mut reload)
        })?;
    let restarted = lifecycle.restarted;
    if let Err(error) = finish(lifecycle) {
        return Err(rollback_failure(&transaction, error, restarted, reload));
    }

    transaction.commit();
    Ok(())
}

pub fn reconcile_daemon_service<Relaunch, Status>(
    daemon_changed: bool,
    daemon_was_registered: bool,
    mut relaunch: Relaunch,
    mut status: Status,
) -> Result<DaemonLifecycleOutcome, InstallerError>
where
    Relaunch: FnMut() -> Result<ServiceRelaunch, InstallerError>,
    Status: FnMut() -> Result<ServiceStatus, InstallerError>,
{
    if daemon_changed && daemon_was_registered {
        return match relaunch().map_err(|error| InstallerError::Update {
            reason: format!("Updated daemon service could not be relaunched: {error}"),
        })? {
            ServiceRelaunch::Restarted { pid } => Ok(DaemonLifecycleOutcome {
                message: format!(
                    "Managed daemon changed; registered service relaunched and healthy (PID {pid})"
                ),
                restarted: true,
            }),
            ServiceRelaunch::NotRegistered => Err(InstallerError::Update {
                reason: "Daemon service registration disappeared before relaunch; no unregistered service was started".to_string(),
            }),
        };
    }

    if daemon_changed {
        return Ok(DaemonLifecycleOutcome {
            message: "Managed daemon changed; service is unregistered or disabled, so no service was started"
                .to_string(),
            restarted: false,
        });
    }

    let status = status()?;
    Ok(DaemonLifecycleOutcome {
        message: match status {
            ServiceStatus::Running { pid } => {
                format!("Running (PID {pid}); daemon artifact unchanged, so no restart was needed")
            }
            ServiceStatus::Loaded { last_exit_status } => format!(
                "Loaded but not running (last exit status: {last_exit_status}); daemon artifact unchanged, so no restart was needed"
            ),
            ServiceStatus::NotLoaded => {
                "Not loaded; daemon artifact unchanged and no service lifecycle change requested"
                    .to_string()
            }
        },
        restarted: false,
    })
}

pub fn rollback_failure(
    transaction: &BinaryTransaction,
    original: InstallerError,
    restore_registered_daemon: bool,
    reload: impl FnMut() -> Result<ServiceRelaunch, InstallerError>,
) -> InstallerError {
    if let Err(error) = transaction.rollback() {
        return InstallerError::Update {
            reason: format!("{original}; managed component rollback also failed: {error}"),
        };
    }

    if restore_registered_daemon && let Err(error) = restore_daemon_after_rollback(reload) {
        return InstallerError::Update {
            reason: format!(
                "{original}; previous binaries were restored, but the daemon service could not be restored: {error}"
            ),
        };
    }
    original
}

pub fn restore_daemon_after_rollback<Relaunch>(mut relaunch: Relaunch) -> Result<(), InstallerError>
where
    Relaunch: FnMut() -> Result<ServiceRelaunch, InstallerError>,
{
    match relaunch()? {
        ServiceRelaunch::Restarted { .. } => Ok(()),
        ServiceRelaunch::NotRegistered => Err(InstallerError::Update {
            reason: "the previously registered daemon service is no longer registered".to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn unchanged_daemon_reports_status_without_relaunching_service() {
        let relaunch_calls = Cell::new(0);
        let status_calls = Cell::new(0);

        let outcome = reconcile_daemon_service(
            false,
            true,
            || {
                relaunch_calls.set(relaunch_calls.get() + 1);
                Ok(ServiceRelaunch::Restarted { pid: 99 })
            },
            || {
                status_calls.set(status_calls.get() + 1);
                Ok(ServiceStatus::Running { pid: 42 })
            },
        )
        .unwrap();

        assert_eq!(relaunch_calls.get(), 0);
        assert_eq!(status_calls.get(), 1);
        assert_eq!(
            outcome,
            DaemonLifecycleOutcome {
                message: "Running (PID 42); daemon artifact unchanged, so no restart was needed"
                    .to_string(),
                restarted: false,
            }
        );
    }

    #[test]
    fn changed_daemon_does_not_start_unregistered_service() {
        let outcome = reconcile_daemon_service(
            true,
            false,
            || panic!("unexpected relaunch"),
            || panic!("unexpected status"),
        )
        .unwrap();
        assert!(!outcome.restarted);
        assert!(outcome.message.contains("unregistered or disabled"));
    }

    #[test]
    fn changed_daemon_relaunches_registered_service_and_reports_healthy_pid() {
        let relaunch_calls = Cell::new(0);

        let outcome = reconcile_daemon_service(
            true,
            true,
            || {
                relaunch_calls.set(relaunch_calls.get() + 1);
                Ok(ServiceRelaunch::Restarted { pid: 73 })
            },
            || Ok(ServiceStatus::NotLoaded),
        )
        .unwrap();

        assert_eq!(relaunch_calls.get(), 1);
        assert_eq!(
            outcome,
            DaemonLifecycleOutcome {
                message:
                    "Managed daemon changed; registered service relaunched and healthy (PID 73)"
                        .to_string(),
                restarted: true,
            }
        );
    }

    #[test]
    fn registered_service_disappearing_during_update_is_a_transaction_failure() {
        let error = reconcile_daemon_service(
            true,
            true,
            || Ok(ServiceRelaunch::NotRegistered),
            || Ok(ServiceStatus::NotLoaded),
        )
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "Daemon service registration disappeared before relaunch; no unregistered service was started"
        );
    }

    #[test]
    fn daemon_relaunch_failure_is_exposed_to_update_transaction() {
        let error = reconcile_daemon_service(
            true,
            true,
            || {
                Err(InstallerError::ServiceHealth {
                    reason: "still inactive".to_string(),
                })
            },
            || Ok(ServiceStatus::NotLoaded),
        )
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "Updated daemon service could not be relaunched: Daemon service did not become healthy after relaunch: still inactive"
        );
    }

    #[test]
    fn rollback_relaunch_requires_previously_registered_service_to_return() {
        assert!(
            restore_daemon_after_rollback(|| Ok(ServiceRelaunch::Restarted { pid: 7 })).is_ok()
        );
        let error =
            restore_daemon_after_rollback(|| Ok(ServiceRelaunch::NotRegistered)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the previously registered daemon service is no longer registered"
        );
    }

    #[test]
    fn startup_without_registered_replacement_leaves_the_service_alone() {
        let transaction = BinaryTransaction::activate(&[]).unwrap();
        finish_startup_refresh(transaction, false, || panic!("unexpected reload")).unwrap();
    }

    #[test]
    fn gui_install_failure_reloads_the_restored_daemon_after_successful_activation() {
        let transaction = BinaryTransaction::activate(&[]).unwrap();
        let mut pids = [73, 91].into_iter();
        let result = finish_activation(
            transaction,
            true,
            true,
            || {
                Ok(ServiceRelaunch::Restarted {
                    pid: pids.next().unwrap(),
                })
            },
            |lifecycle| {
                assert!(lifecycle.restarted);
                Err(InstallerError::Update {
                    reason: "GUI install failed".to_string(),
                })
            },
        );

        assert_eq!(result.unwrap_err().to_string(), "GUI install failed");
        assert_eq!(pids.len(), 0);
    }

    #[test]
    fn startup_and_updater_restore_service_after_replacement_rejection() {
        for startup in [true, false] {
            for rollback_healthy in [true, false] {
                let transaction = BinaryTransaction::activate(&[]).unwrap();
                let mut attempts = 0;
                let reload = || {
                    attempts += 1;
                    match attempts {
                        1 => Err(InstallerError::ServiceHealth {
                            reason: "launch constraint violation".into(),
                        }),
                        2 if rollback_healthy => Ok(ServiceRelaunch::Restarted { pid: 73 }),
                        2 => Err(InstallerError::ServiceHealth {
                            reason: "rollback handshake failed".into(),
                        }),
                        _ => panic!("unexpected retry"),
                    }
                };

                let result = if startup {
                    finish_startup_refresh(transaction, true, reload)
                } else {
                    finish_activation(transaction, true, true, reload, |_| {
                        panic!("GUI install before readiness")
                    })
                };

                let error = result.unwrap_err().to_string();
                assert_eq!(attempts, 2);
                assert!(error.contains("launch constraint violation"));
                assert_eq!(
                    error.contains("rollback handshake failed"),
                    !rollback_healthy
                );
            }
        }
    }

    #[test]
    fn startup_refresh_with_unloaded_plist_drains_detached_daemon_and_bootstraps_launchd() {
        use std::cell::RefCell;

        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join(DAEMON_HOST_LOCK_FILENAME);
        let detached_lock = File::create(&lock_path).unwrap();
        fs2::FileExt::try_lock_exclusive(&detached_lock).unwrap();
        assert!(!host_lock_is_free(&lock_path).unwrap());

        let transaction = BinaryTransaction::activate(&[]).unwrap();
        let mut detached_lock = Some(detached_lock);
        let mut detached_alive = true;
        let mut polls_after_sigterm = 0usize;
        let events: RefCell<Vec<&str>> = RefCell::new(Vec::new());

        finish_startup_refresh_with_drain(
            transaction,
            StartupDaemonRegistration::InstalledUnloaded,
            || {
                drain_detached_daemon_with(
                    || host_lock_is_free(&lock_path),
                    || {
                        events.borrow_mut().push("identify");
                        Ok(4242)
                    },
                    |pid| {
                        assert_eq!(pid, 4242);
                        events.borrow_mut().push("sigterm");
                        Ok(())
                    },
                    |pid| {
                        assert_eq!(pid, 4242);
                        polls_after_sigterm += 1;
                        if polls_after_sigterm >= 3 {
                            detached_alive = false;
                            if let Some(lock) = detached_lock.take() {
                                let _ = fs2::FileExt::unlock(&lock);
                                drop(lock);
                            }
                        }
                        detached_alive
                    },
                    || {},
                )
            },
            || {
                assert!(
                    host_lock_is_free(&lock_path).unwrap(),
                    "host lock must be free before launchd bootstraps the new daemon"
                );
                events.borrow_mut().push("bootstrap_and_handshake");
                Ok(ServiceRelaunch::Restarted { pid: 9001 })
            },
        )
        .expect("startup refresh should drain detached daemon and bootstrap launchd");

        assert_eq!(
            *events.borrow(),
            vec!["identify", "sigterm", "bootstrap_and_handshake"]
        );
        assert!(host_lock_is_free(&lock_path).unwrap());
    }

    #[test]
    fn startup_refresh_refuses_to_stop_unidentified_lock_holder_and_never_bootstraps() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join(DAEMON_HOST_LOCK_FILENAME);
        let unknown_lock = File::create(&lock_path).unwrap();
        fs2::FileExt::try_lock_exclusive(&unknown_lock).unwrap();

        let transaction = BinaryTransaction::activate(&[]).unwrap();
        let error = finish_startup_refresh_with_drain(
            transaction,
            StartupDaemonRegistration::InstalledUnloaded,
            || {
                drain_detached_daemon_with(
                    || host_lock_is_free(&lock_path),
                    || {
                        Err(InstallerError::ServiceHealth {
                            reason: "Refusing to stop unidentified process".into(),
                        })
                    },
                    |_| panic!("must never signal an unidentified process"),
                    |_| true,
                    || {},
                )
            },
            || panic!("must not bootstrap when detached drain failed"),
        )
        .expect_err("unidentified lock holder must abort startup refresh");

        assert!(error.to_string().contains("unidentified process"));
    }

    #[test]
    fn update_fails_and_restores_previous_binaries_when_old_daemon_never_exits() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ApprovedUpdateContext {
            journal_root: dir.path().join("journal"),
            trace_path: None,
            trace_scenario: "rollback".to_string(),
            daemon_changed: true,
            daemon_was_registered: true,
        };
        let mut result = crate::manifest::empty_result("release", "2.0.0", Some("build-99"));
        let mut bootstrap_calls = 0usize;
        let mut callbacks = ApprovedUpdateCallbacks {
            activate_binaries: Box::new(|| BinaryTransaction::activate(&[])),
            verify_links: Box::new(|| Ok(())),
            drain_detached_daemon: Box::new(|| Ok(())),
            reload_daemon: Box::new(|| {
                // Simulate Registration::reload timing out while waiting for launchd to unload:
                // bootstrap is never invoked, so no second daemon is started.
                Err(InstallerError::ServiceHealth {
                    reason: "Timed out waiting for launchd to unload com.vertebrae.daemon after bootout; the old daemon did not exit in time".into(),
                })
            }),
            query_service_status: Box::new(|| Ok(ServiceStatus::Running { pid: 100 })),
            install_gui: Box::new(|| {
                bootstrap_calls += 1;
                panic!("GUI must not install when old daemon never exited")
            }),
            on_progress: Box::new(|_| {}),
        };

        let error = execute_approved_update_transaction(&ctx, &mut result, &mut callbacks)
            .expect_err("update must fail when old daemon never exits");
        drop(callbacks);

        assert_eq!(bootstrap_calls, 0);
        assert!(
            error
                .to_string()
                .contains("Timed out waiting for launchd to unload"),
            "unexpected error: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("rollback did not reach a verified healthy daemon"),
            "expected actionable rollback note: {error}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn startup_refresh_and_timeout_rollback_preserve_exact_binary_on_disk() {
        struct HomeGuard {
            _dir: tempfile::TempDir,
            prev: Option<std::ffi::OsString>,
        }
        impl HomeGuard {
            fn new() -> Self {
                let dir = tempfile::tempdir().unwrap();
                let prev = std::env::var_os("HOME");
                // SAFETY: serialized via serial_test::serial.
                unsafe { std::env::set_var("HOME", dir.path()) };
                Self { _dir: dir, prev }
            }
        }
        impl Drop for HomeGuard {
            fn drop(&mut self) {
                match &self.prev {
                    Some(v) => unsafe { std::env::set_var("HOME", v) },
                    None => unsafe { std::env::remove_var("HOME") },
                }
            }
        }

        let _home = HomeGuard::new();
        let src_dir = tempfile::tempdir().unwrap();
        let old_src = src_dir.path().join("vtb-daemon-old");
        let new_src = src_dir.path().join("vtb-daemon-new");
        fs::write(&old_src, b"old-daemon-v1").unwrap();
        fs::write(&new_src, b"new-daemon-v2").unwrap();

        let staged = crate::install_binary(crate::DAEMON_BIN, &old_src).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), b"old-daemon-v1");

        // Failure case: detached daemon never exits -> previous binary is restored and no bootstrap runs.
        let lock_path = crate::data_dir().unwrap().join(DAEMON_HOST_LOCK_FILENAME);
        let held_lock = File::create(&lock_path).unwrap();
        fs2::FileExt::try_lock_exclusive(&held_lock).unwrap();

        let tx_fail = BinaryTransaction::activate(&[(crate::DAEMON_BIN, &new_src)]).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), b"new-daemon-v2");
        let err = finish_startup_refresh_with_drain(
            tx_fail,
            StartupDaemonRegistration::InstalledUnloaded,
            || {
                drain_detached_daemon_with(
                    || host_lock_is_free(&lock_path),
                    || Ok(7777),
                    |_| Ok(()),
                    |_| true,
                    || {},
                )
            },
            || panic!("must not bootstrap when detached daemon never exited"),
        )
        .expect_err("drain timeout must fail and roll back");
        assert!(err.to_string().contains("Timed out waiting for detached"));
        assert_eq!(
            fs::read(&staged).unwrap(),
            b"old-daemon-v1",
            "previous binary must be restored after drain timeout"
        );

        // Success case: detached daemon exits and releases lock -> new binary committed and launchd owns it.
        let mut held_lock = Some(held_lock);
        let alive = Cell::new(true);
        let tx_ok = BinaryTransaction::activate(&[(crate::DAEMON_BIN, &new_src)]).unwrap();
        let mut launchd_pid = None;
        finish_startup_refresh_with_drain(
            tx_ok,
            StartupDaemonRegistration::InstalledUnloaded,
            || {
                drain_detached_daemon_with(
                    || host_lock_is_free(&lock_path),
                    || Ok(7777),
                    |_| {
                        alive.set(false);
                        if let Some(lock) = held_lock.take() {
                            let _ = fs2::FileExt::unlock(&lock);
                        }
                        Ok(())
                    },
                    |_| alive.get(),
                    || {},
                )
            },
            || {
                assert!(host_lock_is_free(&lock_path).unwrap());
                launchd_pid = Some(9090);
                Ok(ServiceRelaunch::Restarted { pid: 9090 })
            },
        )
        .expect("startup refresh should commit new binary and bootstrap launchd");

        assert_eq!(launchd_pid, Some(9090));
        assert_eq!(fs::read(&staged).unwrap(), b"new-daemon-v2");
    }

    #[test]
    #[serial_test::serial]
    fn drain_failure_rolls_back_activated_binaries_and_leaves_terminal_journal() {
        struct HomeGuard {
            _dir: tempfile::TempDir,
            prev: Option<std::ffi::OsString>,
        }
        impl HomeGuard {
            fn new() -> Self {
                let dir = tempfile::tempdir().unwrap();
                let prev = std::env::var_os("HOME");
                // SAFETY: serialized via serial_test::serial.
                unsafe { std::env::set_var("HOME", dir.path()) };
                Self { _dir: dir, prev }
            }
        }
        impl Drop for HomeGuard {
            fn drop(&mut self) {
                match &self.prev {
                    Some(v) => unsafe { std::env::set_var("HOME", v) },
                    None => unsafe { std::env::remove_var("HOME") },
                }
            }
        }

        let _home = HomeGuard::new();
        let src_dir = tempfile::tempdir().unwrap();
        let old_src = src_dir.path().join("vtb-daemon-old");
        let new_src = src_dir.path().join("vtb-daemon-new");
        fs::write(&old_src, b"old-daemon-v1").unwrap();
        fs::write(&new_src, b"new-daemon-v2").unwrap();
        let staged = crate::install_binary(crate::DAEMON_BIN, &old_src).unwrap();

        let journal_root = src_dir.path().join("journal");
        let ctx = ApprovedUpdateContext {
            journal_root: journal_root.clone(),
            trace_path: None,
            trace_scenario: "rollback".to_string(),
            daemon_changed: true,
            daemon_was_registered: true,
        };
        let mut result = crate::manifest::empty_result("release", "2.0.0", Some("build-1"));
        let mut callbacks = ApprovedUpdateCallbacks {
            activate_binaries: Box::new(|| {
                BinaryTransaction::activate(&[(crate::DAEMON_BIN, &new_src)])
            }),
            verify_links: Box::new(|| Ok(())),
            drain_detached_daemon: Box::new(|| {
                Err(InstallerError::ServiceHealth {
                    reason: "unidentified lock holder".to_string(),
                })
            }),
            reload_daemon: Box::new(|| panic!("must not reload after drain failure")),
            query_service_status: Box::new(|| Ok(ServiceStatus::NotLoaded)),
            install_gui: Box::new(|| panic!("must not install GUI after drain failure")),
            on_progress: Box::new(|_| {}),
        };

        let error = execute_approved_update_transaction(&ctx, &mut result, &mut callbacks)
            .expect_err("drain failure must fail the update");
        drop(callbacks);

        assert!(error.to_string().contains("unidentified lock holder"));
        assert!(
            error
                .to_string()
                .contains("previous binaries were restored")
        );
        assert_eq!(
            fs::read(&staged).unwrap(),
            b"old-daemon-v1",
            "drain failure must restore previous binaries on disk"
        );
        let persisted = UpdateJournalStore::open(&journal_root)
            .unwrap()
            .load()
            .unwrap()
            .unwrap();
        assert_eq!(persisted.journal, UpdatePhase::Rolled);
        assert_eq!(persisted.installed, 0);
        assert_eq!(persisted.expected_version.as_deref(), Some("2.0.0"));
    }

    #[test]
    fn post_restart_reconciliation_uses_persisted_expected_version_when_omitted() {
        let dir = tempfile::tempdir().unwrap();
        let journal_root = dir.path().join("journal");
        let store = UpdateJournalStore::open(&journal_root).unwrap();
        let mut record = DurableJournalRecord::new("tx-persisted-ver");
        record.journal = UpdatePhase::Launched;
        record.launches = 1;
        record.expected_version = Some("0.2.0".to_string());
        store.persist(&record).unwrap();

        let notice = reconcile_post_restart_journal(&journal_root, "0.1.0", None, true, true)
            .unwrap()
            .expect("persisted expected_version must detect stale GUI");
        assert_eq!(notice.phase, "manual");
        assert!(notice.message.contains("expected GUI version 0.2.0"));
        assert!(notice.message.contains("started on 0.1.0"));
        assert_eq!(store.load().unwrap().unwrap().journal, UpdatePhase::Manual);
    }

    #[test]
    fn restart_reservation_is_consumed_at_most_once_per_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let journal_root = dir.path().join("journal");
        let store = UpdateJournalStore::open(&journal_root).unwrap();
        let mut record = DurableJournalRecord::new("tx-restart-once");
        record.journal = UpdatePhase::Reserved;
        record.launches = 0;
        store.persist(&record).unwrap();

        assert!(
            !consume_restart_reservation(&journal_root, Some("wrong-tx")).unwrap(),
            "mismatched transaction id must not consume reservation"
        );
        assert!(
            consume_restart_reservation(&journal_root, Some("tx-restart-once")).unwrap(),
            "first matching consumer must be authorized"
        );
        assert!(
            !consume_restart_reservation(&journal_root, Some("tx-restart-once")).unwrap(),
            "second consumer must be rejected to prevent restart loops"
        );

        let persisted = store.load().unwrap().unwrap();
        assert_eq!(persisted.journal, UpdatePhase::Launched);
        assert_eq!(persisted.launches, 1);
    }

    #[test]
    fn post_restart_reconciliation_completes_on_verified_state_and_reports_recovery_on_faults() {
        // Happy path: Launched + version match + workspace restored + IPC connected -> Done.
        {
            let dir = tempfile::tempdir().unwrap();
            let journal_root = dir.path().join("journal");
            let store = UpdateJournalStore::open(&journal_root).unwrap();
            let mut record = DurableJournalRecord::new("tx-ok");
            record.journal = UpdatePhase::Launched;
            record.launches = 1;
            store.persist(&record).unwrap();

            let notice =
                reconcile_post_restart_journal(&journal_root, "0.2.0", Some("0.2.0"), true, true)
                    .unwrap();
            assert!(notice.is_none());
            assert_eq!(store.load().unwrap().unwrap().journal, UpdatePhase::Done);
        }

        // Version mismatch -> Manual with actionable recovery steps.
        {
            let dir = tempfile::tempdir().unwrap();
            let journal_root = dir.path().join("journal");
            let store = UpdateJournalStore::open(&journal_root).unwrap();
            let mut record = DurableJournalRecord::new("tx-stale-gui");
            record.journal = UpdatePhase::Launched;
            record.launches = 1;
            store.persist(&record).unwrap();

            let notice =
                reconcile_post_restart_journal(&journal_root, "0.1.0", Some("0.2.0"), true, true)
                    .unwrap()
                    .expect("version mismatch must return recovery notice");
            assert_eq!(notice.phase, "manual");
            assert!(notice.message.contains("expected GUI version 0.2.0"));
            assert!(!notice.recovery_steps.is_empty());
            assert_eq!(store.load().unwrap().unwrap().journal, UpdatePhase::Manual);
        }

        // Interrupted restart (stuck in Reserved) -> Manual + ambiguous without restart loop.
        {
            let dir = tempfile::tempdir().unwrap();
            let journal_root = dir.path().join("journal");
            let store = UpdateJournalStore::open(&journal_root).unwrap();
            let mut record = DurableJournalRecord::new("tx-interrupted");
            record.journal = UpdatePhase::Reserved;
            record.launches = 0;
            store.persist(&record).unwrap();

            let notice =
                reconcile_post_restart_journal(&journal_root, "0.2.0", Some("0.2.0"), true, true)
                    .unwrap()
                    .expect("interrupted restart must return recovery notice");
            assert_eq!(notice.phase, "manual");
            assert!(notice.message.contains("interrupted"));
            let persisted = store.load().unwrap().unwrap();
            assert_eq!(persisted.journal, UpdatePhase::Manual);
            assert!(persisted.ambiguous);
            assert!(
                !consume_restart_reservation(&journal_root, Some("tx-interrupted")).unwrap(),
                "interrupted restart must never authorize a second automatic relaunch"
            );
        }
    }

    #[test]
    fn unchanged_or_unregistered_daemon_does_not_drain_detached_process() {
        for (daemon_changed, daemon_was_registered) in
            [(false, true), (true, false), (false, false)]
        {
            let dir = tempfile::tempdir().unwrap();
            let ctx = ApprovedUpdateContext {
                journal_root: dir.path().join("journal"),
                trace_path: None,
                trace_scenario: "ok".to_string(),
                daemon_changed,
                daemon_was_registered,
            };
            let mut result = crate::manifest::empty_result("release", "2.0.0", Some("build-1"));
            let mut callbacks = ApprovedUpdateCallbacks {
                activate_binaries: Box::new(|| BinaryTransaction::activate(&[])),
                verify_links: Box::new(|| Ok(())),
                drain_detached_daemon: Box::new(|| {
                    panic!("must not drain detached daemon when not replacing a registered daemon")
                }),
                reload_daemon: Box::new(|| panic!("must not reload daemon")),
                query_service_status: Box::new(|| Ok(ServiceStatus::NotLoaded)),
                install_gui: Box::new(|| Ok(())),
                on_progress: Box::new(|_| {}),
            };
            let machine =
                execute_approved_update_transaction(&ctx, &mut result, &mut callbacks).unwrap();
            drop(callbacks);
            assert_eq!(machine.phase(), UpdatePhase::Reserved);
        }
    }
}
