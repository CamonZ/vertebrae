# One approved update

Run from the repository root with the repository Rust toolchain, Forge,
Python 3 and npm. The CI entry points are `scripts/validate.sh tla` and
`scripts/validate.sh tla-conform`. For just this suite run

```sh
python3 verification/updater/check.py
bash verification/updater/conform.sh
```

## Current behavior and incident replay

In `crates/installer/src/macos.rs`, `parse_launchctl_list_output` reads a
registered agent's last status. In `service.rs`,
`relaunch_registered_service_with` skips an absent registration and otherwise
requests a relaunch and checks up to 20 times for a running PID. In
`crates/gui/src-tauri/src/local_daemon.rs`, `ensure_non_worktree_daemon_running`
can spawn on NotRegistered. On macOS a registered relaunch error propagates.
The incident starts with an **already detached** chat owner. A working chat
connection alone cannot certify managed ownership.

The retained Incident.cfg counterexample is Init (LWCR raw 19968, exit 78,
detached lock held) → Timeout (update, 20 polls) → Timeout (rollback, 40
cumulative) → Register (agent contends, detached owner still holds lock).
ManagedAfterRepair fails at state 4. In the extended trace Shutdown releases
the lock and Acquire succeeds. The negative control deliberately asks whether
registration alone restored ownership.

The isolated test builds a temporary copy of the installer with a private test
module. It injects tabular status, no-op kickstart and waits, runs the actual
parser and retry loop twice, then uses independent file handles on a private
lock. It also checks the first healthy poll at positions 1 through 20 and
timeout at 21. Trace.cfg checks six observations against the incident steps.
The raw wait status conversion, attribution to update and rollback, and
owner identities are fixture inputs. No launchctl, real LWCR rejection,
service installation, daemon, live lock or user workspace participates.
This tests the macOS parsing path even on Linux. It does not record an actual
GUI update, rollback, or launchd transaction.

## Proposed protocol

Recovery.tla shares transitions across four checks. Distinct states with
everystate 0.4.13 are shown below. The first two stop at the indicated
checkpoint. The GUI slice includes its prerequisites.

| Check | States | Boundary |
| --- | ---: | --- |
| install | 254 | Claim through durable activation |
| daemon | 512 | Managed health or verified rollback |
| gui | 288 | Successful and stale GUI cases with interruption |
| none (composed) | 1014 | All twelve cases through terminal outcome |

* Claim abstracts the approval and the signature and artifact checks of the
  app's former updater as trusted inputs. Two contenders for one release race
  on a durable exclusive claim. The loser cannot proceed. Negative inputs
  defer. Snapshot saves drafts, tabs and conversation before activation.
  Activate represents a single atomic selector for the complete signed bundle
  (old 0 or new 1), retaining the old bundle. Journal records preparation
  before the switch and installation after it.
* Drain requires an identified idle owner and acknowledged graceful release.
  Unknown identity, active work and disabled service defer before mutation.
  Budget reserves each of two repair calls before Repair. The first can
  encounter LWCR, or both can fail. Probe requires managed ownership and
  reads the selected version. A crash of the managed process permits one
  supervised reacquisition after reservation. Rollback switches back, StartOld
  starts the previous service and VerifyOld follows health verification.
  Failed rollback requires manual recovery.
* Journal writes reserved before Launch (the proposed automatic counterpart
  of the relaunch that the former updater left to the user), then launched after observing issuance.
  A reboot at reserved is ambiguous even if Launch never ran. Recover reports
  manual recovery and never replays the token. Restore can observe the three
  saved items in any order. Connect requires fresh IPC. Only matching managed
  daemon, GUI and installed versions, the full snapshot and IPC allow done.
  Stale GUI requires manual recovery.

The retained volatile control follows Claim → Snapshot → prepared → Activate
→ installed → Drain → Budget → Repair → Probe → reserved → Launch → Reboot
(loses reservation) → Recover → Probe → reserved → Launch. Once fails with
two launches. The runner prints the full state sequence. It checks exit code
and property name for every mutant, including missing trust, serialization,
backup, owner protection, health, restoration and fairness.

## Limits of the argument

Each action is atomic. Reboot can interleave at every nonterminal boundary,
including either side of reservation and execution. Terminal outcomes are
absorbing. Effects are distinguishable on recovery by durable state or
idempotent inspection. Calls count observable repair effects, tries count
durable authorizations. The model assumes atomic durable journal replacement,
a preallocated emergency status slot on disk exhaustion at preparation,
stable snapshot and backup, and no torn writes. Owner and GUI fields model
rediscoverable logical identities across reboot (including OS session
restoration after launched). Health, restored items, issuance memory and IPC
are lost. No further work starts during the exclusive window. Each restored
item represents an exact match to the saved value.

Weak fairness of Step excludes permanent stuttering while work is enabled.
Finite monotone steps and one interruption (reboot or daemon crash) bound
interference. Progress requires a terminal outcome. Happy requires success
on normal, transient LWCR and daemon-crash paths except interrupted reserved
tokens or explicit slice endpoints. RollbackProgress requires verified rollback
when the old service can start. Persistent faults, combinations beyond these
cases, cross-release retries, and crashes after terminal acknowledgement are
outside the bound. The proposed journal, atomic bundle selector, owner proof,
quiescence, version probe, automatic restart and exact workspace restoration
need implementation traces before any implementation-level claim.

# Updates across versions

Upgrade.tla covers what one attempt's journal does not: the app and the daemon
have separate chat protocols and storage schemas, every migration commits on its
own, and updates are retried across app restarts. See
[update recovery](../../docs/update-recovery.md) for the behavior in words.

## Incident

The updater before this protocol verified the new daemon with the old app's
chat `Hello`. On an update from protocol 2, schema 9 to protocol 3, schema 11,
the healthy new daemon failed that check after migrating to 11, and the updater
restored and started the schema 9 daemon without looking at the store. The
`legacy rollback 9 to 11` control reproduces this without any crash: Approve,
Apply, JournalInstalled, Unload, Boot, Migrate (10), Migrate (11), rejected
probes until the retry budget ends, Check, Stop, Recheck, Restore, StartOld.
The runner prints every state.

## Results

Distinct states with everystate 0.4.13; `python3 verification/updater/check.py`
takes a few seconds.

| Check | States | Result |
| --- | ---: | --- |
| upgrade (all cases and faults) | 62224 | ok |
| same / protocol / schema / both / unknown | 14903 / 12785 / 12679 / 12679 / 9178 | ok |
| legacy rollback 9 to 11 (no crashes) | 363 | NoIncident violated |
| legacy (no proof, no guard, chat probe) | 8581 | NoIncompatibleRestore violated |
| race (no second check after stopping) | 20833 | NoIncompatibleRestore violated |
| noguard (installed tools unguarded) | 8561 | NoIncompatibleRestore violated |
| skip (any answer passes the probe) | 2022 | NoUnverifiedTarget violated |
| unlocked (previous daemon started without stopping) | 11237 | OneOwner violated |
| forget (a held update ends its journal) | 10612 | TargetKept violated |
| eager (the starting app replaces a running daemon) | 124 | StartupKeepsDaemon violated |
| unfair (no fairness) | 62224 | Completes violated |

Counts of violated checks are the states explored when the check stopped.

`StartupKeepsDaemon` says that opening the app interrupts no daemon, whatever
its release: `Refresh` replaces files only while none runs. Bringing a running
one to another release takes an update or `InstallTools`, which the user starts.

## Bounds and assumptions

* Releases: `old` and `new`, with the versions of five cases. `same`,
  `protocol` only, `schema` only, `both`, and `unknown`, where the old daemon
  predates `release-info`. The schema moves 9, 10, 11.
* Faults: none, one failed app install, app installs that always fail, a new
  daemon that migrates but never becomes ready, and another process that keeps
  the daemon lock and answers the probe.
* At most two crashes of the updater or daemon, at any step, and two probe
  timeouts while the daemon is still starting. Two service starts per attempt.
  Attempts are not bounded.
* Each action is atomic. Journal and binary replacement are atomic renames, and
  SQLite commits a migration together with its `user_version`. Torn writes, disk
  corruption, and a daemon started by hand past the host lock are outside.
* The signed metadata is taken as true. Its verification is tested in
  `manifest.rs`, `bundle_manifest.rs` and `scripts/publish-release-assets.test.mjs`.

Safety holds without fairness. `Completes` says that without a lasting fault
the update ends with the new app and a proven new daemon. It assumes that the
app is reopened, the daemon and service manager make progress, the user installs
the tools where they do not match, approves again (strong fairness), and transient failures are finite as above. For app
installs that always fail it assumes that the user takes the manual step.
`Rests` says that a lasting daemon fault always returns to an app that can act,
within two starts.

## Actions and code

| Action | Code |
| --- | --- |
| Approve, Apply, JournalInstalled | `execute_approved_update_transaction`, `ActiveUpdate::activate`, `BinaryTransaction::apply` |
| Unload, Boot | `ServiceReplacer::start`, `macos/replacement.rs`, `linux.rs` |
| Probe, Timeout | `probe_readiness`, `wait_until_ready`; the daemon answers in `uds/server.rs` |
| Migrate, Ready | `schema::migrate_to`; `LocalHost::mark_ready` in the daemon's `main.rs` |
| InstallGui, GuiFails, JournalReserved | `ActiveUpdate::finish` |
| JournalLaunched | `consume_restart_reservation` |
| Check, Recheck | `RollbackProof::establish`, `ReleasePlan::check`, `chat_store::stored_schema` |
| Stop | `ServiceReplacer::stop`, `StoppedDaemon::hold` |
| Restore, StartOld, JournalRolled | `RollbackProof::restore`, `execute_rollback` |
| held | `ActiveUpdate::hold`, `held_reason` |
| Refresh | `refresh_stale_managed_components`, `refresh_managed_components` |
| InstallTools | `install_bundle`, `replace_installed_tools` |
| MayRefresh | `guard_bundled_components` |
| Finish, Ambiguous | `reconcile_post_restart_journal` |
| ManualInstall | the manual step in `docs/update-recovery.md` |

## Implementation traces

`crates/daemon/tests/updater_upgrade_conformance.rs` runs the real updater,
journal, binary replacement, rollback proof, startup guard, socket probe, host
lock and SQLite migrations in a temporary home directory. `conform.sh` checks
all 329 recorded runs against Upgrade.cfg, naming every step. One run per
instrumented point crashes there: before and after every journal write, after
each migration commit, and around each service step, for every case with and
without a failed app install. Others cover the migration that commits during the
rollback check, a wrong process behind the socket, two timeouts with a safe
rollback, the manual step, and an app that starts beside a running and then a
stopped daemon.

The service manager and the app bundle are simulated, and both releases run in
the test process with configured versions, so launchd, systemd, code signing and
the Tauri installer are not covered. A crash is an unwind of the updater, not a
killed process.
