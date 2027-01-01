# Timing in Rust Tests

How to wait, cancel, control time and clean up in a Rust test. The
[timing inventory](rust-test-timing-inventory.md) says which existing tests still need
this, and who owns them.

[`timing_patterns.rs`](../crates/harness/tests/timing_patterns.rs) runs every pattern
below. Copy what you need into your suite. The repository has several small `until`
helpers on purpose: each waits on another kind of state, and one shared helper would
only hide what a test waits for.

```bash
forge test -p vertebrae-harness --test timing_patterns
```

## Wait for an event, within a limit

Wait for the state the test needs, not for time to pass. Put a generous limit around
the wait. It only ends a test that hangs, so no assertion may depend on its length.
When it expires, say what was awaited and what was last seen.

- State in the same process: `watch::Receiver::wait_for`. It also sees a state that was
  reached before the wait began.
- `Notify`: create and `enable()` the `notified()` future before checking the state, as
  `until` in [background.rs](../crates/harness/src/codex/tests/background.rs) does.
- Messages sent to an actor: send one more that only answers. Its answer shows that the
  earlier ones were handled, as `handled` in the daemon's
  [support.rs](../crates/daemon/src/actors/project_supervisor/tests/support.rs) does. Work
  the actor started elsewhere may still run.
- State in another process, such as a file or a log: poll it within a limit, and report
  the last value.

Check that the signal means what the test needs. "The request arrived" does not mean
"its result was handled", and "nothing is being written" is also true before the write
begins.

## Cancel at a known moment

Bring the work to the moment with a signal, cancel, join the task, then check the
result. Cover cancellation before the work runs, while it waits and as it finishes.
When two outcomes are right for the last one, accept both and check what must hold in
either. `stopping_a_request_…` in
[parts/tests.rs](../crates/review-engine/src/review_story/parts/tests.rs) stops a run
once the expected number of requests is in flight.

## React to file changes

The system can merge file notifications, or send them late or never. Tell the code under
test which files changed, as `Reports` in
[worktree_delta/tests.rs](../crates/chat-runtime/src/worktree_delta/tests.rs) does. Give
the real notifications a test of their own that repeats the edit until one arrives.

## Control time

Use `#[tokio::test(start_paused = true)]` when the rule under test is about time. Tokio
then moves the clock only when every task waits, so a test can compare elapsed time
exactly.

- Moving the clock does not show that a task ran. Wait for its result.
- A paused clock jumps past a timeout as soon as the runtime is idle. Real I/O, child
  processes and blocking threads do not count as work, so do not wait for them on a
  paused clock. `give_up_after_deadline` in
  [registration.rs](../crates/daemon/src/registration.rs) pauses
  only once the real part has stalled.
- A timeout on a paused clock is no protection against a hang. Where one is possible, use
  a limit on the wall clock too, as
  [deadlines.rs](../crates/harness/src/claude/tests/deadlines.rs) does.
- To end a limit in a test with real I/O, first wait until the other side has what it will
  not answer. Then call `pass` in
  [test_support.rs](../crates/harness/src/test_support.rs), which pauses the clock only
  while it moves.
- `tokio::time::timeout` cannot interrupt blocking code. Use `recv_timeout` or a
  similar bounded call there.
- To limit how much work code may do, measure the CPU time of its thread, as `cpu_time` in
  [syntax/tests/support](../crates/syntax/tests/support/mod.rs) does. Wall time also
  counts the time spent waiting for a CPU. CPU time still depends on how fast the CPU is,
  so leave room, and it misses work on other threads.

## End every process

Start a child in its own process group, and give the group an owner that kills it on
drop. Then a failed assertion cleans up as well. `kill_on_drop` alone ends only the
child, not what it started.

- On success, end the group with `reap_process_tree` and check its outcome.
- Show that all are gone by reading the output pipe to its end: every process that
  inherited it holds it open. This needs no process ID, marker file or sleep. It does not
  work for a process that closes or redirects its output.
- When the code under test owns the output pipe, let the fixture hold a named pipe open
  instead, as `Lifeline` in the same `test_support.rs` does.
- When the code under test kills and reaps the one process it started, take its process ID
  from the `Child` and check that it is gone. The fixture then need not report anything
  before the kill.
- Do not let fixtures inherit the test's stdout or stderr. One leaked process then keeps
  a pipe such as `forge test 2>&1 | tail` open until it exits.

## Change a file twice

Linux before 6.13 stamps files from a clock that ticks every few milliseconds. Two quick
writes of equal length then look like one to code that compares size and time. Set the time
yourself, as `rewrite` in `test_support.rs` does.

## Move a Git ref while it is read

Git lists loose refs by reading a directory. On btrfs, a listing can miss a ref that
`git update-ref` or a push replaces at that moment, and a fetch then fails with "couldn't
find remote ref". Create a remote that changes during a fetch with
`git init --bare --ref-format=reftable`, as
[integration_branch.rs](../crates/daemon/tests/integration_branch.rs) does. Do not retry
the fetch.

## Properties that use the disk

Hegel fails a property whose first ten cases take more than 30 s. For cases that write files
or run Git, that measures the machine. Give those
`suppress_health_check = [HealthCheck::TooSlow]`, and keep the number of cases low enough.

## When a test is slow or flaky

Do not add a sleep, a retry, a longer limit, a skip or serial execution. Find which
signal is missing. A longer limit is right only when it is a watchdog and the machine is
merely slow.

## Check new tests

CI runs this check with the other Rust checks. It needs Python 3.11 and takes a few seconds:

```bash
python3 scripts/check-test-timing.py
```

It reads the integration tests, and the modules and functions that only tests compile. It
refuses two things:

- A wait for time to pass: `sleep`, `sleep_until`, `park_timeout` or `interval`.
- An assertion, or an `if` that panics, about how long real time took.

It allows these without an entry:

| Allowed | How it is recognized |
|---|---|
| Bounded poll | The innermost loop around the sleep can end for a reason other than time. It also compares a clock, counts its turns or runs under `timeout` |
| Watchdog | `timeout`, `recv_timeout` and the like, or a clock compared on each turn of such a loop |
| Controlled time | Tokio's clock in a function that is `start_paused` or has called `time::pause()` |
| Fixture data and CPU time | Timestamps, text in strings and comments, clock readings in an assertion's message, and `cpu_time` |

Any other use needs an entry in
[rust-test-timing-exceptions.toml](rust-test-timing-exceptions.toml), which names the file,
the function and the exact code, and gives a `kind` and a `reason`. Add one only if the test
is about a real boundary, such as an OS lock, a file notification or a product timeout, or
if the check cannot see what bounds the wait. The reason must say why load cannot fail the
test. Set `count` if a function has the same code more than once. Changed code needs a new
look at its entry, and an entry without its code fails the check, so the list cannot go
stale.

The check reads text, not types. Review still has to find these:

- A `timeout` or `recv_timeout` that stands for a delay, or is too short for a loaded machine.
- A `sleep` in a shell or Python fixture.
- Elapsed time that a helper returns to the test.
- Helpers in `src` that are not behind `cfg(test)`, such as the mocks of the acceptance crates.
