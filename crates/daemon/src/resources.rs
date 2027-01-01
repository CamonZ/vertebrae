//! What this machine has left for Sacrum's work, and what running steps
//! reserve of it.
//!
//! Sacrum admits work against a report that can be a minute old. So the daemon
//! measures again and reserves locally before it starts a step.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use vertebrae_sacrum_client::resources::{CPU_CORES, DISK_MIB, MEMORY_MIB, accelerator};
use vertebrae_sacrum_client::{ResourceAmounts, ResourceLimits};

mod probe;

/// Dispatches within this time share one sample. An older one is never used.
const SAMPLE_LIFETIME: Duration = Duration::from_secs(5);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a step may be short of resources while no other step runs, whose
/// end could help it.
pub(crate) const PATIENCE: Duration = Duration::from_secs(300);

const RESOURCES_VERSION: u8 = 1;

/// The versioned `resources` object of Sacrum's daemon reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResourceReport {
    version: u8,
    cpu_cores: u64,
    available_memory_mib: u64,
    free_disk_mib: u64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    accelerators: BTreeMap<String, u64>,
}

impl ResourceReport {
    /// `None` unless everything Sacrum requires was measured.
    fn new(amounts: &ResourceAmounts) -> Option<Self> {
        let accelerators = amounts
            .iter()
            .filter_map(|(name, count)| {
                let kind = name.strip_prefix(&accelerator(""))?;
                Some((kind.to_owned(), *count))
            })
            .collect();

        Some(Self {
            version: RESOURCES_VERSION,
            cpu_cores: *amounts.get(CPU_CORES)?,
            available_memory_mib: *amounts.get(MEMORY_MIB)?,
            free_disk_mib: *amounts.get(DISK_MIB)?,
            accelerators,
        })
    }
}

/// Measures the machine. Disk is the least free space of the given checkouts,
/// and absent without any.
type Probe = dyn Fn(&[PathBuf]) -> io::Result<ResourceAmounts> + Send + Sync;

/// Shared by all projects of a daemon, because they compete for one machine.
pub struct ResourceMonitor {
    probe: Arc<Probe>,
    checkouts: Mutex<Vec<PathBuf>>,
    sampling: tokio::sync::Mutex<Sampling>,
    reserved: Arc<Mutex<Reserved>>,
}

#[derive(Default)]
struct Sampling {
    last: Option<Sample>,
    /// Kept while it runs, so that a probe that hangs is not joined by more.
    running: Option<JoinHandle<io::Result<ResourceAmounts>>>,
}

struct Sample {
    started_at: Instant,
    /// `None` when the probe failed, which is not retried any sooner.
    amounts: Option<ResourceAmounts>,
}

#[derive(Default)]
struct Reserved {
    amounts: ResourceAmounts,
    steps: usize,
    /// No step may start until the [`StepPause`] is dropped.
    paused: bool,
}

impl Default for ResourceMonitor {
    fn default() -> Self {
        Self::new(probe::measure)
    }
}

impl ResourceMonitor {
    pub(crate) fn new(
        probe: impl Fn(&[PathBuf]) -> io::Result<ResourceAmounts> + Send + Sync + 'static,
    ) -> Self {
        Self {
            probe: Arc::new(probe),
            checkouts: Mutex::default(),
            sampling: tokio::sync::Mutex::default(),
            reserved: Arc::default(),
        }
    }

    /// The checkouts whose free disk space is reported from now on.
    pub(crate) fn watch(&self, checkouts: Vec<PathBuf>) {
        *lock(&self.checkouts) = checkouts;
    }

    /// What to tell Sacrum, which subtracts its own reservations. `None` when
    /// the machine or its limits are unknown.
    pub(crate) async fn report(&self, limits: Option<&ResourceLimits>) -> Option<ResourceReport> {
        let limits = limits?;
        let mut amounts = self.sample().await?;

        limits.apply(&mut amounts);
        ResourceReport::new(&amounts)
    }

    /// Reserves everything in `request` or nothing, for a step that works in
    /// `workspace`. A step that asks for nothing always gets its reservation.
    pub(crate) async fn reserve(
        &self,
        request: ResourceAmounts,
        workspace: &Path,
        limits: Option<&ResourceLimits>,
    ) -> Result<Reservation, Shortage> {
        let budget = if request.is_empty() {
            Some(ResourceAmounts::new())
        } else {
            self.budget(workspace, limits).await
        };

        let mut reserved = lock(&self.reserved);
        if reserved.paused {
            return Err(Shortage {
                kind: ShortageKind::Paused,
                // The pause ends, so it must not count as being stuck.
                contended: true,
            });
        }
        let contended = reserved.steps > 0;
        let Some(budget) = budget else {
            return Err(Shortage {
                kind: ShortageKind::Unknown,
                contended,
            });
        };

        let short = reserved.shortages(&request, &budget);
        if !short.is_empty() {
            return Err(Shortage {
                kind: ShortageKind::Insufficient(short),
                contended,
            });
        }

        reserved.add(&request);
        Ok(Reservation {
            amounts: request,
            reserved: Arc::clone(&self.reserved),
        })
    }

    /// Counts as a running step while the result lives.
    #[doc(hidden)]
    pub async fn reserve_for_tests(&self) -> Option<Reservation> {
        self.reserve(ResourceAmounts::new(), Path::new("."), None)
            .await
            .ok()
    }

    /// Hold back all steps, unless one runs now.
    pub(crate) fn pause_if_idle(&self) -> Option<StepPause> {
        let mut reserved = lock(&self.reserved);
        if reserved.steps > 0 || reserved.paused {
            return None;
        }
        reserved.paused = true;
        Some(StepPause(Arc::clone(&self.reserved)))
    }

    async fn budget(
        &self,
        workspace: &Path,
        limits: Option<&ResourceLimits>,
    ) -> Option<ResourceAmounts> {
        let limits = limits?;
        let mut amounts = self.sample().await?;

        // The worktree can be on another volume than the checkouts.
        amounts.insert(DISK_MIB.into(), probe::free_disk(workspace)?);
        limits.apply(&mut amounts);
        Some(amounts)
    }

    async fn sample(&self) -> Option<ResourceAmounts> {
        let mut sampling = self.sampling.lock().await;
        if let Some(sample) = &sampling.last
            && sample.started_at.elapsed() < SAMPLE_LIFETIME
        {
            return sample.amounts.clone();
        }

        let started_at = Instant::now();
        let amounts = match self.probe(&mut sampling).await {
            Ok(amounts) => Some(amounts),
            Err(error) => {
                tracing::warn!(%error, "Could not measure the resources of this machine");
                None
            }
        };
        sampling.last = Some(Sample {
            started_at,
            amounts: amounts.clone(),
        });
        amounts
    }

    /// Makes the next dispatch measure again, whatever the time.
    #[cfg(test)]
    pub(crate) async fn expire_sample(&self) {
        self.sampling.lock().await.last = None;
    }

    async fn probe(&self, sampling: &mut Sampling) -> io::Result<ResourceAmounts> {
        if sampling
            .running
            .as_ref()
            .is_some_and(|it| !it.is_finished())
        {
            return Err(io::Error::other("the last measurement still runs"));
        }

        let probe = Arc::clone(&self.probe);
        let checkouts = lock(&self.checkouts).clone();
        let running = tokio::task::spawn_blocking(move || probe(&checkouts));
        let running = sampling.running.insert(running);
        tokio::time::timeout(PROBE_TIMEOUT, running).await??
    }
}

impl Reserved {
    /// The same rule as `Sacrum.Tasks.Resources.shortages/3`.
    fn shortages(&self, request: &ResourceAmounts, budget: &ResourceAmounts) -> Vec<String> {
        let amount =
            |amounts: &ResourceAmounts, name: &str| amounts.get(name).copied().unwrap_or(0);

        request
            .iter()
            .filter(|(name, requested)| {
                requested.saturating_add(amount(&self.amounts, name)) > amount(budget, name)
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn add(&mut self, request: &ResourceAmounts) {
        for (name, amount) in request {
            *self.amounts.entry(name.clone()).or_default() += amount;
        }
        self.steps += 1;
    }

    fn remove(&mut self, request: &ResourceAmounts) {
        for (name, amount) in request {
            if let Some(reserved) = self.amounts.get_mut(name) {
                *reserved -= amount;
            }
        }
        self.steps -= 1;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What one step may use. Dropping it makes the amounts available again, so it
/// has to live as long as the step's processes.
pub struct Reservation {
    amounts: ResourceAmounts,
    reserved: Arc<Mutex<Reserved>>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        lock(&self.reserved).remove(&self.amounts);
    }
}

/// While this exists, no step starts.
#[must_use]
pub(crate) struct StepPause(Arc<Mutex<Reserved>>);

impl Drop for StepPause {
    fn drop(&mut self) {
        lock(&self.0).paused = false;
    }
}

/// Why a step cannot start now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shortage {
    kind: ShortageKind,
    /// Whether other steps were running.
    contended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ShortageKind {
    /// The machine could not be measured or its limits not be read.
    Unknown,
    Insufficient(Vec<String>),
    /// An update of this daemon is being installed.
    Paused,
}

impl std::fmt::Display for Shortage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.kind {
            ShortageKind::Unknown => {
                formatter.write_str("its resources or their limits in config.toml cannot be read")
            }
            ShortageKind::Insufficient(names) => {
                write!(formatter, "it does not have enough {}", names.join(", "))
            }
            ShortageKind::Paused => formatter.write_str("it is being updated"),
        }
    }
}

/// The steps of one project that are short of resources.
#[derive(Default)]
pub(crate) struct WaitingSteps {
    /// Since when each step is short while no other step runs.
    stuck_since: HashMap<String, Instant>,
}

impl WaitingSteps {
    /// Whether the step has waited long enough to give up.
    pub(crate) fn wait(&mut self, execution_id: &str, shortage: &Shortage) -> bool {
        let now = Instant::now();
        let since = self
            .stuck_since
            .entry(execution_id.to_owned())
            .or_insert_with(|| {
                tracing::warn!(execution_id, "Step waits for this location: {shortage}");
                now
            });
        if shortage.contended {
            *since = now;
        }

        now.duration_since(*since) >= PATIENCE
    }

    pub(crate) fn forget(&mut self, execution_id: &str) {
        self.stuck_since.remove(execution_id);
    }
}

#[cfg(test)]
mod tests;
