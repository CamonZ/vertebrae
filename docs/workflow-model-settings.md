# Workflow model settings contract

Workflow steps carry optional provider-neutral execution settings through
`AgentConfig` and `RequestConfig`:

- `speed_tier` is a typed `default`/`fast` preference. Adapters map it to
  their native serving controls.
- `personality` is an opaque, normalized provider style identifier. The
  Codex adapter validates and forwards `none`, `friendly`, and `pragmatic`;
  the Claude adapter maps compatible values to `outputStyle`.
- `verbosity` is a typed `low`/`medium`/`high` output-detail preference. It
  remains independent from reasoning effort, speed, and personality.

The effective value for each setting is resolved in this order:

1. an explicit `RequestConfig` value supplied by the caller;
2. the persisted step `AgentConfig` value;
3. the provider default when both are absent.

Provider validation happens before a runtime is started. Unsupported values
produce an actionable request error; omitted values are preserved as omitted
so existing workflow definitions retain their behavior.

Use `claude-opus-5-6` or `claude-sonnet-5-6` for Claude workflow steps.
Fresh built-in Anthropic chats default to Sonnet 5.6. The picker shows the
latest version of each family. Explicit 5.5 pins and saved sessions keep
their model IDs.

[Both 5.6 models](https://platform.claude.com/docs/en/models/overview) have
a 1M-token context window, 128K maximum output and always-on adaptive thinking.
The API defaults to medium effort. Leave effort unset to inherit Claude Code's
settings or select [low, medium, high, xhigh or max](https://code.claude.com/docs/en/model-config).
The built-in picker offers standard speed for both models because
[Claude Code fast mode](https://code.claude.com/docs/en/fast-mode) is unavailable
for Sonnet 5.6 and generally unavailable for Opus 5.6 on Anthropic.
Explicit `claude-opus-5-5` still supports fast mode.

Claude Haiku 5.5 is available as `claude-haiku-5-5` for Claude daemon steps
and in the desktop Anthropic chat model picker. Both paths require Claude Code
2.1.293 or later. On the Anthropic API, that version also advances the `haiku`
alias to Haiku 5.5; alias resolution on other platforms can differ. Use the
explicit model ID to select this version. Haiku 5.5 has a native 1M-token
context window, reflected in the chat utilization badge. Claude Code manages
adaptive thinking and its default medium effort unless a step sets
`reasoning_effort`, which Vertebrae passes as `--effort`. See the
[Claude Code model configuration](https://code.claude.com/docs/en/model-config)
for provider availability and configuration.

Codex currently exposes `model_verbosity` as an app-server configuration
setting rather than a dedicated `thread/start` or `turn/start` field. Vertebrae
runs every Codex session as a thread on Codex's shared managed App Server
daemon, so a selected verbosity is delivered as a per-thread
`config.model_verbosity` override on `thread/start` and again on every
`thread/resume` (Codex does not persist per-thread config). This keeps
concurrent task runs isolated and avoids changing the user's shared Codex
configuration. The eventual Responses API request remains conceptually
separate: its corresponding output control is `text.verbosity`.

Codex personality is sent through the app-server `personality` request field,
but its availability is model-specific and must come from authoritative
capability discovery. A missing capability is not treated as support; the
surface must represent that state explicitly or apply a documented fallback.
For older Codex versions whose bundled catalog omits the field, Vertebrae uses
an explicit compatibility projection: known GPT-5.6 Luna/Terra/Sol models are
restricted, while other legacy catalog models retain the existing Codex
personality enum until live app-server discovery is available.
