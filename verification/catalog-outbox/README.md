# Offline review delivery and recovery

How one daemon delivers the chats, review threads and discussions it queued
offline, and recovers what Sacrum holds. Run from the repository root with
Forge, Python 3 and npx:

```sh
python3 verification/catalog-outbox/check.py            # model, controls, committed traces
python3 verification/catalog-outbox/check.py --conform  # record production runs and check them
```

`scripts/validate.sh tla` and `tla-conform` run these in CI, with everystate 0.4.13.

## Actions

| Action | Production |
| --- | --- |
| Edit | `enqueue_entity` saves the edit. Online, `deliver_catalog` sends it under the same lock |
| Recover | `exchange`: read, offer refused writes again, deliver. Runs after a reconnect or a client's request |
| Background | `CatalogSyncEngine::sync_scope`: read and deliver without the lock, every 15 seconds |
| Read, Event | `fetch_snapshot` and realtime events, both through `merge_entry` and `discard_children` |
| Skip | An entry in `pending_order` that `blocked` holds back, or that needs no write any more |
| Check | `is_current` in `deliver_entries` |
| Write | `putChatCatalog` or `putReviewThread`, as Sacrum's `ChatCatalog` and `ReviewThreads` answer it |
| Receive | `apply_outcome` |
| Finish | The locked pass saves. The background pass saves only if the catalog did not change meanwhile |
| Cut, Crash | The link drops, or the daemon dies, at any point of a pass |
| Delete | Another daemon deletes a chat, and Sacrum deletes the rows under it |
| LoseCache | The peer restarts without its catalog and a client asks it to recover |

## Properties

- `NothingLost`: every edit is still queued, or in Sacrum, or its chat was deleted. An acknowledged edit is no longer queued, so it must be in Sacrum.
- `ParentsFirst`: Sacrum never holds a thread before its chat, or a discussion before both. The model's Sacrum does not enforce this.
- `AppliedOnce`: lost replies and repeated passes apply an edit once.
- `RefusedIsKept`, `DeadStaysDead`: a refused edit is kept, and a deletion is final.
- `Delivered`: everything that does not depend on a refused record is delivered for good.
- `Recovered`: the peer ends up with the rows that Sacrum holds.

The last two assume that the link comes back after each cut, that cuts, crashes
and edits are finite, that a started pass takes its next step, and that requested
recoveries and background passes keep running. The control without fairness shows
that `Delivered` needs this.

## Bounds

| Check | Entities | Bounds |
| --- | --- | --- |
| refusal | chat, two threads and their discussions, one thread refused, second project | 1 edit each, 1 cut |
| two projects | chat and two threads, one refused; chat and thread in the second project | 1 edit, 1 cut, 1 crash |
| repeated edits | chat and two threads, the first edit of one refused | 2 edits, 1 cut, 1 crash |
| deletion and cache loss | known chat, thread, discussion | 1 edit, 1 cut, 1 cache loss |
| deletion and repeated edits | known chat, thread | 2 edits, 2 cuts, 1 cache loss |

Each negative control turns off one guard and must violate the named property.

## Conformance

`crates/chat-runtime/src/account_catalog/outbox_conformance.rs` runs the
production passes against a fake Sacrum: a backlog with a fault at every
request, an edit during every request of a background pass, a lost cache, and
random schedules. It asserts the promises itself, and `--conform` checks every
recorded run against the model.

`traces/two-daemon-*.jsonl` come from two real daemons and a real Sacrum in
`review_sync.feature`. The scenarios fail when a new recording differs from the
committed one. The relay does not see everything, so these leave some steps out.
The one that loses a reply covers the first project only.

`violations/` holds traces that must be rejected:

| Trace | Source |
| --- | --- |
| stale-edit-overwrites | Production before the `is_current` check, described below |
| child-before-refused-parent | Production without the check in `blocked` |
| refusal-stops-pass | Production with a refusal treated like a lost link |
| lost-reply-drops-edit | Production that clears an edit when no reply arrives |
| two-daemon-discussion-first | The committed refusal trace with two writes swapped by hand |

They are cut after the rejected line and leave out entities that play no part.

## The defect this found

A background pass works on a copy of the catalog without the lock. If the user
edited an entry again and that edit was delivered meanwhile, the pass read the
new row, took its revision, and wrote the older edit over it. Sacrum accepted,
and the acknowledged edit was lost. `deliver_entries` now checks that the saved
catalog is unchanged after it learned the revision and before each write. An
edit after the check moves Sacrum past that revision, so the write conflicts.

## Outside the model

- Edits by several daemons to the same live row, chat moves between projects, local deletions, legacy imports and dependency cycles. Tests in `account_catalog` cover them.
- Order between entries that do not depend on each other. `ordering_matches_an_exhaustive_small_graph_oracle` checks it.
- A crash combined with cache loss. A restarted daemon recovers only on a later reconnect or request.
- The 8 second limit on a background pass, and its single save for all projects. The model saves per project.
- Payload contents and which error codes count as refusals.
