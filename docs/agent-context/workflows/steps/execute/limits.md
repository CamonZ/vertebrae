# Execute limits and cancellation

Purpose: understand Rhai worker capacity, how scripts and their commands stop.
Use this when: overflow, limits, cancellation, isolation, commands, or provider setup.

Concurrency is controlled by the backend dispatcher. The daemon does not impose
an active or pending attempt ceiling. Work runs off Tokio async workers;
cancellation stops evaluation and any in-flight host call, and the worker
settles before a terminal result is persisted. An attempt cancelled before its
blocking evaluation starts never evaluates.

There are no general limits: no deadline, operation limit, or script, context,
result, string or collection size cap. Rhai's default expression and call depth
guards stay. Cancellation is the only way to stop a long or stuck script. The schema
validator compiles once inside the admitted blocking worker.
Compilation/validation cannot be interrupted by Rhai callbacks: cancellation is
checked around these phases, and the attempt is not reported settled until the worker settles.
The entire context is checked before queueing; it is never truncated. Context integers must be within
the signed 64-bit range (-9223372036854775808 through 9223372036854775807).
Larger JSON integers fail with their JSON pointer rather than being rounded to
floating point. Exact limits and ownership
are maintained in repository `docs/architecture.md` and
`crates/daemon/src/script_worker.rs`.

Scripts cannot load file modules or use dynamic eval. Host functions call
services directly from the worker thread, scoped to the execution's project,
and raise a catchable `#{ kind, message }` error (`not_found`, `invalid`,
`cancelled`, `transport`, and `unavailable` when `vtb::code::score` has no
usable local scorer). Writes are not undone on failure or cancellation.
Each attempt uses a fresh Engine/Scope. Cancellation is cooperative; there is
no AST cache. Execute requires no provider binaries or credentials.

The pure `vtb::regex` and `vtb::time` helpers have per-call limits documented
in [regex and time helpers](regex-time.md), and `vtb::json` in
[JSON and text helpers](json-text.md). These caps constrain those operations;
they do not add global script or context limits.

`vtb::cmd::run` commands run as the daemon user with its permissions and
environment, outside any sandbox. `PATH` is the user's login-shell PATH, as for
provider steps; pass `env` to add or override variables; an explicit `cwd` is not confined to the
worktree. A command has no timeout or output cap and occupies its worker
until it exits. Cancelling the step sends
SIGTERM to the command's process group, SIGKILL after a short grace period, and
reaps it before the slot is released; it raises `cancelled` and does not undo
side effects. Background processes a command leaves in its group are killed when
it exits.

By default, `vtb::cmd::run` previews stdout in the session log and run trace.
Pass `#{ log_stdout: false }` to suppress previews for one command. This leaves
the exit code, complete stdout and stderr, and explicit log calls unchanged.

The daemon groups complete lines into ordered records of up to 8 KiB of content, flushing
after 40 ms or at EOF, including a final unterminated line. A newline separates
lines within a record. CRLF becomes LF and invalid UTF-8 is decoded lossily.
An oversized line gets its own record. The daemon appends
` … [stdout line truncated]` after the retained content, so the marker can
bring the record above 8 KiB. Command capture remains uncapped.

Delivery is best effort. A full 256-record queue skips new batches without
blocking the command and the daemon warns with the skipped line count.
Retries reuse the same record key. Before reporting completion, the daemon
waits up to two seconds for acknowledgements. Cancellation skips that wait.
The daemon stops the writer and warns with the count of unconfirmed records,
including any in-flight request that Sacrum may already have received.

Use `vtb::log::info("message")` to write a message to the same attempt without
running a command. Each call creates a separate record, even for repeated
text. It waits for Sacrum to accept the record or for the attempt to be
cancelled, and accepts strings up to 8 KiB in UTF-8. Session logs are visible
to project members who have access
to the run, so keep secrets out of messages and command stdout.

Sacrum owns retries; the worker does not select transitions or start new attempts.

## Related
[Settings](settings.md) · [Concurrency](../../../running/concurrency.md) ·
[Failure table](../../../debugging/failure-table.md)
