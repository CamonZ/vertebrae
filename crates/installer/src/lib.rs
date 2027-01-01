//! Shared installer logic for staging Vertebrae binaries (`vtb`, `vtb-daemon`,
//! `vtb-gate`, `vtb-scorer`) into a per-OS data directory, exposing them under
//! `~/.local/bin`, registering the daemon with the OS service manager
//! (launchd on macOS, systemd `--user` on Linux), and driving the Tauri-free
//! signed update transaction and daemon handover state machine.

mod binary;
mod bundle;
mod bundle_files;
pub mod bundle_manifest;
pub mod bundle_update;
pub mod chat_store;
mod checkout;
mod claude_plugin_dir;
pub mod components;
pub mod daemon_control;
pub mod daemon_probe;
pub mod disk;
mod error;
pub mod external_editor;
pub mod manifest;
mod paths;
pub mod release;
pub mod rollback;
mod service;
pub mod update_channels;
pub mod update_machine;
pub mod worktree_watch;

#[cfg(any(target_os = "linux", test))]
pub mod linux;
#[cfg(any(target_os = "macos", test))]
pub mod macos;

pub use binary::{BinaryTransaction, install_binary, uninstall_binary};
pub use bundle::{InstalledBundle, install_bundle};
pub use claude_plugin_dir::{ClaudePluginDirResolution, resolve_claude_plugin_dir};
pub use components::{
    CLI_BIN, COMPONENTS_ADDED_ON_UPGRADE, ComponentStatus, DAEMON_BIN, GATE_BIN, InstallSelection,
    InstallationStatus, LEGACY_MANAGED_COMPONENTS, SCORER_BIN, ServiceState,
    component_status_from_paths, find_in_search_path, find_on_path, has_managed_legacy_components,
    install_added_upgrade_components_with, installed_at_symlink_path, is_executable_file,
    is_on_path, managed_install_needs_refresh, path_is_missing, record_upgrade_component_handled,
    resolve_component, resolve_sidecar_path_for, sidecar_path_in, stale_components_for_refresh,
    symlink_points_to_staged, upgrade_component_marker,
};
pub use disk::{available_space, sha256_file, sha256_hex};
pub use error::InstallerError;
pub use manifest::{
    ArtifactManifest, COMPONENT_ORDER, ComponentSpec, DAEMON_PROGRESS, DAEMON_RELEASE_KEY,
    ExpectedRelease, GUI_COMPONENT_KEY, GUI_PROGRESS, MANIFEST_SCHEMA, MAX_MANIFEST_BYTES,
    MIN_FREE_SPACE, ReleaseManifest, TRUSTED_MANIFEST_KEYS, UPDATE_CHANNEL_BASE,
    UpdateComponentResult, UpdateComponentState, UpdateTransactionResult, UpdateTransactionState,
    artifact_bytes_changed, decode_public_key, empty_result, failed_result, gui_manifest_url,
    held_result, is_managed_component_active, is_managed_or_absent, make_staging_dir,
    managed_daemon_artifact_changed, manifest_signature_payload, manifest_url, mark_components,
    remove_staging_dir, require_explicit_approval, signature_payload, validate_artifact_metadata,
    validate_manifest, validate_preflight, verify_artifact, verify_daemon_release,
    verify_managed_component_links, verify_manifest_signature, verify_signature,
};
pub use paths::{
    bin_dir, bin_dir_in, checkout_enrollment_dir, data_bin_dir, data_dir,
    installed_agent_context_dir, installed_skills_dir, log_dir, provision_installed_skills_dir,
    symlink_path, user_data_dir,
};
pub use release::{BinaryRelease, DaemonRelease, ReleaseIdentity, inspect_daemon_binary};
pub use rollback::{
    DaemonCallbacks, RefreshScope, ReleasePlan, RollbackProof, TargetExposure,
    finish_startup_refresh, guard_bundled_components, guard_installed_components,
};
pub use service::{
    LAUNCHD_LABEL, SYSTEMD_UNIT_NAME, ServiceInstallReport, ServiceRelaunch, ServiceStatus,
    install_service, relaunch_service_if_registered, service_status,
    service_status_for_installation, uninstall_service,
};
pub use update_machine::{
    ApprovedUpdateCallbacks, ApprovedUpdateContext, DAEMON_HOST_LOCK_FILENAME,
    DaemonLifecycleOutcome, DaemonOwner, DurableJournalRecord, MAX_REPAIR_TRIES,
    RecoveryTraceWriter, RestartedApp, StartupDaemonRegistration, UpdateJournalStore,
    UpdateMachineState, UpdatePhase, UpdatePreconditions, UpdateRecoveryNotice,
    UpdateTransactionMachine, WorkspaceItem, consume_restart_reservation,
    default_update_journal_dir, drain_detached_daemon_with, execute_approved_update_transaction,
    host_lock_is_free, inspect_daemon_registration, inspect_startup_daemon_registration,
    reconcile_post_restart_journal,
};
