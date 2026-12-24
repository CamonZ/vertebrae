# Conversation ownership and successful root delivery

The daemon's chat runtime owns the SQLite ledger. Both cold and prewarmed
sessions use the manager's wrapped event sink. Adoption binds that sink once
to the actor epoch before releasing held events. A fresh backend ID is not
evidence that the previous actor died. A replacement must wait for an idle
actor to close, and a competing open during delivery returns SessionExists.
The reservation survives removal from the backend routing table until the
actor stops writing. The GUI can reconnect to the live actor.

## Reproduce from the repository root

- `forge test -p vertebrae-chat-runtime` exercises the manager, SQLite,
  generated lifecycle schedules, and the existing coordinator and permission contracts.
- `forge test -p gui --test daemon_uds_cutover` exercises desktop commands
  over UDS with controlled harnesses, including Claude standby adoption.
- `python3 scripts/check-lean.py turn-delivery` regenerates the Rust extraction,
  checks the proofs and audits their axioms with Check.lean.
- `scripts/validate.sh tla` checks the queue and lifecycle models, including
  temporal progress. The lifecycle driver runs everystate 0.4.13 with a
  90-second limit per configuration. It saves results and counterexamples in
  `target/verification/lifecycle/`. CI uploads the JSON files.
- `scripts/validate.sh tla-conform` generates cold, adopted and interrupted
  JSONL traces in `target/verification/traces/` and checks each with
  `everystate conform` at zero hidden steps. A mismatch fails the command.

## Proof boundary

The Lean lemmas quantify over extracted Rust status and epoch decisions.
Recovery preserves Completed. A live epoch prevents recovery. Two epochs
authorized against one reservation must be equal, and a stale epoch fails
the mutation guard. The axiom allowlist is propext, Classical.choice and
Quot.sound. The proofs assume a single daemon manager for the database,
serialized admission under its registry lock, distinct epochs without u64
wraparound, and no transfer until the previous actor has stopped mutating
the ledger. They assume atomic SQLite transactions and correct conversion
between stored and core status. Tokio scheduling, process supervision and
SQLite are outside the extraction.

## Model and implementation correspondence

Lifecycle.tla complements TurnDelivery.tla. It bounds exploration to one
conversation, two backend IDs, one competing open, two FIFO requests, one
crash and one recovery. The initial states cover cold creation and adoption.
Request two is waiting when the first terminal arrives. The commit of the
first attempt and durable dispatch intent for the successor share a SQLite
transaction. Dispatch in this model counts the subsequent harness write.
A crash between that transaction and the next write still pauses the
successor because its dispatch intent is already durable.

The command queue is abstracted as available or saturated. The lifecycle
lane reserves three entries for one start, one terminal and one exit. The
model tracks only the successful terminal slot. The synchronous route
coalesces duplicate starts and terminals and rejects retired IDs. Claude
binds its generated turn ID before submission. A root error without a turn
ID denotes session failure. The harness must use distinct turn IDs within
a session and eventually release its previous flight slot.

Weak fairness of Progress suffices because only one of routing, mailbox
delivery, processing and commit is enabled at each pending phase. The
Durable property starts at successful root emission and permits interruption
only when the daemon stops. Storage must succeed. Recovery of a dispatched
request without confirmation pauses it as uncertain. The interrupted trace
simulates loss of the actor by closing it without a terminal and reopening
the persisted conversation. It does not kill a live provider process.

The Rust test uses a current-thread runtime to fill all 64 command slots
and attempt a second open between mailbox delivery and actor processing.
The trace records actual routing and processing observations, checks the
request's committed SQLite status, and counts harness sends independently
of desktop events. The fixture maps one and two to backend numbers 1 and
2 and r1 and r2 to attempt numbers 1 and 2. Raw IDs and epochs accompany
the observations. The model checks the projected state and action order.
A finite trace cannot establish liveness.

| Fault | Independent change | Required failure |
| --- | --- | --- |
| 1 | Skip routing after adoption | EquivalentRouting |
| 2 | Lose terminal when commands saturate | NoSilentLoss |
| 3 | Admit both backends | ExclusiveOwner |
| 4 | Erase completed history on recovery | CompletedStable |
| 5 | Retry an ambiguous dispatch | AtMostOnce |
| 6 | Stall the actor after mailbox delivery | Durable |

The driver requires invariant exit 12 or liveness exit 13 as appropriate,
the matching status and property name, and a nonempty trace. Parse errors,
timeouts and unexpected successes fail validation.
