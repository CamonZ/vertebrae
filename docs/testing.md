# Testing

## Validation entrypoint

Use the repository entrypoint for the authoritative completion checks:

```bash
scripts/validate.sh rust  # focused Rust iteration
scripts/validate.sh gui   # focused GUI iteration
scripts/validate.sh lean  # all four Lean proofs
scripts/validate.sh tla   # TLA+ models, negative controls and GUI chat traces
scripts/validate.sh formal # both formal checks
scripts/validate.sh       # full completion profile
```

CI runs `scripts/validate.sh rust-checks`, `scripts/validate.sh rust-coverage`,
and `scripts/validate.sh tla-conform` in parallel. The checks job uses a digest-pinned Linux GUI runner for its Tauri
system dependencies. It restores Cargo downloads and Forge's Rust and native
object stores. It reuses compatible entries across lockfile changes and saves
updated caches on `master`. The job summary records the restored key and store
statistics. Compare the restore and Rust-check step durations together when
evaluating the cache. GUI library tests and Clippy use the selected Rust
driver for compilation. Formatting runs through the selected driver and its
rustfmt component. Coverage runs the tests with Forge's LLVM backend into an isolated `target/llvm-cov`
directory (`CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`),
purging stale `.profraw`/`.profdata` files and test/binary executables before each run
while preserving compiled dependencies and falling back to a disposable temp
directory if another local coverage run holds the lock. CI caches Cargo
downloads, instrumented Rust units in the Forge store (pruned at 7 days on
`master`), and native objects with `ccache` (`CCACHE_NOHASHDIR=1`,
`CCACHE_BASEDIR=$GITHUB_WORKSPACE`). cargo-llvm-cov supplies the instrumentation
flags and generates the report. It keeps the workspace-wide 75% line threshold.
Rust trace conformance (`TLA+ trace conformance`) runs independently on Ubuntu
24.04 with Forge and its own Cargo and Forge object caches without waiting for
coverage completion. All three jobs must pass `Check & Test`. The local `rust`,
`tla-conform`, `formal`, and `full` profiles remain unchanged.

When the Rust checks or coverage step fails because Linux would not run a file
still open for writing (`spawn ETXTBSY` or `Text file busy (os error 26)`),
[summarize-exec-busy.py](../scripts/summarize-exec-busy.py) adds the failing
tests and a job link to the job summary. It prints no log text, retries nothing,
and leaves the exit code alone. To check a saved log, run
`python3 scripts/summarize-exec-busy.py job.log`; first remove the timestamps
GitHub puts on each line of a downloaded log.

The script resolves paths from the repository root, fails on the first failed
profile command, and does not run acceptance tests or mutate the local Sacrum
database. GUI prerequisites are installed with `bun install --frozen-lockfile` in `crates/gui`. GitHub
acceptance producers build with Forge and use Bun for the GUI runtime dependencies.
Acceptance suites remain Docker-only and are intentionally outside these
profiles.

## Rust Tests

Building the code-scoring runtime crate (`vertebrae-code-scoring-runtime`, the `vtb-scorer` binary and the only crate that links llama.cpp; `vertebrae-code-scoring`, `vertebrae-scorer`, `vertebrae-worktree-changes` and the GUI do not), including staging the GUI sidecars, requires CMake, a C++ compiler, and libclang for bindgen. On macOS, install CMake alongside the Xcode command line tools. Debian and Ubuntu builders use `cmake` and `libclang-dev` alongside the existing build toolchain.

### Guideline enforcement

The workspace's focused Clippy policy and its limits are documented in
[Rust guideline enforcement](rust-guideline-enforcement.md). Every member opts
into the shared lint table. CI denies warnings and checks policy fixtures:

```bash
forge clippy --locked --workspace --exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance -- -D warnings
python3 scripts/check-rust-guidelines.py
python3 scripts/check-direct-proptest.py
python3 scripts/check-test-timing.py
```

The fixture script requires Python 3.11+ and cached `tracing` dependencies from
the preceding Clippy build; its temporary Cargo project runs offline. The Rust
checks compile the GUI without bundling sidecars. Acceptance and release
workflows build and stage the sidecars for their bundles.

### Unit and Integration Tests

```bash
# Run all workspace tests (excludes acceptance test crates)
forge test --quiet --workspace --exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance

# Run tests with output visible
forge test --workspace --exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance -- --nocapture

# Run tests for a specific crate
forge test --quiet -p vertebrae-core
forge test --quiet -p vertebrae-cli
```

### Waiting, time and cleanup

[Timing in Rust tests](rust-test-timing.md) shows how to wait for events, cancel work,
control Tokio time and end processes. The
[timing inventory](rust-test-timing-inventory.md) lists the tests that still depend on
timing, and who owns them. `scripts/check-test-timing.py` refuses new sleeps and
wall-clock assertions in tests; [Check new tests](rust-test-timing.md#check-new-tests)
says what it allows and how to record an exception.

### Executable fixtures

Linux refuses to execute a file that any process has open for writing
(`ETXTBSY`, "Text file busy", OS error 26). Tests hit this in two ways:

- **Inherited write handles.** Test threads share one process. When one test
  forks a child, that child holds every handle open at that moment until it
  execs, including the write handle of a script another test is creating.
  Closing the handle first, syncing, or renaming the file does not help.
- **Shared installs.** One process runs a tool while another is still installing
  it at the same path. Install it once, before the tests, and publish it with an
  atomic rename, as [install-everystate.sh](../scripts/install-everystate.sh) does.

Never write a file in a Rust test and then execute it. Use `fake_executable` from
the dev-only crate [`vertebrae-test-executables`](../crates/test-executables/src/lib.rs).
It links a checked-in launcher that only reads the script the test wrote.
Passing a script to an interpreter as an argument (`bash script.sh`) is also safe.

These are the places where Rust tests create an executable or depend on an
installed one:

| Tests | What is launched | Safeguard |
|---|---|---|
| GitHub auth, Claude (parity, runtime, settings, deadlines), Codex (models, launcher), model picker, code-scoring client, daemon (startup, reviews, `vtb::cmd`, `vtb::code`), installer version query, chat runtime Claude capabilities, GUI enrollment | A script the test wrote | `fake_executable` |
| `spawn_retries_while_a_fixture_is_open_for_writing` in the harness | A script held open for writing on purpose | The production launch retry it tests |
| Chat runtime trace conformance | Shared `everystate` install | CI installs it before the tests. Only the turn delivery tests install it when missing; the others skip, but fail on any other launch error |
| Daemon hook script in `settings_synthesis` | `bash` with the script as an argument | The script is only read |
| Daemon, CLI and acceptance tests | Binaries Cargo built, or the running test binary | Built before the tests start and never written by them |
| Daemon enrollment, project locations and workspace reads | `vtb-daemon` for a home of its own | `installed_daemon` in `crates/daemon/tests/support` launches the built binary on Linux. It copies it only on macOS, which has no such check |
| ACP launch resolution, Docker CLI lookup, installer staging and PATH lookup, worktree changes | Nothing; the tests only inspect the file | None needed |

[SpawnBusy.tla](../crates/daemon/model/SpawnBusy.tla) models three tests that fork
and launch daemons in one process. `scripts/check-spawn-busy-tla.sh`, part of the
tla profile, checks that launching the built binary is never refused, and that
launching a copy the test wrote is. On Linux `core_starts.rs` in the daemon tests
starts at least 160 daemons from eight threads and checks which file each one runs
and that none is left behind.

[AccountSwitch.tla](../crates/daemon/model/AccountSwitch.tla) models three callers of
`scripts/worktree-daemon.py` that register a checkout with two accounts, start its
daemon and stop it, with up to three registrations. `scripts/check-account-switch-tla.sh`,
part of the tla profile, checks that a checkout never runs two daemons, and that
once every caller is done no running daemon uses a replaced account. Its negative
controls ensure the daemon instead of restarting it, and restart without waiting for
the old one to exit. A daemon that hangs while stopping is modelled as stopping, not as
taking runs. `worktree_account_switch.rs` in the daemon tests checks the same two
properties on real daemons, over generated account histories.

[ProjectCheckout.tla](../crates/daemon/model/ProjectCheckout.tla) models one project
actor with two checkouts, two steps and a mailbox of three messages, while the
project is moved, removed and added again. `scripts/check-project-checkout-tla.sh`,
part of the tla profile, checks that no step starts without a checkout, and that the
actor of a removed project never stops before its steps are delivered. Its negative
controls check the checkout only when a dispatch arrives, not when it starts, and stop
the actor without waiting. It leaves out crashes and lost updates to Sacrum.
`project_supervisor/tests/checkouts.rs` checks the real actor over generated histories,
including where each step ran and that its result was delivered once.

[DaemonReplies.tla](../crates/daemon/model/DaemonReplies.tla) models one daemon that joins
and asks for its projects over three connections, two messages after each join, while any
reply ever sent, or a copy for another daemon, can arrive at any time and again.
`scripts/check-daemon-replies-tla.sh`, part of the tla profile, checks that the daemon acts
only on a reply for itself, to the request it waits for, while connected. Its negative
controls skip the daemon check, act on replies while reconnecting, and number messages from
one again on each connection. It leaves out the contents of replies and workspace reads.
`project_locations.rs` in the daemon tests sends such replies to a real daemon, and
`daemon_supervisor/tests.rs` checks every combination of topic, phase and reference.

[IntegrationFetch.tla](../crates/daemon/model/IntegrationFetch.tla) models three callers
that need the integration branch of one repository, while its remote moves through three
tips and can fail at any time. `scripts/check-integration-fetch-tla.sh`, part of the tla
profile, checks that no caller gets a tip the remote had already left when it asked. Its
negative controls share a fetch with callers who asked after it started, and answer with
the last tip after a failed fetch. It leaves out callers that give up, and other programs
that use the same repository. Other daemons take turns through a file lock, which
`daemons_that_fetch_a_moved_tip_at_once_all_get_it` in `workspaces.rs` checks. `integration_branch.rs` in the daemon tests checks the same
on real repositories, and that fetching changes nothing of the developer's.
`revision_freshness.rs` asks a local server about commits that other clones of one
remote are at, and compares every answer with Git's own count. It also checks that no
answer names a local path.

[Workspaces.tla](../crates/daemon/model/Workspaces.tla) models two requests that prepare
or remove the workspaces of two tickets, whose short IDs may be the same, while the remote
moves from one tip to a second, agents change, commit and publish, and a request can be
killed before each step. `scripts/check-workspaces-tla.sh`, part of the tla profile, checks
that everyone is told one base per workspace, which is no older than its first request, that
tickets never share a branch, that no unfinished worktree is handed out, and that no change
or unpublished commit is lost. Each of its seven negative controls drops one guard. It
assumes that Git's check for changes and its removal are one step, that a killed request
writes nothing more, which the lock Git inherits stands for, and that what was published
once stays so. `workspaces.rs` in the daemon tests follows generated histories on real
repositories and kills daemons during the fetch, the checkout and the user's hook.

[CheckoutDiscovery.tla](../crates/daemon/model/CheckoutDiscovery.tla) models one project
with two checkouts under one root, while the user registers and removes it and the root,
the checkouts come and go, and the connection is replaced twice.
`scripts/check-checkout-discovery-tla.sh`, part of the tla profile, checks that a
checkout is only discovered under a configured root, as the only one found, and for a
project the user neither registered nor removed, and that Sacrum takes no snapshot from
before its generation. Its negative controls drop one of these checks each. It leaves out
several projects, incomplete scans and daemon crashes. `tests/discovery.rs` of the
project registry checks the association of four projects against a rule written pair by
pair, `discovery/tests.rs` in the daemon the scan, and `project_locations.rs` two real
daemons over generated changes to checkouts, origins, registrations and policies.

[CheckoutReports.tla](../crates/daemon/model/CheckoutReports.tla) models what Sacrum is
told about one project on one connection, while up to three rounds change its checkout
and memberships, observations and reports overlap. `scripts/check-checkout-reports-tla.sh`,
part of the tla profile, checks that the last report names the checkout served once
nothing is under way, and that no report is refused. Its negative controls ask for no
memberships after a round of an earlier connection, report a checkout that is no longer
served, and report while newer memberships are on their way. It leaves out heartbeats,
memberships enabled again, refused requests and commits made meanwhile.
`project_locations/delivery_order.rs` in the daemon tests holds answers back to force each
order on a real daemon, and `daemon_supervisor/projects/tests.rs` the overlaps.

What a discovery means for new work is a pure rule with 144 inputs, so no model is
needed. `project_locations/tests.rs` in the Sacrum client checks each of them against
Sacrum's admission rule, and that a rule which treats finding as allowing fails. The same
file and `DaemonProjects.test.tsx` run generated discoveries, lost checkouts, reconnects
and decisions, and check that only the owner's own change allows a project.

Remaining risks:

- Production code still launches files it wrote, such as staged binaries. Only
  Claude and ACP launches retry on `ETXTBSY`, up to 10 times 10 ms apart. A test that starts
  to execute such a file can hit the race.
- That retry can hide the race in Claude and ACP tests that write their own executable.
- Nothing enforces the use of `fake_executable`. Look for `set_permissions` or
  `set_mode` with an executable mode when reviewing tests.
- Python tests under `scripts/tests` write and run executables. They finish
  writing before they start parallel launches, so no fork inherits the handle.

### Stress run for executable launches

[stress-exec-busy.py](../scripts/stress-exec-busy.py) checks on Linux that the
safeguards above hold. CI does not run it; run it after changing how tests launch
executables. It builds master from before the fixes (`6d8f025c`) and `HEAD`,
normally and with coverage instrumentation, and runs the same tests from both
with the same number of test threads, alternating between them:

- the fixture tests in the table above, each package a fixed number of times;
- the `everystate conform` tests with one shared install, as in CI; and
- the turn delivery ones with nothing installed, so parallel tests fetch it.

First it holds the fixture launcher, and then the native everystate binary, open
for writing, and requires the tests that launch them to fail with `ETXTBSY`. It
fails if that goes unnoticed, or if any test on `HEAD` fails, is skipped or times
out. It never retries. A baseline that did not fail is only reported.

It tests commits, not uncommitted changes. It needs Linux, the
[Tauri system packages](https://v2.tauri.app/start/prerequisites/#linux), CMake,
libclang, Node with npm, Forge, `cargo-llvm-cov` 0.9.1, about 20 GB of disk, and
`everystate` absent from `PATH`:

```bash
scripts/stress-exec-busy.py            # about 5 minutes after the builds
scripts/stress-exec-busy.py --scale 5  # five times as many iterations
```

On macOS, run it in a Linux container of the acceptance GUI image with `nodejs`,
`npm`, `build-essential` and `libclang-dev` added, as an unprivileged user and on
a clone inside the container. Results, exact commands and the logs of failed runs
are in `target/exec-busy`: `report.md`, `report.json` and `logs/`.

Results on 2026-12-28, Linux 6.8 arm64 with 10 CPUs, 8 test threads and 4 suites at
a time. Iterations that failed with `ETXTBSY`, before / after the fixes:

| Suite | Iterations per revision and mode | Normal | Instrumented |
|---|---|---|---|
| GUI enrollment | 400 | 46 / 0 | 63 / 0 |
| Installer | 200 | 0 / 0 | 0 / 0 |
| Chat runtime Claude capabilities | 400 | 0 / 0 | 0 / 0 |
| GitHub auth | 60 | 0 / 0 | 0 / 0 |
| Code scoring | 30 | 0 / 0 | 0 / 0 |
| Harness, daemon | 15 each | 0 / 0 | 0 / 0 |
| Everystate, shared install | 40 | 0 / 0 | 0 / 0 |
| Everystate, cold install | 40 | 0 / 0 | 1 / 0 |

After the fixes nothing failed for any reason, and all four open-writer checks were
detected. The runs took 281 s, and the first builds about 5 minutes. Limits:

- Only GUI enrollment failed often enough to compare rates. The installer race
  appeared once in each mode in an earlier run and the cold install race once
  here. The other suites did not reproduce it, so their zeros say little.
- Before the fixes, the installer's timeout test also failed in 7 of 200 iterations
  in each mode without printing the cause, and one cold install per mode failed in
  another way. In an earlier run npm reported that a parallel install had already
  created the file.
- GitHub auth tests ran one at a time before the fixes, so they could not race.
- CI runs on x64. The run leaves out the daemon's review story tests, which launch
  no created file and sometimes fail on both revisions for an unrelated reason.

### Property tests

Rust property tests use [Hegel](https://hegel.dev). Add `hegeltest` to the crate's
dev-dependencies at the version the other crates use. Do not add Proptest:
`scripts/check-direct-proptest.py`, part of `scripts/validate.sh rust-checks`,
fails when a manifest declares it. A third-party crate may still depend on it.

`recorder/properties.rs` in the worktree-delta recorder is a good example. When
you write one:

- Set `test_cases` when the test needs another budget than Hegel's default of 100.
- Generate valid inputs directly instead of filtering, and put the simplest choice
  first, since failures shrink towards it. Weight choices by matching ranges of
  one drawn integer.
- Hegel stops shrinking after 500 improvements or five minutes and has no setting
  for less. To see a slow failure sooner, leave `Phase::Shrink` out of `phases`
  while you debug.
- Suppress `HealthCheck::TooSlow` when each case does real work, such as running
  Git. The check fails a run that needs over 30 seconds for its first ten cases.

A local failure is saved in `.hegel/` next to the crate, which Git ignores, and
runs first next time. That database is not shared, and CI disables it and derives
its seed from the test name. So a failure worth keeping becomes a plain `#[test]`
with the shrunk input, such as
`ten_concurrent_401s_and_three_timer_ticks_share_one_refresh` in the daemon. To
replay a CI failure locally, add the `#[hegel::reproduce_failure("…")]` line it
printed.

Hegel needs Rust 1.86+ and builds its engine through a nested `cargo` run, so the
first build needs network access to crates.io. `scripts/validate.sh rust-coverage`
runs the property tests of every crate but the GUI's, which `rust-checks` runs with
the rest of the GUI lib tests.

### Placement requirement matching

`CapabilityReport::satisfies` must answer as Sacrum's `LocationAdmission` does: a
requirement is met only by a ready capability of that kind and name, or by the
OS, whatever the letter case and surrounding whitespace of the requirement and
the OS. Blank names and unknown prefixes are never met. A plain `xcode` means
the tool, which only counts on macOS.

`crates/sacrum-client/fixtures/capability_names.json` is a copy of Sacrum's
`test/support/fixtures/capability_names.json`. Copy it again when Sacrum changes
it; nothing detects a stale copy. `only_an_offered_capability_meets_a_requirement`
compares generated spellings with a list of what the machine offers. Run both with
`forge test -p vertebrae-sacrum-client capabilities`.

Reported names are assumed to be trimmed and lowercase already, as daemons send
them and Sacrum stores them. Sacrum's resource requests, such as `memory_mib:8192`,
are not capabilities and count as unknown prefixes here. `PlacementRequest::parse`
takes them out first. Matching has no state or
concurrency, so there is no TLA+ model. Sacrum proves the handling of colliding
names in `formal/CapabilityKeys.lean`.

### Placement explanations

`vtb place` shows Sacrum's decisions and adds none of its own. So the first eligible
location it names is the one that admission picks, every location the task may use is
named exactly once as eligible, blocked or excluded, and reading changes nothing.

`crates/cli/tests/integration_tests/placement_explanation_tests.rs` checks this for
generated fleets of up to four machines, pins, owners and project settings. The
expected location comes from a search that ranks and explains nothing. Run it with
`forge test -p vertebrae-cli --test integration_tests explanation`. Sacrum's side is
a copy of its rules; its own `resource_admission_test.exs` compares the real
decisions with admission. Reading has no state, so there is no TLA+ model.

### Runs that cannot start

Invariants: a run that Sacrum refused is never shown as running or as free to start, the
tasks it waits for are named exactly as Sacrum lists them, a Sacrum that records no
reason is never read as one that found none, and reading changes nothing.

`crates/sacrum-client/src/task_placement/active_run/tests.rs` checks the first three for
generated runs and diagnoses. `crates/cli/tests/integration_tests/run_wait_tests.rs` replays
an epic with one owner conflict and two dependent tasks, its recovery and older Sacrums, and
`RunWait.test.tsx` does so for the GUI, with live updates and a failed refresh.
`runWait.property.test.ts` checks the wording: every waiting child is counted once, and a
conflict names only locations that disagree. Reading has no state, so there is no TLA+ model.

### Launch reports

Invariants: Sacrum accepts every report, no report contains a configured endpoint,
argument or credential, and a combination is launched only if the report does not call
it unavailable.

`crates/daemon/src/inference/tests.rs` checks them for generated machines and profiles
against a model of Sacrum's parser, which must also agree with Sacrum's own fixture.
Copy `crates/daemon/fixtures/inference_evidence.json` again when Sacrum changes it;
nothing detects a stale copy. Run them with
`forge test -p vertebrae-daemon --lib inference`. No test calls a provider. The report
is a function of the configuration and the last answers, so there is no TLA+ model.

### Readable commits

Invariants: a commit is reported for a project only if its object is in one of that
project's own clones, Sacrum accepts every report, and searching changes no repository.

`crates/daemon/src/revisions/tests.rs` checks them, with Sacrum's own fixture for the format.
Copy `crates/daemon/fixtures/revision_evidence.json` again when Sacrum changes it; nothing
detects a stale copy. `crates/daemon/tests/project_locations/revisions.rs` runs real daemons
against a fake Sacrum, also an older one. Run them with
`forge test -p vertebrae-daemon revisions`. Sacrum decides which ticket may start. The report
is a function of the repositories, so there is no TLA+ model.

### Resource admission

A step starts only when its request, added to the reservations of all steps that
run or are about to, fits a sample no older than five seconds. A reservation ends
with the step's processes, and a step starts at most once.

`scripts/check-resource-admission-tla.sh` checks
`crates/daemon/model/ResourceAdmission.tla` with three steps of size 2, a capacity
of 5, two changes of other use, repeated attempts, cancellation and restarts in any
order (19652 states). It covers one resource. Assumed: other programs do not
take memory within the life of a sample, a step stays within its request, and its
processes end with the daemon. How long a step waits is not modelled.

| Constant | Implementation | `FALSE` violates | Production check |
| --- | --- | --- | --- |
| Fresh | `ResourceMonitor::sample` drops an expired sample | NeverOvercommitted | `steps_start_only_within_a_fresh_sample` |
| Atomic | `ResourceMonitor::reserve` checks and adds under one lock | NeverOvercommitted | `competing_dispatches_share_the_machine_and_its_sample` |
| Held | `StepExecutorConfig::reservation` lives as long as the executor | NeverOvercommitted | `projects_share_one_machine` |
| Once | `Receipts::begin` | StartsOnce | `a_step_short_of_memory_starts_once_when_it_fits`, `a_waiting_step_survives_a_restart` |

`steps_start_only_within_a_fresh_sample` runs generated requests, endings,
pressure, failed probes and passing time against a model that sums up the live
steps. It also counts the probes. Parsing requests and applying limits are pure
rules, so they have tests but no model. Run
`forge test -p vertebrae-daemon --lib -- resources prerequisites` and
`forge test -p vertebrae-sacrum-client resources`.

### Dictation

`forge test -p vertebrae-dictation` needs no microphone. `tests/sequences.rs`
compares random command sequences with a reference machine; add a shrunk failure
to its `REGRESSIONS`. `tests/conversion.rs` compares converted tones with their
exact 16 kHz mono form, to within 0.001 of full scale below 6.5 kHz, and requires
bit-identical output for every way of splitting the input into chunks. Its
`ReplayMicrophone`, in the crate's `test-support` feature, plays a WAV file or
synthetic samples at the capture boundary, in real time or as fast as possible.
Use it to test a recognizer too.

The macOS device itself needs a manual check, which records for two seconds, keeps
no audio and may ask for access:

```bash
forge test -p vertebrae-dictation --lib -- --ignored default_microphone
```

`tests/transcription.rs` runs the production transcriber with scripted models:
previews, pauses, silence, cancellation during a decode, long utterances and
failures. CI runs these.

`tests/parakeet.rs` runs the real model on macOS and is ignored by default. It
fails, and does not skip, if the model or the generated speech is missing. The
recordings in `tests/speech` are redistributable, see its README. The others are
made on your Mac with `say`:

```bash
scripts/generate-dictation-fixtures.py test-output/dictation-fixtures
export DICTATION_FIXTURES_DIR="$PWD/test-output/dictation-fixtures"
export PARAKEET_MODEL_DIR="$HOME/Library/Application Support/Vertebrae/models/parakeet/revisions/1b9656b62082e659d631466eedad15e7fa75b2e0"
forge test -p vertebrae-dictation --test parakeet -- --ignored --nocapture
```

`PARAKEET_MODEL_DIR` is a folder with the files pinned in
`parakeet_model/release.rs`; the path above is where the app installs them. The
test does not check their checksums. The script lists each fixture's voices, rate, text
and expected words:

| Fixtures | Expected |
|---|---|
| `english-slow`, `english-fast`, `spanish-slow`, `spanish-fast` | Key words, at 140 to 240 words per minute |
| `mixed-commit`, `mixed-docker` | Key words of Spanish prompts with English terms |
| `technical-terms` | "refactor", "typescript", "component", "database", "migration" |
| `padded-silence` | Key words between three seconds of silence on each side |
| `long` | The key words of all the above in one utterance |
| `silence`, `noise-hiss`, `noise-rumble`, `noise-typing` | Nothing |

Each one is replayed whole, in 10 ms chunks and in uneven chunks, and the three
transcripts must be identical. Voices differ between macOS versions, so a missing
word can be the voice's fault: listen to the file first.

#### Dictation into each kind of chat

The checks are separate, so that none passes for another. The
[last results](../verification/dictation/RESULTS.md) list them the same way:

| Check | Command | Runs in CI |
|---|---|---|
| Deterministic: the complete chat window for Claude, Codex and ACP with a simulated service | `cd crates/gui && bun run --bun test src/dictation` | Yes |
| Deterministic: nothing private in the log | `forge test -p vertebrae-dictation --test privacy` | Yes |
| Pictures of the composer while dictating | `cd crates/gui && bun perf/dictation-pictures.mjs`, see [dictation visuals](gui-development.md#dictation-visuals) | No |
| Models and recorded runs | the `check.py` in [dictation](../verification/dictation/README.md) and [parakeet-install](../verification/parakeet-install/README.md) | Yes |
| Real model: recordings through production audio processing, Parakeet, the service and the same chat window | `scripts/verify-dictation.py` | No |
| Native app with a recording for a microphone | below | No |
| Physical microphone | below | No |

`src/dictation/providers.test.tsx` and `replay.test.tsx` log every desktop command.
Dictation may use only its own, and Enter must send exactly one message.
Providers are not contacted in either.

`scripts/verify-dictation.py` needs `PARAKEET_MODEL_DIR` as above and compares the
files with the pinned checksums. It runs `crates/dictation/examples/replay.rs` in a
sandbox without a network and an empty home. A missing file, a different
checksum or a skipped check is an error. Without the script `replay.test.tsx` is
reported as skipped, which is not a pass.

To drive the native app without a microphone, start it with the
`dictation-replay` feature. Each session hears the WAV file at its real speed:

```bash
VTB_GUI_FEATURES=dictation-replay \
VTB_DICTATION_WAV="$PWD/crates/dictation/tests/speech/english.wav" \
scripts/gui-macos.sh start
```

A person has to check these with a real microphone, in a signed build. None of
the automated checks covers them:

- macOS asks for access at the first use, and denying and later allowing it works.
- The input device selected in System Settings is the one that is heard.
- Natural speech that mixes English and Spanish is transcribed usefully.
- Typing and scrolling stay smooth while recording and transcribing.

### Speech model installer

`forge test -p vertebrae-sacrum-realtime --lib parakeet_model` installs small
files from a local server into a temporary folder. `install_tests.rs` compares
random sequences of downloads, faults, cancels and restarts with a reference
after every step: the page's state, the bytes on disk and the requests. Add a
shrunk failure to its `REGRESSIONS`.

### Code Coverage

Requires Forge, cargo-llvm-cov, and the llvm-tools-preview Rust component.

```bash
scripts/validate.sh rust-coverage
```

CI runs it with 8 test threads. [Rust Coverage Thread Counts](rust-coverage-threads.md) compares
that with other settings.

### Acceptance Tests

Acceptance tests live in `crates/acceptance`, `crates/gui-acceptance`, and `crates/daemon-acceptance`. They require a live Sacrum backend and run inside Docker only.

**Do NOT run acceptance tests locally** — they need a running Sacrum instance and would pollute the local database.

Acceptance tests shell out to the `vtb` binary (they don't call the service layer directly).

#### Daemon Acceptance Tests

The daemon acceptance suite exercises `vtb-daemon` end-to-end: Sacrum broadcasts
`run_step`, the daemon spawns a child `claude` process, streams output back, and
reports completion/failure. A mock claude binary replaces the real Claude Code
CLI via `CLAUDE_CODE_PATH=/usr/local/bin/mock-claude` — the daemon code path
under test is unchanged.

```bash
docker compose run --rm daemon-test-runner
```

`crates/daemon-acceptance/tests/features/credential_renewal.feature` (tag
`@credential_renewal`) covers automatic access/refresh-token rotation with the daemon's default
configuration. It shortens persisted `access_token_expires_at` to trigger refresh
and covers restart reuse, expired refresh tokens, and owner-rotation recovery
through `vtb-daemon enroll --replace-existing`. The Sacrum image must include
`POST /api/daemon/refresh` and access-token socket authentication (Sacrum ticket
9e5e5e4b). Run only this feature with
`VTB_ACCEPTANCE_FEATURE_GLOB='/app/crates/daemon-acceptance/tests/features/{credential_renewal.feature}' python3 scripts/acceptance.py daemon`.

`crates/daemon-acceptance/tests/features/local_api.feature` drives the daemon's
authenticated loopback API over its WebSocket protocol, without Tauri or a
browser. Its driver is meant for other scenarios too:

- Start from `Given a daemon with local API access`. It puts the account token
  in the scenario's daemon home, which the API needs to reach Sacrum.
- Get the endpoint from `StandaloneDaemon::local_api_endpoint`, which only
  returns the descriptor of the process running now, and connect with
  `LocalApiClient::connect`. After a restart, discover and connect again.
- Call `subscribe_realtime` before making a change whose event you expect. It
  waits for the daemon's acknowledgement and for its Sacrum connection.
- Use `rpc`, or `send_rpc` and `reply` to overlap requests. Events that arrive
  meanwhile stay buffered for `wait_for_event`; match them by project and
  entity ID.
- `DaemonWorld::start_peer_daemon` starts a second daemon with its own home.
- Errors list frame types, topics and IDs only. Keep credentials and payloads
  out of the `waiting_for` text and assertion messages.

Run only this feature with
`VTB_ACCEPTANCE_FEATURE_GLOB='/app/crates/daemon-acceptance/tests/features/{local_api.feature}' python3 scripts/acceptance.py daemon`.

`crates/daemon-acceptance/tests/features/review_discussions.feature` uses that
driver for the daemon's part of review discussions: anchors and their positions,
the saved thread and conversation records, and how a discussion's agent is
started and resumed. Each scenario restarts the daemon and reads the records
back. A discussion's Read call in its transcript is checked in
`SelectionDiscussionContext.test.tsx`, and a saved patch discussion that was
never asked in `ChatWindow.diffReview.test.tsx`, both in
`crates/gui/src/components/ChatWindow`. The GUI features keep what needs the
renderer:

| `selection_discussions_*` journey | Browser failure only it catches |
|---|---|
| Outdated note survives a restart | The marker does not move with its line, or an outdated discussion is missing from Discussions, or repeats its note, once the app restarts |
| Unchanged line in a full file | The keyboard cursor scrolls out of view, or typing loses focus after a discussion in the file is closed |
| Dedicated inline model | The Settings controls do not save the model across a reload, or a discussion launches without it |
| Captured discussion resumes after a restart | Closing Files or asking inline moves the main transcript or loses its draft, or the marker does not come back in the file after a restart |
| Recorded file and its turn | A link opens the wrong turn's text, or the discussion shows on another version of the file |

`crates/daemon-acceptance/tests/features/review_anchors.feature` covers what the
anchors do to the repository itself: mapping across a branch switch, commit and
rebase, untouched staged and unstaged edits, refused captures before the first
commit, and Git refs that are released after a thread or its main conversation
is deleted. `support/git_fixture.rs` provides the project folder and the `git`
helper for both features.

`crates/daemon-acceptance/tests/features/realtime_changes.feature` subscribes
before each task, workflow, step and TaskRun change made with the CLI, waits for
the event of that project and entity, and compares it with fresh daemon and CLI
reads. Pipeline counts are read only after the matching event, so a count that
stays the same still needs an update to have arrived. `SacrumLink` relays a
daemon's connection to Sacrum and can cut it to force a reconnect.

Put new realtime checks in the cheapest suite that can fail for the reason:

- What an event carries, and whether it agrees with stored state: the daemon
  feature above.
- How the list, board, pipeline or a detail panel shows an event:
  `crates/gui/src/components/realtimeSurfaces.test.tsx`, which renders the real
  views and replaces only daemon commands and events.
- Whether events reach a view in the running app: one GUI journey per path. Do
  not add one per change type.

| GUI journey | Browser failure only it catches |
|---|---|
| `tasks_side_panel_delete` (delete) | A task created elsewhere never reaches the open list, or the panel's menu, confirmation and delete request fail in the webview |
| `realtime_task_delete_board` | Task events stop reaching the mounted board, which reads through its own queries |
| `pipeline_step_realtime` | The webview's layout worker does not redraw the canvas for a new workflow or step |
| `pipeline_counts_realtime` | Live run events do not move the active count on the drawn canvas |
| `realtime_step_panel_update` (name) | Step events do not reach an open Atlas panel opened by clicking the canvas |
| `realtime_task_run_update_task_detail` | Run events do not swap the Run and Stop controls in an open task panel |

`local_chat.feature` and `local_chat_titles.feature` use that driver with two
projects and both provider mocks. They cover working directories, delayed
replies across a project switch, saved history, replay, deletion and title
inference. To script a chat's title run, give its `MockResponse` a
`with_title(...)` response: its exit code, output and stderr become those of
the provider's title process. The mocks record each process's directory in
`launches.jsonl`, each Codex thread's in `codex_threads.jsonl` and each title
prompt in `titles.jsonl` under `MOCK_CAPTURE_DIR`. They write no transcripts;
the scenario saves one in the daemon's home before replaying it.

| GUI journey | Browser failure only it catches |
|---|---|
| `account_project_tasks` (interleaved updates) | Switching projects reloads the webview, or the list shows the other project's tasks or misses a change made meanwhile |
| `account_project_tasks` (gate chat) | A reply that finishes while another project is shown is lost or repeated in the open chat, or its gate does not close there |
| `account_project_tasks` (live title) | After a restart in another project, the conversation browser shows an old task title or ignores a rename |
| `project_chat_plus` (Claude) | A fresh chat is launched in the project shown before the switch |
| `project_chat_plus` (Codex) | The provider picker does not change the provider, or changing it loses the project directory |
| `local_chat_lifecycle` (completed filter) | The filter cannot be toggled in the running app, or saved chats do not reach the drawn hierarchy |
| `task_search` (Tasks and Board) | The search button does not open the palette, live tasks do not reach it, or Enter does not open the result |

`crates/daemon-acceptance/tests/features/run_logs.feature` follows a run's log
events over the local API and compares them with fresh `GetRunLogPage`,
`GetTaskRunTrace` and `GetExecution` reads. It covers the order of messages and
commands, command output staying out of the logs, equal adjacent messages, page
boundaries, text deltas that are delivered but not stored, and reported usage
for Claude and Codex. The rules live in `tests/support/run_logs.rs`; scenarios
also run them on histories with a record dropped, repeated or changed and
expect them to fail.
Sacrum broadcasts a record before storing it, so reads of an unfinished
execution repeat until the pages, trace and live records agree. A finished
execution must agree on the first read.

The scenarios also compare their records with
`crates/gui/src/test/fixtures/runLogs.*.json`, which `runLogRendering.test.tsx`
renders live and after reopening. When a change to the events is intended, copy
the delivered JSON from the failure message into the fixture. In GUI acceptance
`execute_session_logs.feature` and `run_pane_streaming_text.feature` keep one
live and reloaded run each. `StreamingMock` scripts the streamed message for
both suites.
`run_history.feature` reads a finished parent run, its child runs and the
evidence of each step execution over the local API. It then edits a step's
prompt and expects a new connection to read the same history.
`review_sync.feature` uses that driver with two daemons that share an account,
an installation ID and two projects, but not their homes or caches. It covers
review thread events, chat deletion, cache loss, and delivery of discussions
queued offline. Only the peer reaches Sacrum over a `SacrumLink`, which can also
lose one reply and list the catalog entities written. The GUI suite keeps
`selection_discussions_sync.feature`: only it fails when a deletion made in one
window leaves the discussion on screen in a file open in another window.
The two offline delivery scenarios also compare what they recorded with the
traces in [verification/catalog-outbox](../verification/catalog-outbox/README.md),
which are checked against a model of the outbox. After an intended change in
delivery, copy the recording from the failure message there and run `check.py`.

`crates/daemon-acceptance/tests/features/workflow_editor.feature` sends the
workflow editor's requests (factory, steps, harness, order, step transitions,
routes, assigned task count and deletion) over that API and reads each result
back with `vtb`. It also checks that invalid references are refused without
changing anything. What the panels send is in the `WorkflowPanel`, `StepPanel`
and `StepInspector` tests, and what they show after saving a factory, route or
harness is in `crates/gui/src/components/workflowEditorSurfaces.test.tsx`.

| `workflow_side_panel` journey | Browser failure only it catches |
|---|---|
| Three steps created | The draft panels lose focus or typed keys, or the running app does not open what it just created |
| Atlas canvas | Clicking a drawn workflow does not open its panel, or inline editing ignores real keys |
| Reordering steps | Alt+arrow does not reach the handle, or focus is lost after a move is saved |
| Transition picker | The picker inside the step editor cannot be opened, clicked or reopened after saving |
| Deleting a workflow | The menu and confirmation cannot be used, or the deleted workflow stays on the canvas |

`crates/daemon-acceptance/tests/features/human_input_gate.feature` covers
`human_input` gates through the same API: field-by-field drafts and their
rejections, gate chats on both provider mocks (launch instructions,
conversation identity, resume and replacement), rejected and stale attempts,
completion and stop. It checks answers and runs in Sacrum directly.
`crates/gui/src/components/ChatWindow/gateChatJourney.test.tsx` follows a gate
chat from Resolve through recorded answers, rejection, completion and stop with
only the daemon replaced. Add provider, draft and retry variations to those two.
The GUI features keep one journey per browser failure:

| GUI journey | Browser failure only it catches |
|---|---|
| Resolve opens a Claude gate chat | Resolve in the run pane does not open a chat, or its hidden opening turn shows as a user message |
| Resolve reopens the gate's chat | A reload loses the saved chat, so Resolve starts a second one |
| Resolve continues an ended draftable gate chat | After a reload Resolve reopens the ended chat instead of starting one from the draft |
| A stalled gate chat is steered | Typed turns do not trigger hints, the answer form or the escape, or a form answer does not reach the progress list |
| A gate is answered directly | The form in the run pane does not submit, or the gate stays after the run moves on |
| A rejected resolution is explained | Live run events do not move the open chat to the next attempt or close it |
| No artifact, and no direct answer | Resolve or the direct answer is offered on a gate that cannot take it |

`crates/daemon-acceptance/tests/features/fleet_lifecycle.feature` registers,
renames, re-issues and unregisters a daemon over that API, then enrolls one and
waits for its telemetry. It compares events and fleet reads with Sacrum and
checks that replaced credentials are refused and never logged.
`project_initialization.feature` initializes a directory, selects the project
and reads the scope back over a new connection. Grouping, search, inspector
fields and the project form are in the `DaemonsPage`, `DaemonInspector` and
`AddProjectPanel` tests.

| GUI journey | Browser failure only it catches |
|---|---|
| `daemons_fleet` (pending daemon) | The fleet page, inspector, token dialog or confirmation cannot be used in the running app, or a change does not refresh the open inspector and list |
| `daemons_fleet` (telemetry) | Activation and telemetry of a daemon enrolled with the displayed token do not reach the open page |
| `local_backend_podman_setup` (creates a project) | The running app does not load on a project it has just initialized and selected |
| `local_backend_colima` | The first-project form, folder dialog or resulting title-bar selection fails in the running app |

### Distributed tickets

`crates/daemon-acceptance/tests/features/distributed_execution.feature` runs the
setup of [Tickets on Two Installations](vtb-guide/distributed-tickets.md): two
daemons with separate homes, locations and clones of one repository. Six tickets of
one epic are split 1, 2, 5 and 3, 4, 6. Their builds record when and in which
worktree they ran, which shows that each location reached its limit without
exceeding it. The other scenarios cover a pinned location that is offline, a build
that needs a tool neither installation has, and an installation enrolled without a
location.

| Feature beside it | Covers |
|---|---|
| `dependent_tickets.feature` | Unpublished, published and fetched work, two prerequisites on two machines, dependencies for the order or an artifact, a lost connection during a build and a restart while waiting |
| `partial_repositories.feature` | A repository that one installation lacks and gets later, and tasks below a ticket |

Each build leaves a line per attempt, so work that ran twice shows even if Sacrum counted
it once. Where tickets hand over work, the refs of the repositories are compared to show
that nobody else wrote to them.

| GUI journey | Browser failure only it catches |
|---|---|
| `remote_run_observation` | The app does not recover a remote run after it was closed, or cannot show the run's changes without a local checkout |

`docker-compose.yml` turns on `SACRUM_DISTRIBUTED_TICKETS` and
`SACRUM_WORKSPACE_READS` for these, in every suite.

```bash
VTB_ACCEPTANCE_FEATURE_GLOB='/app/crates/daemon-acceptance/tests/features/{distributed_execution.feature,dependent_tickets.feature,partial_repositories.feature}' python3 scripts/acceptance.py daemon
VTB_ACCEPTANCE_FEATURE_GLOB='/app/crates/gui-acceptance/tests/features/{remote_run_observation.feature}' python3 scripts/acceptance.py gui
```

### Integration lab

`scripts/integration-lab.py` runs a disposable Sacrum and database, two headless
Linux locations and this checkout's native macOS app. Use it for behavior that
needs separate machines, such as work that continues while the app is closed.

```bash
export DOCKER_CONTEXT=colima              # any engine, on macOS also a profile of its own
scripts/integration-lab.py up             # replaces this checkout's previous lab
scripts/integration-lab.py verify
GUI_DEV_PORT=1431 scripts/integration-lab.py gui
scripts/integration-lab.py vtb location list
scripts/integration-lab.py status         # IDs and build revisions, no credentials
scripts/integration-lab.py down
```

| Part | Isolation |
|---|---|
| Sacrum, Postgres | Random account token and key for each `up`, and a free loopback port |
| `builder-a`, `builder-b` | Own container, home volume and checkout. Enrolled with a one-time credential, without the account token. Each shares a network only with Sacrum |
| App | Home and daemon under `test-output/integration-lab/gui-home`. Its project folder is empty, so it only observes |
| CLI | `vtb` in a container of its own, with the account token |

If `up` reports that Sacrum's URL does not answer on this host, the engine is not
forwarding ports. Restart its virtual machine, for example with `colima restart`.

`up` compiles the tools for Linux from the tracked and untracked files of the
checkout, without ignored ones. The engine needs no checkout mount and no buildx.
Builds reuse the caches of the acceptance suites. Locations answer provider steps
with the acceptance mocks, because Sacrum schedules nothing at a location without
providers.

`verify` checks that Sacrum refuses each daemon's credential for the other, that
neither location has the account token, and that a task pinned to each location ran
there and left its file only in that home. It can be repeated.

A failed or interrupted `up` removes what it created and keeps the logs in
`test-output/integration-lab-logs`. After a kill, the next `up` or `down` removes
the rest. Only Docker resources labeled with this checkout's lab are touched. The
image `vtb-lab:<key>` and the build caches stay. Quit the app before `up` or
`down`, which are refused while `gui` runs. After `kill -9` of `gui` they are not
refused, but the app may still be open, so quit it yourself. To test the removal,
inject a failure after any stage:

```bash
scripts/integration-lab.py up --fail-after enroll_locations
```

`scripts/tests/test_integration_lab.py` runs histories of failed, killed and
repeated commands against a fake Docker. The
[model](../verification/integration-lab/README.md) covers overlapping commands.

### Mac and Linux fleet

`scripts/fleet-validation.py` runs an epic over this Mac and a Linux machine of the
integration lab. Only here does a macOS daemon share an epic with a Linux one. It takes one
to two minutes:

```bash
scripts/integration-lab.py up
forge build -p vertebrae-daemon -p daemon-acceptance --bins
scripts/fleet-validation.py

# With a daemon from before commits were reported
scripts/fleet-validation.py --mac-daemon <path> --without-commit-reports
```

- The Mac has both repositories of a project and Linux one. The ticket that requires
  `os:linux` runs on Linux, and the one that needs the other repository on the Mac.
- A ticket pinned to the Mac depends on the Linux one. It waits while the work is
  unpublished, and while the published commit is not on the Mac, and then builds from it.
- During this, Linux loses its network in the middle of a build, and the Mac's daemon is
  killed and started again.
- At the end, files on both machines must show that each ticket was built exactly once.

The Mac's daemon runs from a directory of its own under `/tmp`, with its own home, so an
installed app and its daemon are not touched. It is given the provider mocks of the
acceptance suites. The script removes its project and daemon from
the lab afterwards. After a failure, the daemon's log is in `test-output/integration-lab-logs`.

### Observer absence

Invariant: six sibling tickets, 1, 2 and 5 at `builder-a` with two slots and 3, 4
and 6 at `builder-b` with one, each run once at their own location, whether or not
the app is open. No location exceeds its limit, and an app opened afterwards, without
a checkout, shows the owner, log and output that Sacrum recorded.

`scripts/observer-absence.py` checks this on the integration lab:

```bash
GUI_DEV_PORT=1431 scripts/integration-lab.py gui   # in another terminal
scripts/observer-absence.py start                  # three tickets run, three wait
# Quit the app with ⌘Q
scripts/observer-absence.py absence                # prints the seed of the finishing order
# Run the gui command again
scripts/observer-absence.py compare                # once its window is open
```

Repeat with `start --blocked`. It stops `builder-b`, so that its tickets have an
offline pin, and requires `tool:xcode` for ticket 5. Each of these is first refused on
its own and then waits in the epic without an owner or an execution, while slots are
free at `builder-a`. `absence` starts `builder-b` again, lets its tickets finish there,
and stops ticket 5 and the epic. Ticket 5 must never have run. `absence --seed N`
repeats a finishing order.

Every ticket builds in its own worktree, holding its slot until the script lets it
finish, and is then reviewed by the provider mock. The build's receipt is random, so
a log or output that contains it can only come from that build. `absence` requires
that no app of this checkout runs when it starts and after every build. It compares
Sacrum's runs, outputs and logs with the files at both locations, where a second
build, a second review or a trace at the wrong location would show. The daemon that
the app installed for this Mac keeps running, but has no project enabled.

`compare` opens each run with `scripts/gui_cua.py`. The pane must show the run's ID,
location, steps and agent message exactly once, and **View work** the built file. It
needs the window in front and a few seconds per ticket without other input.

| Claim | Model in Sacrum, `formal/ObserverAbsence.tla` | Check here |
|---|---|---|
| Tickets progress while nobody watches | `Progress` | `absence` finishes all tickets with the app closed |
| Limits hold and free slots are used | `WithinCapacity` | `agrees` after every ticket, and overlapping build times |
| Each ticket is dispatched once | `Once` | `discrepancies` counts runs, executions, builds and reviews |
| A returning observer shows the server's state | `Reconciled` | `compare` |

`scripts/tests/test_observer_absence.py` runs these checks on generated histories of
a reference scheduler, which they must accept, and on the same histories with one
fault added, which they must reject.

The limits are checked on builds only, because reviews leave no start and end time
at their location. A review needs a slot too, so a built ticket can wait for one
while other tickets build. Daemon crashes, lost connections and recovery of a run's owner are
covered by the model and by Sacrum's own tests, not here.

### Rhai execute demo

`crates/daemon-acceptance/tests/features/execute.feature` creates disposable
fixtures for a deterministic inference producer, a real Rhai transform,
a JSON consumer, and a terminal finish. Execute steps are created through
`vtb step add --step-type execute` with inline and `@file` scripts, without a
harness. The transform script is then updated through
`vtb step update --script @file`, and definition reads verify the retained schema and absent runtime
context before the run. The isolated Sacrum image must contain
the merged Sacrum PR 235 context/GraphQL/render/dispatch contract; an older image cannot run
these scenarios. Both `sacrum` and `seeder` must use that same companion image.
Run only these scenarios with a Compose environment override setting
`CUCUMBER_FILTER_TAGS=@execute` on `daemon-test-runner`, or run the whole suite
with the command above. Use a unique Compose project name and tear down its
containers and volumes after the run.

The producer persists `{"name":"example","quantity":3,"unit_price":12}`.
The transform is authored with this config, without a harness:

```json
{
  "version": 1,
  "script": "#{ name: execution.previous_output.name, total: execution.previous_output.quantity * execution.previous_output.unit_price }",
  "output_schema": {
    "type": "object",
    "properties": {"name": {"type": "string"}, "total": {"type": "number"}},
    "required": ["name", "total"],
    "additionalProperties": false
  }
}
```

Its output is `{"name":"example","total":36}`. The consumer reads
`steps.transform.output.total` and validates a numeric `observed_total`. It also
returns all six namespace bindings and compares them with its persisted
`config.context`, proving the full server snapshot reaches the Rhai scope. A second example changes quantity to 4 and asserts total 48.
The tests also inspect resolved execution snapshots, common TaskRun identity,
absence of inference metadata, and evaluation/schema failures. Existing
provider mock scenarios use `llm_inference`; they do not prove Rhai execution.

`execute_rollup.feature` runs the child-outcome rollup sample from
`docs/agent-context/workflows/steps/execute/host-reads.md`. The step definitions
embed that doc and take the first `rhai` and `json` blocks as the script and
output schema, so editing the sample changes what the scenarios run.

`execute_task_writes.feature` covers `vtb::tasks::create`, `update`, `archive`
and `unarchive`, including other-project targets and refused patch keys.
`execute_plan_children.feature` runs the plan-children sample from
`docs/agent-context/workflows/steps/execute/host-writes.md` the same way: the
first `json` block is the plan, the first `rhai` block the script, and the
`--output-schema` value the schema.

`execute_task_edits.feature` covers the section, checklist, code-ref, parent
and dependency edits on existing and newly created tasks, reruns, ordinals
that survive an earlier section's removal, cycles and other-project targets.
It runs the checklist sample from
`docs/agent-context/workflows/steps/execute/host-edits.md` (its first `rhai`
block) twice in one script.

`execute_artifact_writes.feature` covers `vtb::artifacts::put` and `put_json`
creating and replacing artifacts on the script's task, another task and the
project, their stored bodies, filenames and provenance, a retried attempt that
converges, output persistence overwriting a `put` to the same name, and
other-project targets. It runs the progress sample from
`docs/agent-context/workflows/steps/execute/host-artifact-writes.md` (its
first `rhai` block) twice in one script.

`execute_deletes.feature` covers `vtb::tasks::delete` with and without cascade
and `vtb::artifacts::delete` on a task and the project, reruns that treat
`not_found` as done, refusals for the running task, another task's active
TaskRun and a cascade that reaches either, artifacts that outlive their task,
and other-project targets. It runs the scratch-children sample from
`docs/agent-context/workflows/steps/execute/host-deletes.md` (its first `rhai`
block).

`execute_notifications.feature` covers `vtb::notifications::send` and
`escape`: messages stored byte for byte with escaped link labels, the default
severity, separate notifications for identical sends, history paged one at a
time, marking read (idempotent, keeping the first read time), invalid
arguments that publish nothing, and an uncaught error failing the step. It
runs the report sample from
`docs/agent-context/workflows/steps/execute/host-notifications.md` (its first
`rhai` block) and checks the stored message links the artifact and task.

**Mock prompt-as-JSON envelope.** The step's `prompt` is parsed by the mock as a
JSON envelope with this schema:

```json
{
  "exit_code": 0,
  "delay_ms": 0,
  "stdout_file": "happy_path__completed__step1.stdout.jsonl",
  "stderr_file": null
}
```

- `exit_code` (int) — exit code the mock returns after emitting output.
- `delay_ms` (int) — milliseconds to sleep before exiting (used by the cancel
  scenario). Sleep is interruptible so SIGKILL kills the mock promptly.
- `stdout_file` / `stderr_file` (string|null) — paths (relative to
  `MOCK_OUTPUT_DIR`, which is `/mocks/` in the container) to fixture files whose
  contents are emitted verbatim to stdout/stderr. Absolute paths and `..`
  components are rejected.
- `next_file` (string, optional) — written by `MockResponse::followed_by`: the
  envelope played the next time the same prompt is delivered (a step that runs
  again in one TaskRun receives the same prompt). The last envelope in the chain
  repeats. Deliveries are counted in the scenario's `MOCK_CAPTURE_DIR`.
- `discard_session` (bool, optional) — written by
  `MockResponse::with_discarded_session`: the provider forgets this turn's
  conversation afterwards. A later Claude launch resuming or forking it prints
  `No conversation found with session ID: <id>`, emits an
  `error_during_execution` result and exits 1 before reading a turn; Codex
  answers `thread/resume`/`thread/fork` with `-32600 no rollout found for
  thread id <id>`.

In persistent stream-json sessions mock-claude rewrites each fixture record's
`session_id` to the launch's conversation (`--session-id`, else the `--resume`
target), as Claude echoes it, and appends every argv to
`MOCK_CAPTURE_DIR/invocations.jsonl`. mock-codex gives each `thread/start` a
distinct thread id and rejects resuming or forking a thread it did not create.
`route_sessions.feature` uses these to prove route-driven new, resume and
rejected-resume conversations on both harnesses, including a resume across an
`inter_workflow` route and its failure into a non-`llm_inference` step, and
`transition_sessions.feature` proves that a step entered over a resume edge
(`--transition-session`) continues the previous step's conversation, also past
a stop step from the run that stopped there (and fails when that run has no
turn). `parent_child.feature` proves that `--children-session` children fork
the parent's conversation while the parent resumes its own, and that a child
whose entry step is not `llm_inference` fails. These scenarios assert the
provider launch (`--resume`/`--fork-session`, `thread/resume`/`thread/fork`)
and the lineage Sacrum records (`resume_session_id`,
`conversation_root_execution_id`, `forked_from_execution_id`). The failure
scenarios assert `dispatch_failed` and the step id in `outcome_context.reason`;
Sacrum keeps the error code (`session_requires_llm_inference`,
`session_not_found`) in its log only, so they cannot tell the two apart.

Fixture files live under `crates/daemon-acceptance/mocks/` and are mounted at
`/mocks/` inside the container. Per-scenario isolation requires unique fixture
filenames: `<feature>__<scenario_slug>__<step>.{stdout,stderr}.jsonl`.

**Liquid template caveat.** Sacrum runs a Liquid template pass over
`payload.prompt`, triggered by `{{`, `}}`, `{%`, and `%}` sequences. The
`MockResponse` builder rejects envelopes whose string values contain any of
those sequences so the scripted prompt arrives at the daemon intact. Bare `{`
or `}` from normal JSON nesting are safe.

### CI Postgres image cache

The acceptance workflow caches a `docker save` archive of Postgres between
GitHub-hosted jobs. Its key includes the pinned source image digest, runner OS
and architecture. A hit loads the archive; a miss pulls the pinned image and
saves it before tests start. An unreadable archive falls back to pulling.

CI tags the image as `vtb-acceptance-postgres:ci` and passes it through
`VTB_ACCEPTANCE_POSTGRES_IMAGE` to Compose because image archives retain tags,
not registry digest references. Local runs keep the existing ECR image default.
Update `POSTGRES_IMAGE_SOURCE` in `.github/workflows/acceptance.yml` to refresh
Postgres and invalidate the cache. This caches the image only: test containers
and database volumes are still disposed after each run. Compare the cache
restore/load timings with pulls in CI to verify the benefit.

## GUI Tests (React)

```bash
cd crates/gui

# Run tests once
bun run --bun test

# Run tests in watch mode
bun run test:watch

# Run tests with coverage report
bun run test:coverage

# Resolve the layered stylesheet cascade for described elements
bun run test:cascade

# Check the font-size lint rules against known violations
bun run test:font-size
```

`test:cascade` loads `src/index.css` with its layered imports through
`scripts/css-cascade.mjs` and checks which rule wins for shared controls whose
base and modifiers sit in different cascade layers. jsdom does not apply
cascade layers, so these checks do not use it. Add a case there when moving a
rule between stylesheets or layers changes which rule wins.

### Strict lint ratchet

New code is held to strict lint rules while violations that predate them may
only go down. Use `bun run` for local GUI checks.

- **ESLint:** `eslint.config.js` adds `strictTypeChecked`,
  `switch-exhaustiveness-check`, `no-explicit-any`, `no-non-null-assertion`,
  `complexity` ≤ 10, `max-depth` ≤ 3 and `max-lines` ≤ 300 on top of the
  previous rules. `eslint-ratchet-baseline.json` records, per legacy file, each
  strict rule's violation count; the config turns only those rules off for
  those files so editors stay quiet on legacy code.
- **tsc:** `tsconfig.strict.json` extends `tsconfig.json` with
  `noUncheckedIndexedAccess` and `exactOptionalPropertyTypes`;
  `tsc-ratchet-baseline.json` records error counts per legacy file. A tsconfig
  `exclude` cannot grandfather files because imported files are still checked,
  so the ratchet script filters by file instead. `bun run typecheck` still
  checks the whole app under `tsconfig.json`.

`bun run lint` and `bun run typecheck:strict` run
`scripts/lint-ratchet.mjs`, which checks with the baseline ignored and fails
when a file or rule outside the baseline violates, a recorded count grows, or a
count drops without the baseline being lowered. After fixing legacy violations,
run `bun run ratchet:update` and commit the smaller baseline; it refuses to
record new violations. `bun run test:ratchet` covers the comparison logic.

The Rust half of the ratchet is described in
[Rust guideline enforcement](rust-guideline-enforcement.md#strict-ratchet).

`bun run lint:css` also enforces the type scale: the
`vertebrae/no-font-size-literals` Stylelint rule rejects px/rem font sizes
outside `src/styles/tokens.css`, and `scripts/check-font-size-classes.mjs`
rejects `text-[Npx]` classes, retired size utilities and literal inline font
sizes in TypeScript sources. `test:font-size` covers both checks.

### Native macOS GUI verification

Use the [native macOS worktree runbook](gui-development.md#verify-a-gui-change-on-macos)
to exercise changes in WKWebView and native macOS interactions, such as folder
pickers, menus, keyboard shortcuts, and window behavior. Record the actions
you observed and run `scripts/validate.sh gui` for the GUI validation profile.
The existing Colima smoke test below still covers Linux and its native GTK
folder chooser.

### GUI-managed Docker smoke tests

For GUI-driven machine and project setup against the local Colima engine, run:

```bash
python3 scripts/acceptance-colima.py
```

The opt-in lane runs the actual Linux Tauri UI with WebDriver and the native
GTK folder chooser against the host Colima Docker socket. It uses a disposable
app home and a unique managed database. In the machine setup checklist it
chooses Docker and starts the local backend, waits for this computer to be
registered, then chooses the folder, creates the project and enters the app.
It never invokes setup/project commands directly. Component binaries and mock
AI executables are fixture prerequisites; backend configuration and projects
start absent. This does not verify the macOS WebView or component installer.
Screenshots/logs are retained under `test-output/colima-*`. Only test-owned
containers and the database volume are removed; build caches are retained.

The `Colima GUI project setup` job in `.github/workflows/acceptance.yml` runs
this same scenario on PRs targeting master, master pushes and manual runs.
On an Ubuntu 24.04 runner it starts a real Colima QEMU VM accelerated by KVM
with pinned Colima and Lima versions. The job downloads and validates the same
GUI runtime archive as the shards, then runs the prebuilt test against the
Colima engine without compiling inside the VM. Local runs can still compile
from the checkout. CI saves diagnostics and timings under `test-output/colima`.
The runner
cleans up its stack, and an always-run job step deletes the disposable Colima
VM and its data even after a test failure. This validates the Linux webview
against Colima, not the native macOS webview or first-install component flow.

The local-backend Docker smoke tests are ignored by default because they pull an
actual GHCR Sacrum image and create temporary Docker resources. Run them only in
an isolated Docker environment. They resolve the latest published backend from
the `backend-master/latest.json` manifest, just like fresh setup. Supply a distinct
official digest-pinned image for the update portion:

```bash
VERTEBRAE_TEST_SACRUM_UPDATE_IMAGE_REF='<second-official-sacrum-digest>' \
forge test -p gui --lib docker_smoke_fresh_stack_covers_provisioning_persistence_and_updates \
  -- --ignored --nocapture
```

This verifies PostgreSQL 18 logical replication, migrations, `/healthz`, generated
secrets and token seeding, log redaction, controller restart persistence, and an
approved Sacrum image update without database recreation. A separate Unix-only
adoption smoke test exercises the legacy `scripts/dev-backend.sh` contract. It
requires the explicit opt-in below, starts only when no `vertebrae-dev` stack or
volume already exists, and destroys the test-created legacy volume when complete:

```bash
VERTEBRAE_TEST_ALLOW_LEGACY_STACK=1 \
forge test -p gui --lib docker_smoke_adopts_dev_backend_without_reseeding_or_replacing_v17_volume \
  -- --ignored --nocapture
```

The default Rust and GUI test suites do not require Docker for local-backend
adoption. Unit and component tests use temporary application-data paths and
mocked Docker runners; they must not write the user's shared `config.toml`,
start or remove containers, or delete/replace volumes. The ignored adoption
smoke test is the only adoption-specific test that creates Docker resources,
and it is opt-in, requires an isolated Docker environment, and cleans up only
resources it created.

### GUI-managed Podman acceptance scenarios

The GUI acceptance runner includes a separate `@podman` phase using a real
Podman 5.6.2 engine and podman-compose 1.5.0. The final runner image contains
neither `docker` nor `docker-compose`; image build and entrypoint checks assert
their absence on disk. It starts
the GUI as a dedicated UID 1000 user with its own HOME, rootless storage and API
socket. No host container-engine socket is mounted. The disposable outer runner
is privileged to allow nested user namespaces; the test user retains SYS_ADMIN
inside that container for kernels that restrict unprivileged namespace creation.
The nested engine uses VFS storage and disabled cgroups. Without a systemd user
manager, a runner loop executes `podman healthcheck run` against the containers'
actual configured checks. This lane does not validate health-check scheduling by
a desktop service manager, desktop storage drivers, SELinux, macOS VM forwarding
or host restarts.

```bash
python3 scripts/acceptance.py gui
# Run just the Podman phase while iterating:
GUI_ACCEPTANCE_PODMAN_ONLY=1 python3 scripts/acceptance.py gui
```

The `local_backend_podman_*.feature` files invoke real Tauri commands to provision a stack,
authenticate with saved GUI settings, restart the application, and reopen the saved
installation. It checks loopback reachability and refusal of non-loopback TCP
ingress. A combined setup scenario provisions a fresh self-hosted backend,
creates and selects a project through the real GUI commands, verifies the project
exists in that backend, and checks it remains active after restarting the GUI.
Other scenarios cover saved identity, database/token preservation, cross-runtime refusal,
changed-storage refusal, missing-volume refusal without recreation, and refusal
to silently replace a missing legacy Docker Compose provider. A separate scenario
checks that fresh setup installed the latest manifest image and release metadata,
and that an already-current update is refused without changing containers or data. Poisoned
inherited engine/provider variables exercise explicit target selection. Engine
metadata, provider version and API/driver logs are saved under the run's
`podman/` output directory. Actual replacement between distinct image digests is
covered by the opt-in Docker and Podman smoke tests below.

### GUI-managed Podman smoke test

The adapter targets the configurations below. The Docker-hosted acceptance lane
verifies a real Linux rootless engine/provider pair; desktop and macOS machine
verification remain pending. Run and record the smoke test on each platform
before claiming desktop, VM forwarding, SELinux or restart compatibility.

| Configuration | Prerequisites | Current evidence |
|---|---|---|
| Linux rootless in isolated acceptance container | Podman 5.6.2, podman-compose 1.5.0, Linux arm64 | Seven real GUI scenarios / 51 steps passed, including fresh backend/project setup and latest-release verification; VFS, disabled cgroups, runner-scheduled health checks |
| Linux rootless, previous Docker Compose lane | Podman 5.6.2, standalone Docker Compose 2.26.1-4, Linux arm64 | Four real GUI scenarios passed in PR #501; retained compatibility unit tests |
| Linux native desktop rootless | Podman 5.6+, running user API socket, podman-compose 1.5+ or standalone Docker Compose 2.24+ | Mocked target/command/lifecycle tests; native-host smoke pending |
| macOS rootless machine | Podman 5.6+, running registered machine, rootless connection and shared app-data directory, podman-compose 1.5+ or standalone Docker Compose 2.24+ | Mocked machine/connection/restart-identity tests; real smoke pending |
| Windows or rootful Podman | Outside this integration | Rejected by runtime validation |

Version checks cover podman-compose 1.5+ and standalone Docker Compose 2.24+.
Saved installations keep their provider path and kind; omitted kind in older
schema-2 state means Docker Compose. Missing providers require restoring the
saved executable rather than automatically switching implementations.
Record additional tested engine/provider pairs in the table. The GUI only discovers
installed tools. Setup then validates the engine, saved connection and provider.
A stopped socket/machine requires the user to start it; a changed saved machine
identity (including SSH forwarding/connection details) is rejected rather than
silently retargeted. Test machine/host restarts and record whether the identity
remains stable on the chosen Podman release.

Use an isolated rootless engine/machine. The initial image resolves from the
latest `backend-master/latest.json` manifest; supply a distinct official Sacrum
digest for the update portion:

```bash
VERTEBRAE_TEST_PODMAN=1 \
VERTEBRAE_TEST_NON_LOOPBACK_HOST='<this-host-non-loopback-ip>' \
VERTEBRAE_TEST_SACRUM_UPDATE_IMAGE_REF='<second-official-sacrum-digest>' \
forge test -p gui --lib podman_smoke_provision_reopen_update_and_volume_preservation \
  -- --ignored --nocapture
```

This opt-in test creates a unique Compose project and app-data directory under
HOME (so it can be shared with the macOS machine), provisions PostgreSQL/Sacrum,
checks logical replication, seeds/authenticates, reopens using saved identity,
updates Sacrum, verifies a database sentinel/token/volume survive, and checks
loopback container bindings, refusal of TCP ingress on the supplied non-loopback
host interface, and log redaction. It cleans up only its own project
and database volume and does not write the user's client configuration.
Ordinary tests use fake runners and temporary paths and never start Podman.

Real-platform verification must also confirm **host** loopback reachability and
rejection of non-loopback ingress (including macOS VM forwarding), SELinux and
shared-file access, restart persistence, missing/foreign-volume refusal, and
Docker/Podman coexistence. Container inspection alone cannot prove host/VM
network isolation. Defaults, SSH machine fields and JSON formats follow the
current [machine inspection](https://docs.podman.io/en/stable/markdown/podman-machine-inspect.1.html)
and [info](https://docs.podman.io/en/stable/markdown/podman-info.1.html)
contracts, which still require real-platform verification.

## Linting and Formatting

```bash
# Format code
forge fmt

# Check formatting without modifying files
forge fmt --check

# Run clippy linter (quiet mode)
forge clippy --quiet

# Run clippy treating warnings as errors (used in CI/pre-commit)
forge clippy --quiet -- -D warnings
```

## Pre-commit Hook

The git pre-commit hook runs all quality checks automatically. See [Git Hooks](git-hooks.md) for setup.

Checks run in order:

1. `forge fmt --check` — formatting
2. `forge clippy --quiet -- -D warnings` — linting
3. `scripts/validate.sh rust-coverage` — tests + coverage >= 75% (via `forge test --llvm` + `forge llvm-cov`)
4. `bun run test` (in `crates/gui`) — React tests

### Timed acceptance runs with reusable caches

Use Python 3 on the host to run the isolated Docker stack:

```bash
python3 scripts/acceptance.py              # CLI, GUI, daemon; all results collected
python3 scripts/acceptance.py gui          # One suite
GUI_ACCEPTANCE_SCREENSHOTS=all python3 scripts/acceptance.py gui
python3 -m unittest discover -s scripts/tests -p test_acceptance_runner.py
```

GUI shards use the measured feature durations in
`scripts/gui-feature-timings.json`. To refresh them, pass logs from successful
Acceptance Tests runs or the `gui-timings.jsonl` files from their GUI shard
artifacts:

```bash
gh run view <run-id> --log > acceptance.log
python3 scripts/refresh-gui-feature-timings.py acceptance.log
```

The refresh sums median scenario durations for each complete feature. Features
with missing or ambiguous samples use the existing work estimate on the
millisecond scale. The initial weights come from Acceptance Tests run
`45976759580`.

The runner creates a unique Compose project for every invocation and always
tears it down, including its database and temporary GUI node_modules volume.
The cache overlay keeps Cargo downloads, compiled targets, Rust toolchains,
Forge objects, and Bun downloads in external Docker volumes. These survive runtime teardown.
Local cache identity derives from the checkout path; GitHub-hosted CI supplies
the run ID and attempt through `VTB_ACCEPTANCE_CACHE_KEY`. CI named volumes last
for that disposable job; the job-private build directories described below can
be restored across runs. The runner prints the resolved cache name.
To benchmark an empty cache, supply a new key; reuse that key for warm runs.
Only remove these named cache volumes when no run is using them.

Runner images contain only system packages and tools; the checkout is mounted
and compiled inside the container, so feature files and acceptance crates never
require an image rebuild. Each image is tagged
`ghcr.io/camonz/vtb-acceptance-<suite>:<Dockerfile digest>`. The runner uses a
local copy, then pulls the published tag for the Docker host's platform, and
builds locally only when neither exists. Published images are amd64, matching
the CI runners, so other hosts build natively.

In CI, the reusable `.github/workflows/acceptance-images.yml` workflow resolves
one image per invocation. Each suite calls it independently before building its
runtime. The shards use that image and runtime, as does Colima for GUI. A
registry hit hands off the tag's current digest and the Docker platform, read from
manifest metadata in the `image-<suite>-resolve` phase without downloading layers.
A tag that is missing, unreachable or has no image for the platform builds once and
uploads a Docker archive for that run. Malformed metadata fails the job. Consumers pull by digest or verify the archive
checksum. The suite runtime manifest binds the build to that portable identity. On pushes to
`master`, a separate job publishes the already-built image to GHCR. Pull
requests use read-only registry access for preparation and can load the
workflow artifact without publishing.

Homelab runner pods set `VTB_GHCR_CACHE` to the `host:port` of an anonymous
HTTP proxy for GHCR. After validating the handoff, `--load-image` pulls the
pinned digest of a public runner image through that proxy, in the
`image-<suite>-cache` phase. If that fails or exceeds six minutes, it pulls the
same digest from GHCR in the `image-<suite>` phase. The runtime identity is the
digest in both cases, and the `Prepared runner` log line names the source.
Preparation resolves mutable tags against GHCR and publishing needs credentials, so
neither uses the proxy. On a cold cache or after a tag update, the first consumer's
pull makes the proxy fetch the missing layers. GitHub-hosted runners, Colima and archive handoffs are
unaffected.

For timing comparisons, sum `build_count` in each suite's handoff
`runner.json`. On the previous workflow, count `image-<suite>-build` phases
across the acceptance run and its independent publisher. Measure time to first
shard from the run attempt's start to the earliest `Run acceptance suites`
step start. Measure total acceptance time from the same start to the completion
of `Acceptance Tests`, and record workflow completion separately if another job
finishes later. Compare cold and warm runs on the same runner pool and record the
run IDs, changed image inputs, and build-cache hits or misses. Compare the
GUI build job’s creation and start times with those of CLI and daemon shards on
`homelab` to see whether they queue ahead of it.

Set `VTB_ACCEPTANCE_REGISTRY` to use another registry locally. If a Dockerfile
starts to `COPY` files, include them in `image_ref()` in `scripts/acceptance.py`.

The backend image defaults to `ghcr.io/camonz/sacrum:master`. To test an
unmerged Sacrum branch, build its checkout under a local tag and select it with
`SACRUM_IMAGE` for that run only; the shared `master` tag stays untouched:

```bash
docker build -t sacrum:local <sacrum-checkout>
SACRUM_IMAGE=sacrum:local python3 scripts/acceptance.py daemon
```

`SACRUM_IMAGE` applies to both the `sacrum` and `seeder` services, so the
seeder always evaluates against the schema the server migrated. Direct
`docker compose` commands honor it too.

The runner uses nonblocking Unix file locks on both the checkout and cache
identity. A second run that would modify the same staged sidecars, frontend
files, or compiled binaries fails with a clear message. Independent worktrees
with different cache identities can run independently. Direct `docker compose`
commands remain available, but do not use the cache overlay or these locks;
do not overlap them with a managed run in the same checkout.

Logs, failure screenshots, and JSONL timings are written to a unique directory
under `test-output/`, or to `VTB_ACCEPTANCE_OUTPUT` when explicitly supplied.
Use a distinct output directory for each run. CI uploads this directory even
when a suite fails. Runner timings separate image preparation, backend startup,
seeding, each suite, and cleanup. Entrypoint timings separate compilation from
scenario execution; the latter includes an incremental Forge build check.
GUI timings additionally record setup, scenario, cleanup, and screenshot costs.
Scenario timing includes setup and cleanup; do not add these nested measurements
together when computing total wall time.

GUI navigation and project setup wait for the expected route, visible page
content, and selected project. Each scenario owns its app/WebDriver session.
Setup waits for the app's initial routing to show its project row instead of
interrupting the initial document load with another navigation.
The after-hook closes it after failure diagnostics and before backend cleanup,
including setup failures. Steps within a scenario share the session, including
explicit reload and restart checks. This prevents a failed WebKit network process
from cascading cancelled document loads into later scenarios. Project-row timeouts
report the current page URL, title and text alongside the failure screenshot.
Setup also creates a temporary task, observes two
distinct title updates through the live list, then deletes it and waits for its
removal. This closes the gap between page rendering and channel subscription;
the first observation alone could come from the initial fetch. The task remains
tracked for fallback cleanup if readiness fails. Interaction targets must be visible and enabled;
subsequent assertions wait for their required state. The waits probe immediately
and share a bounded deadline, including slow WebDriver requests. Failure
screenshots are enabled by default; `GUI_ACCEPTANCE_SCREENSHOTS=all` restores
per-action diagnostics. Mock delays that test cancellation remain intact.

Local suite execution remains sequential by default. CI has one runtime build job
per suite (CLI, daemon and GUI), followed by two CLI, six daemon and eight GUI
shards. Producers compile the app/components, mocks and the suite's test executable
once. The GUI bundle also carries its installed frontend dependencies. Each
producer uploads a compressed runtime artifact; every shard in that suite downloads
that same artifact and runs the compiled test executable directly. Shards do not
invoke Cargo or npm install, and there is no compilation fallback for a missing or
mismatched bundle. Colima starts after GUI image preparation. It boots its VM
and loads the runner image while the GUI runtime builds, then waits for the
runtime upload before downloading the artifact and running the test. Colima
uses GitHub-hosted Ubuntu 24.04 because its QEMU guest stalled loading images
on Ubuntu 26.04.

Acceptance execution uses both GitHub-hosted runners and the Linux x64 `homelab`
scale set. CLI shards 1 and 2, daemon shards 2 to 5, and GUI shards 5 and 6 target
`homelab`; the other eight execution shards remain on `ubuntu-latest`, including
every GUI shard with rootless Podman backend scenarios (2, 3 and 8). The GUI
runtime producer also targets `homelab`; CLI/daemon producers, Colima, and the
summary remain on GitHub-hosted runners. Fork pull requests use GitHub-hosted
runners for every build and shard. There is no matrix-wide concurrency cap:
the home-lab scale set limits its own jobs without throttling GitHub-hosted shards.
See [homelab capacity](#homelab-capacity-under-overlapping-runs) for the queueing assessment.

Both runtime producers and execution shards install Docker Compose v2.38.2
before verifying it. This matches the existing GitHub-hosted runner version and
provides the missing CLI plugin in the ARC runner container; the DinD sidecar
provides its separate Docker daemon.

The home-lab runners use a privileged Docker-in-Docker daemon per disposable
runner pod, with shared ephemeral workspace paths for the runner and daemon.
Its Docker cache volumes are discarded with that daemon rather than retained
on the node's host Docker engine. Keep the runtime platform checks: the current
GitHub-built bundles require a Linux amd64 Docker engine on the consuming runner.

#### Homelab capacity under overlapping runs

Eight of 16 shards plus the GUI build need nine homelab jobs per trusted run, so
the pool must have eight runners before this routing is used. The figures below
replay the 27 complete acceptance runs that overlapped another run between
2026-12-27 20:00 and 2026-12-28 16:35 UTC. They are **projections, not
measurements of the new routing**. The previous routing sent three shards, the GUI
build and the Linux release build to four runners.

| Routing and pool | Homelab wait, mean / p50 / p90 (min) | Acceptance duration, p50 / p90 (min) | GitHub-hosted job minutes per run |
|---|---|---|---|
| Previous, 4 runners (observed) | 3.2 / 1.8 / 8.4 | 16.6 / 32.0 | 77.9 |
| Previous, 4 runners (replayed) | 3.1 / 2.6 / 8.0 | 17.1 / 22.4 | 77.9 |
| New shards, 4 runners | 22.7 / 18.8 / 47.6 | 43.1 / 100.0 | 65.7 |
| New shards, 8 runners, Linux release build kept | 2.1 / 1.2 / 5.4 | 17.4 / 23.4 | 65.7 |
| **New shards, 8 runners, no Linux release build** | **1.6 / 0.3 / 4.2** | **16.8 / 21.5** | **65.7** |

The replay takes job creation, start and completion times from the GitHub jobs API
and queues homelab jobs first in, first out. It adds 90 seconds of runner turnover
per job, which reproduces the observed mean wait. Moved shards are lengthened by
the difference seen between the two runner types: 1.8 times for CLI and daemon,
1.3 times for GUI. These ratios compare different shards, so they are approximate.
GitHub-hosted queueing is kept as observed, and the replay understates the
observed p90 duration.

Bottlenecks to watch:

- One run can occupy most of the pool. Overlapping runs still queue, with a worst projected
  wait of 13 minutes. If homelab jobs also slow down by 25% when eight run at
  once, the mean wait becomes 2.0 minutes and p90 duration 26.1 minutes.
- A delayed GUI build delays all eight GUI shards, because it shares the pool with
  the shards and has no priority.
- Homelab starts the backend more slowly: 26 to 37 seconds in run 52339580917,
  against 14 to 19 seconds on GitHub-hosted runners. That exposed a startup race.
  Postgres passed a Unix socket health check while its temporary `initdb` server
  was running, then restarted under Sacrum's migration. The health check now uses
  TCP. Sacrum exited during startup on homelab in that run and in two earlier ones
  (51962874530 and 51978776857). Their Sacrum logs were not kept, so the race is
  the likely cause rather than a proven one. A failed backend start now saves
  `backend-logs.log` with the shard diagnostics.
- Fewer than eight available runners is the largest risk. With four, the replayed
  queue keeps growing during busy periods.

The first live run of this routing, pull request run
[52339580917](https://github.com/CamonZ/vertebrae/actions/runs/52339580917), had
homelab waits of 0.4 minutes on average and at most. GitHub-hosted jobs waited 5.1
minutes on average and up to 10.8. The run took 32.2 minutes and used 50.9
GitHub-hosted job minutes. CLI shard 1 failed at backend startup, so its time is
short. In this run the GitHub-hosted queue, not homelab, was the bottleneck. One
run is not enough to confirm the projections.

After rollout, repeat the comparison on at least ten overlapping trusted runs.
Use `gh api --paginate "repos/CamonZ/vertebrae/actions/runs/<run-id>/jobs?filter=all"`:
wait is `started_at - created_at`, homelab jobs have the `homelab` label, and
hosted minutes sum the durations of the remaining jobs. If p90 wait exceeds the
previous 8.4 minutes, return GUI shards 5 and 6 to `ubuntu-latest` first.

Bundles contain only runtime executables, GUI dependencies and a manifest bound
to the suite, source-content fingerprint, runner image and Docker platform. The
runner checks that identity before starting a backend. A checkout changed during
build is rejected. Producers create no database; shards own separate checkouts,
Compose projects/databases, runtime homes, GUI/browser state, mocks and diagnostics.
The required summary depends on both producers and shards, including build failures.
Each suite’s runtime upload must succeed before its shard matrix starts. A
GitHub-hosted job checks the upload status while the producer can finish saving
its cache. The summary waits for all producers and shards.

Build once and run an individual shard locally:

```bash
VTB_ACCEPTANCE_OUTPUT="$PWD/test-output/gui-runtime" python3 scripts/acceptance.py gui --build-only
python3 scripts/acceptance.py gui --prebuilt "$PWD/test-output/gui-runtime/runtime.tar.gz" --shard-index 1 --shard-count 8
```

Acceptance producers restore Cargo and Bun downloads, the Forge store, and the
native object cache. Each producer builds in a job-private target directory.
Pushes to `master` save a new acceptance cache only when no entry matches its
exact key. CI Rust checks, TLA+ trace conformance,
acceptance producers and release builds expire Forge store entries older than
seven days before saving. The previous 2 GB limit removed recently compiled units
from larger stores even when it freed very few bytes.

For a warm-run comparison, check the matched restore key, the Forge reuse count
at the start and end of the job, and the units and bytes removed by GC. Compare
the build phase durations and the archive transfer times separately.
`VTB_ACCEPTANCE_BUILD_CACHE_DIR` enables bind mounts for producer caches.
Acceptance keys include runner platform, suite, toolchain and image inputs, and a
hash of the lockfiles, Cargo manifests and `docker/acceptance-build.sh`. The commit
is not part of the key: Forge recompiles changed workspace crates on every hit, and
per-commit entries added almost no units while evicting each other from GitHub's 10 GB
repository limit. A changed dependency input restores the latest entry for the same
toolchain and saves one new entry from `master`.

#### Garage build cache

Homelab producers restore from Garage, the S3 store on omarchy, before GitHub's cache.
`scripts/acceptance_cache.py` uses the runner's `CI_S3_ENDPOINT` with path-style
requests to the `ci-vertebrae` bucket. The infrastructure contract is
`docs/homelab-runner-cache.md` in `CamonZ/tradebananas_infra`.

- **Entries** are named `build/<suite>/<cache key>/<SHA-256>.tar.zst`, with the same key
  as the GitHub entry. A restore takes the exact key, or else the newest entry for the
  same suite and toolchain. It verifies the checksum before extracting, and extracts
  beside the cache directory so a failure leaves nothing behind.
- **Fallback:** any Garage hit skips the GitHub download. Missing credentials, a miss, an
  outage, a timeout or a corrupt entry continue to `actions/cache`, then to a clean
  build. Runners without `CI_S3_ENDPOINT` go straight to `actions/cache`.
- **Saves** run only on pushes to `master` without an exact hit in Garage. A successful
  Garage save skips the GitHub one. An exact GitHub hit still seeds Garage. A corrupt
  entry is deleted and replaced by the next save.
- **Retention:** each suite keeps its two newest entries within its own budget: 2 GiB for
  CLI, 2 GiB for daemon and 4 GiB for GUI. Separate budgets keep concurrent saves
  inside the 18 GiB bucket quota, which the [CI build caches](#ci-build-caches-on-homelab) share.
- **Credentials:** `CI_S3_ACCESS_KEY_ID` and `CI_S3_SECRET_ACCESS_KEY` are repository
  Actions secrets, set by an operator as the infrastructure document describes. Only the
  restore and save steps receive them, and fork pull requests never do. The key can
  write, so the `master` restriction is enforced by the workflow and script, not by
  Garage. Anyone who can push a branch to this repository is trusted with it.

The job summary records the source, restored key, archive size, download, extraction,
build, packaging and save durations. Take end-to-end times from the jobs API. For
comparison, GitHub cache restores in run 52413036263 took 90s for CLI (689 MB), 79s for
daemon (700 MB) and 170s for GUI (1.56 GB).

#### CI build caches on homelab

Rust coverage, TLA+ trace conformance, the Lean dependency build, every Lean proof and
the history window model run on `homelab`. Fork pull requests run them on
`ubuntu-24.04`. Each job installs the packages that the homelab runner image lacks.

These jobs cache through `.github/actions/restore-build-cache` and
`.github/actions/save-build-cache`, which use the same script, bucket and credentials as
the acceptance builds. `CI_CACHES` in `scripts/acceptance_cache.py` lists what each cache
holds. Restores try Garage, then GitHub, then start from an empty directory. Saves run only
on pushes to `master`, and go to GitHub only when Garage did not store the entry.

| Suite | Jobs | Cached paths | Budget |
|---|---|---|---|
| `coverage` | Rust coverage | `cargo/registry`, `cargo/git`, `forge/store` and `ccache` in `$RUNNER_TEMP/build-cache` | 2 GiB |
| `conform` | TLA+ trace conformance | The same paths as `coverage` | 3 GiB |
| `lean` | Lean dependency build (saves), Lean proofs (restore only) | `bin`, `cache/hax`, `cache/charon`, `elan/bin`, `elan/settings.toml`, `elan/toolchains` and `lean/.lake/packages` in `target/verification` | 3 GiB |
| `bun` | History window model | `~/.bun/install/cache` | 1 GiB |

Each suite keeps at most its two newest entries within its budget. All budgets add up to
17 GiB of the 18 GiB quota.

One run needs at most seven `homelab` runners for these jobs: four at the start, then the
five proofs beside any Rust job still running. With the nine that an acceptance run needs,
one push uses the whole pool of 16, so overlapping runs queue.

`python3 scripts/acceptance_cache.py describe <suite>` computes the key. Keys other than
`bun` start with `ci-<suite>-<hash of the path list>-<OS and version>-<architecture>-`.

- **`coverage` and `conform`** add a hash of `rust-toolchain.toml`, `.cargo/config*`,
  `scripts/install-forge.sh`, the Cargo profiles, and the `CARGO_PROFILE_*`,
  `CARGO_INCREMENTAL` and `RUSTFLAGS` variables. Only entries that match up to here are
  restored. The rest of the key is a hash of `Cargo.lock` and the commit, so each `master`
  push saves an entry and the next commit starts from the newest one. Forge and ccache
  check their inputs on every hit and recompile what changed. `.github/actions/setup-cached-forge`
  installs Forge in `/var/lib/forge`, because Forge refuses a plugin below a world-writable
  directory such as `/home/runner` on `homelab`, and keeps only its store in the cache. It also
  turns off Forge's native caching, which identifies the compiler per machine and so
  never hit on a new runner, and puts ccache in front of the compilers with
  `CCACHE_COMPILERCHECK=content` instead.
- **`lean`** adds `python3 scripts/check-lean.py --deps-key` and is only restored exactly.
- **`bun`** reuses the GitHub key of the GUI jobs, so its GitHub fallback stays current.

The caches hold compiled inputs only. Tests, trace checks, extraction, proofs and axiom
checks run every time. The Lean project archive passes between jobs of one run as a
GitHub artifact and is never stored in Garage.

A pull request that changes the Lean pins does not save its dependencies. Each of its
Lean proof jobs then builds them again.

**Debug information.** The two Rust jobs set `CARGO_PROFILE_TEST_DEBUG=0`, and coverage
also sets `CARGO_PROFILE_DEV_DEBUG=0` like `scripts/validate.sh rust-coverage`. No job
needs DWARF: coverage reads LLVM's own source mappings, panics keep their file and line, and
Charon takes source positions from the compiler. Local profiles keep `line-tables-only`.
To debug a conformance test with symbols, run `scripts/validate.sh tla-conform` locally.

The figures below come from 2027-01-01, with the workflow run by `act` in the public Actions
runner image with Garage v2.6.0, 6 CPUs and 8 GB of memory on ARM64. They are **not homelab
timings**. Every run used a new container.

| Job step | Cold | Warm | Warm reuse |
|---|---|---|---|
| Conformance build and checks | 197s | 71s | 718 of 718 native objects, 807 Rust units; 36 compiled |
| Coverage build, tests and report | 412s | 326s | 857 of 857 native objects, 331 Rust units; 238 compiled |
| Lean extraction and dependency build | 315s | 65s | Dependency download skipped (91s to 0s) |
| GUI dependencies for the history window model | 140s | 1s | All packages |

| Conformance, same revision | `line-tables-only` | `CARGO_PROFILE_TEST_DEBUG=0` | Change |
|---|---|---|---|
| `target/debug` | 5.90 GB | 3.78 GB | -36% |
| Test executables | 1.72 GB | 0.56 GB | -67% |
| Garage archive | 1,215 MB | 941 MB | -23% |

Coverage already compiled without debug information, so its size did not change: 9.50 GB
of output and a 380 MB archive. Its totals stayed at 239,101 regions, 18,412 functions and
158,986 lines, with 86.8% of lines covered here and on the previous hosted run. The Lean
archive is 1.57 GB, including the Lean toolchain, and the Bun archive is 159 MB.

#### Runtime artifact delivery

Suite runtimes stay on GitHub Artifacts. In ten successful runs from 2026-12-28 and
2026-12-29, `Download suite runtime` had a median of 37s on homelab and 7s on
GitHub-hosted runners. Reducing every homelab download to 5s would have finished the
last shard a median of 18.5s earlier, and at most 85s, in runs of about 16 minutes.
Hosted shards often finish last, and they need the GitHub upload regardless. A Garage
copy would also add an upload before the shards start. One run's three bundles total
590 MB, so even two days of them would not fit beside the build caches in the bucket.
Revisit this if homelab downloads become a larger share of the critical path.

`actions/cache` also separates entries by its literal paths and compression. Entries
written with gzip are not restored on a runner with zstd, and homelab and
GitHub-hosted runners do not share entries because their temporary directories
differ. The first run after either changes is a cold build, not an eviction. Fork
pull requests run hosted without a matching entry and build cold. The job summary
records the restored key and whether zstd is installed. Confirm `cache.tzst` in the
restore and save logs.

`.github/actions/setup-compose` keeps the runner's Docker Compose when it is exactly
the pinned version and installs that version otherwise.
Local source runs compile with Forge in the runner container and persist its store
and native cache in the named Forge volume. GUI source runs use Bun for the frozen
install, sidecars, and Vite. Explicit cache directories are locked, as
are the checkout and named-volume cache identity. Runtime databases and GUI
node_modules volumes remain disposable; the producer's temporary dependency volume
is removed after packaging.

The target is roughly five minutes per shard, including artifact download, setup,
tests and cleanup. The suite build and cold cache misses are additional
workflow time. Confirm the target using subsequent hosted CI durations; local
verification does not establish a five-minute hosted average.

Run one partition explicitly (indexes are one-based):

```bash
python3 scripts/acceptance.py gui --shard-index 1 --shard-count 8
```

Feature paths are discovered recursively. CLI files remain sorted and distributed
round-robin. GUI and daemon files use deterministic largest-first assignment to
the least-loaded shard, estimating work from step, scenario and table-row counts.
Each feature belongs to exactly one shard, preserving scenario/feature setup and
the GUI's serial browser lifecycle. Existing `@skip`, Colima and Podman filtering still
applies within each partition; the Podman phase receives the same feature glob.
Empty/invalid partitions fail before containers start. Generated globs retain
braces even for a single feature, so globwalk does not treat an absolute
filename as a traversal root and silently run zero scenarios. `shard-manifest.json`
records the selected feature paths alongside the normal diagnostics. Source weights
are estimates, not measured durations, so one long feature can still dominate.
Adding features can rebalance partitions. Do not run shards concurrently in the
same checkout/cache: the runner's exclusive locks remain enforced.

CI also runs Rust validation/coverage, GUI static checks, and four Vitest file
shards independently. Each Vitest shard runs under Bun with at most two workers; the full property
case counts and assertions are retained. Rust coverage stays in one job to preserve
the aggregate 75% gate without duplicating tests or incorrectly combining partial
coverage. The `Check & Test` and `Acceptance Tests` aggregate jobs require every
constituent job to succeed, including failed/canceled shards (`fail-fast: false`).
Colima retains its existing independent required check.

The existing dev/test optimization profiles are retained until a controlled
benchmark demonstrates that aligning them improves total build-plus-test time.
Use `scripts/bench-forge-build.py` and the baseline report in
[Forge Build Benchmarks](forge-build-benchmarks.md) to measure cold, no-op,
leaf-edit, shared-edit, concurrent-checkout, and CI stage timings without
mutating developer caches.

## Formal verification

The full profile and CI's Check & Test aggregate require the Lean and TLA+ checks.
Run them on Apple Silicon macOS or x86-64 or ARM64 Linux with rustup, curl,
shasum, tar with zstd support, Git, Python 3.11+ and npm. Allow several gigabytes
for the initial downloads and builds. The Lean check installs cargo-hax 0.5.1
and elan 4.5.0 under the repository's target directory. Charon installs its
nightly toolchain through rustup. Hax and Mathlib also use user caches.

The [Lean driver](../scripts/check-lean.py) lists the proofs for both local
validation and the CI matrix. It extracts each Rust crate into Lean and checks
that the toolchain and Lake dependency pins agree. One Lake build compiles the
imports of every proof obligation in a shared workspace under
`target/verification/lean`.

On a cold workspace or after a toolchain/dependency change, the driver
materializes pinned Lake packages, runs targeted `lake exe cache get` for the
Mathlib modules imported by `aeneas`, `hax`, and the proof projects, compiles
shared dependencies (`aeneas`, `hax`/`CoreModels`, and extracted modules), and
records a `.vtb-deps-key.json` stamp under `.lake/packages`. On a warm run whose
stamp and manifest-resolved package build directories match, it skips package
hydration and reuses the compiled `.lake/packages` outputs directly while still
regenerating every Rust extraction and rebuilding project modules.

In CI, `lean-build` and `formal-lean` share the `lean`
[build cache](#ci-build-caches-on-homelab), keyed by
`python3 scripts/check-lean.py --deps-key` from `scripts/install-lean.sh`, each
project's `hax.toml`, `lake-manifest.json`, and proof Mathlib imports. It holds
the extraction tools, the Lean toolchain and `target/verification/lean/.lake/packages`.
Charon's nightly Rust toolchain is installed by rustup on each run. `lean-build` hands a
project-only `lean-project.tar.zst` archive (a few megabytes, excluding
`lean/.lake/packages`) to each `formal-lean` matrix job. If the dependency cache
misses in `formal-lean`, `--prepared` falls back to cold hydration and rebuilds
dependencies before verifying the proof and its `Check.lean` axiom check. All
matrix jobs must pass, and a failure leaves the other jobs running.

Use `python3 scripts/check-lean.py --list` to see the proof names and
`python3 scripts/check-lean.py --deps-key` to inspect the dependency cache key.
For an individual proof, run `python3 scripts/check-lean.py turn-delivery`. To
reproduce the CI split locally, run `python3 scripts/check-lean.py --prepare`
followed by `python3 scripts/check-lean.py --prepared turn-delivery`. Repeat
preparation after changing Rust inputs, proofs, or dependencies.
Unit tests in `scripts/tests/test_check_lean.py` cover key determinism,
invalidation, warm reuse, cold fallback, and the CI workflow cache contract.

### Replay verification

The [extraction crate](../verification/replay/Cargo.toml) compiles the same
[page calculation](../crates/harness/src/runtime/replay/bounds.rs) used by
TranscriptReplay. Hax regenerates Lean via Charon and Aeneas on every run.
Keep the Lake manifest in sync with the pins in
[hax.toml](../verification/replay/hax.toml) when upgrading dependencies.

The [Lean proof](../verification/replay/proofs/lean/Replay/Verification/ProofObligations.lean)
covers any finite event list, in-range cursor and positive page size. Each
page contains exactly the smaller of the limit and the remaining count.
The cursor decreases whenever events remain. The older prefix followed by
the page reconstructs the original prefix, and the continuation flag agrees
with the presence of older events. The axiom check permits only propext,
Classical.choice and Quot.sound. This trusts extraction and the Rust models.
Cursor decoding, storage reads, cache memory and rendering remain outside
the theorem.

The [TLA+ model](../crates/gui/src/chat/model/HistoryWindow.tla) checks
window contiguity and stale responses for the configured finite state space
using everystate. Disabling the guard must specifically violate Fresh.
[install-everystate.sh](../scripts/install-everystate.sh) pins the version for
every check and installs it once per checkout. CI also puts it on PATH before the
coverage run, so the trace conformance tests in `vertebrae-chat-runtime` never
download it.

Run `scripts/check-gui-chat-tla.sh` for the
[gate chat, streamed text and run navigation models](../crates/gui/src/chat/model/README.md#gate-chats-streamed-text-and-run-navigation).
It records traces from the production store and hooks, checks that they conform,
and checks that recorded faulty traces do not. It needs the GUI dependencies.

The [registration retry model](../crates/gui/src/machineSetup/model/README.md)
checks that each token saved for a backend starts at most one automatic
registration while saves, checks and registrations overlap.
`scripts/check-registration-retry-tla.sh`, part of the tla profile, checks the
model, its negative controls and traces recorded from the machine setup hook.

The [catalog outbox model](../verification/catalog-outbox/README.md) checks
offline delivery of chats and review threads: lost replies, refusals, deletions,
cache loss and a background pass that a newer edit overtakes. Run
`python3 verification/catalog-outbox/check.py` for the model, its negative
controls and the committed traces, and add `--conform` to record and check
production runs instead.

The [dictation model](../verification/dictation/README.md) checks two sessions
and two drafts with late, repeated and reordered results. Run
`python3 verification/dictation/check.py` for the model, its negative controls
and the rejected traces. Add `--conform` to record and check production runs of
the service, or `--composer` for those of the chat composer.

The [speech model installer](../verification/parakeet-install/README.md) checks
two pinned revisions with overlapping retries, cancels and restarts. Run
`python3 verification/parakeet-install/check.py` in the same two ways.

The [schema migration model](../verification/schema-migration/README.md) checks
an older release that migrates a store while a newer one takes it further. Run
`python3 verification/schema-migration/check.py` in the same two ways.

The [gate answer checks](../verification/gate-answer/README.md) cover an answer
delivered more than once on its way to the next step's prompt. Run
`python3 verification/gate-answer/check.py`, or add `--sacrum` to render fixture
and generated answers with a Sacrum release, which needs Docker.

The [project registry model](../verification/project-registry/README.md) checks that
no registered project is lost while the projects move from `config.toml` to
`local-chat.db`. Run `python3 verification/project-registry/check.py` in the same two
ways.

The [project cache models](../crates/gui/src/query/model/README.md) check
project switches, delayed replies, live events, reconnects and the owners of
runs against the TanStack Query cache. Vitest drives the production queries and listeners
through random schedules and compares fixed ones with committed traces.
`scripts/check-project-cache-tla.sh`, part of the tla profile, checks the
models, their negative controls and those traces. It also requires traces
recorded before a fix to be rejected. After an intended change in ordering,
run the four model tests with `-u`, then run the script.
