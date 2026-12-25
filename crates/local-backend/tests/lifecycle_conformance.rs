//! Integration trace generators for `everystate conform` against
//! `verification/local-backend/LocalBackendLifecycle.tla`.

use std::path::PathBuf;

use vertebrae_local_backend::lifecycle::{
    ActiveOp, LifecycleCoordinator, LifecycleEffect, LifecycleEvent, LifecyclePhase, RequestedOp,
};

fn trace_path(name: &str) -> PathBuf {
    let dir = std::env::var_os("VTB_LOCAL_BACKEND_TRACES")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("vtb-local-backend-traces"));
    dir.join(format!("{name}.jsonl"))
}

#[test]
fn fresh_boot_and_idempotent_stop() {
    let path = trace_path("fresh_boot_and_idempotent_stop");
    let coordinator = LifecycleCoordinator::with_trace_file(&path).expect("create trace file");

    // Idempotent stop on Stopped stack.
    let (state, effects) = coordinator.apply(LifecycleEvent::ManualStop);
    assert_eq!(state.phase, LifecyclePhase::Stopped);
    assert!(effects.is_empty());

    // Boot start -> StartingVM -> ComposeUp -> HealthProbing -> Ready.
    let (state, _) = coordinator.apply(LifecycleEvent::BootStart);
    assert_eq!(state.phase, LifecyclePhase::StartingVm);
    let gen = state.op_generation;

    // Concurrent manual start while boot is in flight is rejected.
    let (state, effects) = coordinator.apply(LifecycleEvent::ManualStart {
        needs_legacy_migration: false,
    });
    assert_eq!(state.phase, LifecyclePhase::StartingVm);
    assert_eq!(
        effects,
        vec![LifecycleEffect::RejectConcurrentOperation {
            requested: RequestedOp::Start,
            active: ActiveOp::Start,
        }]
    );

    let (state, _) = coordinator.apply(LifecycleEvent::VmReady { op_generation: gen });
    assert_eq!(state.phase, LifecyclePhase::ComposeUp);
    let (state, _) = coordinator.apply(LifecycleEvent::ComposeStarted { op_generation: gen });
    assert_eq!(state.phase, LifecyclePhase::HealthProbing);
    let (state, _) = coordinator.apply(LifecycleEvent::HealthPassed { op_generation: gen });
    assert_eq!(state.phase, LifecyclePhase::Ready);
    assert!(state.storage_present);

    // Stop -> Stopped, preserving storage, then repeat Stop idempotently.
    let (state, _) = coordinator.apply(LifecycleEvent::ManualStop);
    assert_eq!(state.phase, LifecyclePhase::Stopping);
    let stop_gen = state.op_generation;
    let (state, _) = coordinator.apply(LifecycleEvent::StopCompleted {
        op_generation: stop_gen,
    });
    assert_eq!(state.phase, LifecyclePhase::Stopped);
    assert!(state.storage_present);

    let (state, effects) = coordinator.apply(LifecycleEvent::ManualStop);
    assert_eq!(state.phase, LifecyclePhase::Stopped);
    assert!(effects.is_empty());
}

#[test]
fn legacy_migration_and_reset() {
    let path = trace_path("legacy_migration_and_reset");
    let coordinator = LifecycleCoordinator::with_trace_file(&path).expect("create trace file");

    let (state, _) = coordinator.apply(LifecycleEvent::ManualStart {
        needs_legacy_migration: true,
    });
    let gen = state.op_generation;
    let (state, _) = coordinator.apply(LifecycleEvent::VmReady { op_generation: gen });
    assert_eq!(state.phase, LifecyclePhase::MigratingLegacy);

    // Reset during migration is rejected; storage is never deleted while Start is in flight.
    let (state, effects) = coordinator.apply(LifecycleEvent::ManualReset);
    assert_eq!(state.phase, LifecyclePhase::MigratingLegacy);
    assert!(!state.storage_deleting);
    assert_eq!(
        effects,
        vec![LifecycleEffect::RejectConcurrentOperation {
            requested: RequestedOp::Reset,
            active: ActiveOp::Start,
        }]
    );

    let (state, _) = coordinator.apply(LifecycleEvent::LegacyMigrated { op_generation: gen });
    assert_eq!(state.phase, LifecyclePhase::ComposeUp);
    let (_state, _) = coordinator.apply(LifecycleEvent::ComposeStarted { op_generation: gen });
    let (state, _) = coordinator.apply(LifecycleEvent::HealthPassed { op_generation: gen });
    assert_eq!(state.phase, LifecyclePhase::Ready);

    // Now reset from Ready -> Resetting -> Stopped (storage cleared).
    let (state, _) = coordinator.apply(LifecycleEvent::ManualReset);
    assert_eq!(state.phase, LifecyclePhase::Resetting);
    assert!(state.storage_deleting);
    let reset_gen = state.op_generation;
    let (state, _) = coordinator.apply(LifecycleEvent::ResetCompleted {
        op_generation: reset_gen,
    });
    assert_eq!(state.phase, LifecyclePhase::Stopped);
    assert!(!state.storage_present);
    assert!(!state.storage_deleting);
}

#[test]
fn crash_recovery_and_concurrent_rejection() {
    let path = trace_path("crash_recovery_and_concurrent_rejection");
    let coordinator = LifecycleCoordinator::with_trace_file(&path).expect("create trace file");

    // Start, advance to ComposeUp, then crash mid-startup.
    let (state, _) = coordinator.apply(LifecycleEvent::BootStart);
    let gen1 = state.op_generation;
    let (state, _) = coordinator.apply(LifecycleEvent::VmReady {
        op_generation: gen1,
    });
    assert_eq!(state.phase, LifecyclePhase::ComposeUp);

    let (state, _) = coordinator.apply(LifecycleEvent::Crash);
    assert_eq!(state.phase, LifecyclePhase::Degraded);
    assert_eq!(state.active_op, ActiveOp::None);
    assert!(state.stale_artifacts);
    assert!(state.crashed);

    // Recover with a fresh start; stale artifacts are cleaned when VM comes up.
    let (state, effects) = coordinator.apply(LifecycleEvent::ManualStart {
        needs_legacy_migration: false,
    });
    let gen2 = state.op_generation;
    assert_eq!(state.phase, LifecyclePhase::StartingVm);
    assert!(effects.contains(&LifecycleEffect::CleanStaleArtifacts {
        op_generation: gen2,
    }));

    // Health fails on gen2 -> Degraded -> Reset cleans up to Stopped.
    let (state, _) = coordinator.apply(LifecycleEvent::VmReady {
        op_generation: gen2,
    });
    assert!(!state.stale_artifacts);
    let (_state, _) = coordinator.apply(LifecycleEvent::ComposeStarted {
        op_generation: gen2,
    });
    let (state, _) = coordinator.apply(LifecycleEvent::HealthFailed {
        op_generation: gen2,
        reason: "healthz timeout".to_string(),
    });
    assert_eq!(state.phase, LifecyclePhase::Degraded);

    let (state, _) = coordinator.apply(LifecycleEvent::ManualReset);
    let gen3 = state.op_generation;
    assert_eq!(state.phase, LifecyclePhase::Resetting);
    let (state, _) = coordinator.apply(LifecycleEvent::ResetCompleted {
        op_generation: gen3,
    });
    assert_eq!(state.phase, LifecyclePhase::Stopped);
}
