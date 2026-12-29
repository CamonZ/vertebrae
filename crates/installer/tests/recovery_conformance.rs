//! Integration and fault-injection tests for the Tauri-free signed update
//! transaction and daemon handover state machine in `vertebrae_installer`.
//!
//! Each scenario drives the real `UpdateTransactionMachine` and file-backed
//! `UpdateJournalStore` and writes a JSONL trace to `VTB_UPDATER_TRACES`
//! (or a temporary directory) that `everystate conform` checks against
//! `verification/updater/Recovery.tla`.

use std::fs::{self, File, OpenOptions};
use std::path::PathBuf;

use vertebrae_installer::{
    ApprovedUpdateCallbacks, ApprovedUpdateContext, BinaryTransaction, DaemonCallbacks,
    DaemonOwner, DaemonRelease, InstallerError, RecoveryTraceWriter, ReleaseIdentity, ReleasePlan,
    RollbackProof, ServiceRelaunch, ServiceStatus, TargetExposure, UpdateJournalStore, UpdatePhase,
    UpdatePreconditions, UpdateTransactionMachine, WorkspaceItem, daemon_control::StoppedDaemon,
    empty_result, execute_approved_update_transaction,
};

/// Two releases that share a protocol and schema, so going back is safe.
fn releases() -> ReleasePlan {
    let release = |version: &str| {
        DaemonRelease::current(ReleaseIdentity {
            version: version.to_string(),
            build: "build-42".to_string(),
        })
    };
    ReleasePlan {
        target: release("2.0.0"),
        previous: Some(release("1.0.0")),
        app: release("1.0.0"),
    }
}

fn context(dir: &std::path::Path, trace: &str, scenario: &str) -> ApprovedUpdateContext {
    ApprovedUpdateContext {
        journal_root: dir.join("journal"),
        trace_path: Some(trace_path(trace)),
        trace_scenario: scenario.to_string(),
        daemon_changed: true,
        daemon_was_registered: true,
        releases: releases(),
        #[cfg(feature = "fault-injection")]
        journal_observer: None,
    }
}

fn daemon_callbacks<'a>(
    dir: &std::path::Path,
    drain_detached: impl FnMut() -> Result<(), InstallerError> + 'a,
    start: impl FnMut(&DaemonRelease) -> Result<ServiceRelaunch, InstallerError> + 'a,
) -> DaemonCallbacks<'a> {
    let lock = dir.join("vtb-daemon.lock");
    DaemonCallbacks {
        drain_detached: Box::new(drain_detached),
        start: Box::new(start),
        stop: Box::new(move || StoppedDaemon::hold(&lock)),
        stored_schema: Box::new(|| Ok(None)),
    }
}

fn rollback_proof() -> RollbackProof {
    let dir = tempfile::tempdir().unwrap();
    let mut daemon = daemon_callbacks(dir.path(), || Ok(()), |_| panic!("a proof starts nothing"));
    RollbackProof::establish(&releases(), TargetExposure::NeverStarted, &mut daemon).unwrap()
}

fn trace_path(name: &str) -> PathBuf {
    let dir = std::env::var_os("VTB_UPDATER_TRACES")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("vtb-updater-traces"));
    dir.join(format!("{name}.jsonl"))
}

fn new_machine(
    trace_name: &str,
    scenario: &str,
    preconditions: UpdatePreconditions,
) -> (tempfile::TempDir, UpdateTransactionMachine) {
    let dir = tempfile::tempdir().expect("create journal tempdir");
    let store = UpdateJournalStore::open(dir.path().join("journal")).expect("open journal store");
    let trace = RecoveryTraceWriter::create(&trace_path(trace_name), scenario)
        .expect("create recovery trace");
    let machine = UpdateTransactionMachine::new(
        store,
        format!("tx-{trace_name}"),
        preconditions,
        Some(trace),
    )
    .expect("init update machine");
    (dir, machine)
}

fn happy_preconditions() -> UpdatePreconditions {
    UpdatePreconditions {
        approved: true,
        signature_verified: true,
        service_disabled: false,
        active_work: false,
        initial_owner: DaemonOwner::Detached,
    }
}

#[test]
fn trace_ok_happy_path_with_real_lock_handover() {
    let (dir, mut machine) = new_machine("ok", "ok", happy_preconditions());
    let lock_path = dir.path().join("daemon.lock");
    let detached_lock = File::create(&lock_path).expect("create detached daemon lock");
    fs2::FileExt::try_lock_exclusive(&detached_lock).expect("detached holds lock");

    assert_eq!(machine.claim(1).unwrap(), UpdatePhase::Claimed);
    assert_eq!(machine.snapshot_workspace().unwrap(), UpdatePhase::Claimed);
    assert_eq!(
        machine.commit_prepared(false).unwrap(),
        UpdatePhase::Prepared
    );

    let bundle_path = dir.path().join("active-bundle");
    fs::write(&bundle_path, b"v1").unwrap();
    assert_eq!(
        machine
            .activate_bundle(|| {
                fs::write(&bundle_path, b"v2").map_err(|e| InstallerError::Update {
                    reason: e.to_string(),
                })
            })
            .unwrap(),
        UpdatePhase::Installed
    );

    // Graceful drain releases detached lock before launchd/systemd repair acquires it.
    let mut detached_opt = Some(detached_lock);
    machine
        .drain_detached_daemon(|| {
            if let Some(lock) = detached_opt.take() {
                fs2::FileExt::unlock(&lock).map_err(|e| InstallerError::Update {
                    reason: e.to_string(),
                })?;
                drop(lock);
            }
            Ok(())
        })
        .unwrap();

    let managed_lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .expect("open managed lock handle");
    let acquired = machine
        .attempt_managed_repair(|attempt| {
            assert_eq!(attempt, 0);
            fs2::FileExt::try_lock_exclusive(&managed_lock).map_err(|e| {
                InstallerError::Update {
                    reason: e.to_string(),
                }
            })?;
            Ok(true)
        })
        .unwrap();
    assert!(acquired);

    machine
        .probe_managed_daemon(|generation| {
            assert_eq!(generation, 1);
            Ok(())
        })
        .unwrap();

    assert_eq!(
        machine.reserve_gui_restart().unwrap(),
        UpdatePhase::Reserved
    );
    assert_eq!(
        machine.launch_gui_once(|| Ok(true)).unwrap(),
        UpdatePhase::Launched
    );

    for item in WorkspaceItem::ALL {
        machine.restore_workspace_item(item).unwrap();
    }
    machine.connect_ipc().unwrap();
    assert_eq!(machine.complete().unwrap(), UpdatePhase::Done);
    assert_eq!(machine.state().durable.launches, 1);
    assert!(machine.state().healthy);
    assert_eq!(machine.state().owner, DaemonOwner::Managed);
}

#[test]
fn trace_lwcr_transient_repair_succeeds_on_second_attempt() {
    let (_dir, mut machine) = new_machine("lwcr", "lwcr", happy_preconditions());
    machine.claim(1).unwrap();
    machine.snapshot_workspace().unwrap();
    machine.commit_prepared(false).unwrap();
    machine.activate_bundle(|| Ok(())).unwrap();
    machine.drain_detached_daemon(|| Ok(())).unwrap();

    // First attempt encounters transient LWCR exit 78; second succeeds.
    assert!(
        !machine
            .attempt_managed_repair(|attempt| Ok(attempt > 0))
            .unwrap()
    );
    assert!(
        machine
            .attempt_managed_repair(|attempt| Ok(attempt > 0))
            .unwrap()
    );
    assert_eq!(machine.state().durable.tries, 2);
    assert_eq!(machine.state().durable.calls, 2);

    machine.probe_managed_daemon(|_| Ok(())).unwrap();
    machine.reserve_gui_restart().unwrap();
    machine.launch_gui_once(|| Ok(true)).unwrap();
    for item in WorkspaceItem::ALL {
        machine.restore_workspace_item(item).unwrap();
    }
    machine.connect_ipc().unwrap();
    assert_eq!(machine.complete().unwrap(), UpdatePhase::Done);
}

#[test]
fn trace_daemon_crash_reacquires_and_completes() {
    let (_dir, mut machine) = new_machine("daemon_crash", "daemonCrash", happy_preconditions());
    machine.claim(1).unwrap();
    machine.snapshot_workspace().unwrap();
    machine.commit_prepared(false).unwrap();
    machine.activate_bundle(|| Ok(())).unwrap();
    machine.drain_detached_daemon(|| Ok(())).unwrap();
    assert!(machine.attempt_managed_repair(|_| Ok(true)).unwrap());
    machine.probe_managed_daemon(|_| Ok(())).unwrap();
    machine.reserve_gui_restart().unwrap();
    machine.launch_gui_once(|| Ok(true)).unwrap();

    // Managed daemon crashes after relaunch: IPC cannot connect until supervised reacquire + probe.
    machine.observe_daemon_crash().unwrap();
    assert!(machine.connect_ipc().is_err());

    machine.reacquire_managed_daemon().unwrap();
    machine.probe_managed_daemon(|_| Ok(())).unwrap();

    for item in WorkspaceItem::ALL {
        machine.restore_workspace_item(item).unwrap();
    }
    machine.connect_ipc().unwrap();
    assert_eq!(machine.complete().unwrap(), UpdatePhase::Done);
}

#[test]
fn trace_rollback_restores_previous_version_and_verifies_daemon() {
    let (dir, mut machine) = new_machine("rollback", "rollback", happy_preconditions());
    let bundle_path = dir.path().join("active-bundle");
    fs::write(&bundle_path, b"old-v1").unwrap();

    machine.claim(1).unwrap();
    machine.snapshot_workspace().unwrap();
    machine.commit_prepared(false).unwrap();
    machine
        .activate_bundle(|| {
            fs::write(&bundle_path, b"new-v2").unwrap();
            Ok(())
        })
        .unwrap();
    machine.drain_detached_daemon(|| Ok(())).unwrap();

    // Both repair attempts fail -> budget exhausted -> Undo.
    assert!(!machine.attempt_managed_repair(|_| Ok(false)).unwrap());
    assert!(!machine.attempt_managed_repair(|_| Ok(false)).unwrap());
    assert!(machine.attempt_managed_repair(|_| Ok(true)).is_err());

    assert_eq!(
        machine.begin_rollback(&rollback_proof()).unwrap(),
        UpdatePhase::Undo
    );
    let outcome = machine
        .execute_rollback(
            || {
                fs::write(&bundle_path, b"old-v1").unwrap();
                Ok(())
            },
            || Ok(()),
            |generation| {
                assert_eq!(generation, 0);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(outcome, UpdatePhase::Rolled);
    assert_eq!(fs::read(&bundle_path).unwrap(), b"old-v1");
    assert_eq!(machine.state().durable.installed, 0);
    assert!(machine.state().durable.verified);
    assert_eq!(machine.state().durable.launches, 0);
}

#[test]
fn trace_failed_rollback_surfaces_manual_recovery() {
    let (_dir, mut machine) =
        new_machine("failed_rollback", "failedRollback", happy_preconditions());
    machine.claim(1).unwrap();
    machine.snapshot_workspace().unwrap();
    machine.commit_prepared(false).unwrap();
    machine.activate_bundle(|| Ok(())).unwrap();
    machine.drain_detached_daemon(|| Ok(())).unwrap();
    assert!(!machine.attempt_managed_repair(|_| Ok(false)).unwrap());
    assert!(!machine.attempt_managed_repair(|_| Ok(false)).unwrap());
    machine.begin_rollback(&rollback_proof()).unwrap();

    let outcome = machine
        .execute_rollback(
            || {
                Err(InstallerError::Update {
                    reason: "backup restore I/O error".to_string(),
                })
            },
            || panic!("must not start old service when restore failed"),
            |_| panic!("must not probe when restore failed"),
        )
        .unwrap();
    assert_eq!(outcome, UpdatePhase::Manual);
    assert_eq!(machine.state().durable.launches, 0);
}

#[test]
fn trace_reboot_at_reserved_transitions_to_manual_and_never_replays_launch() {
    let (_dir, mut machine) = new_machine("reboot_reserved", "ok", happy_preconditions());
    machine.claim(1).unwrap();
    machine.snapshot_workspace().unwrap();
    machine.commit_prepared(false).unwrap();
    machine.activate_bundle(|| Ok(())).unwrap();
    machine.drain_detached_daemon(|| Ok(())).unwrap();
    assert!(machine.attempt_managed_repair(|_| Ok(true)).unwrap());
    machine.probe_managed_daemon(|_| Ok(())).unwrap();
    assert_eq!(
        machine.reserve_gui_restart().unwrap(),
        UpdatePhase::Reserved
    );

    // Crash right after writing durable Reserved token (ambiguous whether Launch fired).
    machine.simulate_reboot().unwrap();
    assert!(machine.launch_gui_once(|| Ok(true)).is_err());

    // Recovery reads durable Reserved from disk, marks Manual, and forbids replay.
    assert_eq!(machine.recover_after_reboot().unwrap(), UpdatePhase::Manual);
    assert!(machine.state().durable.ambiguous);
    assert_eq!(machine.state().durable.launches, 0);
    assert!(machine.launch_gui_once(|| Ok(true)).is_err());
}

#[test]
fn trace_stale_gui_requires_manual_recovery() {
    let (_dir, mut machine) = new_machine("stale", "stale", happy_preconditions());
    machine.claim(1).unwrap();
    machine.snapshot_workspace().unwrap();
    machine.commit_prepared(false).unwrap();
    machine.activate_bundle(|| Ok(())).unwrap();
    machine.drain_detached_daemon(|| Ok(())).unwrap();
    assert!(machine.attempt_managed_repair(|_| Ok(true)).unwrap());
    machine.probe_managed_daemon(|_| Ok(())).unwrap();
    machine.reserve_gui_restart().unwrap();

    // Launched GUI reports old generation (false -> 0) -> Manual.
    assert_eq!(
        machine.launch_gui_once(|| Ok(false)).unwrap(),
        UpdatePhase::Manual
    );
    assert_eq!(machine.state().durable.launches, 1);
}

#[test]
fn trace_precondition_deferrals_and_disk_full() {
    for (name, scenario, pre) in [
        (
            "unsigned",
            "unsigned",
            UpdatePreconditions {
                signature_verified: false,
                ..happy_preconditions()
            },
        ),
        (
            "unapproved",
            "unapproved",
            UpdatePreconditions {
                approved: false,
                ..happy_preconditions()
            },
        ),
    ] {
        let (_dir, mut machine) = new_machine(name, scenario, pre);
        assert_eq!(machine.claim(1).unwrap(), UpdatePhase::Deferred);
        assert_eq!(machine.state().durable.installed, 0);
        assert_eq!(machine.state().durable.launches, 0);
    }

    for (name, scenario, pre) in [
        (
            "active",
            "active",
            UpdatePreconditions {
                active_work: true,
                ..happy_preconditions()
            },
        ),
        (
            "unknown",
            "unknown",
            UpdatePreconditions {
                initial_owner: DaemonOwner::Unknown,
                ..happy_preconditions()
            },
        ),
        (
            "disabled",
            "disabled",
            UpdatePreconditions {
                service_disabled: true,
                ..happy_preconditions()
            },
        ),
    ] {
        let (_dir, mut machine) = new_machine(name, scenario, pre);
        assert_eq!(machine.claim(1).unwrap(), UpdatePhase::Claimed);
        assert_eq!(machine.snapshot_workspace().unwrap(), UpdatePhase::Deferred);
        assert_eq!(machine.state().durable.installed, 0);
        assert_eq!(machine.state().durable.launches, 0);
    }

    let (_dir, mut disk_machine) = new_machine("disk", "disk", happy_preconditions());
    disk_machine.claim(1).unwrap();
    disk_machine.snapshot_workspace().unwrap();
    assert_eq!(
        disk_machine.commit_prepared(true).unwrap(),
        UpdatePhase::Manual
    );
    assert_eq!(disk_machine.state().durable.installed, 0);
}

#[test]
fn fault_injection_concurrent_claim_is_serialized_by_exclusive_lock() {
    let dir = tempfile::tempdir().unwrap();
    let journal_root = dir.path().join("shared-journal");
    let store1 = UpdateJournalStore::open(&journal_root).unwrap();
    let store2 = UpdateJournalStore::open(&journal_root).unwrap();

    let mut m1 =
        UpdateTransactionMachine::new(store1, "tx-1", happy_preconditions(), None).unwrap();
    let mut m2 =
        UpdateTransactionMachine::new(store2, "tx-2", happy_preconditions(), None).unwrap();

    assert_eq!(m1.claim(1).unwrap(), UpdatePhase::Claimed);
    let err = m2
        .claim(2)
        .expect_err("second concurrent contender must be rejected");
    assert!(err.to_string().contains("already active"));
}

#[test]
fn fault_injection_forbids_restart_before_healthy_daemon_and_double_launch() {
    let dir = tempfile::tempdir().unwrap();
    let store = UpdateJournalStore::open(dir.path().join("journal")).unwrap();
    let mut machine =
        UpdateTransactionMachine::new(store, "tx-guards", happy_preconditions(), None).unwrap();

    machine.claim(1).unwrap();
    machine.snapshot_workspace().unwrap();
    machine.commit_prepared(false).unwrap();
    machine.activate_bundle(|| Ok(())).unwrap();
    machine.drain_detached_daemon(|| Ok(())).unwrap();

    // Cannot reserve restart before daemon is managed and healthy.
    assert!(machine.reserve_gui_restart().is_err());

    assert!(machine.attempt_managed_repair(|_| Ok(true)).unwrap());
    // Still unhealthy until probed!
    assert!(machine.reserve_gui_restart().is_err());

    machine.probe_managed_daemon(|_| Ok(())).unwrap();
    assert_eq!(
        machine.reserve_gui_restart().unwrap(),
        UpdatePhase::Reserved
    );
    assert_eq!(
        machine.launch_gui_once(|| Ok(true)).unwrap(),
        UpdatePhase::Launched
    );

    // Second launch is strictly forbidden.
    assert!(machine.launch_gui_once(|| Ok(true)).is_err());
    assert_eq!(machine.state().durable.launches, 1);
}

#[test]
fn fault_injection_cross_process_recovery_from_reserved_marks_manual_and_forbids_replay() {
    let dir = tempfile::tempdir().unwrap();
    let journal_root = dir.path().join("journal");

    // Empty store recovers cleanly to Idle.
    let empty_store = UpdateJournalStore::open(&journal_root).unwrap();
    let idle = UpdateTransactionMachine::recover_from_store(
        empty_store,
        "tx-empty",
        happy_preconditions(),
        None,
    )
    .unwrap();
    assert_eq!(idle.phase(), UpdatePhase::Idle);
    drop(idle);

    // Process 1 advances to Reserved and crashes (dropped without Launch).
    let store1 = UpdateJournalStore::open(&journal_root).unwrap();
    let mut m1 =
        UpdateTransactionMachine::new(store1, "tx-crash", happy_preconditions(), None).unwrap();
    m1.claim(1).unwrap();
    m1.snapshot_workspace().unwrap();
    m1.commit_prepared(false).unwrap();
    m1.activate_bundle(|| Ok(())).unwrap();
    m1.drain_detached_daemon(|| Ok(())).unwrap();
    assert!(m1.attempt_managed_repair(|_| Ok(true)).unwrap());
    m1.probe_managed_daemon(|_| Ok(())).unwrap();
    assert_eq!(m1.reserve_gui_restart().unwrap(), UpdatePhase::Reserved);
    drop(m1);

    // Process 2 opens a fresh store at the same directory and recovers from disk.
    let store2 = UpdateJournalStore::open(&journal_root).unwrap();
    let mut m2 = UpdateTransactionMachine::recover_from_store(
        store2,
        "tx-fallback",
        happy_preconditions(),
        None,
    )
    .unwrap();
    assert_eq!(m2.phase(), UpdatePhase::Manual);
    assert!(m2.state().durable.ambiguous);
    assert_eq!(m2.state().durable.launches, 0);
    assert!(m2.launch_gui_once(|| Ok(true)).is_err());

    // Durable journal on disk also reflects Manual + ambiguous.
    let reloaded = UpdateJournalStore::open(&journal_root)
        .unwrap()
        .load()
        .unwrap()
        .expect("persisted journal");
    assert_eq!(reloaded.journal, UpdatePhase::Manual);
    assert!(reloaded.ambiguous);
}

#[test]
fn fault_injection_rollback_service_and_probe_failures_transition_to_manual_without_wedging() {
    // 1. start_old_service failure after restore_binaries succeeds.
    {
        let dir = tempfile::tempdir().unwrap();
        let journal_root = dir.path().join("journal");
        let store = UpdateJournalStore::open(&journal_root).unwrap();
        let mut machine =
            UpdateTransactionMachine::new(store, "tx-rb-start", happy_preconditions(), None)
                .unwrap();
        machine.claim(1).unwrap();
        machine.snapshot_workspace().unwrap();
        machine.commit_prepared(false).unwrap();
        machine.activate_bundle(|| Ok(())).unwrap();
        machine.drain_detached_daemon(|| Ok(())).unwrap();
        assert!(!machine.attempt_managed_repair(|_| Ok(false)).unwrap());
        assert!(!machine.attempt_managed_repair(|_| Ok(false)).unwrap());
        machine.begin_rollback(&rollback_proof()).unwrap();

        let phase = machine
            .execute_rollback(
                || Ok(()),
                || {
                    Err(InstallerError::ServiceHealth {
                        reason: "old service failed".to_string(),
                    })
                },
                |_| panic!("probe must not run if start_old_service failed"),
            )
            .unwrap();
        assert_eq!(phase, UpdatePhase::Manual);
        assert_eq!(machine.state().durable.installed, 0);

        let persisted = UpdateJournalStore::open(&journal_root)
            .unwrap()
            .load()
            .unwrap()
            .unwrap();
        assert_eq!(persisted.journal, UpdatePhase::Manual);
        assert_eq!(persisted.installed, 0);
    }

    // 2. probe_old_daemon failure after restore_binaries and start_old_service succeed.
    {
        let dir = tempfile::tempdir().unwrap();
        let journal_root = dir.path().join("journal");
        let store = UpdateJournalStore::open(&journal_root).unwrap();
        let mut machine =
            UpdateTransactionMachine::new(store, "tx-rb-probe", happy_preconditions(), None)
                .unwrap();
        machine.claim(1).unwrap();
        machine.snapshot_workspace().unwrap();
        machine.commit_prepared(false).unwrap();
        machine.activate_bundle(|| Ok(())).unwrap();
        machine.drain_detached_daemon(|| Ok(())).unwrap();
        assert!(!machine.attempt_managed_repair(|_| Ok(false)).unwrap());
        assert!(!machine.attempt_managed_repair(|_| Ok(false)).unwrap());
        machine.begin_rollback(&rollback_proof()).unwrap();

        let phase = machine
            .execute_rollback(
                || Ok(()),
                || Ok(()),
                |_| {
                    Err(InstallerError::ServiceHealth {
                        reason: "old daemon probe timed out".to_string(),
                    })
                },
            )
            .unwrap();
        assert_eq!(phase, UpdatePhase::Manual);
        assert_eq!(machine.state().durable.installed, 0);
    }
}

#[test]
fn trace_production_orchestrator_end_to_end_conforms_to_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path(), "production_orchestrator", "ok");
    let mut result = empty_result("release", "2.0.0", Some("build-42"));
    let mut progress_events = 0usize;
    let mut drained = false;
    let mut gui_installed = false;

    let mut callbacks = ApprovedUpdateCallbacks {
        prepare_binaries: Box::new(|| BinaryTransaction::prepare(&[])),
        verify_links: Box::new(|| Ok(())),
        daemon: daemon_callbacks(
            dir.path(),
            || {
                drained = true;
                Ok(())
            },
            |_| Ok(ServiceRelaunch::Restarted { pid: 505 }),
        ),
        query_service_status: Box::new(|| Ok(ServiceStatus::Running { pid: 505 })),
        install_gui: Box::new(|| {
            gui_installed = true;
            Ok(())
        }),
        on_progress: Box::new(|_| progress_events += 1),
    };

    let mut machine =
        execute_approved_update_transaction(&ctx, &mut result, &mut callbacks).unwrap();
    drop(callbacks);
    assert!(result.transaction_id.is_some());
    assert!(drained);
    assert!(gui_installed);
    assert!(progress_events >= 3);
    assert_eq!(machine.phase(), UpdatePhase::Reserved);

    // Complete automatic relaunch -> workspace restore -> IPC -> Done on the same machine.
    assert_eq!(
        machine.launch_gui_once(|| Ok(true)).unwrap(),
        UpdatePhase::Launched
    );
    for item in WorkspaceItem::ALL {
        machine.restore_workspace_item(item).unwrap();
    }
    machine.connect_ipc().unwrap();
    assert_eq!(machine.complete().unwrap(), UpdatePhase::Done);
}

#[test]
fn trace_production_orchestrator_rollback_conforms_to_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path(), "production_orchestrator_rollback", "rollback");
    let mut result = empty_result("release", "2.0.0", Some("build-42"));
    let mut started = Vec::new();

    let mut callbacks = ApprovedUpdateCallbacks {
        prepare_binaries: Box::new(|| BinaryTransaction::prepare(&[])),
        verify_links: Box::new(|| Ok(())),
        daemon: daemon_callbacks(
            dir.path(),
            || Ok(()),
            |release| {
                started.push(release.version.clone());
                if release.version == "2.0.0" {
                    Err(InstallerError::ServiceHealth {
                        reason: "LWCR exit 78".to_string(),
                    })
                } else {
                    Ok(ServiceRelaunch::Restarted { pid: 404 })
                }
            },
        ),
        query_service_status: Box::new(|| Ok(ServiceStatus::Running { pid: 404 })),
        install_gui: Box::new(|| panic!("GUI must not install when daemon handover failed")),
        on_progress: Box::new(|_| {}),
    };

    let err = execute_approved_update_transaction(&ctx, &mut result, &mut callbacks)
        .expect_err("exhausted daemon repair budget must fail and roll back");
    drop(callbacks);
    assert!(err.to_string().contains("LWCR exit 78"));
    assert_eq!(started, ["2.0.0", "2.0.0", "1.0.0"]);

    let persisted = UpdateJournalStore::open(&ctx.journal_root)
        .unwrap()
        .load()
        .unwrap()
        .expect("persisted rollback journal");
    assert_eq!(persisted.journal, UpdatePhase::Rolled);
    assert_eq!(persisted.installed, 0);
    assert!(persisted.verified);
}
