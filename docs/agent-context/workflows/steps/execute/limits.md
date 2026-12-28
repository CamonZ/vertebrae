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
usable local scorer or `vtb::reviews` cannot reach a review). Writes are not
undone on failure or cancellation.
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

Use `vtb::log::info("Checking worktree")` to send a text update to the run
trace. Each call creates a separate record, even for repeated text. It waits
for Sacrum to accept the record or for cancellation. Messages can contain up
to 8 KiB of UTF-8 text.

Each successful `vtb::cmd::run` launch records one tool call with the program
and ordered arguments. A completed call means the process started successfully.
The exit code is available to the script when the process ends.
The trace omits command options, stdin, stdout and
stderr. The script still receives the full command result. The legacy boolean
`log_stdout` option is accepted and has no effect.

Project members with run access can see messages and arguments, including
inline shell scripts. Common credential flags such as `--token` and
`--password` have their values masked, but arbitrary arguments and shell
source can contain secrets. Keep secrets out of both. Use stdin for sensitive data.

Retries reuse the same record key. Before reporting completion, the daemon
waits up to two seconds for acknowledgements. Cancellation skips that wait.
The daemon stops the writer and warns with the count of unconfirmed records,
including any in-flight request that Sacrum may already have received.

Sacrum owns retries; the worker does not select transitions or start new attempts.

## Related
[Settings](settings.md) · [Concurrency](../../../running/concurrency.md) ·
[Failure table](../../../debugging/failure-table.md)
