# Rust Test Timing Inventory

What each test that looked timing-sensitive needs, and how the suites behaved before any
of them was changed. This is a snapshot of `dc2d1530`, taken on 2027-01-01. For how to
write such tests, see [Timing in Rust tests](rust-test-timing.md).

## Inventory

[rust-test-timing-inventory.csv](rust-test-timing-inventory.csv) has one row for each of
the 737 tests that the
[audit](vtb://artifact/58c5f0e9-b4e7-4af0-9eb4-c3eff5308fd9) listed. The source path and
test name together are the key.

| Column | Meaning |
|---|---|
| `audit_line`, `line` | Line of the test in the audit and in `dc2d1530` |
| `suite` | Package and target to pass to `forge test -p` |
| `owner`, `related` | Ticket that handles the row, and another that touches it |
| `direct_signal` | Timing code in the test itself |
| `indirect_signal` | Timed helpers the test reaches, with the calls that lead there |
| `rejected_leads` | Helpers the audit matched by name that the test does not reach |
| `pattern`, `disposition`, `evidence` | What it is, what to do, and why |

| Disposition | Rows | What to do |
|---|---|---|
| `migrate` | 114 | Replace the wait or assertion named in `evidence` |
| `real-time-boundary` | 26 | Keep: it tests a real timeout, lock, device or service, or is a benchmark |
| `already-safe` | 376 | Nothing: it waits for events, polls within a limit or controls its clock |
| `false-positive` | 221 | Nothing: the signal is a timestamp, a setting or a wrong name match |

A row becomes `migrated`, with new evidence, once its ticket has fixed it. The counts here
stay those of the snapshot.

CI does not read this inventory. It checks the code against
[rust-test-timing-exceptions.toml](rust-test-timing-exceptions.toml); see
[Check new tests](rust-test-timing.md#check-new-tests).

All 737 tests still exist under the same name and path. Six moved to another line. The
audit gave 444 of them only because of a helper name; 244 of its 953 helper matches were
wrong, mostly other functions called `until`, `send` or `settle`.

| Owner | Scope | Migrate | Boundary | Safe | False positive |
|---|---|---|---|---|---|
| VTB-2796 | `a_step_short_of_memory_starts_once_when_it_fits` | 1 | | | |
| VTB-2797 | `an_unanswered_read_shows_nothing_and_stops_at_the_owner` | 1 | | | |
| VTB-2798 | `a_tip_is_never_older_than_its_request` | 1 | | | |
| VTB-2799 | `work_runs_in_discovered_checkouts` | 1 | | | |
| VTB-2800 | `the_watcher_follows_commits_edits_and_worktrees` | 1 | | | |
| VTB-2802 | Other daemon tests | 35 | 3 | 164 | 83 |
| VTB-2803 | Harness | 28 | 4 | 77 | 29 |
| VTB-2804 | Chat runtime | 36 | 3 | 28 | 6 |
| VTB-2805 | All other crates | 10 | 16 | 107 | 103 |

### Shared causes

Fix the helper once instead of each test that uses it.

| Helper | Tests to migrate | Problem | Signal to use |
|---|---|---|---|
| `tool_starts` in [worktree_delta/tests.rs](../crates/chat-runtime/src/worktree_delta/tests.rs) | 25 | Sleeps 100 ms for the baseline to be taken | The gate's `start_pending()` |
| `written` in [stories.rs](../crates/daemon/src/reviews/tests/stories.rs) | 15 | Returns before the write has started | The announced story update |
| `runtime_with_timeouts` in [codex/tests/mod.rs](../crates/harness/src/codex/tests/mod.rs) | 9 | 40 ms for each request to a real WebSocket, also those that must succeed | A short limit only for the request that must time out |
| `exchange` in [questions.rs](../crates/harness/src/codex/tests/questions.rs) | 5 | Sleeps 20 ms for the question to be pending | The pending question |
| `checked` in [prerequisites.rs](../crates/daemon/src/actors/project_supervisor/tests/prerequisites.rs) | 4 | Counts requests Sacrum received, not finished evaluations | The recorded evaluation |
| `exercise_cancellation` in [recovery.rs](../crates/daemon/src/actors/project_supervisor/tests/recovery.rs) | 3 | Sleeps 50 ms before it stops the actor | `drain()` on the actor, which handles queued messages before it stops |
| `assert_unknown_source_fails_with_provider_reason` in [claude/tests/runtime.rs](../crates/harness/src/claude/tests/runtime.rs) | 3 | Sleeps to choose which side acts first | A fixture that waits to be released |

### Harness result (VTB-2803)

The 138 harness rows are now 31 `migrated`, 4 `real-time-boundary`, 75 `already-safe` and 28
`false-positive`. Three rows were wrong in the snapshot:

- `a_process_that_stops_reading_…` read a file that its fixture had created but not yet
  written.
- `missing_steering_echo_…` spent 4 s of a 5 s limit in product timeouts.
- `generated_cache_schedules_…` needed a new file time for each write, and failed in every
  run on Linux 6.8. So did
  `tracks_work_resumption_and_completion_without_requiring_a_loaded_parent_page` in
  [child_sessions.rs](../crates/harness/src/codex/child_sessions.rs), which the audit does
  not list.

The library suite, first attempts without retries, on macOS with 18 CPUs and other builds
running. Each of three rounds ran four suites at once:

| | Before | After |
|---|---|---|
| Time of the 28 `migrate` tests, added up, median of 3 runs | 9.7 s | 1.0 s |
| Suites passed, 8 threads each | 11 of 12 | 12 of 12 |
| Suites passed, 16 threads each | 8 of 12 | 12 of 12 |
| Suites passed, 18 threads each | 10 of 12 | 12 of 12 |

`client_timeout_becomes_one_failed_terminal_outcome` caused six of the seven failures, and
`a_process_that_stops_reading_…` the other. On Linux 6.8 with 6 CPUs, two suites at once
passed at 6, 8 and 16 threads.

### Result for the other crates (VTB-2805)

The 236 rows of VTB-2805 are now 13 `migrated`, 15 `real-time-boundary`, 107 `already-safe`
and 101 `false-positive`. Three rows, all in `crates/local-backend`, were wrong in the
snapshot:

- `system_runner_bounds_captured_output` gave a real shell 2 s to finish.
- `health_polling_stops_after_success` needed its second probe to come within 1 s.
- `health_timeout_returns_bounded_service_logs` fakes all its I/O, so it needs no real time.

Two migrated tests could not fail for what they claim to check, and now can:

- `the_deadline_stops_every_phase_promptly` allowed 100 ms beyond the budget in debug
  builds, about as long as a whole diff takes. CPU time overshoots by less than 2 ms, so
  25 ms is enough.
- `racing_clients_share_one_scorer_…` checked only the process while a unit ran. A scorer
  that stops too early still waits for its model, so the test now checks the socket too.

First attempts without retries, on macOS with 18 CPUs and other builds running. In three
rounds for each thread count, up to four of the eight suites with migrated tests ran at once:

| | Before | After |
|---|---|---|
| Time of the 10 `migrate` tests, added up, median of 3 runs | 7.9 s | 5.8 s |
| Suites passed, 8 threads each | 96 of 96 | 96 of 96 |
| Suites passed, 16 threads each | 96 of 96 | 96 of 96 |
| Suites passed, 18 threads each | 94 of 96 | 96 of 96 |
| Each of the 10 tests 20 times, beside 54 busy loops | 185 of 200 | 200 of 200 |

`the_deadline_stops_every_phase_promptly` caused all 17 failures.

### Daemon result (VTB-2802)

The 285 rows of VTB-2802 are now 38 `migrated`, 3 `real-time-boundary`, 161 `already-safe` and
83 `false-positive`. VTB-2796 had already replaced `checked`, which settled three of them.
Three were `already-safe` in the snapshot:

- `cancellation_is_delivered_when_sacrum_reads_in_progress_…` and `marker_oracle_…` waited at
  most 10 s for a real 5 s timer.
- `merging_an_open_review_…` polled for what one look of the watcher decides.

The snapshot gave the wrong cause for `written`. The write has always begun when it is called.
But the story and its write are read one after the other, so a write that ends in between
shows as a review without a story. The status also changes before the story has taken in the
latest edits. With both gaps widened by a sleep in the product, four of the story tests
failed before the change and none after it. The product still has the first gap.

`a_workspace_keeps_its_base_and_its_work` failed once in 17 runs, and can again. It waits for
nothing that depends on load: it prepares two tasks at once, and the product locks each task,
not the repository. Git creates `.git/worktrees/<name>/commondir` empty and then fills it, and
a Git command for the other task that reads it in between ends with "failed to read …
commondir". The fix belongs in `workspaces.rs`, not in the test.

First attempts without retries, on macOS with 18 CPUs and other builds running:

| | Before | After |
|---|---|---|
| Time of the 38 tests beside 40 busy loops, ten at a time, added up, median of 5 runs | 56.4 s | 39.6 s |
| Of these, the story property test, which runs Git | 12.3 s | 12.1 s |
| Passed in those runs | 190 of 190 | 190 of 190 |
| Suites passed, 8, 16 and 18 threads each | 48 of 48 | 48 of 48 |

Each thread count ran eight suites twice, four at a time. Load alone reproduced no failure
here, so the numbers show speed, and that nothing broke. The evidence for reliability is the
forced order above and the signals named in each row.

### Chat runtime result (VTB-2804)

The 73 chat runtime rows are now 36 `migrated`, 3 `real-time-boundary`, 28 `already-safe`
and 6 `false-positive`.

- macOS can merge file notifications, or send them late or never. The tests of the recorder
  and the watch now report changes themselves. Only
  `native_writes_rename_and_delete_invalidate_but_ignored_paths_do_not` and
  `an_idle_edit_on_disk_reaches_the_recorder` need the system to report one, and repeat the
  edit until it does.
- The recorder tells tests what it is doing (`Phase` in
  [recorder.rs](../crates/chat-runtime/src/worktree_delta/recorder.rs)). Tests start the
  next tool, stop the recorder or fill its queue at each of these moments.

Failures under load that were not in the audit:

- `write_reduction_model_…` and `applying_the_recorded_patch_…` failed Hegel's check that ten
  cases take less than 30 s. Twelve properties that use the disk or Git take 6 to 11 s
  under load, and all others less than 1.5 s. None of the twelve has that check any more.
  They still run every case.
- `local_file_resolution_requires_a_canonical_file_under_the_project_root` used one file name
  in the shared temporary directory, so two suites at once removed each other's file.

First attempts without retries, on macOS with 18 CPUs and other builds running. Four suites ran at once:

| | Before | After |
|---|---|---|
| Time of the 36 `migrate` tests, added up, median of 3 runs | 35.5 s | 19.4 s |
| Library suites passed, 8 threads each | 0 of 12 | 4 of 4 |
| Library suites passed, 16 threads each | 0 of 12 | 4 of 4 |
| Library suites passed, 18 threads each | 0 of 12 | 8 of 8 |
| Only the migrated library tests and their modules, 8, 16 and 18 threads | 3 of 36 | 36 of 36 |

The two integration suites with migrated tests passed every time, before and after.

### Related tickets

| Ticket | Relation |
|---|---|
| VTB-2215 | Three rows here. It also names `incoming_and_outgoing_calls_agree` in `crates/syntax/tests/intelligence_props.rs`, which the audit does not list. Keep that one there |
| VTB-2572 | The review story tests, fixed here with `written`. What remains there is the exclusion of these tests in `scripts/stress-exec-busy.py` |
| VTB-2577 | Already fixed by `7e5ef470`; its row is `already-safe` |
| VTB-2494 | Drop order of a daemon fixture in the acceptance crate. No row here |
| VTB-2040, 2231, 2431, 2530, 2668 | TypeScript tests, outside this inventory |

### How the rows were decided

A script parsed each test and followed its calls to timed helpers within the crate's test
code. Every directly timed test and every timed helper was then classified by hand.

- Calls were matched by name and module, not by the compiler. A call made through a trait,
  a macro or a closure can be missing.
- `already-safe` means that no result depends on timing. It is not a stress result.
- Only the audit's tests are covered. It can have missed others, as VTB-2215 shows.
- Lines and counts are those of `dc2d1530`. Use the test name to find a row later.

## First-attempt baseline

These runs had no retries. Compare them with first attempts only.

**Local**, `dc2d1530`, macOS with 18 CPUs, default threads, other builds running (load 5
to 37): 3306 passed, 1 failed, 23 ignored in 7 min 54 s after a 1 min 52 s build.

```bash
forge test --locked --no-fail-fast --workspace --exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance
```

`native_writes_rename_and_delete_invalidate_but_ignored_paths_do_not` in the chat runtime
failed at `worktree_watch.rs:289` with `Elapsed`. It expects one notification for each
operation, but the system can merge native events or send extra ones. That cause comes
from reading the code; it was not reproduced. VTB-2804 owns the row.

The library tests of `daemon-acceptance` and `gui-acceptance` ran separately: 17 and 8
passed. Of the audited tests, 708 ran locally. 15 are ignored by default, and
14 need Docker or Linux.

**CI**, "Rust coverage" with 8 test threads. A run stops at the first package target that
fails, so it says nothing about later ones.

| Job | Commit | Attempt | Failed test |
|---|---|---|---|
| 164381418879 | `0d747650` | 1 | `a_step_short_of_memory_starts_once_when_it_fits` |
| 164381422866 | `24f1e8f3` | 1 | `a_step_short_of_memory_starts_once_when_it_fits` |
| 164383936762 | `7a2667ca` | 1 | `an_unanswered_read_shows_nothing_and_stops_at_the_owner` |
| 164358336285 | `9644f0f9` | 1 | `work_runs_in_discovered_checkouts` |
| 164365113840 | `9644f0f9` | 2 | `a_tip_is_never_older_than_its_request` |

The last one is a second attempt. It shows a failure, not a first-attempt rate.
