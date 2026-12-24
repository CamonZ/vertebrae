# One approved update

Run from the repository root with the repository Rust toolchain, Forge,
Python 3 and npx. The CI entry points are `scripts/validate.sh tla` and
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

* Claim abstracts `update.rs` require_explicit_approval, verify_manifest_signature
  and verify_artifact as trusted inputs. Two contenders for one release race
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
  of `update.rs` relaunch_application), then launched after observing issuance.
  A reboot at reserved is ambiguous even if Launch never ran. Recover reports
  manual recovery and never replays the token. Restore can observe the three
  saved items in any order. Connect requires fresh IPC. Only matching managed
  daemon, GUI and installed versions, the full snapshot and IPC allow done.
  Stale GUI requires manual recovery. These checks extend the current
  finish_activation and finish_startup_refresh boundaries.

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
