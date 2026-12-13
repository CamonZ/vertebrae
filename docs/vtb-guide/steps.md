# Steps

### Managing Steps

```bash
# Add a step to an existing workflow
vtb step add "Testing" -w <workflow-id> --harness claude \
  --goal "Verify implementation" \
  --model sonnet \
  --order 1

# Add a finish step (completes the task when reached)
vtb step add "Approved" -w <workflow-id> --harness claude --step-type finish

# Add a stop boundary (ends this run and continues to the one target later)
vtb step add "Pause Run" -w <workflow-id> --harness claude --step-type stop \
  --transition-to <next-step-id>

# Add step with transition restrictions
vtb step add "Needs Work" -w <workflow-id> --harness claude --transition-to <step-id>

# Add step with prompt and agent config
vtb step add "Coding" -w <workflow-id> --harness claude \
  --prompt "Implement the task described in {{task.id}}" \
  --agent-config '{"model":"opus","max_budget_usd":5.0}'

# Add provider execution settings
vtb step add "Codex review" -w <workflow-id> \
  --harness codex \
  --provider openai \
  --model gpt-5.5 \
  --speed-tier fast \
  --personality pragmatic \
  --verbosity high

# Add step with agents and skills
vtb step add "Review" -w <workflow-id> --harness claude \
  --agent .claude/agents/reviewer.md \
  --skill review \
  --skill simplify

# Add step with step type and output schema
vtb step add "Evaluate" -w <workflow-id> --harness claude \
  --step-type llm_inference \
  --output-schema '{"type":"object","required":["passed"],"properties":{"passed":{"type":"boolean"}}}'

# Persist validated structured output as a task artifact (Sacrum-owned)
vtb step add "Evaluate" -w <workflow-id> --harness claude \
  --step-type llm_inference \
  --output-schema '{"type":"object","required":["passed"]}' \
  --persistence-options '{"artifact":{"logical_name":"step_result"}}'

# Add a structured_inference step: provider, model, state, and questions are
# required; state may be JSON or a string template, questions may be @file
vtb step add "Classify" -w <workflow-id> --harness typesafe \
  --step-type structured_inference \
  --provider typesafe \
  --model <model> \
  --state '{"title":"{{ task.title }}"}' \
  --questions @classify-questions.json

# Add a human-input gate resolved by attaching an "approval" artifact
vtb step add "Needs Input" -w <workflow-id> --harness claude --step-type human_input \
  --role @approval-role.md --question @approval-question.md --artifact approval \
  --output-schema '{"type":"object","required":["approved"],"properties":{"approved":{"type":"boolean"}}}'

# Add a Rhai transformation without a provider harness
vtb step add "Transform" -w <workflow-id> --step-type execute \
  --script @transform.rhai --output-schema '{"type":"object"}'

# Add a routing step
vtb step add "Router" -w <workflow-id> --harness claude --step-type route

# Configure a route after its graph and predecessor contracts exist
vtb step update <step-id> --route-config '<route-config-json>'

# Add a promptless terminal step
vtb step add "Complete" -w <workflow-id> --harness claude --step-type finish

# Machine-readable creation result
vtb --json step add "Review" -w <workflow-id> --harness claude

# List, show, update, delete steps
vtb step list <workflow-id>
vtb --json step list <workflow-id>
vtb step show <step-id>
vtb step update <step-id> --goal "New goal" --model opus
vtb step update <step-id> --speed-tier fast --personality friendly --verbosity low
vtb step update <step-id> --clear-speed-tier --clear-personality --clear-verbosity
vtb step update <step-id> --prompt "New prompt for {{task.id}}"
vtb step update <step-id> --clear-prompt
vtb step update <execute-step-id> --script @transform.rhai
vtb step update <step-id> --output-schema '{"type":"object"}'
vtb step update <step-id> --clear-output-schema
vtb step update <step-id> --route-config '<route-config-json>'
vtb step update <step-id> --clear-route-config
vtb step update <step-id> --questions '{"label":{"type":"noul","instructions":"Is the label correct?","criteria":{"true":"The label matches","false":"The label does not match"}}}'
vtb step update <step-id> --persistence-options '{"artifact":{"logical_name":"step_result"}}'
vtb step update <step-id> --clear-persistence-options
vtb step update <step-id> --clear-agents --clear-skills
vtb step delete <step-id>
vtb step delete <step-id> --force
vtb --json step delete <step-id>
```

`vtb step add` takes a required `<name>` positional argument plus required
`--workflow` / `-w`. `--harness` is required except for `--step-type execute`,
which requires `--script` and `--output-schema` and rejects harness settings.
Run `vtb step add --help` for the complete creation flag list.
`--transition-to` accepts full UUIDs or 8-character short IDs. The global
`--json` flag returns a creation envelope with `command`, `status`, `step_id`,
and `workflow_id`.

For `structured_inference` steps, `--provider` and `--model` set
`config.provider` and `config.model` (any non-blank provider name; no
allow-list), `--state` sets the input, and `--questions` sets the map of
System One questions keyed by question ID. Each question carries a `type`
(`noul`, `choice`, or `score`), `instructions`, and `criteria` (optional for
`noul`). `--state` decodes a JSON object, array, or string and otherwise sends
the value as a string template; `{{ dotted.path }}` references are resolved by
Sacrum at dispatch. `--state` and `--questions` also accept `@path` to read the
value from a file. Sacrum requires all four fields on create and derives its
answer validation schema from the questions. For `llm_inference`, `--provider`
and `--model` remain `agent_config` shortcuts. Execute rejects inference flags;
`--state` and `--questions` are rejected on other types with
`config: $.<field>: is not supported for <type> steps`.

`--harness` selects the step runtime independently of model and request
settings. It accepts `claude`, `codex`, `typesafe`, or `acp`. Execute omits it and runs
Rhai directly. In other API clients, omission for inference keeps Sacrum's
configured default and provider backfill behavior. TypeSafe supports
`structured_inference` steps. Claude, Codex, and ACP run `llm_inference` steps.
`--provider` and `--model` continue to configure the request, and do not set
the step harness. `--provider` accepts a built-in provider or a custom
`[providers.<id>]` ID; see [Harness and Provider Settings](#harness-and-provider-settings).

`vtb step list` takes exactly one required `<workflow>` argument and no
command-specific flags. `vtb step list --help` shows only the global `--json`
flag plus `-h` / `--help`. Human-readable output is ordered by each step's
`order` field and includes the step name, ID, type, and model:

```text
Steps for workflow '<workflow-id>':
1. coding (id: a1b2c3d4, type: llm_inference, harness: claude, model: sonnet)
2. testing (id: e5f6a7b8, type: llm_inference, harness: codex, model: gpt-5.5)
3. approved (id: c9d0e1f2, type: finish, harness: claude)
```

The model is `agent_config.model` for `llm_inference` steps and `config.model`
for `structured_inference` steps; other types omit it. Missing harness values
are displayed as `server-default` and defer to Sacrum's default/backfill,
except execute, which displays `(none)` and uses no harness.

When the workflow has no steps, it prints `No steps found for workflow
'<workflow-id>'`. With the global `--json` flag, `step list` returns the raw
array of step objects and does not wrap the response in an `output` field.

`vtb step show` takes exactly one required `<id>` argument: the step ID to show.
It accepts a full UUID or an 8-character hex short ID and resolves IDs
case-insensitively. The command has no aliases, defaults, or value enums; its
help lists only `<ID>`, `--json`, and `-h` / `--help`.

Human-readable output is a flat detail view with the step ID and name, workflow
ID, order, step type, goal, agents, skills, model, output schema, transitions,
and created/updated timestamps:

```text
Step: 925c50ac-a1ed-4f5b-82c3-9dcb0773597b - implement
============================================================

Workflow:      84b28cbb-9c65-4d64-9ea0-b74587f9d056
Order:         1
Step Type:     llm_inference
Harness:       codex
Goal:          Implement the ticket in the assigned worktree.
Agents:        (none)
Skills:        (none)
Model:         gpt-5.5
Output Schema: (none)
Route Config:  (none)
Transitions:   57d373b1-e40d-4a42-9ae4-1c6461d7a2b9
Created:       2026-05-29 12:53
Updated:       2026-05-30 16:48
```

The config lines depend on the step type: `structured_inference` steps show
`Provider`, `Model`, `State`, and `Fields`; `route` steps show `Route Config`;
`wait_children` steps show `Output Schema` and `Children Session` (the fork
set with `--children-session fork:<step>`, or `(none)`); `human_input` steps
show `Role`, `Question`, `Artifact`, and `Output Schema`; `execute` definitions show `Script`
and `Output Schema`; config-less types show
`Config: (none)`.

Missing optional fields are shown as `(none)`, and missing timestamps are shown
as `-`. If a full UUID reaches `step show` but no matching step exists, the
command fails with `Step not found: <id>`. If an 8-character hex short ID cannot
be resolved, the shared ID resolver reports `step with prefix '<id>' not found`.

With the global `--json` flag, `step show` returns the raw `Step` object and
does not wrap the response in an `output` field:

```bash
vtb --json step show <step-id>
```

The JSON object includes fields such as `id`, `name`, `workflow_id`, `order`,
`goal`, `step_type`, `config`, `transitions_to`, `created_at`, and `updated_at`.
`config` holds the fields declared for the step type and is null for
`stop` and `finish`.
When configured, `persistence_options` is also included; it is `null`/absent
for steps without persistence configuration. `route_config` is nullable opaque
JSON and an empty object is distinct from `null`.

`vtb step update` takes exactly one required `<id>` argument: the step ID to
update. It accepts a full UUID or an 8-character hex short ID and resolves IDs
case-insensitively. Every command-specific flag is optional, so running
`vtb step update <step-id>` with no property flags is accepted and performs a
request with no property changes before reporting success.

| Flag | Short | Behavior |
|------|-------|----------|
| `--name <NAME>` | | Replace the step name |
| `--harness <HARNESS>` | | Select `claude`, `codex`, `typesafe`, or `acp`. Execute omits this flag. |
| `--goal <GOAL>` | `-g` | Replace the step goal |
| `--agent <AGENT>` | `-a` | Replace the full agents list; repeat for multiple agents |
| `--clear-agents` | | Replace the agents list with an empty list |
| `--skill <SKILL>` | `-s` | Replace the full skills list; repeat for multiple skills |
| `--clear-skills` | | Replace the skills list with an empty list |
| `--prompt <PROMPT>` | | Replace the execution prompt |
| `--clear-prompt` | | Explicitly clear a retained prompt |
| `--script <RHAI>` | | Replace an execute step's Rhai script, inline or from `@path`; omitted fields remain unchanged |
| `--agent-config <JSON>` | | Replace/overlay the full agent config from a JSON string |
| `--model <MODEL>` | `-m` | Set `config.model` on `structured_inference` steps, otherwise `agent_config.model` |
| `--provider <PROVIDER>` | | Set `config.provider` on `structured_inference` steps, otherwise `agent_config.provider`: a built-in provider (`anthropic`/`claude`, `openai`/`codex`, or `typesafe`) or a custom `[providers.<id>]` ID; alias `--model-provider` |
| `--state <JSON\|STRING>` | | Replace a `structured_inference` step's state; JSON or string template, or `@path` |
| `--questions <JSON>` | | Replace a `structured_inference` step's question map, inline or `@path` |
| `--codex-model-provider <PROVIDER>` | | Set `agent_config.codex_model_provider`; alias `--codex-provider`; only valid when the resulting provider is OpenAI/Codex |
| `--reasoning-effort <EFFORT>` | | Set `agent_config.reasoning_effort`; valid values are `low`, `medium`, `high`, and `xhigh`, plus `max` on Claude; not valid on the TypeSafe harness |
| `--speed-tier <TIER>` | | Set `agent_config.speed_tier`; values are `default` and `fast` |
| `--personality <STYLE>` | | Set the provider style identifier; Codex accepts `none`, `friendly`, and `pragmatic` when the selected model advertises support |
| `--verbosity <LEVEL>` | | Set `agent_config.verbosity` to `low`, `medium`, or `high`; alias `--output-verbosity`; currently valid for OpenAI/Codex |
| `--clear-speed-tier` | | Remove `agent_config.speed_tier` |
| `--clear-personality` | | Remove `agent_config.personality` |
| `--clear-verbosity` | | Remove `agent_config.verbosity` |
| `--output-schema <JSON>` | | Replace the step output schema from a JSON string |
| `--clear-output-schema` | | Remove an optional output schema; execute's required schema cannot be cleared |
| `--route-config <JSON>` | | Replace the opaque deterministic route configuration |
| `--clear-route-config` | | Remove the route configuration, leaving a route draft |
| `--role <TEXT\|@PATH>` | | Replace a `human_input` step's role (stored verbatim, never rendered) |
| `--clear-role` | | Remove the `human_input` role; the generic gate role applies |
| `--question <TEXT\|@PATH>` | | Replace a `human_input` step's question template |
| `--clear-question` | | Remove the `human_input` question |
| `--artifact <NAME>` | | Replace the logical name of the artifact that resolves a `human_input` step |
| `--clear-artifact` | | Remove the `human_input` artifact name |
| `--persistence-options <JSON>` | | Replace Sacrum's persistence configuration |
| `--clear-persistence-options` | | Remove the persistence configuration |
| `--order <ORDER>` | `-o` | Replace the 0-indexed step order |
| `--transition-to <STEP_ID>` | `-t` | Replace the full transitions list; repeat for multiple target steps |
| `--clear-transitions` | | Replace the transitions list with an empty list |

For replacement-list fields, update is not additive: any provided `--agent`,
`--skill`, or `--transition-to` values replace the existing list. The matching
`--clear-*` flags win for that field when present. `--agent-config` starts from
the supplied JSON; shortcut flags then overlay individual fields before the
config is validated and persisted. Speed tier, personality, and verbosity are
independent settings: reasoning effort controls internal reasoning, speed tier
selects serving latency, personality selects style, and verbosity controls
output detail.

Invalid JSON in `--agent-config`, `--output-schema`, `--persistence-options`, or
`--route-config`
fails before persistence. Sacrum validates persistence configuration and
surfaces errors for blank/overlong logical names, unknown keys, missing
`output_schema`, and terminal `finish`/`stop` steps.
For a `route` step, `--prompt` and other inference-only flags are rejected. Route
configuration errors are validated by Sacrum and retain their nested field
path in the CLI diagnostic. A route may be created without configuration as a
non-runnable draft, and `--clear-route-config` returns a configured route to
that draft state.
Built-in provider/model mismatches, Codex upstream provider usage when the
resulting provider is Anthropic, reasoning effort the harness does not accept,
and output verbosity on a non-Codex harness are rejected by the CLI before the
step is updated. For a
custom provider the CLI applies harness rules only when the step selects a
harness explicitly; the executing daemon validates the rest against its
profile.
If a full UUID reaches `step update` but no matching step exists, the command
fails with `Step not found: <id>`. If an 8-character hex short ID cannot be
resolved, the shared ID resolver reports `step with prefix '<id>' not found`.

Human-readable success output is:

```text
Updated step: <step-id>
```

With the global `--json` flag, `step update` returns an operation envelope:

```json
{
  "command": "step update",
  "status": "updated",
  "step_id": "<step-id>"
}
```

`vtb step delete` takes exactly one required `<id>` argument: the step ID to
delete. It accepts a full UUID or an 8-character hex short ID and resolves IDs
case-insensitively. Its only command-specific flag is `--force` / `-f`.
Deletion does not prompt for confirmation today, so `--force` is accepted for
compatibility with delete-style commands rather than changing behavior.

Human-readable success output is:

```text
Deleted step: <step-id>
```

With the global `--json` flag, `step delete` returns an operation envelope:

```json
{
  "command": "step delete",
  "status": "deleted",
  "step_id": "<step-id>"
}
```

The JSON `step_id` is lowercased. If a full UUID reaches `step delete` but no
matching step exists, the command fails with `Step not found: <id>`. If an
8-character hex short ID cannot be resolved, the shared ID resolver reports
`step with prefix '<id>' not found`.

### Step Properties

| Property | Description |
|----------|-------------|
| `name` | Step name (e.g., "backlog", "coding", "review") |
| `order` | Execution order (lower = first, 0-indexed) |
| `step_type` | `finish` marks the task complete when reached |
| `goal` | What this step accomplishes |
| `prompt` | Template sent to the executing agent (supports `{{task.id}}` interpolation) |
| `model` | AI model shortcut (sonnet, haiku, opus) |
| `agent-config` | Full LLM config JSON (model, budget, tools, permissions) |
| `provider` | Provider shortcut: built-in (`anthropic`/`claude`, `openai`/`codex`, or `typesafe`) or a custom `[providers.<id>]` ID; `--model-provider` is an alias |
| `codex-model-provider` | Codex upstream provider shortcut from `~/.codex/config.toml`; `--codex-provider` is an alias |
| `reasoning-effort` | Reasoning effort (`low`, `medium`, `high`, `xhigh`; `max` on Claude) |
| `agents` | Agent file paths for AI-assisted execution |
| `skills` | Slash commands available during this step |
| `transition-to` | Restrict which steps can follow this one |
| `step-type` | CLI creation type: `llm_inference`, `structured_inference`, `execute`, `route`, `wait_children`, `human_input`, `stop`, or `finish` |
| `script` | Execute step's Rhai source, inline or from `@path` |
| `output-schema` | JSON Schema for structured output enforcement (see below) |
| `route-config` | Opaque nullable V1 deterministic route program; only valid for `route` steps |

### Step Types

Each step has a fixed `step_type` that determines its role in the workflow.
The CLI exposes these types through `--step-type` and their type-specific config flags.

| Type | Description |
|------|-------------|
| `llm_inference` | **Default.** Runs the configured prompt through the selected agent harness. |
| `structured_inference` | Runs resolved state and fixed questions through the TypeSafe harness and returns its JSON answer map. |
| `execute` | Runs a Rhai JSON transformation in the daemon, which can read tasks and named artifacts in its project through `vtb::tasks` and `vtb::artifacts`, create, update, archive and delete tasks and edit their content and relationships through `vtb::tasks`, write and delete named artifacts through `vtb::artifacts`, send Markdown notifications to the project through `vtb::notifications`, and run local commands through `vtb::cmd`, validates its returned JSON, and completes without a provider harness. Create with `--script` and `--output-schema`. |
| `route` | Sacrum-local deterministic control step. Evaluates `route_config`; it does not dispatch a daemon prompt or use `output_schema` as a routing program. |
| `wait_children` | Parent/child orchestration barrier — pauses the parent until all child tasks complete. Handled server-side by Sacrum; the daemon does not execute this step type directly. |
| `human_input` | Human review/input gate. The workflow pauses for external input instead of dispatching a daemon execution. Configure it with `--role` (the resolving agent's role, stored verbatim, inline or `@path`), `--question` (a template rendered when the run parks, inline or `@path`), `--artifact` (the logical name that resolves the gate), and `--output-schema` (the JSON Schema the response must satisfy); all are optional. |
| `stop` | Run boundary. Ends the current TaskRun as `stopped` without completing the task or dispatching the step; it must have exactly one outgoing transition, which a later TaskRun follows. |
| `finish` | Promptless terminal step. Completes the task immediately, has no outgoing transitions, and is never dispatched to a daemon executor. |

```bash
# Set step type on creation
vtb step add "Eval" -w <wf-id> --harness claude --step-type llm_inference

# Create a human-input gate
vtb step add "Needs Input" -w <wf-id> --harness claude --step-type human_input

# Create a promptless terminal step
vtb step add "Complete" -w <wf-id> --harness claude --step-type finish

# Create a stop boundary with one continuation
vtb step add "Pause Run" -w <wf-id> --harness claude --step-type stop --transition-to <next-step-id>

```

A `route` step evaluates its `route_config` locally and deterministically,
without a daemon execution. Step type is fixed after creation; create a new
step to use a different type.

`finish` is the sole terminal step type. Its prompt, agent configuration, output
schema, and outgoing transitions must be empty. Sacrum owns task completion and
dependent-task readiness; the daemon and GUI render that backend state and treat
finish as a completion event rather than an AI execution.

`stop` is a run boundary, not a completion step and not the same as the operator
`vtb stop-taskrun` control. When the orchestrator reaches it, Sacrum stops the
current TaskRun with `outcome_kind=run_boundary`, leaves the task incomplete, and
does not dispatch the stop step. A later TaskRun bypasses the stop through its
single outgoing transition. The CLI and client reject stop steps unless exactly
one outgoing transition is provided.

The step types are carried unchanged through the Sacrum API, core models,
CLI JSON output, Tauri bindings, Atlas/task-location surfaces, and trace
normalization. Unknown future wire values remain available through the
`unsupported` compatibility variant.

### Execute transformations

Authored execute config has required `version=1`, non-empty `script`, and
valid JSON Schema object `output_schema`. `context` is server-written on executions;
authored `context` and obsolete `input` are rejected. Create and update with:

```bash
vtb step add "Transform" -w <workflow-id> --step-type execute \
  --script 'execution.previous_output.quantity * execution.previous_output.unit_price' \
  --output-schema '{"type":"number"}'
vtb step update <step-id> --script @transform.rhai
```

`--script` reads a UTF-8 file when prefixed with `@`, otherwise it preserves the
inline source. Creation sets `version=1` and requires a non-empty script and valid
JSON Schema object; script syntax and output validity are checked at runtime.
Updates preserve omitted config fields, and execute's required output schema
cannot be cleared. Omit `--harness`; inference flags are rejected. GraphQL config
remains available, while the GUI has no script editor in this PoC. Read a definition
with `vtb step show` or `vtb --json step show`; runtime context is available only
on a TaskRun's step execution.

Sacrum snapshots the complete canonical context and renders the script before
dispatch. The daemon binds `task`, `execution`, `inputs`, `steps`, `workflow`,
and `artifacts` as typed Rhai variables in a fresh scope. It returns
schema-validated JSON for later steps in the same TaskRun. Rhai runs in a
daemon-wide blocking worker with cancellation and no deadline, operation, or
size limits. Scripts can read tasks, their hierarchy and dependencies in the
execution's project through the `vtb::tasks` host functions, and artifact
bodies on a task or the project by logical name through `vtb::artifacts`.
`vtb::tasks::create`, `update`, `archive`, `unarchive` and `delete` write
tasks, and the section, checklist, code-ref, parent and dependency edits change
their content and relationships. `delete` refuses the running task and any
task with an active TaskRun, and cascades only when asked.
`vtb::artifacts::put` and `put_json` create or replace a named artifact on a
task or the project and record the execution that wrote it;
`vtb::artifacts::delete` removes one. `vtb::notifications::send` publishes a
Markdown notification, which can link tasks and artifacts with `vtb://` URIs,
to the project's Activity panel. Writes apply immediately; a failed or cancelled
script does not undo them, and creating a task or adding a dependency never
starts a TaskRun.
The pure `vtb::regex` and `vtb::time` modules provide bounded regex operations,
ISO 8601 calendar date/offset date-time parsing, UTC formatting, and checked
millisecond arithmetic; see [their API and accepted formats](../agent-context/workflows/steps/execute/regex-time.md).
The pure `vtb::json` and `vtb::text` modules validate values against a JSON
Schema, read JSON out of model prose, and cut text to a byte budget; see
[JSON and text helpers](../agent-context/workflows/steps/execute/json-text.md).
`vtb::cmd::run` runs a command in the task worktree (else the project root) and
returns its exit code and output; it runs as the daemon user with no sandbox,
timeout or output cap, and cancelling the step kills its process group. Sacrum
retains workflow progression and retries.

See [execute agent guidance](../agent-context/workflows/steps/execute/index.md) for the
CLI/GraphQL authoring, context/output example, limits, and diagnostics,
[a child-outcome rollup](../agent-context/workflows/steps/execute/host-reads.md)
that reads tasks and artifacts,
[plan children created once per key](../agent-context/workflows/steps/execute/host-writes.md),
[content and relationship edits](../agent-context/workflows/steps/execute/host-edits.md),
[artifact writes](../agent-context/workflows/steps/execute/host-artifact-writes.md),
[notifications](../agent-context/workflows/steps/execute/host-notifications.md),
[worktree splitting and scoring](../agent-context/workflows/steps/execute/host-code.md), and
[the Docker-only demo](../testing.md#rhai-execute-demo) for isolated verification.

### Deterministic route configuration

`route_config` is nullable, opaque JSON owned semantically by Sacrum. Vertebrae
only parses JSON syntax, checks argument consistency, transports the value, and
renders backend diagnostics. It must not interpret the route AST or generate a
prompt, output schema, or client-side evaluator.

A V1 configuration has this envelope:

```json
{
  "version": 1,
  "match_policy": "exactly_one",
  "rules": [
    {
      "id": "approved-result",
      "when": {
        "ref": "previous_output.route.result",
        "op": "eq",
        "value": "approved"
      },
      "transition": {
        "type": "intra_workflow",
        "step_id": "00000000-0000-0000-0000-000000000001"
      },
      "handoff": {"decision": "{{ previous_output.route.result }}"}
    },
    {
      "id": "urgent-task",
      "when": {
        "all": [
          {"ref": "task.level", "op": "in", "value": ["ticket", "task"]},
          {"ref": "task.tags", "op": "contains", "value": "urgent"},
          {"ref": "execution.step_visit_count", "op": "lte", "value": 3}
        ]
      },
      "transition": {
        "type": "inter_workflow",
        "workflow_id": "00000000-0000-0000-0000-000000000002"
      }
    }
  ],
  "default": {
    "transition": {
      "type": "intra_workflow",
      "step_id": "00000000-0000-0000-0000-000000000003"
    },
    "handoff": {}
  }
}
```

This example shows the complete V1 node shapes; choose predicates and targets
for the workflow so the rules remain mutually exclusive under
`match_policy: "exactly_one"`.

Replace the UUID placeholders with persisted graph targets. The closed V1
references are `previous_output.route.result`, `task.level`, `task.tags`, and
`execution.step_visit_count`. Their supported operators are respectively
`eq`/`neq`/`in`, `eq`/`neq`/`in`, `contains`/`contains_any`/`contains_all`, and
`eq`/`neq`/`lt`/`lte`/`gt`/`gte`/`in`. Conditions compose with non-empty `all`,
`any`, and `not` nodes. Every rule has a unique identifier, a condition, and a
transition; the optional handoff is copied into the next execution and may use
only the closed route interpolation context.

Sacrum requires exactly one rule to match. A `default` decision is used only
when no rule matches; it is required when an open-domain reference such as tags
or visit count leaves cases that rules cannot enumerate. An intra-workflow
target names an outgoing step transition. An inter-workflow target names an
outgoing workflow transition, which enters the destination workflow's configured
target or initial step. Sacrum also checks predecessor result schemas, target
edges, coverage, and graph legality; invalid nested rules are reported with
their full `route_config` path.

Recommended authoring order is: create the workflow topology and persisted
transition targets; give each predecessor its structured `route` result
contract; create the `route` step as a draft; then set `--route-config` and let
Sacrum validate the complete graph. `--clear-route-config` leaves a non-runnable
route draft. Route steps accept only `route_config` inside `config`. They do not use a
prompt or output schema. Existing route programs are not inferred or rewritten.

### Output Schemas

`llm_inference` and `wait_children` steps can define an `output_schema` — a JSON Schema
describing the expected structured output from the selected harness. When present:

- The daemon passes it to the selected harness subprocess, enforcing structured output
- The step-level `output_schema` takes precedence over `agent_config.json_schema`
- This enables reliable machine-readable responses for inference steps and other automated pipeline stages. It is not a route program: Sacrum routes from `route_config`.

```bash
# Set output schema on creation
vtb step add "Eval" -w <wf-id> --harness claude --step-type llm_inference \
  --output-schema '{"type":"object","required":["summary","passed"],"properties":{"summary":{"type":"string"},"passed":{"type":"boolean"}}}'

# Update output schema
vtb step update <step-id> --output-schema '{"type":"object"}'

# Clear output schema
vtb step update <step-id> --clear-output-schema
```

### Persistence Options

Steps may ask Sacrum's orchestrator to persist validated structured output as a
named JSON artifact attached to the current task:

```json
{"artifact":{"logical_name":"step_result"}}
```

The `logical_name` must be nonblank and at most 255 characters. Artifact
persistence requires an `output_schema`; Sacrum rejects unknown keys and
rejects persistence on `finish` and `stop` steps. `llm_inference` and `wait_children` outputs/snapshots are persisted by Sacrum,
while route decisions are handled and audited locally by Sacrum. Repeated
writes upsert the task's
`<logical_name>.json` artifact. The daemon only executes and validates output;
it does not interpret this setting or create artifacts.

### Harness and Provider Settings

`--harness` selects the runtime for a step. Its exact values are `claude`,
`codex`, `typesafe`, and `acp`. When the field is omitted, Sacrum's configured default
and provider-backfill behavior remain in effect; the daemon then derives the
harness from `agent_config.provider`. `--provider` and `--model` configure the
provider and model separately. Explicit provider/request settings must be
compatible with the selected runtime.

`--provider` names either a built-in provider (`anthropic`, `openai`,
`typesafe`) or a custom provider declared under `[providers.<id>]` in the
executing machine's config.toml (see
[SACRUM_CONFIG.md](../SACRUM_CONFIG.md)). A custom provider binds to one
harness. For ACP, pass the ID of a named profile with `harness = "acp"` and an
agent executable. Its model list is optional. Other custom profiles can supply
an endpoint, credentials, and a model list:

```toml
[providers.openrouter]
harness = "claude"
base_url = "https://openrouter.ai/api"
api_key_env = "OPENROUTER_API_KEY"
models = ["moonshotai/kimi-k2"]
```

```bash
vtb step add "coding" -w <workflow> --harness claude \
  --provider openrouter --model moonshotai/kimi-k2
```

The daemon fails the execution with a descriptive error when the provider is
not configured on that machine, when its harness differs from the step's
`--harness`, or when the model is not in its `models` list. It reports the
provider ID and harness on the execution.

| `--harness` | Runtime | Binary/transport | Provider-binary lookup env var |
|-----------|---------|------------------|--------------------------------|
| `claude` | Claude Code streaming harness | `claude`, persistent stream-json session | `CLAUDE_CODE_PATH` |
| `codex` | Codex App Server streaming harness | `codex`, App Server WebSocket | `CODEX_PATH` |
| `typesafe` | TypeSafe structured-inference runtime | System One API | Optional `TYPESAFE_API_KEY` or `[typesafe].api_key`; without a key no `Authorization` header is sent |
| `acp` | ACP inference with new, resumed, or forked sessions | Configured agent, ACP v1 over stdio | [Named ACP provider](../architecture.md#harnesses-and-providers) |

The harnesses emit normalized events through the shared runtime contract. The
daemon persists those events as `format=harness` session logs and the GUI
replays them through one projection. TypeSafe is supported for
`structured_inference`; Claude, Codex, and ACP support `llm_inference`. See
[Architecture — Harness Modules](../architecture.md#harness-modules) for crate
ownership and runtime selection.

When no explicit harness is present, the daemon defaults to **Anthropic** if
the legacy provider setting is also unset. For Claude and Codex it resolves the harness binary by
checking the provider-specific environment variable first, then the user's login-shell
`PATH`, then well-known install locations (`~/.local/bin`, `/usr/local/bin`,
`/opt/homebrew/bin`).

> **For built-in providers, authentication is the harness's job, not
> Vertebrae's.** The daemon does not read `ANTHROPIC_API_KEY`,
> `OPENAI_API_KEY`, or any other vendor credential directly. (Custom providers
> are the exception: their `[providers.<id>]` entry names the credential.) Each provider authenticates through its own CLI's existing
> mechanism — typically `claude login` for Claude Code and `codex login` (or
> the equivalent vendor env var the harness itself reads) for Codex. Run the
> harness once interactively, confirm it works standalone, then point
> Vertebrae at it.

#### Setting the harness and request settings on a step

`vtb step add` requires `--harness`; `vtb step update` accepts it and requires
it whenever the update sets the provider (`--provider` or a `provider` in
`--agent-config`). A built-in provider must match the harness (`anthropic` →
`claude`, `openai` → `codex`, `typesafe` → `typesafe`). With `--harness acp`,
set `--provider` to the named ACP profile ID. An update can replace the
harness. To configure a Codex request as well, use `--provider` (alias:
`--model-provider`), `--model`, `--codex-model-provider` (alias:
`--codex-provider`), and `--reasoning-effort`. These flags set request
configuration and do not choose the step runtime:

```bash
# Claude harness with the default Anthropic provider
vtb step add "Coding" -w <wf-id> --harness claude --model sonnet

# Select Claude and configure a Claude model
vtb step add "Coding" -w <wf-id> \
  --harness claude \
  --provider anthropic \
  --model claude-sonnet-4-20250514

# Select Codex and configure a GPT model (alias --model-provider also works)
vtb step add "Coding" -w <wf-id> \
  --harness codex \
  --model-provider openai \
  --model gpt-5.5 \
  --reasoning-effort high

# Codex harness with an OpenRouter upstream provider configured in ~/.codex/config.toml
vtb step add "Coding" -w <wf-id> --harness codex \
  --provider openai \
  --codex-model-provider openrouter \
  --model deepseek/deepseek-v4-flash

# Codex harness with a Z.ai upstream provider configured in ~/.codex/config.toml
vtb step add "Coding" -w <wf-id> --harness codex \
  --provider openai \
  --codex-provider zai \
  --model glm-5.1

# Switch an existing step over to Codex
vtb step update <step-id> --harness codex --provider openai --model o3-mini --reasoning-effort high

# Drop back to Anthropic
vtb step update <step-id> --harness claude --provider anthropic --model opus
```

Accepted provider names (case-insensitive): `anthropic` / `claude`,
`openai` / `codex`.

For Codex steps, `provider=openai` selects the local Codex harness. It does not
necessarily mean the upstream model API is OpenAI. Set
`codex_model_provider` with `--codex-model-provider` when Codex should use a
custom upstream provider from `~/.codex/config.toml`; Vertebrae passes it as
The daemon sends `model_provider` through the Codex App Server initialization
request. Keep API keys and bearer tokens in Codex config or environment, not
in Vertebrae task data.

Reasoning effort is supported on the Claude, Codex, and ACP harnesses. Valid
values are `low`, `medium`, `high`, and `xhigh`, and Claude also accepts `max`;
unsupported values such as `minimal` are rejected. Claude receives the value as
its `--effort` option. An ACP step sends the value to the agent as its
`thought_level` session option, and the run fails if the agent does not offer
that value. A TypeSafe step plus `--reasoning-effort` is rejected before
persistence or execution. When `--provider` moves a step to another harness,
an existing effort that harness does not accept is cleared.

Speed tier accepts `default` and `fast`. Codex maps these to its `default` and
`priority` service tiers; Claude preserves its existing standard/fast-mode
mapping. Personality is forwarded independently of reasoning effort and speed.
Codex exposes `friendly`, `pragmatic`, and `none`, but the GUI filters these by
the selected model's live `supportsPersonality` capability. GPT-5.6 Luna,
Terra, and Sol currently report that capability as false, so they expose only
None/provider default; GPT-5.5 and Codex Spark report true.

Output verbosity accepts `low`, `medium`, and `high`. Codex's current
app-server accepts this as the process-local `model_verbosity` setting, which
maps to the Responses API's `text.verbosity` concept. Vertebrae applies it to
the app-server process for that workflow execution, so concurrent task runs do
not race through a shared Codex configuration. Claude does not currently
support this setting and rejects an explicit value.

#### Recognized model aliases

The CLI validates the `(provider, model)` pair against a small built-in
catalog before persisting the step:

- **Anthropic:** the bare aliases `opus`, `sonnet`, `haiku`, plus any
  `claude-*` / `claude` model name.
- **OpenAI:** any `gpt-*` / `gpt` model, the reasoning aliases `o<digit>...`
  (e.g. `o1`, `o1-mini`, `o3`, `o3-mini`, `o4-mini`), and `codex-*` / `codex`.

Mismatched pairs (e.g. `--provider openai --model claude-opus-4-5`) are
rejected at the CLI with an actionable error. Unknown model names are also
rejected by the static catalog for Claude and OpenAI, with an exception when
`--provider openai` is paired with `--codex-model-provider`,
which tells Vertebrae to leave provider-scoped model IDs such as
`deepseek/deepseek-v4-flash` or `glm-5.1` to Codex. `codex_model_provider` is
rejected with `--provider anthropic` because Claude Code does not understand
Codex upstream provider profiles. ACP validates model IDs from the configured
agent during session setup. `--agent-config` is still useful when you
need to set provider/model together with lower-level config fields:

```bash
vtb step update <step-id> \
  --agent-config '{"provider":"openai","codex_model_provider":"openrouter","model":"deepseek/deepseek-v4-flash","reasoning_effort":"high","max_budget_usd":5.0}'
```

#### Local smoke test

The end-to-end smoke path exercises both providers. It assumes the daemon was
installed through the GUI onboarding flow and the relevant harness CLI is
logged in.

```bash
# 0. Confirm the harnesses Vertebrae will spawn are reachable.
which claude   # or set CLAUDE_CODE_PATH
which codex    # or set CODEX_PATH
claude --version
codex --version

# 1. Anthropic / Claude default behavior.
#    Provider is unset on the step, so the daemon picks Anthropic and runs `claude`.
vtb workflow add "Smoke-Claude" --step Hello:sonnet
vtb add "Smoke: Claude default" -d "say hi"
vtb workflow assign <task-id> <smoke-claude-wf-id>
vtb start-taskrun <task-id>
# Confirm the run in the GUI or by watching daemon logs.

# 2. OpenAI / Codex provider selection.
#    Separate workflow whose single step targets Codex/gpt-5.5.
vtb workflow add "Smoke-Codex"
vtb step add "Hello" -w <smoke-codex-wf-id> --harness codex \
  --provider openai \
  --model gpt-5.5 \
  --reasoning-effort high \
  --prompt "Reply with the single word: ok"
vtb add "Smoke: Codex" -d "say hi"
vtb workflow assign <task-id-2> <smoke-codex-wf-id>
vtb start-taskrun <task-id-2>
# Confirm the run in the GUI or by watching daemon logs.
```

Each smoke task uses a workflow with one step, started as a durable TaskRun, so
the execution is unambiguous about which provider the daemon resolved. The
resolved provider and model are persisted on the `StepExecution` record and
reported back to the backend. The CLI does not expose `StepExecution` detail
output, so confirm the harness was used by tailing daemon logs or inspecting
the spawned process while the run is in flight.

#### Out of scope for the MVP

The current tranche is intentionally CLI-driven. The following are **not**
supported and should not be assumed to work:

- **GUI profile editing.** Provider/model selection is set via `vtb step
  add` / `vtb step update` only. The GUI does not yet expose a profile editor.
- **Remote or durable workers.** The daemon runs locally and spawns local
  harness binaries. Remote daemon routing, durable worker registration, and
  claim/lease assignment are not implemented.
- **Arbitrary harness profiles.** Only the two built-in providers
  (`anthropic`, `openai`) are recognized. User-owned harness profile
  registries and arbitrary binary profiles are deferred.
- **Storing secrets in Sacrum.** API keys, login tokens, and other vendor
  credentials must remain with the harness CLI on the local machine. Sacrum
  does not store, proxy, or distribute provider secrets.

---
