//! Pure functional local-backend lifecycle state machine and trace recorder.
//!
//! Models the container/VM stack lifecycle:
//! `Stopped -> StartingVm -> MigratingLegacy -> ComposeUp -> HealthProbing -> Ready | Degraded -> Stopping | Resetting`
//!
//! All transitions flow through [`step`], which is pure and deterministic.
//! Verified against `verification/local-backend/LocalBackendLifecycle.tla` via
//! `everystate` and `everystate conform`.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::json;

/// Explicit lifecycle phase of the local backend VM/compose stack.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LifecyclePhase {
    #[default]
    Stopped,
    StartingVm,
    MigratingLegacy,
    ComposeUp,
    HealthProbing,
    Ready,
    Degraded,
    Stopping,
    Resetting,
}

impl LifecyclePhase {
    #[must_use]
    pub fn tla_name(self) -> &'static str {
        match self {
            Self::Stopped => "Stopped",
            Self::StartingVm => "StartingVM",
            Self::MigratingLegacy => "MigratingLegacy",
            Self::ComposeUp => "ComposeUp",
            Self::HealthProbing => "HealthProbing",
            Self::Ready => "Ready",
            Self::Degraded => "Degraded",
            Self::Stopping => "Stopping",
            Self::Resetting => "Resetting",
        }
    }
}

/// Exclusive in-flight operation owning the VM/compose stack.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActiveOp {
    #[default]
    None,
    Start,
    Stop,
    Reset,
}

impl ActiveOp {
    #[must_use]
    pub fn tla_name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Reset => "Reset",
        }
    }
}

/// Operation requested by boot or a manual user action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestedOp {
    Start,
    Stop,
    Reset,
}

/// Pure state of the local backend lifecycle machine.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleState {
    pub phase: LifecyclePhase,
    pub active_op: ActiveOp,
    pub op_generation: u64,
    pub in_flight_start: u64,
    pub in_flight_stop: u64,
    pub in_flight_reset: u64,
    pub storage_present: bool,
    pub storage_deleting: bool,
    pub legacy_migration_needed: bool,
    pub stale_artifacts: bool,
    pub crashed: bool,
}

impl LifecycleState {
    /// Returns true if the stack has no active operation and can accept a new one.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.active_op == ActiveOp::None
    }

    /// Returns true if a start operation is currently in flight.
    #[must_use]
    pub fn is_starting(&self) -> bool {
        self.in_flight_start > 0
    }

    /// Serialize state fields in the exact shape checked by `LocalBackendLifecycle.tla`.
    #[must_use]
    pub fn to_tla_json(&self) -> serde_json::Value {
        json!({
            "phase": self.phase.tla_name(),
            "activeOp": self.active_op.tla_name(),
            "opGen": self.op_generation,
            "inFlightStart": self.in_flight_start,
            "inFlightStop": self.in_flight_stop,
            "inFlightReset": self.in_flight_reset,
            "storagePresent": self.storage_present,
            "storageDeleting": self.storage_deleting,
            "legacyMigrationNeeded": self.legacy_migration_needed,
            "staleArtifacts": self.stale_artifacts,
            "crashed": self.crashed,
        })
    }
}

/// Events driving the local backend lifecycle state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleEvent {
    BootStart,
    ManualStart { needs_legacy_migration: bool },
    ManualStop,
    ManualReset,
    VmReady { op_generation: u64 },
    VmFailed { op_generation: u64, reason: String },
    LegacyMigrated { op_generation: u64 },
    LegacyMigrationFailed { op_generation: u64, reason: String },
    ComposeStarted { op_generation: u64 },
    ComposeFailed { op_generation: u64, reason: String },
    HealthPassed { op_generation: u64 },
    HealthFailed { op_generation: u64, reason: String },
    StopCompleted { op_generation: u64 },
    ResetCompleted { op_generation: u64 },
    Crash,
}

impl LifecycleEvent {
    #[must_use]
    pub fn tla_action(&self) -> &'static str {
        match self {
            Self::BootStart => "BootStart",
            Self::ManualStart {
                needs_legacy_migration: true,
            } => "ManualStartLegacy",
            Self::ManualStart {
                needs_legacy_migration: false,
            } => "ManualStartFresh",
            Self::ManualStop => "ManualStop",
            Self::ManualReset => "ManualReset",
            Self::VmReady { .. } => "VmReady",
            Self::VmFailed { .. } => "VmFailed",
            Self::LegacyMigrated { .. } => "LegacyMigrated",
            Self::LegacyMigrationFailed { .. } => "LegacyMigrationFailed",
            Self::ComposeStarted { .. } => "ComposeStarted",
            Self::ComposeFailed { .. } => "ComposeFailed",
            Self::HealthPassed { .. } => "HealthPassed",
            Self::HealthFailed { .. } => "HealthFailed",
            Self::StopCompleted { .. } => "StopCompleted",
            Self::ResetCompleted { .. } => "ResetCompleted",
            Self::Crash => "Crash",
        }
    }
}

/// Side effects requested by [`step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleEffect {
    CleanStaleArtifacts {
        op_generation: u64,
    },
    StartVm {
        op_generation: u64,
    },
    MigrateLegacy {
        op_generation: u64,
    },
    RunComposeUp {
        op_generation: u64,
    },
    ProbeHealth {
        op_generation: u64,
    },
    RunComposeDown {
        op_generation: u64,
        delete_storage: bool,
    },
    RejectConcurrentOperation {
        requested: RequestedOp,
        active: ActiveOp,
    },
    RecordFailure {
        phase: LifecyclePhase,
        reason: String,
    },
    PhaseChanged {
        from: LifecyclePhase,
        to: LifecyclePhase,
    },
}

/// Pure functional transition core for the local backend lifecycle.
#[must_use]
pub fn step(
    state: &LifecycleState,
    event: LifecycleEvent,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    match event {
        LifecycleEvent::BootStart => step_start(state, false),
        LifecycleEvent::ManualStart {
            needs_legacy_migration,
        } => step_start(state, needs_legacy_migration),
        LifecycleEvent::ManualStop => step_stop(state),
        LifecycleEvent::ManualReset => step_reset(state),
        LifecycleEvent::VmReady { op_generation } => step_vm_ready(state, op_generation),
        LifecycleEvent::LegacyMigrated { op_generation } => {
            step_legacy_migrated(state, op_generation)
        }
        LifecycleEvent::ComposeStarted { op_generation } => {
            step_compose_started(state, op_generation)
        }
        LifecycleEvent::HealthPassed { op_generation } => step_health_passed(state, op_generation),
        LifecycleEvent::StopCompleted { op_generation } => {
            step_stop_completed(state, op_generation)
        }
        LifecycleEvent::ResetCompleted { op_generation } => {
            step_reset_completed(state, op_generation)
        }
        LifecycleEvent::Crash => step_crash(state),
        LifecycleEvent::VmFailed {
            op_generation,
            reason,
        } => step_failure(state, LifecyclePhase::StartingVm, op_generation, reason),
        LifecycleEvent::LegacyMigrationFailed {
            op_generation,
            reason,
        } => step_failure(
            state,
            LifecyclePhase::MigratingLegacy,
            op_generation,
            reason,
        ),
        LifecycleEvent::ComposeFailed {
            op_generation,
            reason,
        } => step_failure(state, LifecyclePhase::ComposeUp, op_generation, reason),
        LifecycleEvent::HealthFailed {
            op_generation,
            reason,
        } => step_failure(state, LifecyclePhase::HealthProbing, op_generation, reason),
    }
}

fn step_failure(
    state: &LifecycleState,
    phase: LifecyclePhase,
    op_generation: u64,
    reason: String,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    let mark_stale = phase == LifecyclePhase::StartingVm;
    step_start_failed(state, phase, op_generation, reason, mark_stale)
}

fn step_start(
    state: &LifecycleState,
    needs_legacy_migration: bool,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.active_op != ActiveOp::None {
        return (
            state.clone(),
            vec![LifecycleEffect::RejectConcurrentOperation {
                requested: RequestedOp::Start,
                active: state.active_op,
            }],
        );
    }
    if state.phase == LifecyclePhase::Ready {
        return (state.clone(), Vec::new());
    }

    let next_gen = state.op_generation + 1;
    let mut next = state.clone();
    next.phase = LifecyclePhase::StartingVm;
    next.active_op = ActiveOp::Start;
    next.op_generation = next_gen;
    next.in_flight_start = 1;
    next.legacy_migration_needed = needs_legacy_migration;
    next.crashed = false;

    let mut effects = Vec::new();
    if state.stale_artifacts {
        effects.push(LifecycleEffect::CleanStaleArtifacts {
            op_generation: next_gen,
        });
    }
    effects.push(LifecycleEffect::StartVm {
        op_generation: next_gen,
    });
    effects.push(LifecycleEffect::PhaseChanged {
        from: state.phase,
        to: next.phase,
    });
    (next, effects)
}

fn step_stop(state: &LifecycleState) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.active_op != ActiveOp::None {
        return (
            state.clone(),
            vec![LifecycleEffect::RejectConcurrentOperation {
                requested: RequestedOp::Stop,
                active: state.active_op,
            }],
        );
    }
    if state.phase == LifecyclePhase::Stopped {
        return (state.clone(), Vec::new());
    }

    let next_gen = state.op_generation + 1;
    let mut next = state.clone();
    next.phase = LifecyclePhase::Stopping;
    next.active_op = ActiveOp::Stop;
    next.op_generation = next_gen;
    next.in_flight_stop = 1;
    next.crashed = false;

    let mut effects = Vec::new();
    if state.stale_artifacts {
        effects.push(LifecycleEffect::CleanStaleArtifacts {
            op_generation: next_gen,
        });
    }
    effects.push(LifecycleEffect::RunComposeDown {
        op_generation: next_gen,
        delete_storage: false,
    });
    effects.push(LifecycleEffect::PhaseChanged {
        from: state.phase,
        to: next.phase,
    });
    (next, effects)
}

fn step_reset(state: &LifecycleState) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.active_op != ActiveOp::None {
        return (
            state.clone(),
            vec![LifecycleEffect::RejectConcurrentOperation {
                requested: RequestedOp::Reset,
                active: state.active_op,
            }],
        );
    }
    if state.phase == LifecyclePhase::Stopped && !state.storage_present && !state.stale_artifacts {
        return (state.clone(), Vec::new());
    }

    let next_gen = state.op_generation + 1;
    let mut next = state.clone();
    next.phase = LifecyclePhase::Resetting;
    next.active_op = ActiveOp::Reset;
    next.op_generation = next_gen;
    next.in_flight_reset = 1;
    next.storage_deleting = true;
    next.crashed = false;

    let mut effects = Vec::new();
    if state.stale_artifacts {
        effects.push(LifecycleEffect::CleanStaleArtifacts {
            op_generation: next_gen,
        });
    }
    effects.push(LifecycleEffect::RunComposeDown {
        op_generation: next_gen,
        delete_storage: true,
    });
    effects.push(LifecycleEffect::PhaseChanged {
        from: state.phase,
        to: next.phase,
    });
    (next, effects)
}

fn step_vm_ready(
    state: &LifecycleState,
    op_generation: u64,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.phase != LifecyclePhase::StartingVm
        || state.active_op != ActiveOp::Start
        || op_generation != state.op_generation
    {
        return (state.clone(), Vec::new());
    }

    let mut next = state.clone();
    next.stale_artifacts = false;
    let effect = if state.legacy_migration_needed {
        next.phase = LifecyclePhase::MigratingLegacy;
        LifecycleEffect::MigrateLegacy { op_generation }
    } else {
        next.phase = LifecyclePhase::ComposeUp;
        LifecycleEffect::RunComposeUp { op_generation }
    };
    let effects = vec![
        effect,
        LifecycleEffect::PhaseChanged {
            from: state.phase,
            to: next.phase,
        },
    ];
    (next, effects)
}

fn step_legacy_migrated(
    state: &LifecycleState,
    op_generation: u64,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.phase != LifecyclePhase::MigratingLegacy
        || state.active_op != ActiveOp::Start
        || op_generation != state.op_generation
    {
        return (state.clone(), Vec::new());
    }

    let mut next = state.clone();
    next.legacy_migration_needed = false;
    next.phase = LifecyclePhase::ComposeUp;
    let effects = vec![
        LifecycleEffect::RunComposeUp { op_generation },
        LifecycleEffect::PhaseChanged {
            from: state.phase,
            to: next.phase,
        },
    ];
    (next, effects)
}

fn step_compose_started(
    state: &LifecycleState,
    op_generation: u64,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.phase != LifecyclePhase::ComposeUp
        || state.active_op != ActiveOp::Start
        || op_generation != state.op_generation
    {
        return (state.clone(), Vec::new());
    }

    let mut next = state.clone();
    next.storage_present = true;
    next.phase = LifecyclePhase::HealthProbing;
    let effects = vec![
        LifecycleEffect::ProbeHealth { op_generation },
        LifecycleEffect::PhaseChanged {
            from: state.phase,
            to: next.phase,
        },
    ];
    (next, effects)
}

fn step_health_passed(
    state: &LifecycleState,
    op_generation: u64,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.phase != LifecyclePhase::HealthProbing
        || state.active_op != ActiveOp::Start
        || op_generation != state.op_generation
    {
        return (state.clone(), Vec::new());
    }

    let mut next = state.clone();
    next.phase = LifecyclePhase::Ready;
    next.active_op = ActiveOp::None;
    next.in_flight_start = 0;
    let effects = vec![LifecycleEffect::PhaseChanged {
        from: state.phase,
        to: next.phase,
    }];
    (next, effects)
}

fn step_start_failed(
    state: &LifecycleState,
    expected_phase: LifecyclePhase,
    op_generation: u64,
    reason: String,
    mark_stale: bool,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.phase != expected_phase
        || state.active_op != ActiveOp::Start
        || op_generation != state.op_generation
    {
        return (state.clone(), Vec::new());
    }

    let mut next = state.clone();
    next.phase = LifecyclePhase::Degraded;
    next.active_op = ActiveOp::None;
    next.in_flight_start = 0;
    if mark_stale {
        next.stale_artifacts = true;
    }
    let effects = vec![
        LifecycleEffect::RecordFailure {
            phase: expected_phase,
            reason,
        },
        LifecycleEffect::PhaseChanged {
            from: state.phase,
            to: next.phase,
        },
    ];
    (next, effects)
}

fn step_stop_completed(
    state: &LifecycleState,
    op_generation: u64,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.phase != LifecyclePhase::Stopping
        || state.active_op != ActiveOp::Stop
        || op_generation != state.op_generation
    {
        return (state.clone(), Vec::new());
    }

    let mut next = state.clone();
    next.phase = LifecyclePhase::Stopped;
    next.active_op = ActiveOp::None;
    next.in_flight_stop = 0;
    next.stale_artifacts = false;
    let effects = vec![LifecycleEffect::PhaseChanged {
        from: state.phase,
        to: next.phase,
    }];
    (next, effects)
}

fn step_reset_completed(
    state: &LifecycleState,
    op_generation: u64,
) -> (LifecycleState, Vec<LifecycleEffect>) {
    if state.phase != LifecyclePhase::Resetting
        || state.active_op != ActiveOp::Reset
        || op_generation != state.op_generation
    {
        return (state.clone(), Vec::new());
    }

    let mut next = state.clone();
    next.phase = LifecyclePhase::Stopped;
    next.active_op = ActiveOp::None;
    next.in_flight_reset = 0;
    next.storage_present = false;
    next.storage_deleting = false;
    next.stale_artifacts = false;
    next.legacy_migration_needed = false;
    let effects = vec![LifecycleEffect::PhaseChanged {
        from: state.phase,
        to: next.phase,
    }];
    (next, effects)
}

fn step_crash(state: &LifecycleState) -> (LifecycleState, Vec<LifecycleEffect>) {
    let mut next = state.clone();
    next.active_op = ActiveOp::None;
    next.in_flight_start = 0;
    next.in_flight_stop = 0;
    next.in_flight_reset = 0;
    next.storage_deleting = false;
    next.crashed = true;

    if state.phase != LifecyclePhase::Stopped {
        next.phase = LifecyclePhase::Degraded;
        next.stale_artifacts = true;
    }

    let effects = if next.phase != state.phase {
        vec![LifecycleEffect::PhaseChanged {
            from: state.phase,
            to: next.phase,
        }]
    } else {
        Vec::new()
    };
    (next, effects)
}

/// Thread-safe coordinator wrapping [`step`] with optional JSONL trace output
/// for `everystate conform`.
#[derive(Debug, Clone)]
pub struct LifecycleCoordinator {
    state: Arc<Mutex<LifecycleState>>,
    trace_path: Option<PathBuf>,
}

impl Default for LifecycleCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl LifecycleCoordinator {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(LifecycleState::default())),
            trace_path: None,
        }
    }

    /// Create a coordinator that writes an `everystate conform` JSONL trace to `path`.
    pub fn with_trace_file(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let trace_path = path.as_ref().to_path_buf();
        if let Some(parent) = trace_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let initial = LifecycleState::default();
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&trace_path)?;
        writeln!(file, "{}", json!({ "state": initial.to_tla_json() }))?;
        Ok(Self {
            state: Arc::new(Mutex::new(initial)),
            trace_path: Some(trace_path),
        })
    }

    /// Snapshot the current lifecycle state.
    #[must_use]
    pub fn snapshot(&self) -> LifecycleState {
        self.state
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone())
    }

    /// Apply one event through [`step`], updating the state and appending a trace observation
    /// when trace recording is enabled.
    pub fn apply(&self, event: LifecycleEvent) -> (LifecycleState, Vec<LifecycleEffect>) {
        let action = event.tla_action();
        let (next, effects) = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let (next, effects) = step(&guard, event);
            *guard = next.clone();
            (next, effects)
        };
        if let Some(path) = &self.trace_path {
            let _ = append_trace_line(path, action, &next);
        }
        (next, effects)
    }
}

fn append_trace_line(path: &Path, action: &str, state: &LifecycleState) -> std::io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(
        file,
        "{}",
        json!({
            "action": action,
            "state": state.to_tla_json(),
        })
    )
}

/// Process-wide lifecycle coordinator used by high-level service entrypoints so
/// concurrent GUI boot and manual Start/Stop/Reset requests cannot overlap.
pub fn global_coordinator() -> &'static LifecycleCoordinator {
    static COORDINATOR: OnceLock<LifecycleCoordinator> = OnceLock::new();
    COORDINATOR.get_or_init(LifecycleCoordinator::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_start_walks_full_lifecycle_to_ready() {
        let state = LifecycleState::default();
        let (state, effects) = step(
            &state,
            LifecycleEvent::ManualStart {
                needs_legacy_migration: false,
            },
        );
        assert_eq!(state.phase, LifecyclePhase::StartingVm);
        assert_eq!(state.active_op, ActiveOp::Start);
        assert_eq!(state.op_generation, 1);
        assert!(effects.contains(&LifecycleEffect::StartVm { op_generation: 1 }));

        let (state, effects) = step(&state, LifecycleEvent::VmReady { op_generation: 1 });
        assert_eq!(state.phase, LifecyclePhase::ComposeUp);
        assert!(effects.contains(&LifecycleEffect::RunComposeUp { op_generation: 1 }));

        let (state, effects) = step(&state, LifecycleEvent::ComposeStarted { op_generation: 1 });
        assert_eq!(state.phase, LifecyclePhase::HealthProbing);
        assert!(state.storage_present);
        assert!(effects.contains(&LifecycleEffect::ProbeHealth { op_generation: 1 }));

        let (state, _) = step(&state, LifecycleEvent::HealthPassed { op_generation: 1 });
        assert_eq!(state.phase, LifecyclePhase::Ready);
        assert_eq!(state.active_op, ActiveOp::None);
        assert_eq!(state.in_flight_start, 0);
    }

    #[test]
    fn legacy_start_visits_migrating_legacy_phase() {
        let state = LifecycleState::default();
        let (state, _) = step(
            &state,
            LifecycleEvent::ManualStart {
                needs_legacy_migration: true,
            },
        );
        let (state, effects) = step(&state, LifecycleEvent::VmReady { op_generation: 1 });
        assert_eq!(state.phase, LifecyclePhase::MigratingLegacy);
        assert!(effects.contains(&LifecycleEffect::MigrateLegacy { op_generation: 1 }));

        let (state, effects) = step(&state, LifecycleEvent::LegacyMigrated { op_generation: 1 });
        assert_eq!(state.phase, LifecyclePhase::ComposeUp);
        assert!(!state.legacy_migration_needed);
        assert!(effects.contains(&LifecycleEffect::RunComposeUp { op_generation: 1 }));
    }

    #[test]
    fn concurrent_stop_and_reset_are_rejected_while_start_is_in_flight() {
        let state = LifecycleState::default();
        let (starting, _) = step(&state, LifecycleEvent::BootStart);

        let (after_stop, stop_effects) = step(&starting, LifecycleEvent::ManualStop);
        assert_eq!(after_stop, starting);
        assert_eq!(
            stop_effects,
            vec![LifecycleEffect::RejectConcurrentOperation {
                requested: RequestedOp::Stop,
                active: ActiveOp::Start,
            }]
        );

        let (after_reset, reset_effects) = step(&starting, LifecycleEvent::ManualReset);
        assert_eq!(after_reset, starting);
        assert!(!after_reset.storage_deleting);
        assert_eq!(
            reset_effects,
            vec![LifecycleEffect::RejectConcurrentOperation {
                requested: RequestedOp::Reset,
                active: ActiveOp::Start,
            }]
        );
    }

    #[test]
    fn crash_in_any_active_phase_leaves_recoverable_degraded_state() {
        let state = LifecycleState::default();
        let (state, _) = step(&state, LifecycleEvent::BootStart);
        let (state, _) = step(&state, LifecycleEvent::VmReady { op_generation: 1 });
        let (crashed, _) = step(&state, LifecycleEvent::Crash);

        assert_eq!(crashed.phase, LifecyclePhase::Degraded);
        assert_eq!(crashed.active_op, ActiveOp::None);
        assert_eq!(crashed.in_flight_start, 0);
        assert!(!crashed.storage_deleting);
        assert!(crashed.stale_artifacts);

        // Stale completion from before crash is ignored.
        let (after_stale, stale_effects) = step(
            &crashed,
            LifecycleEvent::ComposeStarted { op_generation: 1 },
        );
        assert_eq!(after_stale, crashed);
        assert!(stale_effects.is_empty());

        // Recovery start cleans stale artifacts and bumps generation.
        let (recovered, effects) = step(&crashed, LifecycleEvent::BootStart);
        assert_eq!(recovered.phase, LifecyclePhase::StartingVm);
        assert_eq!(recovered.op_generation, 2);
        assert!(effects.contains(&LifecycleEffect::CleanStaleArtifacts { op_generation: 2 }));
    }

    #[test]
    fn teardown_is_idempotent_when_already_stopped() {
        let state = LifecycleState::default();
        let (after_stop, effects) = step(&state, LifecycleEvent::ManualStop);
        assert_eq!(after_stop, state);
        assert!(effects.is_empty());

        let (after_reset, reset_effects) = step(&state, LifecycleEvent::ManualReset);
        assert_eq!(after_reset, state);
        assert!(reset_effects.is_empty());
    }
}
