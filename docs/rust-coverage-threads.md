# Rust Coverage Thread Counts

How long the "Rust coverage" job takes on `homelab` with `RUST_TEST_THREADS` at 8, at 16 and
unset, and what fails. Measured on 2027-01-01 at `7cb95043`. CI still uses 8; changing it is
separate work.

## Recommendation

**Keep 8.** No setting was measurably faster, and none was free of failures:

- Under the same load, the three settings differ by less than the load itself changes them.
- One test failed at every setting, and nothing else failed at any. It misses a signal; the
  thread count is not the cause. [Fix it](#the-failing-test) before changing the setting.

These points are **inconclusive**:

- Whether one setting is more reliable. In full runs the test failed only at 8, in 4 of 9. In
  the stress runs it failed only at 16 and unset, in 6 of 30.
- Whether unset is slightly faster. It had the shortest tests in all three matched rounds, by 3
  to 15 s over 16. Three rounds cannot tell that from noise.

## Results

Every run is a first attempt. [rust-coverage-threads.csv](rust-coverage-threads.csv) has the
start, end and phases of each. All 27 full runs selected the same 3,333 tests, of which 15 are
ignored, and covered 87.07% or 87.08% of lines. The gate is 75%.

| Runs | Threads | Passed | Build, s | Tests, s | Report, s |
|---|---|---|---|---|---|
| One at a time | 8 | 3 of 3 | 48, **61**, 70 | 306, **323**, 343 | 58, **58**, 61 |
| | 16 | 3 of 3 | 48, **49**, 51 | 321, **352**, 356 | 64, **69**, 95 |
| | unset | 3 of 3 | 49, **52**, 71 | 305, **357**, 397 | 57, **58**, 67 |
| Three at once, one of each setting | 8 | 1 of 3 | 100, **116**, 120 | 370, **496**, 521 | 61, **75**, 82 |
| | 16 | 3 of 3 | 100, **108**, 116 | 360, **416**, 494 | 63, **72**, 85 |
| | unset | 3 of 3 | 98, **113**, 120 | 346, **413**, 488 | 65, **70**, 85 |
| Three at once, all the same setting | 8 | 1 of 3 | 113, **116**, 116 | 391, **411**, 417 | 80, **80**, 80 |
| | 16 | 3 of 3 | 139, **144**, 144 | 369, **371**, 381 | 62, **63**, 64 |
| | unset | 3 of 3 | 117, **164**, 176 | 536, **555**, 621 | 75, **77**, 80 |

Each cell lists all three runs in order of size, with the median in bold.

**Compare settings only in the second group.** Its runs share one machine at one time. Other
projects' jobs also run on this machine and used between 0.2 and 11 of its 24 CPUs, which the
`other_cpus` column shows. In the third group they used 5 CPUs during the runs at 8, 2 at 16
and 11 at unset, so that group shows only that overlapping runs work.

In the second group, 8 looks slower because the failing test waits 20 s for its signal, and
Hegel then repeats it. Without the chat runtime library tests, the rounds are about even:

| Tests without `vertebrae_chat_runtime`, s | 8 | 16 | unset | Other CPUs |
|---|---|---|---|---|
| Round 1 | 338 | 329 | 315 | 0.4 |
| Round 2 | 366 | 370 | 365 | 5.5 |
| Round 3 | 441 | 444 | 444 | 8.6 |

The tests used only 2 to 4.3 CPUs on average at any setting. Test executables run one after
another, and none ends before its longest test, so more threads help little.

### In CI

The 29 coverage jobs that passed at 8 threads on 2027-01-01, before 15:25 UTC, on many
revisions. Queue time is `started_at - created_at` of each attempt in the jobs API.

| Phase, s | Shortest | Median | Longest |
|---|---|---|---|
| Queue | 11 | 19 | 303 |
| Restore | 1 | 7 | 20 |
| Build | 52 | 81 | 135 |
| Tests | 241 | 381 | 848 |
| Report | 55 | 72 | 131 |

Of 31 first attempts that reached the tests at 8 threads, 23 passed. All 12 since 12:43 UTC
did. The only two with the setting unset failed, on tests that have been fixed since, so CI
cannot compare the settings either.

## Stress run

The tests that had failed in CI, and the migrated ones that depend most on Linux, ran 15 times
at each setting with coverage instrumentation, the three settings side by side.

| Tests | 8 | 16 | unset |
|---|---|---|---|
| Daemon: `prerequisites::`, `reviews::tests::edits`, `reviews::tests::watching`, `script_worker::` | 15 | 15 | 15 |
| Daemon: `workspace_reads`, `project_locations`, `integration_branch`, `workspaces`, each | 15 | 15 | 15 |
| Harness: `codex::`, `claude::tests::deadlines`, `replay::cache` | 15 | 15 | 15 |
| Syntax: `semantic_budget`, `activity`, each | 15 | 15 | 15 |
| Chat runtime: `worktree_watch`, `worktree_delta` | 15 | **12** | **12** |

Numbers are passes out of 15. This settles what earlier tickets left to check on Linux:

- `NotFetched` did not return in `integration_branch`, in 45 stress runs and 27 full runs. The
  working directory is on btrfs, and `/tmp` is an overlay on the same disk.
- The CPU time limits in `semantic_budget` and `activity` hold with instrumentation.
- The races in `workspaces.rs` (VTB-2830) and `stories.rs` (VTB-2828) did not show. That does
  not prove that they are gone.

## The failing test

`each_tool_is_attributed_exactly_the_file_it_wrote` in
[recorder_attribution.rs](../crates/chat-runtime/src/worktree_delta/tests/recorder_attribution.rs)
caused all 12 failures: 4 in full runs, 2 in pilot runs and 6 under stress. Hegel prints only this:

```text
note: unconfirmed failure: failed 0 of 10 replays after the observed failure — a rare failure, or the environment changed between executions
```

A copy of the test that logs its state gave the cause:

```text
TIMEOUT not refreshing: Waiting { watching: true }
MISSED after 5s: reads before=3 now=4
```

For `Meanwhile::Refreshing`, the test waits until the recorder's phase is `Refreshing`. The
phase is in a `watch` channel, which keeps only the latest value. If the recorder reads the
worktree and returns to `Waiting` before the test looks, the test waits 20 s for a phase that
is over. The count of reads had gone from 3 to 4, so the recorder did its work.

The fix belongs in the test: note `checkpoints` before the report, then wait until the phase is
`Refreshing` or the count has grown. A longer limit or a retry would only hide it. This was not
changed here, so that all runs measure one revision.

## Method

Three pods on the machine of the `homelab` runners (Ryzen 9 7900X, 24 CPUs, 30 GiB) used the image and the CPU and
memory requests of the CI runner, and the tool versions of `ci.yml`. They differ from CI in
these ways:

- They ran outside the GitHub queue and restored no cache. Each kept one filled by a first
  build. Every run then started without a target directory and took 332 Rust units from the
  Forge store, compiled 245 and found every native object in ccache. CI does about the same.
- Each pod was limited to 12 GiB of memory, to protect the other jobs. Linux killed nothing.
- `scripts/validate.sh rust-coverage` ran with `--no-fail-fast`, and wrote its report after a
  failure too. Otherwise a failure hides every later test.
- A small parent process collected orphaned processes, as the shell in a CI runner does.

The first two runs, at 8 threads, still stopped at the first failure. They are in the CSV as
pilots, and not in the tables of results. Single runs took the settings in the order 8, 16,
unset; 16, unset, 8; unset, 8, 16. The matched rounds moved each setting to another pod.

To split logs into phases, count tests and compare their selection:

```bash
gh api repos/CamonZ/vertebrae/actions/jobs/<job-id>/logs > <job-id>.txt
python3 scripts/rust-coverage-times.py <job-id>.txt
```

It also reads the output of `scripts/validate.sh rust-coverage` if each line starts with a UTC
timestamp. Print one more line when the command ends. It checks the gate after its last output,
which took 27 to 43 s here, and the report phase of such a log ends at the last line.
