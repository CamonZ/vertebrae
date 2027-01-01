//! Bounds how many provider processes are cold-starting at once.
//!
//! A step holds a slot from just before its provider process is spawned
//! until that process reports it initialized. Running steps hold nothing, so
//! the gate limits startup contention without limiting step concurrency.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use vertebrae_harness::CodexEndpointCache;

/// What every step of the daemon shares while its provider starts.
#[derive(Default)]
pub struct HarnessStartups {
    /// Bounds the provider processes cold-starting at once.
    pub gate: StartupGate,
    /// Where the managed Codex App Server daemon was last found, so only the
    /// first attach asks the Codex CLI.
    pub codex_endpoints: Arc<CodexEndpointCache>,
}

impl HarnessStartups {
    pub fn prewarm_codex_app_server(
        &self,
        capabilities: &crate::capabilities::DaemonCapabilities,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let codex = capabilities.provider_binaries.openai.clone()?;
        let factory = vertebrae_harness::HarnessRuntimeFactory::new(
            vertebrae_harness::HarnessFactoryConfig {
                codex: vertebrae_harness::CodexSettings {
                    executable: vertebrae_harness::ExecutableState::Configured(codex),
                    endpoints: Arc::clone(&self.codex_endpoints),
                },
                search_path: Some(capabilities.shell_path.clone().into()),
                ..Default::default()
            },
        );
        Some(tokio::spawn(async move {
            factory.prewarm_codex_app_server().await;
        }))
    }
}

/// Provider processes allowed to initialize at the same time.
const CONCURRENT_STARTUPS: usize = 4;

/// Longest a step waits for a slot before starting without one. The gate
/// smooths startup; it must never keep a step from running.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct StartupGate {
    slots: Arc<Semaphore>,
    patience: Duration,
}

impl Default for StartupGate {
    fn default() -> Self {
        Self::new(CONCURRENT_STARTUPS, PATIENCE)
    }
}

impl StartupGate {
    pub fn new(concurrent_startups: usize, patience: Duration) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(concurrent_startups)),
            patience,
        }
    }

    /// Waits for a startup slot. Returns without one once `patience` runs
    /// out, so a stuck startup delays the steps behind it but never blocks
    /// them.
    pub async fn admit(&self) -> StartupSlot {
        let acquiring = Arc::clone(&self.slots).acquire_owned();
        let permit = tokio::time::timeout(self.patience, acquiring)
            .await
            .ok()
            .and_then(Result::ok);
        StartupSlot {
            permit: Mutex::new(permit),
        }
    }

    /// Steps that hold a slot or wait for one.
    #[cfg(test)]
    pub(crate) fn claims(&self) -> usize {
        // Each has a handle of its own, next to the gate's.
        Arc::strong_count(&self.slots) - 1
    }
}

/// One step's claim on the gate. Released when the provider initializes, and
/// on drop for every path where it never does: failed spawn, startup
/// timeout, cancellation.
pub struct StartupSlot {
    permit: Mutex<Option<OwnedSemaphorePermit>>,
}

impl StartupSlot {
    /// The provider process initialized. Later calls do nothing.
    pub fn release(&self) {
        self.permit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use tokio::task::JoinHandle;

    use super::*;

    impl StartupSlot {
        fn is_held(&self) -> bool {
            self.permit.lock().unwrap().is_some()
        }
    }

    const PATIENCE: Duration = Duration::from_secs(30);

    /// One step as the test drives it, next to what the model says of it.
    enum Step {
        /// Queued at a full gate until `gives_up`.
        Waiting {
            admission: JoinHandle<StartupSlot>,
            gives_up: tokio::time::Instant,
        },
        /// Admitted; `holds` is the model's claim that it has a slot.
        Starting { slot: StartupSlot, holds: bool },
        /// Initialized, ended, or cancelled while waiting.
        Gone,
    }

    #[derive(Debug, Clone)]
    enum Event {
        Admit,
        /// The step's provider initialized (possibly not for the first time).
        Initialize(usize),
        /// The step ended or was cancelled, wherever it was.
        End(usize),
        Wait(u64),
    }

    fn event(tc: &TestCase) -> Event {
        let index = || tc.draw(gs::integers::<usize>());
        match tc.draw(gs::integers::<u8>().max_value(7)) {
            0..=2 => Event::Admit,
            3..=4 => Event::Initialize(index()),
            5..=6 => Event::End(index()),
            _ => Event::Wait(tc.draw(gs::integers::<u64>().min_value(1).max_value(44))),
        }
    }

    async fn settle() {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    /**
     * The gate against a model, over generated histories of steps being
     * admitted concurrently, initializing, ending or being cancelled
     * (while starting or while still queued), and time passing. With
     * `holding` = the steps that got a slot and have neither initialized
     * nor ended:
     * - `holding` never exceeds the limit, and free slots always equal
     *   the limit minus `holding`;
     * - a step gets a slot at once when one is free; otherwise it queues
     *   and gets the next freed slot in arrival order, or starts without
     *   one when its patience runs out, no sooner;
     * - initializing or ending frees exactly that step's slot, once;
     * - a step cancelled while queued never takes a slot.
     */
    #[hegel::test(test_cases = 256)]
    fn slots_are_held_only_by_steps_still_starting(tc: hegel::TestCase) {
        let limit = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let events = tc.draw(gs::vecs(hegel::compose!(|tc| { event(tc) })).max_size(59));

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        runtime.block_on(async {
            let gate = Arc::new(StartupGate::new(limit, PATIENCE));
            let mut steps: Vec<Step> = Vec::new();

            for event in events {
                let count = steps.len().max(1);
                match event {
                    Event::Admit => {
                        let gate = Arc::clone(&gate);
                        steps.push(Step::Waiting {
                            admission: tokio::spawn(async move { gate.admit().await }),
                            gives_up: tokio::time::Instant::now() + PATIENCE,
                        });
                    }
                    Event::Initialize(index) if !steps.is_empty() => {
                        if let Step::Starting { slot, holds } = &mut steps[index % count] {
                            slot.release();
                            *holds = false;
                        }
                    }
                    Event::End(index) if !steps.is_empty() => {
                        let index = index % count;
                        if let Step::Waiting { admission, .. } = &steps[index] {
                            admission.abort();
                        }
                        steps[index] = Step::Gone;
                    }
                    Event::Wait(seconds) => {
                        tokio::time::advance(Duration::from_secs(seconds)).await;
                    }
                    Event::Initialize(_) | Event::End(_) => {}
                }
                settle().await;

                // The model: queued steps, in arrival order, take free
                // slots; those out of patience start without one.
                let now = tokio::time::Instant::now();
                let mut holding = steps
                    .iter()
                    .filter(|step| matches!(step, Step::Starting { holds: true, .. }))
                    .count();
                for step in &mut steps {
                    let Step::Waiting {
                        admission,
                        gives_up,
                    } = step
                    else {
                        continue;
                    };
                    let gets_slot = holding < limit;
                    if !gets_slot && now < *gives_up {
                        assert!(!admission.is_finished());
                        continue;
                    }
                    assert!(admission.is_finished());
                    let slot = admission.await.unwrap();
                    assert_eq!(slot.is_held(), gets_slot);
                    holding += usize::from(gets_slot);
                    *step = Step::Starting {
                        slot,
                        holds: gets_slot,
                    };
                }
                assert!(holding <= limit);
                assert_eq!(gate.slots.available_permits(), limit - holding);
            }
        });
    }

    /// A step waiting on a full gate gets the slot the moment another step
    /// initializes, without waiting out the gate's patience.
    #[tokio::test(start_paused = true)]
    async fn a_waiting_step_takes_the_slot_an_initialized_step_frees() {
        let gate = Arc::new(StartupGate::new(1, PATIENCE));
        let first = gate.admit().await;
        let waiting = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move {
                let before = tokio::time::Instant::now();
                (gate.admit().await, before.elapsed())
            }
        });
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!waiting.is_finished());

        first.release();
        let (second, waited) = waiting.await.unwrap();

        assert!(second.is_held());
        assert_eq!(waited, Duration::from_secs(5));
    }
}
