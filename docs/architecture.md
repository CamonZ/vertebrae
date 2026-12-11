# Architecture

Vertebrae is a Rust workspace with interface, daemon, and test crates. The production crates share a trait-based service abstraction backed by the Sacrum GraphQL API and Phoenix channels.

> For the full system-level view including the Sacrum backend, daemon execution model, and real-time architecture, see [System Overview](system-overview.md).

## Crate Map

```
vertebrae/
├── crates/core/           # Shared contracts: traits + domain models
├── crates/harness/        # Provider selection/composition for HarnessRuntime
├── crates/harness-core/   # V1 runtime, event, and replay contracts
├── crates/harness-claude/ # Claude streaming CLI adapter
├── crates/harness-codex/  # Codex App Server streaming adapter
├── crates/harness-acp/   # Shared ACP chat and workflow adapter
├── crates/sacrum-client/  # HTTP client implementing the service traits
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

    subgraph "Shared Contract Layer"
        TS["TaskService trait"]
        WS["WorkflowService trait"]
        ES["ExecutionService trait"]
        SS["StepService trait"]
        AS["ArtifactService trait"]
        VSvc["VertebraeServices container"]
    end

    Factory["HarnessRuntimeFactory<br/>crates/harness"]
    Claude["Claude adapter<br/>crates/harness-claude"]
    Codex["Codex adapter<br/>crates/harness-codex"]
    ACP["Shared ACP adapter<br/>crates/harness-acp"]

    subgraph "Backend Client (crates/sacrum-client)"
        SC["GraphqlClient (reqwest)"]
        STS["SacrumTaskService"]
        SWS["SacrumWorkflowService"]
        SES["SacrumExecutionService"]
        SSS["SacrumStepService"]
        SAS["SacrumArtifactService"]
    end

    subgraph "Remote Backend"
        Sacrum["Sacrum (Phoenix/Elixir)"]
        GQL["GraphQL API + Bearer auth"]
        WS2["WebSocket (Phoenix Channels)"]
    end

    CLI --> VSvc
    GUI --> VSvc
    Daemon --> VSvc
    GUI --> Factory
    Daemon --> Factory
    Factory --> Claude & Codex & ACP

    VSvc --> TS & WS & ES & SS & AS
    TS -.-> STS
    WS -.-> SWS
    ES -.-> SES
    SS -.-> SSS
    AS -.-> SAS

    STS & SWS & SES & SSS & SAS --> SC
    SC -->|POST /graphql| GQL --> Sacrum

    GUI -.->|Real-time sync| WS2
    Daemon -.->|Run step events| WS2
    WS2 --> Sacrum
```

## Core (`crates/core`)

The shared contract layer. Contains **no backend implementation** — only traits, domain models, and error types.

### Service Traits

| Trait | Purpose |
|-------|---------|
| `TaskService` | Task CRUD, relationships, sections, code refs, tree queries |
| `WorkflowService` | Workflow CRUD, assignment, step progression, chaining |
| `ExecutionService` | Step execution history and session logs |
| `StepService` | First-class workflow step CRUD |
| `ArtifactService` | Project-scoped artifact CRUD |

### Service Container

`VertebraeServices` bundles all five service traits:

```rust
pub struct VertebraeServices {
    pub tasks: Arc<dyn TaskService>,
    pub workflows: Arc<dyn WorkflowService>,
    pub executions: Arc<dyn ExecutionService>,
    pub steps: Arc<dyn StepService>,
    pub artifacts: Arc<dyn ArtifactService>,
}
```

CLI, GUI, and daemon all construct it via a `from_sacrum()` factory at startup. Commands and handlers only depend on the traits — never on transport details.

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

## Harness Crates

The harness crates are the only place provider wire protocols live. Every
surface — GUI local chat and daemon step execution — talks to them through one
provider-neutral contract, so there is a single normalized event stream for
both live delivery and `format=harness` `SessionLog` replay.

### Crate ownership

| Crate | Owns | Must not contain |
|-------|------|------------------|
| `crates/harness-core` | The V1 contract: `HarnessRuntime`, `SessionHandle`/`TurnHandle`, `HarnessEventV1` + drafts, `EventSequencer`, `EventSink`, `ControlSink`, capabilities, and the canonical projection | Provider wire types, surface orchestration |
| `crates/harness-claude` | Claude Code discovery, launch policy, live stream-json decoding, durable transcript discovery/replay, control responses, process lifetime | GUI, daemon, actor, persistence, or provider-settings code |
| `crates/harness-codex` | Codex managed App Server daemon attachment, WebSocket JSON-RPC, durable rollout discovery/replay, model catalog, turn and control mapping | GUI, daemon, actor, persistence, or provider-settings code |
| `crates/harness-acp` | ACP v1 session negotiation, model discovery and selection, interactive chat, new/resumed/forked workflow sessions, one-shot runs, and normalized V1 events | GUI, daemon, actor, persistence, or provider-settings code |
| `crates/harness` | Runtime **selection** only: `HarnessRuntimeFactory` maps a step's explicit `harness` (`claude`, `codex`, `typesafe`, `acp`) to an adapter; when absent, it preserves the legacy `AgentConfig.provider` default/backfill path | Wire protocols, event decoding |

Only `crates/harness` depends on the adapter crates. Surfaces depend on
`vertebrae-harness` (construction) and `vertebrae-harness-core` (contract), and
never on a concrete adapter crate directly — that is what keeps provider
knowledge out of the daemon and the GUI.

```
crates/daemon ──┐                  ┌── crates/harness-claude
                ├── crates/harness ┤
crates/gui ─────┘        │         └── crates/harness-codex
                         │                     │
                         └──── crates/harness-core ────┘
```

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
harness crates; the GUI receives normalized V1 events through
`HarnessRuntimeFactory`.

Durable replay is paged newest-first at the provider-neutral boundary. Each
page retains chronological event order and returns an opaque cursor for the
next older page. The cursor binds its event boundary to a transcript revision
(path, byte length, and modification time), adapter normalizer version, and
replay stream, so a changed transcript or projection invalidates an outstanding
cursor instead of combining events from different revisions.
Prepending pages reconstructs the same ordered normalized event stream as full
replay. Cold newest-page requests read a bounded JSONL tail in the provider
adapter; stable source-position sequences and deterministic replay event IDs
make that page identical to a later full normalization. Older-page requests
may populate a revision-keyed normalized cache that is bounded by entries,
events, and serialized bytes. Provider paths, JSONL formats, indexing, and
decoding remain adapter-owned.

The shared paging machinery lives in `harness-core/src/replay/` as focused
modules: `cursor.rs` (cursor codec), `revision.rs` (transcript revision
identity), `tail.rs` (bounded JSONL tail reads), `cache.rs` (bounded LRU plus
single-flight loading), and `mod.rs` (the page contract and the
`load_transcript_page` driver that adapters delegate to). An adapter supplies
only discovery, its projection key, a bounded tail decoder, and a full
normalizer; every branching decision — cold tail, cache hit, deferred
normalization — lives in the one shared driver. Codex keeps its rollout record
parsing in `harness-codex/src/rollout.rs`; the GUI keeps replay bookkeeping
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
   `harness-core`. Emit `HarnessEventDraftV1` — never a provider-shaped event —
   map provider approvals onto `ControlRequestEnvelope`, and own the
   translation of a `ProviderProfile` into launch settings.
3. Add the crate as a dependency of `crates/harness` only, and extend
   `HarnessRuntimeFactory::create_for_resolved` plus
   `normalized_request_config` with the new match arm.
4. Surfaces need no provider-specific code: the daemon persists the normalized
   events unchanged, and the GUI renders them through the existing projection.

Adding a provider for an existing harness needs no code: declare it under
`[providers.<id>]`.

## Sacrum Client (`crates/sacrum-client`)

Concrete implementations of all service traits via GraphQL.

### Configuration

- `~/.config/vertebrae/config.toml` holds global Sacrum settings and project registrations
- `VTB_URL`, `VTB_TOKEN`, and `VTB_PROJECT_ID` can override CLI configuration
- `SacrumConfig::load()` resolves the CLI project by matching the current git root against configured project paths
- `SacrumConfig::load_for_project()` resolves a GUI-selected project by slug

See [SACRUM_CONFIG.md](SACRUM_CONFIG.md) for full reference.

### HTTP Client

`GraphqlClient` wraps `reqwest::Client` with bearer auth:

- Posts all operations to `{base_url}/graphql`
- Sends `Authorization: Bearer <token>` and `Content-Type: application/json`
- Extracts typed values from `data.<field>`
- Reports GraphQL errors separately from HTTP errors

### Service Implementations

| Struct | Implements | Maps to |
|--------|------------|---------|
| `SacrumTaskService` | `TaskService` | Task GraphQL queries and mutations |
| `SacrumWorkflowService` | `WorkflowService` | Workflow GraphQL queries and mutations |
| `SacrumExecutionService` | `ExecutionService` | Execution GraphQL queries and mutations |
| `SacrumStepService` | `StepService` | Step GraphQL queries and mutations |
| `SacrumArtifactService` | `ArtifactService` | Artifact GraphQL queries and mutations |

## CLI (`crates/cli`)

Binary name: `vtb`

- Uses `clap` with derive macros for argument parsing
- Follows Rust 2024 edition conventions
- 30+ subcommands organized in `crates/cli/src/commands/`
- Output modes: tree (hierarchical, default), table (flat), JSON (`--json`)
- At startup: loads Sacrum config, creates `SacrumClient`, builds `VertebraeServices`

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
`not_found`, `invalid`, `cancelled`, or `transport`. Services are never called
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
`vtb::cmd::run` spawns an
argv command (no implicit shell) as the daemon user, unsandboxed, in its own
process group, defaulting to the step's working directory (task worktree, else
project root) carried on `ScriptScope`, with the login-shell `PATH` that
provider subprocesses get unless the script's `env` overrides it. It runs through
`HostContext::block_on_owned` instead of `call`: the future is never dropped on
cancel; it terminates the group (SIGTERM, then SIGKILL after a grace period via
`vertebrae_harness_core::reap_process_tree`) and reaps the leader before raising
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
publisher after reconnect. The report contains daemon version, host/platform
metadata, startup time, and discovered provider/harness readiness booleans.
Credentials, executable paths, diagnostics, project identifiers, and capacity
or queue counts are never sent. Phoenix protocol heartbeats keep the socket
alive but do not update Sacrum daemon liveness; application heartbeats do.

At daemon boot, shell PATH, provider executable discovery, managed skill roots,
and Claude installed-skill compatibility are captured in one immutable,
process-local capability snapshot shared by all project and step actors. The
snapshot is observational: a missing provider remains present with its
diagnostic, and the requested step retains the existing provider error path.
Installing or updating Claude Code, providers, or skills while the daemon is
running takes effect after restart. File-backed provider profiles, TypeSafe
settings and credential references are captured separately for each new request;
active executions retain their owned configuration. Credential resolution holds
a shared config-file lock until the selected key is captured, coordinating with
atomic settings writes and retirement of old OS-store entries. Custom-provider
readiness metadata is refreshed on the existing application heartbeat.

## GUI (`crates/gui`)

Tauri 2 + React 19 desktop application.

See [GUI Development](gui-development.md) for dev setup and frontend details.

- **~34 Tauri commands** wrapping `VertebraeServices`
- **WebSocket real-time sync** via Phoenix channels

The GUI reads the account-scoped daemon fleet/detail GraphQL snapshots and
consumes the account-channel `daemon_metrics` event. Tauri maps the durable
snapshot to `Daemon` and the ephemeral event to `DaemonMetrics`; the frontend
merges metrics only into existing connection-scoped cache entries. Live health,
freshness, and capability values shown by the inspector therefore remain
server-derived and unavailable values are not inferred locally.
- **Provider-neutral local chat harnesses** for Claude and Codex sessions,
  built through the shared `HarnessRuntimeFactory` (see [Harness Crates](#harness-crates))
- Workflow execution commands delegate to Sacrum; daemon clients pick up execution events
