# Architecture

Vertebrae is a Rust workspace with interface, daemon, and test crates. The production crates share a typed client for the Sacrum GraphQL API and Phoenix channels.

> For the full system-level view including the Sacrum backend, daemon execution model, and real-time architecture, see [System Overview](system-overview.md).

## Crate Map

```
vertebrae/
├── crates/core/           # Shared traits, domain models, and session events
├── crates/harness/        # Provider selection/composition for HarnessRuntime
├── crates/harness/src/runtime/ # Shared process, sequencing and replay support
├── crates/harness/src/typesafe/ # TypeSafe HTTP adapter
├── crates/harness/src/claude/ # Claude streaming CLI adapter
├── crates/harness/src/codex/  # Codex App Server streaming adapter
├── crates/harness/src/acp/   # Shared ACP chat and workflow adapter
├── crates/sacrum-client/  # Typed GraphQL operations and transport
├── crates/dictation/      # Microphone capture and dictation sessions
├── crates/cli/            # CLI binary (vtb)
├── crates/daemon/         # Background step executor (vtb-daemon)
└── crates/gui/            # Tauri + React desktop app
```

```mermaid
flowchart TB
    subgraph "User Interfaces"
        CLI["CLI (vtb)<br/>crates/cli"]
        GUI["Tauri Desktop App<br/>crates/gui"]
        Daemon["Daemon (vtb-daemon)<br/>crates/daemon"]
    end

    Core["Domain models and session contracts"]
    Factory["HarnessRuntimeFactory<br/>crates/harness"]
    Claude["Claude adapter<br/>crates/harness/src/claude"]
    Codex["Codex adapter<br/>crates/harness/src/codex"]
    ACP["Shared ACP adapter<br/>crates/harness/src/acp"]

    subgraph "Backend Client (crates/sacrum-client)"
        SC["GraphqlClient (reqwest)"]
    end

    subgraph "Remote Backend"
        Sacrum["Sacrum (Phoenix/Elixir)"]
        GQL["GraphQL API + Bearer auth"]
        WS2["WebSocket (Phoenix Channels)"]
    end

    CLI & GUI & Daemon --> SC
    CLI & GUI & Daemon & SC --> Core
    GUI --> Factory
    Daemon --> Factory
    Factory --> Claude & Codex & ACP

    SC -->|POST /graphql| GQL --> Sacrum

    GUI -.->|Real-time sync| WS2
    Daemon -.->|Run step events| WS2
    WS2 --> Sacrum
```

## Core (`crates/core`)

Core owns domain models, validation, errors and the [session event contract](session.md). Session projection and replay decisions operate on supplied data. The harness runtime owns filesystem access, process lifetime and asynchronous orchestration.

### Domain Models

Key types: `Task`, `Workflow`, `Step`, `StepHarness`, `Artifact`, `Section`, `CodeRef`, `StepExecution`, `SessionLog`, `TaskFilter`, `Priority`, `Level`, `StepType`

Steps carry:
- `step_type: StepType` — the execution mode, such as `llm_inference` or `structured_inference`
- `harness: Option<StepHarness>` — optional `claude`, `codex`, `typesafe`, or `acp` runtime selector
- `output_schema: Option<Value>` — JSON Schema for execute/evaluate structured output enforcement
- `route_config: Option<Value>` — nullable opaque deterministic route program, validated and evaluated by Sacrum
- `persistence_options: Option<Value>` — Sacrum-owned artifact persistence configuration
- `agent_config: AgentConfig` — LLM configuration (model, budget, tools, permissions, json_schema)

DTOs: `CreateTaskOptions`, `UpdateTaskOptions`, `CreateWorkflowOptions`, `CreateArtifactInput`, `UpdateArtifactInput`, `StepUpdate`, etc.

Error types: `ServiceError`, `ServiceResult`

## Harness Modules

The harness crate is the only place provider wire protocols live. Every
surface — GUI local chat and daemon step execution — talks to it through one
provider-neutral contract, so there is a single normalized event stream for
both live delivery and `format=harness` `SessionLog` replay.

### Module ownership

| Module | Owns | Must not contain |
|-------|------|------------------|
| `crates/core/src/session` | The V1 contract: `HarnessRuntime`, `SessionHandle`/`TurnHandle`, `HarnessEventV1` + drafts, `EventSink`, `ControlSink`, capabilities, and the canonical projection | Provider wire types, surface orchestration |
| `crates/harness/src/runtime` | Run handles and outcomes, control request lifetimes, event sequencing, tracing, schema validation, process management, shutdown and transcript I/O | Provider wire protocols |
| `crates/harness/src/claude` | Claude Code discovery, launch policy, live stream-json decoding, durable transcript discovery/replay, control responses, process lifetime | GUI, daemon, actor, persistence, or provider-settings code |
| `crates/harness/src/codex` | Codex managed App Server daemon attachment, WebSocket JSON-RPC, durable rollout discovery/replay, model catalog, turn and control mapping | GUI, daemon, actor, persistence, or provider-settings code |
| `crates/harness/src/acp` | ACP v1 session negotiation, model discovery and selection, interactive chat, new/resumed/forked workflow sessions, one-shot runs, and normalized V1 events | GUI, daemon, actor, persistence, or provider-settings code |
| `crates/harness/src/typesafe` | TypeSafe HTTP requests, response validation and translation | GUI and daemon orchestration |
| `crates/harness/src/lib.rs` | Runtime **selection** only: `HarnessRuntimeFactory` maps a step's explicit `harness` (`claude`, `codex`, `typesafe`, `acp`) to an adapter; when absent, it preserves the legacy `AgentConfig.provider` default/backfill path | Wire protocols, event decoding |

The GUI and daemon use the factory in `vertebrae-harness` and the session
contract in `vertebrae_core::session`. Provider modules translate wire events
and decide which control requests to forward. The shared control broker tracks
each pending request by task ID so that a late answer cannot resolve a new
request with the same provider ID. Adapters keep their own response formats,
transcript decoders and background activity rules.

### Event flow

Adapters emit `HarnessEventDraftV1`; `EventSequencer` assigns per-stream
sequence numbers and produces `HarnessEventV1`. That single stream feeds:

- **Live delivery** — the GUI's local-chat event sink translates
  `HarnessEventV1` into local-chat Tauri events
- **Persistence** — the daemon's `SessionLogEventSink` writes serialized
  `HarnessEventV1` payloads as `format=harness` `SessionLog` records
- **Replay** — provider adapters discover their own durable JSONL and normalize
  it into those same `format=harness` events; the GUI projects the neutral
  records through the canonical parser, so replayed chat matches what was
  shown live

Provider transcript files are discovered and parsed only by their individual
harness modules; the GUI receives normalized V1 events through
`HarnessRuntimeFactory`.

Every independently updatable item carries a stable identity: tools by
`tool_call_id`, and text, reasoning and plan items by `correlation.item_id`.
Adapters generate an ID when the provider omits one, and reuse it for that
item's deltas, its snapshots and transcript replay. The GUI orders an
execution's events from that identity in `gui/src/types/harnessOrder.ts`. Only
explicit turn or lifecycle events split ordering segments: session and turn
starts, `turn_input`, `turn_finished`, `run_finished`, `error` and
`session_closed`. Within a segment, items sit at their first-seen
`item_started_at`. An item whose first events compaction dropped stays in the
segment it started in, never before its own turn's start. Events without an
item ID, such as usage, background work and diagnostics, never start a
segment. As a result, live views, reconnects and refreshes from compacted
history show items in the same order. That order only affects display. The
parser still reduces every event in stream sequence, so lifecycle events such
as errors and turn ends apply exactly between the updates before and after
them.

Durable replay is paged newest-first at the provider-neutral boundary. Each
page retains chronological event order and returns an opaque cursor for the
next older page. The cursor binds its event boundary to a transcript revision
(path, byte length, and modification time), adapter normalizer version, and
replay stream, so a changed transcript or projection invalidates an outstanding
cursor instead of combining events from different revisions.
Prepending pages reconstructs the same ordered normalized event stream as full
replay. Cold newest-page requests read a bounded JSONL tail in the provider
adapter; stable source-position sequences and deterministic replay event IDs
make that page identical to a later full normalization. Claude transcripts mix
messages with attachment and bookkeeping records, so its adapter keeps the
newest run of records that do not depend on anything before the window. It
reads one larger window, up to 1 MiB, before deferring to full normalization
when that run has no visible message and does not fill a page. Older-page requests
may populate a revision-keyed normalized cache that is bounded by entries,
events, and serialized bytes. Provider paths, JSONL formats, indexing, and
decoding remain adapter-owned.

The shared paging machinery lives in `core/src/session/replay/` as focused
modules: `cursor.rs` (cursor codec), `revision.rs` (transcript revision
identity), `tail.rs` (bounded JSONL tail reads), `cache.rs` (bounded LRU plus
single-flight loading), and `mod.rs` (the page contract and the
`load_transcript_page` driver that adapters delegate to). An adapter supplies
only discovery, its projection key, a bounded tail decoder, and a full
normalizer; every branching decision — cold tail, cache hit, deferred
normalization — lives in the one shared driver. Codex keeps its rollout record
parsing in `harness/src/codex/rollout.rs`; the GUI keeps replay bookkeeping
in `gui/src/stores/providerReplay.ts` beside the chat store.

### Harnesses and providers

A **harness** (`StepHarness`) is the runtime adapter. A **provider**
(`ProviderId` in `AgentConfig.provider`) identifies what the harness connects
to. The built-in providers `anthropic`, `openai`, and `typesafe` use their
matching harnesses. ACP agents always use named provider profiles. Custom
providers are per-machine
`[providers.<id>]` entries in config.toml (`ProviderProfile`, see
[SACRUM_CONFIG.md](SACRUM_CONFIG.md)) bound to one harness.

- Claude, Codex, and TypeSafe use their built-in provider when the step omits
  a provider. A step that omits both harness and provider defaults to
  Anthropic. ACP requires a named provider profile. An explicit harness must
  match the provider's harness.
- Capability rules (reasoning effort, personality, verbosity, and one-shot
  option limits) key on the harness. Anthropic, OpenAI, and TypeSafe validate
  against static built-in catalogs. Named providers use their configured
  `models` list, which can be empty for ACP agents with dynamic model discovery.
- `acp` is a harness for `llm_inference`. The daemon opens the step's ACP
  session in the task worktree and applies any explicit model, reasoning
  effort or speed tier against the agent's ACP choices before prompting.
  Workflow session routing follows the agent's negotiated
  `sessionCapabilities`: `new` uses `session/new`, `resume` uses
  `session/resume` (or `session/load`), and `fork` uses `session/fork`, which
  returns a new session ID and leaves the source unchanged. A step reports its
  ACP session ID as its native session ID when the agent can resume, load or
  fork it. Resuming or forking fails with an explicit error when the agent does
  not advertise that capability or no longer has the session; it never falls
  back to a fresh session. Unattended permission requests receive a cancelled
  response. Structured inference and output schemas are unsupported.

Configure each ACP agent as a named provider in the shared Vertebrae
`config.toml`, or use **Add ACP provider** under **Settings → Providers & Models**.

```toml
[providers.example-agent]
harness = "acp"
executable = "/absolute/path/to/agent"
args = ["--acp"]
models = ["example-model"]
```

Select `harness = "acp"` and `agent_config.provider = "example-agent"` on a
workflow step. Desktop chat uses the same provider and retains saved chat
connection IDs. A command name resolves on the executing machine's login shell
PATH. Arguments are passed literally, and the optional `env` table supplies
agent-specific environment overrides. Leaving `models` empty lets the agent
validate any requested model. A nonempty model list restricts workflow requests
to those IDs. The daemon reads the provider for each new execution.

Legacy desktop ACP connections are read as named provider profiles and written
to `[providers.<id>]` the next time settings are saved. Move any experimental
`[daemon.acp]` configuration into a named provider and select that ID on the step. To move a Mistral Vibe
workflow or bundle, give it the `acp` harness and the ID of a named provider
configured to launch `vibe-acp`. Workflow authoring requires a Sacrum version
that accepts the `acp` selector.

### Adding a harness

1. Add the variant to `StepHarness` and a `BuiltinProvider` for it in
   `crates/core/src/model_catalog.rs` (a static model list only when the
   provider catalog is actually fixed).
2. Create `crates/harness-<name>` implementing `HarnessRuntime` from
   `core::session`. Emit `HarnessEventDraftV1` — never a provider-shaped event —
   give every updatable item a stable ID shared by live and replay, map
   provider approvals onto `ControlRequestEnvelope`, and own the translation
   of a `ProviderProfile` into launch settings.
3. Add the crate as a dependency of `crates/harness` only, and extend
   `HarnessRuntimeFactory::create_for_resolved` plus
   `normalized_request_config` with the new match arm.
4. Surfaces need no provider-specific code: the daemon persists the normalized
   events unchanged, and the GUI renders them through the existing projection.

Adding a provider for an existing harness needs no code: declare it under
`[providers.<id>]`.

## Sacrum Client (`crates/sacrum-client`)

The CLI, GUI and daemon use the same typed GraphQL operations.

### Configuration

- `~/.config/vertebrae/config.toml` holds global Sacrum settings
- `VTB_URL`, `VTB_TOKEN`, and `VTB_PROJECT_ID` can override CLI configuration
- `SacrumConfig::load()` resolves the CLI project by matching the current git root against the registered checkouts
- `SacrumConfig::load_for_project()` connects the configured account to a project ID
- `crates/project-registry` holds the registered checkouts, described under
  [Project registry](#project-registry)

See [SACRUM_CONFIG.md](SACRUM_CONFIG.md) for full reference.

### HTTP Client

`GraphqlClient` wraps `reqwest::Client` with bearer auth:

- Posts all operations to `{base_url}/graphql`
- Sends `Authorization: Bearer <token>` and `Content-Type: application/json`
- Extracts typed values from `data.<field>`
- Reports GraphQL errors separately from HTTP errors

Task, workflow, step, execution, notification and artifact operations are inherent methods on `GraphqlClient`, grouped by domain. The worktree score store uses only the three operations in `ArtifactStore`. The daemon session log sink uses `LogWriter` to append logs.

## CLI (`crates/cli`)

Binary name: `vtb`

- Uses `clap` with derive macros for argument parsing
- Follows Rust 2024 edition conventions
- 30+ subcommands organized in `crates/cli/src/commands/`
- Output modes: tree (hierarchical, default), table (flat), JSON (`--json`)
- At startup: loads Sacrum config, constructs a project-scoped `GraphqlClient`

See [vtb Guide](vtb-guide.md) for the CLI guide entrypoint.

## Daemon (`crates/daemon`)

Binary name: `vtb-daemon`

Actor-based system using Ractor:

```
DaemonSupervisor
  └── ProjectSupervisor (one per connected project)
        └── StepExecutor (one per active step execution)
```

- Connects to Sacrum via Phoenix WebSocket using the stable identity from
  protected `daemon.toml` and joins only `daemon:<id>`.
- Receives `run_step` and `cancel_step` events on the daemon channel. Each
  payload includes a project ID, which selects the configured local project
  mapping and its `ProjectSupervisor`.
- Passes the optional step `harness`, `AgentConfig`, and portable request
  options to the shared `HarnessRuntimeFactory`. An explicit selector chooses
  the matching Claude, Codex, or TypeSafe runtime; when absent, Sacrum's
  configured default/backfill and the legacy provider selection are preserved.
  TypeSafe requires `structured_inference`; Claude and Codex handle
  `llm_inference`. The selector remains separate from model/request settings.
  See
  [vtb Guide — Harness and Provider Settings](vtb-guide/steps.md#harness-and-provider-settings).
- When an `llm_inference` step has an `output_schema`, passes it through the
  provider-neutral harness request to enforce structured output
- Step-level `output_schema` takes precedence over `agent_config.json_schema`
- Persists the harness's normalized `HarnessEventV1` stream to Sacrum as
  `format=harness` `SessionLog` records via `SessionLogEventSink`
- Reports completion/failure with token counts, cost, and the actual
  provider/model used, derived from the normalized usage and outcome events
- Handles daemon-dispatched `llm_inference`, `structured_inference`, and
  `execute` steps. Execute selects a bounded Rhai worker before any provider
  resolution and records no inference model, token, or cost metadata. Sacrum
  supplies the immutable rendered script, complete canonical JSON context, and output
  schema; the daemon does not render templates again. `route` is a Sacrum-local
  deterministic control step and is never dispatched to a daemon.
- Runs as a macOS launchd or Linux systemd user service installed by the GUI onboarding flow.
  Service installation only writes the service definition; it never rewrites
  standalone enrollment state.

Execute concurrency is controlled by the backend dispatcher; the daemon does
not impose active or pending slot limits. Sacrum owns retries. Each attempt creates a fresh Rhai
Engine/Scope inside `spawn_blocking`, with no file module loading or dynamic
eval. Nothing bounds a script: there is no deadline, operation limit, or script,
context, result, string, or collection size cap. Rhai's default expression and
call depth guards stay, because a stack overflow aborts the whole daemon.
Cancellation is the only way to stop a long or stuck script. Schema structure is
checked at dispatch; its validator is compiled once inside the admitted blocking
worker and reused for output validation. The six server namespaces (`task`,
`execution`, `inputs`, `steps`, `workflow`, `artifacts`) are bound directly as
Rhai variables through typed JSON conversion. Context integers must fit the signed
64-bit Rhai integer range; larger integers fail with their JSON pointer rather
than being rounded to floating point. JSON floating-point values retain their
floating-point representation. Context is required on dispatch,
never authored or rendered again, and kept separate from mutable execution audit
metadata. All namespace maps are checked before queueing; no input-only
fallback or silent truncation is performed.

Host functions are registered per attempt and run on the script's blocking
worker thread. Each one makes a direct, unstaged service call through
`HostContext::call`, which blocks that thread on the async request using the
runtime handle and races it against the attempt's cancellation. The daemon fills
in the execution's project ID on every call; scripts never pass one. Failures
raise a catchable Rhai error `#{ kind, message, function }` with `kind` one of
`not_found`, `invalid`, `cancelled`, `transport`, or `unavailable`. Services are never called
synchronously from actor handlers or async workers. `crates/daemon/src/script_host/`
registers the production modules: `vtb::regex` provides bounded Rust-regex
matching, captures and replacement; `vtb::time` parses the documented ISO 8601
calendar-date/offset-date-time subset to UTC epoch milliseconds and provides
checked millisecond arithmetic; `vtb::json` validates script values against a
JSON Schema with the execute output validator and reads JSON out of raw text
or a fenced `json` block; `vtb::text::truncate_bytes` cuts text to a byte
budget on a UTF-8 character boundary. `vtb::tasks` reads (`get`, `find`, `parent`,
`children`, `dependencies`, `dependents`) compare each task's `project_id` with
the execution's project and treat a mismatch as absent. `vtb::artifacts` reads
(`list`, `lookup`, `read`, `read_json`) address a task or `"project"` subject by
logical name through the project-scoped `artifactByLogicalName` and subject
listings; raw by-ID artifact reads are not exposed. `vtb::notifications::send`
publishes a Markdown notification to the execution's project through the
`NotificationService` (`publishNotification`); the project comes from the
scope, never the script, and each call creates a new notification.
`vtb::reviews` (`open`, `report`, `findings`, `resolve`, `update_story`) calls
the daemon's own `ReviewService`, the one the local server serves the GUI from;
`WorkflowHost` hands it to the script worker. Another project's review is
`not_found`, and a change it has begun runs to its end when the step is
cancelled. `vtb::workspaces` (`prepare`, `remove`) gives the executing task a
[worktree of its own](#task-workspaces), only when a script asks. `vtb::cmd::run` spawns an
argv command (no implicit shell) as the daemon user, unsandboxed, in its own
process group, defaulting to the step's working directory (task worktree, else
project root) carried on `ScriptScope`, with the login-shell `PATH` that
provider subprocesses get unless the script's `env` overrides it. It runs through
`HostContext::block_on_owned` instead of `call`: the future is never dropped on
cancel; it terminates the group (SIGTERM, then SIGKILL after a grace period via
`vertebrae_harness::runtime::reap_process_tree`) and reaps the leader before raising
`cancelled`, so the slot stays held until then. When the leader exits normally,
remaining group members are killed.

Cancellation signals queued/running work and joins its settlement before the
terminal report. Schema compilation and validation are not interrupted by Rhai
callbacks; cancellation is checked around those phases, and capacity remains
owned until the blocking worker and any in-flight host call settle. A running evaluation
retains capacity until it exits, including
panic unwinding. The workspace release profile uses `panic="unwind"` so a worker
panic can fail one attempt and recover its slot; `panic="abort"` would terminate
the whole daemon. Cooperative cancellation does not provide process isolation;
commands started by `vtb::cmd` are owned and reaped, but not sandboxed.

Standalone daemons publish a bounded, sanitized v1 report after the enrolled
`daemon:<id>` channel join and restart a single 30-second application heartbeat
publisher after reconnect. The report contains daemon version, operating
system, architecture, host name, startup time, and readiness booleans for tools,
providers and harnesses. Each heartbeat rechecks them and sends a new report
only when something changed. Reports and heartbeats also carry the machine's
[resources](#resources) and [what it can launch](#what-a-location-can-launch).
Credentials, executable paths, diagnostics, project identifiers, and the number
of running or waiting steps are never sent. Phoenix protocol heartbeats keep the socket
alive but do not update Sacrum daemon liveness; application heartbeats do.

Sacrum treats any `false` entry as a degraded location and refuses
capability-aware admission there. So `git` is always reported, while `bun`,
`cargo`, `docker`, `gh`, `node`, `python3` and `xcode` appear only when they are
usable. A missing optional tool then blocks only tasks that require it. Tools are
looked up in the login shell `PATH` without being run: presence does not prove
that a Docker engine is running or an Xcode license is accepted. `xcode` needs
`xcodebuild` in the active developer directory, because `/usr/bin/xcodebuild`
exists on every Mac. TypeSafe is reported when it has a key or an endpoint.
Report changes stay within version 1, which Sacrum already accepts.

Before a step is marked running, the daemon rechecks that this machine can still
run it (`crates/daemon/src/prerequisites.rs`):

- every step: the task's placement requirements, when the project has
  `requireCapabilities` on. [Resource requests](#resources) come last;
- inference steps: the provider's profile, credential variable, executable, model
  and [sign-in](#what-a-location-can-launch),
  then the assigned worktree, or the project checkout when none is assigned.

A failed check fails the execution with the reason and launches nothing. If
Sacrum cannot be reached for the requirements, the step stays pending and is
retried. If Sacrum rejects that query, as releases without placement
requirements do, only the local checks apply. Scripts skip the directory check
because they may create or remove the worktree; `vtb::cmd` checks its directory
for each command.

The projects a daemon serves are the checkouts in its
[project registry](#project-registry). It is read again at startup, after every join, on each application
heartbeat and before each `run_step`, so projects are added, moved and removed
without a restart. Running steps finish in the directory they started in, and a
removed project stops once their results are delivered. If the registry cannot be
read, the daemon keeps the projects it has.

After every join and on each application heartbeat the daemon also asks Sacrum for
the projects enabled at its location (`project_locations`), then sends one
`checkout_report` for each: the membership's `generation`, the next `sequence`,
and either the checkout's commit or that it is not ready. For this it only reads the
repository; it never clones, checks out or cleans. Paths and the reason a
checkout is not ready stay in the daemon's log. A refused report is not repeated:
the next round fetches the memberships and observes again. An observation is not
reported while newer memberships are on their way, which are observed instead, and it is
repeated if the project's checkout changed meanwhile. A project without a
membership is still served, and a Sacrum without project locations receives no
reports.

After every join the daemon opens a checkout inventory (`inventory_open`). Each round,
on opening and then at most once a minute, it asks for the account's projects and their
authorized origins, looks through the configured roots, updates the discovered
checkouts in the registry, and sends a `checkout_inventory`. That lists the IDs of the
projects with a directory here, registered or discovered, and never a path. It
is partial after an incomplete scan or with more than 500 projects. If the discovered
checkouts changed, the daemon also asks for the enabled projects again and reports them on
the same connection, even if the round started on an earlier one. A snapshot is only
sent under the generation its round started in, so what was seen before a reconnect is
looked at again.

If Sacrum offers version 2 of the inventory, the round also asks for the declared
repositories and lists those in the checkouts of their projects, with ID, origin and
commit. `crates/daemon/src/repositories.rs` finds them: the checkout's own repository, or those
directly in it if it is a folder (`Container` in `crates/project-registry`, which the chats
use too). Two clones of one origin are reported as undecided. If anything in a folder
could not be read, the snapshot is partial, so nothing is taken for absent. What is said about
repositories expires after 180 seconds. The `checkout_report` of such a folder carries the
commit of the repository with the project's own origin, which the daemon knows after its
first round.

`crates/daemon/src/discovery.rs` scans and builds the snapshots, and
`daemon_supervisor/discovery.rs` runs the rounds. A Sacrum without inventories gets none,
and then nothing is discovered. Discovery never changes which projects are enabled.

The daemon also compares each checkout's commit with its integration branch, on
every heartbeat. The result is fresh, ahead, behind, diverged or unknown.
Uncommitted work does not count. It is logged when it changes, and not sent to
Sacrum, which has no field for it. `crates/daemon/src/integration.rs` fetches the branch every five minutes
and when a `run_step` without a worktree arrives. That step does not wait for the
fetch. After a failed fetch the result is unknown until the next one succeeds. Work
that must start from the current tip calls `IntegrationBranches::fetch`, which never
answers with a tip from before the call. A fetch only writes objects and a ref under
`refs/vertebrae/integration/`. It leaves `refs/remotes` alone, because moving those
in the background would let `git push --force-with-lease` drop commits nobody has seen.
[Project checkouts](SACRUM_CONFIG.md#project-checkouts) says how the branch is chosen.

`vtb location list` and the GUI's Daemons page show how current each location is.
They take the commit each location reported from Sacrum and ask the local server of
their own machine to `compare_revisions`, which compares them with the tip the same
`IntegrationBranches` fetched. So all locations are measured against one tip, and a
machine without a checkout of the project cannot tell. An answer waits eight seconds
for a fetch and is `pending` after that. What is unknown is sent as a code; the
cause, which can name local paths, stays in the daemon's log. Readiness is listed
without waiting for any of this.
#### Task workspaces

`crates/daemon/src/workspaces.rs` makes a worktree beside the main checkout for a task, on a
branch of its own, both named `<main checkout's directory>-<task short ID>`. Everything it
knows is in Git, so a retry, another step, a restarted daemon or a second one on the same
repository finds the same workspace:

- `refs/vertebrae/workspaces/<task ID>/<branch>` is the commit the branch started from. The
  first request fetches the integration branch with the `IntegrationBranches` the freshness
  checks use, and writes this ref and the branch in one transaction. Later requests only
  read it: nothing is fetched or rebased. A branch without that ref belongs to someone else
  and is refused.
- The worktree is added with a Git lock that is released once Git and the `post-checkout`
  hook are done. One that is still locked was given to nobody, and is made again.
- Fetches of one remote wait for each other through a file lock in `vertebrae/integration` of
  the shared Git directory, also between daemons, because Git fails one of two fetches that
  move the same ref. Git does not inherit this one: a fetch left hanging by a killed daemon
  does not block later ones, but can make one of them fail, and that can be retried.
- A file lock per task, in `vertebrae/workspaces` of the shared Git directory, lets one
  request at a time work on it. Git inherits it, so it also holds while Git still runs after
  its daemon was killed.

Removing refuses uncommitted or untracked files, and commits that are neither in the base,
nor in a remote-tracking branch, nor in a fetched integration tip. The branch is only deleted
if it is still at the commit that was checked. Files Git ignores are deleted.

The owner enables and disables projects per location with `vtb location` or on
the GUI's Daemons page. See [Locations](vtb-guide/locations.md) for the states.

Sacrum decides where a run goes. `crates/sacrum-client/src/task_placement.rs`
reads its `placementDecisions`, so that the GUI can say why a task would not start.
For locations that Sacrum leaves out of them, such as all but the pinned one, it
applies the same rules to what they last reported. `vtb place` shows the same
decisions as Sacrum words them (`task_placement/explanation.rs`), and
`vtb location explain` shows Sacrum's `availability` of a project. Both clients
change placements through `task_placement.rs`; the GUI does so with the local server's `list_task_placements` and
`place_tasks`. A bulk change is one Sacrum update per task, with one outcome
each.

What work needs from a machine, and what machines reported, goes through
`crates/sacrum-client/src/placement_policy.rs`: declared repositories with the state of
each at every location, project policies and ticket additions, and the tools and services
that daemons checked. Sacrum validates policies and combines them. The local server offers
the same as `get_project_placement`, `set_project_placement_policy`,
`get_task_placement_policy`, `set_task_placement_additions`, `change_project_repository`
and `list_capability_evidence`. Two errors tell clients to disable their controls:

- `placement_policy_unsupported`: this Sacrum predates policies. It refuses the whole
  request, so nothing is saved. Locations and checkouts keep working.
- `policy_version_unsupported`: the stored policy has a newer format than this client
  knows. It is never shown as an empty policy, which saving would then overwrite.

`TaskRun.admission_diagnosis` says why a run could not start, even before its first step
execution. Null means that nothing stands in its way. It is absent when unknown, as in
live events and from a Sacrum without diagnoses; reading the run again gets it. Branch on
its `category`, since codes are an open set. `task_placement/active_run.rs` turns it into
the `active_run` of a `TaskPlacement`, with names for its locations and tasks. `vtb place`,
`vtb show` and the GUI all show that one value, and word it themselves. Fields that an
older Sacrum rejects are left out of the query, and the run is then `unexplained`.

A task's changes and conversations can be read from the location that holds it.
The asking daemon handles `read_remote_workspace` by opening a user socket and
sending `read` on Sacrum's `workspace_read:<id>` channel. Sacrum authorizes it and
pushes `workspace_read` to the owning daemon, which advertises
`workspace_read_version` when it joins. The owner
(`crates/daemon/src/workspace_reads/`) checks again before it reads anything:

- the project's membership still has the `generation` the read was authorized
  under, and the project registry names one checkout for it;
- the task belongs to the project and is assigned to this daemon;
- the task's worktree path is absolute, has no `..`, and is a worktree of that
  checkout's repository. The main checkout never stands in for a missing one;
- chats come from the catalog of the asking account.

An answer is either the content or `out_of_scope`, `no_worktree` or `unreadable`;
paths and causes stay in the owner's log. Conversations are limited to the five
newest, 200 events each and 2 MiB in all. The answer repeats the target, and the
asking daemon refuses one for another target. It never reads its own checkout or
chats instead, and writes nothing to its catalog. An offline owner is
`location_unavailable` and a silent one `location_timed_out`. Closing the HTTP
request leaves the channel, which cancels the read at the owner. Sacrum serves
these reads only when it runs with `SACRUM_WORKSPACE_READS=true`.

At daemon boot, shell PATH, provider executable discovery, managed skill roots,
and Claude installed-skill compatibility are captured in one immutable,
process-local capability snapshot shared by all project and step actors. The
snapshot is observational: a missing provider remains present with its
diagnostic, and a step that requests it fails with that diagnostic. An
executable that disappears after boot is reported as unavailable.
Installing or updating Claude Code, providers, or skills while the daemon is
running takes effect after restart. File-backed provider profiles, TypeSafe
settings and credential references are captured separately for each new request;
active executions retain their owned configuration. Credential resolution holds
a shared config-file lock until the selected key is captured, coordinating with
atomic settings writes and retirement of old OS-store entries. Custom-provider
readiness metadata is refreshed on the existing application heartbeat.

### What a location can launch

Every report and heartbeat carries `inference`: one entry for each provider and the
harness it runs through, with its `status`, the step type it can run and the models
of its profile. Sacrum uses it for 90 seconds and holds a step back while no location
has a `ready` entry for its exact provider, harness and model. Another provider on the
same harness does not count, and nothing is substituted. The join announces
`inference_version`, without which Sacrum would treat the daemon as an older one. A
Sacrum without this check ignores both.

`DaemonCapabilities::readiness` (`crates/daemon/src/inference.rs`) decides for the
report and, right before a launch, for the step:

| `status` | Meaning |
|---|---|
| `ready` | Installed, configured and, where the provider has its own sign-in, signed in |
| `unavailable` | The executable, a credential or the sign-in is missing, or the profile is invalid |
| `unknown` | Everything is there, but the provider has not confirmed that it is signed in |

`capabilities.providers` still only says that the executable or key is there.

Sign-ins are asked for without a prompt or a model: `claude auth status --json`, if
this release of Claude Code has it, `account/read` of the Codex app server, and for an
ACP agent a session that is closed again. Claude and Codex are asked on each heartbeat.
A signed-in agent is asked every five minutes, others each minute. A changed answer is
reported at once. An edited profile counts as never asked. Providers with an endpoint
or key in their profile have no sign-in to ask about.

A launch refuses a missing or signed-out provider, after asking a signed-out one once
more, and a model or step type it does not have. It lets `unknown` pass, because only
an older Sacrum sends such a step.

An entry has names only. Reasons, paths, endpoints, arguments and credentials stay on
the machine. Some things are therefore not reported, and Sacrum holds the steps that
need them:

- provider and model names that look like an address, a path or a credential, and
  models after the 64th of a profile;
- a Codex step with its own `codex_model_provider` while Codex itself is signed out.

A key in the OS credential store counts as present when its reference is valid. The
store is only opened for a launch, as it may ask the user. While `config.toml` cannot
be read, no entry is sent.

`crates/daemon/fixtures/inference_evidence.json` is a copy of Sacrum's
`test/support/fixtures/inference_evidence.json`. See
[Launch reports](testing.md#launch-reports) for the tests.

### Resources

`crates/daemon/src/resources.rs` measures CPU cores, available memory, free disk
space and NVIDIA GPUs (`cuda`), and lowers them to the owner's
[`[resource_limits]`](SACRUM_CONFIG.md#fields). Sacrum uses the last report for 90
seconds, so every report and heartbeat includes `resources`. They are left out
when the machine cannot be measured, `config.toml` cannot be read or no project
has a checkout here. Sacrum then admits no work that requests resources.

- CPU cores and memory respect the affinity and cgroup v2 limits of the daemon.
  Memory counts what is free or a copy of something on disk.
- Disk is the least free space among the checkouts. One that does not respond
  makes the whole measurement fail.
- A sample is shared for five seconds, however many steps are dispatched, and
  never used after that. One probe runs at a time and may take two seconds.

Before a step starts, the daemon reserves its requests (`cpu_cores:4`,
`memory_mib:8192`, `disk_mib:20480`, `accelerator:cuda:1`) from a fresh sample,
minus the reservations of the running steps of all projects. Disk is measured
again where the step works, its worktree or checkout. The reservation ends with
the step's processes.

A step that does not fit stays pending, as if Sacrum could not be reached: it is
not reported as running, keeps its place and workspace, can be cancelled, and is
tried again every five seconds. After five minutes short of resources with no
other step running on the machine, it fails with the missing resources. A smaller
step can overtake a waiting one.

The memory a running step uses counts twice, in the sample and in its
reservation. The daemon cannot tell it from other use, so less work starts in
parallel than could fit. Steps without requests reserve nothing.

### Tools and services

`capabilities.tools` in a report only says which executables exist. Project policies need
more, so `crates/daemon/src/evidence.rs` runs checks in the background and sends their
results as `evidence`: a name, whether it is `ready`, `unavailable` or `unknown`, and a
version if it is a plain number. Paths, commands and output never leave the daemon.

| Kind | Names | Ready when |
|---|---|---|
| Tools, also per checkout | `rust`, `cargo`, `forge`, `elixir`, `otp`, `node`, `bun`, `python3` | The program prints its version |
| Tools | `git`, `gh`, `xcode`, `docker`, `podman`, `psql`, `nats`, `nats-server` | The program prints its version |
| Services | `docker`, `podman` | The client reaches its engine |
| Services | `postgresql` | `pg_isready` succeeds. The version needs a login without a prompt |
| Services | `timescaledb` | The server has the extension and preloaded it, which needs such a login too |
| Services | `nats` | A server on `localhost:4222` introduces itself |

- PostgreSQL is looked for where `libpq` does, such as in `PGHOST`. Anything else needs a
  [check of the owner](SACRUM_CONFIG.md#fields), which can also replace one of these.
- What is not installed is left out.
- Toolchain managers decide by directory, so those tools run in every checkout too. A
  project gets its own entry when the result differs from the machine's. Nothing is
  installed for that: a pinned toolchain that is missing is `unavailable`. Tools use the
  environment of the daemon, where `RUSTUP_TOOLCHAIN` overrides every project.
- A check has five seconds and is killed after that, with all it started. Six run at a time.
- Results of services are renewed with each heartbeat and those of tools every five
  minutes. Older ones soon count as `unknown`, and Sacrum forgets them after 90 seconds
  without news.
- Only projects with a membership at this location are named. Sacrum refuses a message that
  names any other, and for the same reason evidence has a message of its own: liveness,
  providers and resources never depend on it.
- Sacrum accepts 128 entries. Beyond that the daemon leaves out whole capabilities, those
  with the most entries first, and logs which.

### Readable commits

A ticket that depends on another one may start only where the commits published for that
one can be read. With each heartbeat, `crates/daemon/src/revisions.rs` asks Sacrum for the
commits that are needed (`project.requiredRevisions`), looks for them in the background and
sends those it found as `revisions`.

- A commit counts if its object is in the project's checkout, or in a clone of the
  project's origin or a declared repository within the project's folder. An origin that is
  cloned twice there is ambiguous and left out.
- Looking never fetches, checks out or writes anything.
- The report is valid for 90 seconds from the start of the search. Only one search runs at
  a time, so a file system that hangs holds up nothing else.
- Sacrum accepts 128 entries. Beyond that the commits of the latest tickets of every project
  are sent.
- Like evidence, it has a message of its own, as Sacrum refuses one that names an unknown
  project.
- A Sacrum without `requiredRevisions` is sent nothing. A daemon that sends nothing proves
  only the commit it has checked out.

## GUI (`crates/gui`)

Tauri 2 + React 19 desktop application.

See [GUI Development](gui-development.md) for dev setup and frontend details.

- **~34 Tauri commands** using `GraphqlClient`
- **WebSocket real-time sync** via Phoenix channels

The GUI reads the account-scoped daemon fleet/detail GraphQL snapshots and
consumes the account-channel `daemon_metrics` event. Tauri maps the durable
snapshot to `Daemon` and the ephemeral event to `DaemonMetrics`; the frontend
merges metrics only into existing connection-scoped cache entries. Live health,
freshness, and capability values shown by the inspector therefore remain
server-derived and unavailable values are not inferred locally.
- **Provider-neutral local chat harnesses** for Claude, Codex, and ACP sessions,
  hosted in `crates/chat-runtime` inside `vtb-daemon` and accessed from the GUI
  over the local Unix domain socket (UDS) client
- Workflow execution commands delegate to Sacrum; daemon clients pick up execution events
- **Dictation sessions** in `crates/dictation`, exposed by `src-tauri/src/dictation.rs`.
  See [Dictation sessions](gui-development.md#dictation-sessions)

## Headless Runtime & Dual-Peer Daemon (`crates/chat-runtime`, `crates/daemon`)

`vtb-daemon` runs two independent peers behind a single daemon-lifetime `fs2` lock
in `vertebrae_installer::data_dir()`:

- **LocalHost (always on):** Boots `crates/chat-runtime` (per-conversation Tokio
  actors driven by pure `step(state, event) -> (next_state, Vec<Effect>)`
  transitions) and binds the local UDS control server (`0o700` directory, `0o600`
  socket, `<104`-byte macOS `sun_path` guard) unconditionally at startup—even when
  unenrolled, offline, or after workflow identity retirement.
- **WorkflowHost (enrollment-gated):** Runs `DaemonSupervisor` → `ProjectSupervisor`
  → `StepExecutor` against Sacrum when enrolled. Credential expiry, Sacrum outages,
  or identity retirement stop *only* `WorkflowHost` and never exit `vtb-daemon` or
  disrupt active local chat sessions.
- **Graceful shutdown:** Receiving `SIGTERM`/`SIGINT` drains in-flight local UDS
  connections, stops `WorkflowHost` cleanly, checkpoints the SQLite WAL database,
  removes the UDS socket file, and releases the `fs2` lock.

### Unified SQLite WAL Store, Backup & Rollback

App-owned local chat state (sessions, turn attempt ledger, queues, reconnectable
permissions, incremental ACP transcripts, and catalog metadata) lives in one
SQLite WAL database (`local-chat.db`, migrated via `PRAGMA user_version`) under
`vertebrae_installer::data_dir()`. Provider-owned transcripts (`~/.claude`,
`~/.codex`) remain read-only and Git refs (`refs/vertebrae/*`) remain in `.git`.

Each account's chat catalog is one JSON document in `catalog_sidecars`, which stays
authoritative for chats and pending edits. `catalog_chats` indexes its chats by
account and project, so that `load_local_chat_project_history` and
`load_cached_local_chat_project_exclusions` do not decode the document. The
transaction that saves a document also updates its changed rows. Triggers mark the
rows stale after any other write, and the next read rebuilds them. The `exclusion`
column holds what the last active-only read hid. It is not in the document, so
completing or reopening a ticket rewrites only the affected rows. After a change to
what `account_catalog::projection::classify` returns, raise `VIEW_VERSION` in
`store/chat_visibility.rs`. Measure these reads with
`forge test --release -p vertebrae-chat-runtime --lib history::bench -- --ignored --nocapture`.

- **Backup:** Stop `vtb-daemon` (or run `sqlite3 local-chat.db ".backup local-chat.backup.db"`)
  so WAL frames are flushed into a consistent snapshot.
- **Rollback:** Legacy v3/v1 `deny_unknown_fields` JSON/JSONL files are left
  untouched/snapshotted during import. To roll back, stop `vtb-daemon`, move
  `local-chat.db` (plus `-wal`/`-shm`) aside, and restore the previous binary
  release; the legacy files remain intact.

#### Installation identity

The table `installation_identity` in `local-chat.db` holds one UUID, under which
Sacrum files this installation's chats. It is also the installation's *location*, to which
[enrollment](SACRUM_CONFIG.md#location) binds the daemon.
`LocalChatStore::open_installation` creates it when `vtb-daemon` starts, enrolled or not.
Enrolling a location creates it earlier if needed (`ensure_installation_id`). Everything
else only reads it, with `installation_id` or, without opening or migrating the store,
`find_installation_id`. Installing binaries does not touch it, and the database refuses
to change or delete it.

- **Upgrade:** Releases before schema 12 kept the UUID in `chat-installation-id`. The
  daemon imports it and leaves the file alone. If the file is invalid, or names
  another UUID than the database, the daemon does not start and its log names the file
  and, for a conflict, both UUIDs. An invalid file is refused before the database is
  migrated. Put back the right file. Remove it only if `local-chat.db` already holds
  the right UUID.
- **Restored backup:** The UUID belongs to the data directory, not to the machine.
  Restoring `local-chat.db`, on this or another machine, continues the same
  installation. Never run the original and the copy at the same time: Sacrum cannot
  tell them apart. A backup from before schema 12 has no UUID, so restore its
  `chat-installation-id` too. Without that file the daemon creates a new one.
- **Independent clone:** A copied home directory or disk image is still the same
  installation. To make the copy independent, before its daemon first starts, move
  every chat file in its data directory aside: `local-chat.db` (plus `-wal`/`-shm`),
  `chat-installation-id`, `chat-catalog-*`, `local-chat-*`, `acp-transcripts`,
  `app-state.json` and `legacy-pre-cutover-snapshot`. The daemon then creates a new
  UUID and an empty chat store. The chats stay with the original, because their catalog
  state belongs to its UUID. Enroll the copy again: a copied `daemon.toml` still names
  the original's daemon, and enrolling the copy gives it its own.
- **Rollback:** An older daemon cannot open schema 12. After the rollback above it uses
  `chat-installation-id`, which an installation created on schema 12 does not have. To
  keep the UUID, write it to that file first:
  `sqlite3 local-chat.db "SELECT installation_id FROM installation_identity" > chat-installation-id`

### Project registry

`crates/project-registry` owns which checkout on this machine belongs to which
project. Its table `project_checkouts` in `local-chat.db` maps a slug to a project ID,
a path and the connection (backend and API token) it was registered with. The
catalog's `accounts` document names the account behind a connection.

`crates/project-registry` also decides which discovered checkout belongs to which
project: `RepositoryOrigin` reduces a remote to `host[:port]/path`, and `associate` matches
it to the account's projects in the transaction that saves the result, so that a
registration, removal or root change made during a scan counts. Discovered checkouts are
rows of `project_checkouts` marked `discovered`, so everything that reads projects finds
them. `checkout_roots` and `removed_projects` hold the user's choices (schema 14).
[CheckoutDiscovery.tla](../crates/daemon/model/CheckoutDiscovery.tla) models the races.

The daemon creates the tables with the store's other migrations (schema 13). The CLI,
GUI and daemon then read and change them directly, so the daemon need not run. Until
the tables exist, the `[projects]` entries of `config.toml` count. The first use of the
tables copies the entries and marks them as copied in one transaction, while holding
the lock of `config.toml`. After that only the database is read and written; nothing
is written to both. [Project checkouts](SACRUM_CONFIG.md#project-checkouts) describes
upgrades, rollbacks and worktrees, and
[the model](../verification/project-registry/README.md) covers races and crashes.

### Reviews of Branches

`crates/daemon/src/reviews` owns reviews and is their only writer; the GUI goes
through the local server (`list_reviews`, `get_review_tickets`, `open_review`, `get_review`,
`get_review_changes`, `get_review_intent`, `set_chunk_reviewed`,
`start_review_discussion`, `delete_review_discussion`, `get_review_edit_changes`, `undo_review_edit`,
`fix_review_finding`, `report_review_findings`,
`resolve_review_finding`, `dismiss_review_finding`, `reopen_review_finding`,
`delete_review`,
`remove_review_worktree`, `list_review_branches`, `fetch_review_branches`,
`measure_review_branch`, `get_branch_prs`, `get_branch_standings`,
`fetch_review_branch`, `update_review_branch`, `update_branch_story`,
`stop_branch_story`, and the `branch_review_changed` event). A project has
one review per branch, and opening it again returns it.

- **Revisions** hold the merge base, HEAD, a snapshot of uncommitted work and
  the walk's chunks (`crates/worktree-changes`: `capture`, `chunks`). The
  schema refuses to update one. The daemon makes a new one when the branch, its
  base or its files move, but not during a rebase. The current revision stays,
  and so does any that a story, finding or discussion holds
  (`review_revision_holders`). Others go two hours after being replaced, so a
  slow review can still land.
- **Merged branches** (`crates/worktree-changes`: `merged`; `reviews/merges.rs`,
  `review_merges`). A merge leaves nothing between a branch and its base, so a
  merged branch is compared with the merge base there was just before.
  - *Git tells first.* A merge commit is the first commit on the base's own line
    that has the branch. A squash or rebase is the commit whose tree is what
    merging the branch into the one before it gives. When the base only moved
    forward onto the branch, the review's earlier revisions tell.
  - *A pull request tells the rest*: a squash that was edited, or commits that
    are no longer here, which are fetched by ID. GitHub is asked when a review
    opens empty or its branch is nowhere. What `get_branch_prs` finds is used
    too, without the caller waiting.
  - *What is stored* is the last merge: its head, merge base, commit and time.
    `ReviewRecord.merged` is set only while the current revision is at that
    head. Later commits are compared with it, so only they are new. One whose
    commit left the base, as when a local merge is undone, is forgotten.
  - *A branch that is gone* keeps its revision. A review can be opened for one
    that was merged; it has no checkout and the branch is not made again. When
    its commits cannot be found, opening fails with the reason, and an existing
    empty review has `commits_missing`.
- **Snapshots** are commits made with an in-memory index, so the user's index
  and files are untouched. `refs/vertebrae/reviews/<review>/<revision>` keeps
  them from `git gc`. Uncommitted files over 16 MiB are listed, not copied.
- **Branches to choose from.** A branch that is both local and on a remote is
  listed once, as local. Listing reads only refs; the size of each change is
  measured per branch, on request. Fetching covers every remote, drops
  remote-tracking refs of branches deleted there, and writes nothing else but
  `vertebrae-fetched` in the common git directory: its time is when the remotes
  were last fetched, because git empties `FETCH_HEAD` when a fetch fails.
- **Changes.** `get_review_changes` gives a revision's files and patches, read
  from Git in the main checkout, so they can be read after the review's own
  worktree is gone. A file without a patch (binary, too large) names its
  contents in `WorktreeChange.content`, so new contents are a new chunk.
- **Without a model** a review still tells what it is. `get_review_changes`
  also gives the revision's `Outline` (`crates/worktree-changes`): the branch's
  own commits, and the size by area. An area is a directory; the most changed
  one is split for as long as few remain. `get_review_intent` gives what the
  pull request the page found says, else the title and goal of the review's
  ticket, else that there are only commits. A source that cannot be read is
  passed over.
- **Reviewed marks** (`review_marks`) belong to the review, by chunk
  fingerprint: the path and the changed lines, without line numbers or context.
  A chunk whose content changes is unread; one that only moves keeps its mark.
  Marks are kept when their chunk goes, so a chunk that comes back, after a
  revert or a stash, is still read. `ReviewRecord.reviewed_count` counts the
  current revision's chunks that are marked.
- **Discussions** (`review_discussions`) are owned by the review; a chat's are
  in the account catalog, and none is in both. The row holds the lines as they
  were read, the revision they were read in (which it keeps), what was first
  asked and what the agent ran on. Its ID, `review-discussion-<uuid>`, is also
  its conversation's, so the transcript is an ordinary one. Deleting a review
  ends its sessions and removes its discussions with their conversations. They
  stay on this machine: Sacrum's catalog holds chats, and a review's discussion
  is refused there (`save_local_chat_session_index`).
  - *Asking only reads.* The manager starts such a session from the row alone:
    read-only, with the lines, their reason and finding in the agent's
    instructions, whatever permission the caller sent. Claude gets only its
    reading tools, Codex a read-only sandbox. An ACP agent has no such limit
    we can set, so it is refused. A conversation without its row does not start.
  - *Editing changes the branch's files* (`reviews/edits.rs`, `review_edits`).
    An edit is one turn of the discussion, in a process of its own that has
    file tools and no commands, so undo covers all it can do. It leaves its
    changes uncommitted. The branch must be checked out.
  - *One edit at a time per worktree.* `WorktreeTurns` (chat runtime) holds the
    worktree from before the edit's first revision until after its last. An
    edit waits for the turns under way there, and turns asked later wait for
    it, in order. Chats still share a worktree with each other. Meanwhile the
    review makes no revision, and its branch is not updated nor its checkout
    removed.
  - *What an edit changed* is the difference between the revisions made just
    before and just after it, which its row holds. That is known for one that
    failed or was stopped too. One cut off by a restart is settled when the
    daemon starts, from the files as they then are.
  - *Undo* (`crates/worktree-changes`: `undo.rs`) puts back only the lines the
    edit changed, and keeps later changes beside them. If any of its lines
    changed since, or can't be told apart, it refuses with the reason and
    writes nothing.
  - *Following the code.* `get_review` places each on the current revision from
    the one it was read in: through edits around it, renames, and a move whose
    chunk has the same fingerprint. Lines that were changed have no place.
- **Stories** (`reviews/stories.rs`, `review_stories`) belong to the review and
  are written over one revision, which each holds. `open_review` starts one
  when asked to and the review has none, and answers without waiting for it. A
  workflow script asks (`story: true`); the GUI never does.
  `Story::place` (`crates/review-engine`) lays a story over the current
  revision's chunks: each is told, left out by the story, or new, and in one of
  those only. It finds a chunk by its content, then by its declaration (told,
  but changed). Staleness is counted from that placement and never stored, so
  a rebase that changes no chunk leaves a story current. An edit moves the story
  along without the model (`Story::after_edit`): a chunk it changed keeps its
  place, and a new one is told with the request as its reason.
  `update_branch_story`
  either fits (`fit`) the story, asking the model about new and changed chunks
  only, or writes another (`rewrite`). There is one write per review at a time,
  kept in `review_story_writes`. The story it replaces stays until it succeeds,
  and one that fails, is stopped or is cut off by a restart changes nothing.
  A story also holds what nobody has verified and up to three diagrams
  (`review_story/diagrams.rs`): a flow spec, the chapter it shows, beats that
  show another one, and the code its parts stand for. The links follow every
  renumbering, placement and fit. One that leads nowhere is dropped and its
  diagram stays. The daemon does not check the spec; the page leaves out one it
  cannot draw. `flow_guide.md` tells the writer which part kinds, ports and
  verbs there are, and a GUI test holds it to the registry. A change read in
  parts gets its diagrams when the parts are joined, from the hunks' names.
- **Findings** (`reviews/findings.rs`, `review_findings`) belong to the review,
  by source and the key that source gave them. Pull request comments and
  failed checks are not findings.
  - *Reporting* (`crates/review-engine`: `review_findings`). A report names its
    source, the revision it read and whether it is complete, and is stored
    whole or not at all: one bad finding refuses it, by name. A known key is
    updated, never doubled. A fixed or withdrawn one opens again. A dismissed
    one stays dismissed until it is on other code. A complete report withdraws
    its own source's open findings it leaves out, and no other source's.
  - *Closing.* `resolve_review_finding` is a source's word that it is fixed,
    and never takes a person's dismissal back. Only a person dismisses, with a
    reason, and reopens.
  - *Code scores.* `vertebrae_worktree_changes::findings` gives each signal a
    key by file and function, not by line, so reporting it again after code
    above it moved finds the same finding.
  - *Fixing.* `fix_review_finding` starts an edit in a discussion that names the
    finding. An edit that completes with changes makes the finding fixed.
    Undoing the last such edit opens it again, as does a new report of it. One
    whose code the changes no longer show cannot be fixed this way.
  - *Following the code.* A finding holds the revision it was last reported on.
    Where it is now (in place, changed or gone) is worked out on every read, by
    its chunk's content, then by the chunk's declaration, and never stored: code
    that goes does not close a finding.
- **Ticket** (`reviews/tickets.rs`). A review is for the ticket it names
  (`ticket_id`), else for the one ticket whose worktree is on its branch now.
  With none or several, or when the named one is gone, it has no ticket.
  Epics, tasks and archived tickets do not count for a branch.
  `get_review_tickets` works it out on each read, apart from `list_reviews`,
  because it asks Sacrum and reviews are read without it.
- **Checkout.** A branch is reviewed where it is checked out. Otherwise the
  daemon makes a worktree beside the main checkout, named
  `<project slug>-<ticket short id>` when the branch names a ticket
  (`ticket/7765cee8-title` → `vertebrae-7765cee8`), else
  `<project slug>-<branch>`, with a number if that is taken. The slug is the
  one the project is registered as, whatever the main checkout's directory is
  called. Worktrees that already exist are used where
  they are and never renamed. A branch only on a remote is fetched and made
  local first. An open that fails takes back the worktree and branch it made.
  Making a worktree again for an existing review is announced at once, also
  when it brings no new revision.
- **Pull requests** are looked up on GitHub by branch, in any state, and never
  stored; nor are their comments. An open one wins, then the last updated. One
  whose head is in a fork is not the branch's own. `get_branch_prs` answers per
  branch, so one that fails or has no GitHub remote does not hide the others.
- **GitHub's rate limit** is kept by `GitHubClient` for every caller. Once a
  limit is reached, `RateGate` refuses requests with `rate_limited` and the time
  left, without sending them, until GitHub's reset or `retry-after` has passed,
  or for a minute when GitHub names no time. GraphQL and REST count apart.
- **CI time** (`review_engine::github::ci_run`, `get_github_ci_run`) is read per
  workflow run and attempt, and never stored. The jobs' times come from the
  Actions REST API. What each job needs is only in the workflow files, read at
  the run's commit and, for the reusable workflows in `referenced_workflows`, at
  theirs. A pull request's run is made from a merge commit that GitHub names
  only through a workflow called from the same repository; without one, the file
  is read at the PR's head. GitHub lists jobs by name, so a name is matched to
  the job that made it (its `name` with a gap per expression, matrix values,
  `caller / job` for calls). The chain goes from the last job to end to the
  needed job that ended last, through skipped jobs, and stops at jobs kept from
  an earlier attempt. An unreadable file, a name that fits no job or several, or
  a job that started before one it needs had ended gives the reason in place of
  a chain, never a guess. Files are cached by commit in `vertebrae-github`.
- **Standing** (`worktree_changes::sync`) is worked out from the commit graph on
  each read: not pushed, in sync, ahead, behind or diverged, against the PR's
  head or else the branch of the same name on its remote. The configured
  upstream is not used, because a branch made from `origin/master` may track it.
  `not_fetched` means the PR's head is not here yet; `fetch_review_branch` gets
  it.
- **Update** only fast-forwards a branch that is behind. It refuses, changing
  nothing, when an uncommitted file is among those the update changes, and never
  stashes. A branch checked out nowhere has only its ref moved, and only if it is
  still where it was read.
- **Removal.** Deleting a review keeps its worktree. Removing the worktree is
  its own request: refused for the main checkout, during a rebase, and while
  there is uncommitted work that the user has not confirmed losing.

### Version-Locked Upgrades & UDS Security

- **Exact handshake:** Every UDS connection exchanges
  `Hello { protocol_version, storage_schema_version, daemon_version }`. On any
  mismatch, the GUI surfaces a version-mismatch banner and **never** falls back
  to a second embedded writer against `local-chat.db`.
- **Upgrade order:** Upgrade `vtb-daemon` and the desktop GUI together (or restart
  `vtb-daemon` immediately after updating the bundle) so both sides report the same
  `daemon_version` and `storage_schema_version`.
- **Peer-PID ancestry guard:** Control UDS connections verify peer credentials
  (`LOCAL_PEERPID` on macOS, `SO_PEERCRED` on Linux) and reject daemon-spawned
  agent child process groups so agents cannot self-approve permissions. `vtb-gate`
  uses a separate socket from the client control socket.

### Operational Troubleshooting

| Symptom | Cause | Action |
|---|---|---|
| GUI shows **Daemon version mismatch** banner | Desktop app and running `vtb-daemon` have different `daemon_version` or `storage_schema_version` | Install the update in Settings > Updates, or see [When the app starts](update-recovery.md#when-the-app-starts). Reopening the app leaves a running daemon alone. Never delete `local-chat.db` to bypass version checks. |
| GUI shows **Daemon unavailable** | `vtb-daemon` is not running or socket path exceeds 104 bytes on macOS | Check `vtb-daemon` logs in `vertebrae_installer::data_dir()`, verify socket dir permissions (`0o700`) and socket mode (`0o600`), and ensure `XDG_RUNTIME_DIR`/data dir path is short. |
| Second `vtb-daemon` exits immediately with `AlreadyRunning` | Existing daemon holds the `fs2` lock in `data_dir` | Inspect the running PID; stop the existing instance cleanly before starting another. |
| Agent tool call receives `PermissionDenied` on control socket | Peer-PID ancestry guard blocked a daemon-spawned child process | Expected security behavior; approvals must be resolved by a non-child client (e.g. desktop GUI). |
| Turn marked `uncertain` after crash | Process crashed after bytes were written to provider (`dispatched` in Turn Attempt Ledger) | Inspect conversation state on reconnect and explicitly retry or dismiss; the runtime never auto-retries post-dispatch. |

### Baseline vs. Post-Cutover Latency & Memory Profile

- **Memory:** Consolidating 6 fragmented JSON/JSONL stores and per-window
  `LocalChatSessionManager` instances into one `vtb-daemon` `LocalHost` with
  SQLite WAL removes duplicate in-memory transcript/catalog copies from the Tauri
  process; closing the desktop GUI frees WebView/React memory while active turns
  and queued follow-ups continue in `vtb-daemon`.
- **Latency:** Local UDS round-trips (`send_command` / `query_snapshot` / ordered
  `(epoch, seq)` stream delivery) add sub-millisecond IPC overhead while
  eliminating full-file JSON rewrites on every ACP transcript delta and queue edit.
