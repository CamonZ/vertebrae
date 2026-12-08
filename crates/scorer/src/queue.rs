//! The scorer's one queue, which every client shares. The model runs one
//! unit at a time: interactive work before background work, jobs at one
//! priority taking turns a unit at a time, and units with the key of the
//! running unit riding along with it instead of running again.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use vertebrae_code_scoring::{
    wire::{JobName, Priority},
    Job,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ClientId(pub u64);

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// [`Job::key`]: units with one key are read once for all.
#[derive(Debug, Clone, PartialEq, Eq)]
struct JobKey(String);

/// A job as its client named it; names are unique per client.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct JobId {
    pub client: ClientId,
    pub name: JobName,
}

/// The `unit`th unit of a job's submit.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct UnitId {
    pub job: JobId,
    pub unit: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Taking every unit would hold more than the queue's capacity.
    Full,
    /// The client already has an unfinished job by this name.
    Duplicate,
}

struct Queued {
    unit: usize,
    key: JobKey,
    job: Job,
}

struct Pending {
    priority: Priority,
    units: VecDeque<Queued>,
}

/// The unit the model is reading and every unit waiting on its result.
struct Running {
    key: JobKey,
    units: Vec<UnitId>,
}

/// Jobs with queued units, by priority, in turn order.
#[derive(Default)]
struct Turns {
    interactive: VecDeque<JobId>,
    background: VecDeque<JobId>,
}

impl Turns {
    fn of(&mut self, priority: Priority) -> &mut VecDeque<JobId> {
        match priority {
            Priority::Interactive => &mut self.interactive,
            Priority::Background => &mut self.background,
        }
    }

    /// The turns at the highest priority that has any.
    fn first_waiting(&mut self) -> Option<&mut VecDeque<JobId>> {
        [&mut self.interactive, &mut self.background]
            .into_iter()
            .find(|turns| !turns.is_empty())
    }
}

pub(crate) struct Queue {
    capacity: usize,
    pending: BTreeMap<JobId, Pending>,
    turns: Turns,
    /// `None` while the model is free.
    running: Option<Running>,
}

impl Queue {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            pending: BTreeMap::new(),
            turns: Default::default(),
            running: None,
        }
    }

    /// Queues `units` as `job`, wholly or not at all. A unit whose key is
    /// running joins it.
    pub fn submit(
        &mut self,
        job: JobId,
        priority: Priority,
        units: Vec<Job>,
    ) -> Result<(), Refusal> {
        if self.unfinished(&job) {
            return Err(Refusal::Duplicate);
        }
        if self.held() + units.len() > self.capacity {
            return Err(Refusal::Full);
        }

        let mut queued = VecDeque::new();
        for (unit, work) in units.into_iter().enumerate() {
            let key = JobKey(work.key());
            let id = UnitId {
                job: job.clone(),
                unit,
            };

            match &mut self.running {
                Some(running) if running.key == key => running.units.push(id),
                _ => queued.push_back(Queued {
                    unit,
                    key,
                    job: work,
                }),
            }
        }

        if !queued.is_empty() {
            self.turns.of(priority).push_back(job.clone());
            self.pending.insert(
                job,
                Pending {
                    priority,
                    units: queued,
                },
            );
        }

        Ok(())
    }

    /// Drops whatever of `job` is queued or waiting; its running unit, if
    /// any, finishes for the others waiting on it, or for none.
    pub fn cancel(&mut self, job: &JobId) {
        self.remove(job);

        if let Some(running) = &mut self.running {
            running.units.retain(|unit| &unit.job != job);
        }
    }

    pub fn disconnect(&mut self, client: ClientId) {
        let jobs: Vec<JobId> = self
            .pending
            .keys()
            .chain(
                self.running
                    .iter()
                    .flat_map(|running| running.units.iter().map(|unit| &unit.job)),
            )
            .filter(|job| job.client == client)
            .cloned()
            .collect();

        for job in jobs {
            self.cancel(&job);
        }
    }

    /// When the model is free, takes the next unit to run: the first unit of
    /// the job whose turn it is at the highest priority with queued units.
    /// Every queued unit with its key waits on it.
    #[expect(
        clippy::expect_used,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn start(&mut self) -> Option<Job> {
        if self.running.is_some() {
            return None;
        }

        let turns = self.turns.first_waiting()?;
        let id = turns.pop_front()?;
        let pending = self
            .pending
            .get_mut(&id)
            .expect("a job in turn has queued units");
        let first = pending
            .units
            .pop_front()
            .expect("a job in turn has queued units");

        if pending.units.is_empty() {
            self.pending.remove(&id);
        } else {
            turns.push_back(id.clone());
        }

        let mut units = vec![UnitId {
            job: id,
            unit: first.unit,
        }];

        let mut emptied = Vec::new();
        for (job, pending) in &mut self.pending {
            pending.units.retain(|queued| {
                let same = queued.key == first.key;

                if same {
                    units.push(UnitId {
                        job: job.clone(),
                        unit: queued.unit,
                    });
                }

                !same
            });

            if pending.units.is_empty() {
                emptied.push(job.clone());
            }
        }

        for job in emptied {
            self.remove(&job);
        }

        self.running = Some(Running {
            key: first.key,
            units,
        });

        Some(first.job)
    }

    /// The running unit's result is in: the units it answers.
    pub fn finish(&mut self) -> Vec<UnitId> {
        self.running
            .take()
            .map(|running| running.units)
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.running.is_none() && self.pending.is_empty()
    }

    /// Queued units and those waiting on the running one: capacity bounds
    /// both, so one result never answers more than it.
    fn held(&self) -> usize {
        let waiting = self
            .running
            .as_ref()
            .map_or(0, |running| running.units.len());
        let queued: usize = self
            .pending
            .values()
            .map(|pending| pending.units.len())
            .sum();

        waiting + queued
    }

    fn unfinished(&self, job: &JobId) -> bool {
        self.pending.contains_key(job)
            || self
                .running
                .as_ref()
                .is_some_and(|running| running.units.iter().any(|unit| &unit.job == job))
    }

    fn remove(&mut self, job: &JobId) {
        if let Some(pending) = self.pending.remove(job) {
            self.turns.of(pending.priority).retain(|turn| turn != job);
        }
    }
}
