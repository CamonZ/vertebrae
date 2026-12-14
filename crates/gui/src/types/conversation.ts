/**
 * Types and projection helpers for normalized harness session logs.
 *
 * SessionLog.content contains serialized HarnessEventV1 JSON. This module
 * transforms those provider-neutral events into the ConversationEvent model
 * consumed by the trace and chat renderers.
 */

import type { SessionLog } from "../bindings";
import { isHiddenTurn } from "../utils/gateChat";
import {
  displayRanks,
  sequenceHarnessRows,
  type OrderRow,
} from "./harnessOrder";
import {
  backgroundWorkKind,
  backgroundWorkStatus,
  type BackgroundRosterUpdate,
  type BackgroundWorkUpdate,
} from "../stores/backgroundWork";

/** Persisted provider-neutral event emitted by the shared harness runtime. */
interface HarnessRawEvent {
  version: 1;
  sequence?: number;
  event_id: string;
  stream_id: string;
  correlation?: {
    session_id?: string;
    thread_id?: string;
    turn_id?: string;
    run_id?: string;
    item_id?: string;
    parent_tool_call_id?: string;
    provider_resume_id?: string;
  };
  timestamp?: string;
  semantics?: "delta" | "snapshot";
  type: string;
  data: Record<string, unknown>;
}

// ============================================================================
// Parsed Conversation Event Types
// ============================================================================

/** Base event with timestamp */
interface BaseEvent {
  timestamp: string;
  /**
   * Subagent linkage (the only intra-run nesting axis). When set, this event
   * was emitted by a spawned subagent and this is the normalized parent
   * tool-call id. The normalizer's `groupBySpawn` reads this (via
   * `readParentToolUseId`) to lift the event into a nested child Thread.
   * Undefined on the main agent's own events.
   */
  parentToolUseId?: string;
}

/** Exact human or agent input included in the normalized transcript. */
export interface UserMessageEvent extends BaseEvent {
  kind: "user_message";
  text: string;
  inputId?: string;
  turnId?: string;
}

export interface GateEvaluationEvent extends BaseEvent {
  kind: "gate_evaluation";
  attempt: number;
  verdict: unknown;
}

export interface ResolutionSubmissionEvent extends BaseEvent {
  kind: "resolution_submission";
  artifact: string;
  executionId: string;
  values: unknown;
}

/** Session start event emitted by the normalized harness stream. */
export interface SessionStartEvent extends BaseEvent {
  kind: "session_start";
  model: string;
  sessionId: string;
}

/** Session end event emitted by the normalized harness stream. */
export interface SessionEndEvent extends BaseEvent {
  successful?: boolean;
  kind: "session_end";
  durationMs: number;
  numTurns: number;
  costUsd: number;
}

/** Thinking/text content from assistant */
export interface ThinkingEvent extends BaseEvent {
  kind: "thinking";
  text: string;
}

/** Final assistant text intended for the user. */
export type AssistantMessageLifecycle =
  | "streaming"
  | "completed"
  | "interrupted";

export interface AssistantMessageEvent extends BaseEvent {
  kind: "assistant_message";
  referenceReplyId?: string;
  text: string;
  /** Provider-neutral item identity, when the harness supplies one. */
  itemId?: string;
  turnId?: string;
  /** Terminal/streaming state for this individual assistant item. */
  lifecycle?: AssistantMessageLifecycle;
}

/** Provider heartbeat activity, when represented by a harness adapter. */
export interface ThinkingHeartbeatEvent extends BaseEvent {
  kind: "thinking_heartbeat";
  sessionId: string;
  estimatedTokens: number;
  estimatedTokensDelta: number;
}

/** Subagent progress snapshot, when represented by a harness adapter. */
export interface TaskProgressEvent extends BaseEvent {
  kind: "task_progress";
  toolUseId: string;
  taskId?: string;
  description: string;
  subagentType?: string;
}

/** Subagent start event, when represented by a harness adapter. */
export interface TaskStartedEvent extends BaseEvent {
  kind: "task_started";
  toolUseId?: string;
  taskId?: string;
  description: string;
  subagentType?: string;
}

export interface BackgroundWorkConversationEvent extends BaseEvent {
  kind: "background_work";
  update: BackgroundWorkUpdate;
}

/** Every background task the provider reports as running; replaces the last. */
export interface BackgroundRosterConversationEvent extends BaseEvent {
  kind: "background_roster";
  roster: BackgroundRosterUpdate;
}

/** Task-level notification event from the normalized transcript. */
export interface TaskNotificationEvent extends BaseEvent {
  kind: "task_notification";
  message: string;
}

/** Provider rate-limit status snapshot, when represented by a harness adapter. */
export interface RateLimitEvent extends BaseEvent {
  kind: "rate_limit";
  sessionId?: string;
  status?: string;
  rateLimitType?: string;
  resetsAt?: number;
  overageStatus?: string;
  overageDisabledReason?: string;
  isUsingOverage?: boolean;
}

/** Tool icons by tool name */
export const TOOL_ICONS: Record<string, string> = {
  Bash: "terminal",
  Read: "file-text",
  Grep: "search",
  Glob: "folder-search",
  Edit: "edit",
  Write: "file-plus",
  WebFetch: "globe",
  WebSearch: "search",
  Task: "git-branch",
  TaskOutput: "file-output",
  // MCP tools
  mcp__morph_mcp__edit_file: "edit",
  mcp__morph_mcp__warpgrep_codebase_search: "search",
};

/** Get icon for a tool */
export function getToolIcon(toolName: string): string {
  if (toolName in TOOL_ICONS) {
    return TOOL_ICONS[toolName];
  }
  if (toolName.includes("warpgrep") || toolName.includes("search")) {
    return "search";
  }
  if (toolName.includes("edit")) {
    return "edit";
  }
  return "wrench";
}

/** Recover descriptions from tool inputs saved before summaries were normalized. */
export function reportedToolSummary(
  name: string,
  input: Record<string, unknown>,
  summary?: string
): string | undefined {
  for (const candidate of [
    input.toolSummary,
    summary,
    name === "Bash" ? input.description : undefined,
  ]) {
    if (typeof candidate === "string" && candidate.trim())
      return candidate.trim();
  }
}

/** Tool call event projected from a normalized harness tool_call payload. */
export interface ToolCallEvent extends BaseEvent {
  kind: "tool_call";
  toolKey?: string;
  status?: string;
  rawInput?: string;
  toolId: string;
  toolName: string;
  displayName: string;
  icon: string;
  summary: string;
  reportedSummary?: string;
  input: Record<string, unknown>;
}

/** Tool result event projected from a normalized harness tool_output payload. */
export interface ToolResultEvent extends BaseEvent {
  kind: "tool_result";
  toolKey?: string;
  status?: string;
  toolUseId: string;
  isError: boolean;
  result: string;
}

/**
 * Status of a normalized file-change patch application.
 *
 * The harness schema reports terminal statuses as an enum; we keep the
 * discriminator open so unknown future statuses don't break projection.
 */
export type PatchApplyStatus = "completed" | "failed" | string;

/** A single per-file change inside a normalized `file_change` event. */
export interface FileUpdateChange {
  /** Repo-relative path of the file being changed. */
  path: string;
  /** Change kind: add, delete, or update (open for forward compatibility). */
  kind: "add" | "delete" | "update" | string;
  /** Unified diff body, including projected file content for add/delete changes. */
  diff?: string;
}

/**
 * File-edit event carrying one or more {@link FileUpdateChange} entries
 * plus the patch application status. Both harnesses normalize their native
 * edit/write/apply-patch lifecycle into this shape.
 */
export interface FileEditEvent extends BaseEvent {
  kind: "file_edit";
  toolKey?: string;
  toolId: string;
  status: PatchApplyStatus;
  changes: FileUpdateChange[];
}

/** A single checklist row in a normalized harness plan. */
export interface TodoListItem {
  text: string;
  completed: boolean;
}

/**
 * Plan/todo checklist event sourced from normalized harness plan snapshots.
 * The parser dedupes by `itemId`, replacing earlier entries in place so the
 * timeline shows the latest state without growing unboundedly.
 */
export interface TodoListEvent extends BaseEvent {
  kind: "todo_list";
  itemId: string;
  items: TodoListItem[];
}

/** Union of all conversation events */
export type ConversationEvent =
  | UserMessageEvent
  | GateEvaluationEvent
  | ResolutionSubmissionEvent
  | SessionStartEvent
  | SessionEndEvent
  | ThinkingEvent
  | AssistantMessageEvent
  | ToolCallEvent
  | ToolResultEvent
  | FileEditEvent
  | TodoListEvent
  | ThinkingHeartbeatEvent
  | TaskProgressEvent
  | TaskStartedEvent
  | TaskNotificationEvent
  | BackgroundWorkConversationEvent
  | BackgroundRosterConversationEvent
  | RateLimitEvent;

// ============================================================================
// Parsing Utilities
// ============================================================================

/** Get a human-friendly display name for a tool */
function getToolDisplayName(name: string): string {
  // Handle MCP tools
  if (name.startsWith("mcp__")) {
    const parts = name.split("__");
    return parts[parts.length - 1].replace(/_/g, " ");
  }
  return name;
}

/** Get a summary of the tool call for display */
function getToolSummary(name: string, input: Record<string, unknown>): string {
  const maxLen = 80;

  switch (name) {
    case "Bash":
      return truncate(String(input.command || ""), maxLen);
    case "Read": {
      const path = String(input.file_path || "");
      return path.split("/").pop() || path;
    }
    case "Grep":
      return `pattern: ${truncate(String(input.pattern || ""), maxLen - 10)}`;
    case "Glob":
      return truncate(String(input.pattern || ""), maxLen);
    case "Edit": {
      const editPath = String(input.file_path || "");
      return editPath.split("/").pop() || editPath;
    }
    case "Write": {
      const writePath = String(input.file_path || "");
      return writePath.split("/").pop() || writePath;
    }
    case "Agent":
      return truncate(
        String(
          input.description ||
            input.prompt ||
            input.agent_nickname ||
            input.agent_path ||
            "Agent"
        ),
        maxLen
      );
    case "Agent Result":
      return truncate(
        String(input.agent_nickname || input.agent_path || "Agent result"),
        maxLen
      );
    case "mcp__morph_mcp__warpgrep_codebase_search":
      return truncate(String(input.search_string || ""), maxLen);
    case "mcp__morph_mcp__edit_file": {
      const mcpPath = String(input.path || "");
      return mcpPath.split("/").pop() || mcpPath;
    }
    default:
      return truncate(JSON.stringify(input), maxLen);
  }
}

function truncate(s: string, maxLen: number): string {
  if (s.length <= maxLen) return s;
  return s.slice(0, maxLen - 3) + "...";
}

function readString(value: unknown): string | undefined {
  return typeof value === "string" && value.trim().length > 0
    ? value
    : undefined;
}

function readNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value)
    ? value
    : undefined;
}

function readRecord(value: unknown): Record<string, unknown> | undefined {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function parseRecord(value: unknown): Record<string, unknown> | undefined {
  if (typeof value === "string") {
    try {
      return readRecord(JSON.parse(value) as unknown);
    } catch {
      return undefined;
    }
  }
  return readRecord(value);
}

function shouldKeepUserMessage(text: string): boolean {
  const trimmed = text.trim();
  return (
    trimmed.length > 0 &&
    !isHiddenTurn(trimmed) &&
    !trimmed.includes("# AGENTS.md instructions for ") &&
    !trimmed.includes("<recommended_plugins>") &&
    !trimmed.includes("<environment_context>")
  );
}

function parseGateEvaluation(text: string): GateEvaluationEvent | null {
  const trimmed = text.trim();
  const hiddenOpen = "<vertebrae-hidden-turn>";
  const hiddenClose = "</vertebrae-hidden-turn>";
  const marker = "[Vertebrae evaluation]";
  if (
    !trimmed.startsWith(hiddenOpen) ||
    !trimmed.endsWith(hiddenClose) ||
    !trimmed.includes(marker)
  ) {
    return null;
  }
  const markerIndex = trimmed.indexOf(marker);
  const openingTag = '<vertebrae-evaluation attempt="';
  const evaluationIndex = trimmed.indexOf(openingTag, markerIndex);
  if (evaluationIndex === -1) return null;
  const attemptStart = evaluationIndex + openingTag.length;
  const attemptEnd = trimmed.indexOf('">', attemptStart);
  if (attemptEnd === -1) return null;
  const attempt = Number(trimmed.slice(attemptStart, attemptEnd));
  if (!Number.isInteger(attempt) || attempt < 1) return null;
  const contentStart = attemptEnd + 2;
  const closingTag = "</vertebrae-evaluation>";
  const contentEnd = trimmed.indexOf(closingTag, contentStart);
  if (
    contentEnd === -1 ||
    trimmed.indexOf(closingTag, contentEnd + closingTag.length) !== -1
  ) {
    return null;
  }
  let verdict: unknown = null;
  try {
    verdict = JSON.parse(trimmed.slice(contentStart, contentEnd));
  } catch {
    return null;
  }
  return { kind: "gate_evaluation", attempt, verdict, timestamp: "" };
}

/**
 * Background subagent completion notices are injected into the transcript as
 * `user`-role lines wrapping a `<task-notification>` block — the user never
 * typed them. Returns the human-readable notice (the `<summary>` body, falling
 * back to `<status>`) when the text is such a block, undefined otherwise.
 */
function readTaskNotificationText(text: string): string | undefined {
  if (!text.trimStart().startsWith("<task-notification>")) return undefined;
  const tag = (name: string) =>
    text.match(new RegExp(`<${name}>([\\s\\S]*?)</${name}>`))?.[1]?.trim();
  return tag("summary") ?? tag("status") ?? "Background task notification";
}

function readHarnessNotificationText(text: string): string | undefined {
  const taskNotification = readTaskNotificationText(text);
  if (taskNotification) return taskNotification;
  const match = text.match(
    /^\s*<subagent_notification>\s*([\s\S]*?)\s*<\/subagent_notification>/
  );
  if (!match) return undefined;
  const body = parseRecord(match[1]);
  const status = body?.status;
  const completed = readString(readRecord(status)?.completed);
  if (completed) return `Subagent completed: ${completed}`;
  if (typeof status === "string" && status) return `Subagent ${status}`;
  return "Subagent notification";
}

function isHarnessRawEvent(raw: unknown): raw is HarnessRawEvent {
  const record = readRecord(raw);
  return (
    record?.version === 1 &&
    typeof record.event_id === "string" &&
    typeof record.stream_id === "string" &&
    typeof record.type === "string" &&
    readRecord(record.data) !== undefined
  );
}

function outputText(output: unknown): string {
  return typeof output === "string" ? output : (JSON.stringify(output) ?? "");
}

function harnessOutcomeMetrics(data: Record<string, unknown>): {
  durationMs: number;
  numTurns: number;
  costUsd: number;
} {
  const metrics = readRecord(data.metrics);
  const usage = readRecord(data.usage);
  const usageCostMicrousd = readNumber(usage?.cost_microusd);
  return {
    durationMs: readNumber(metrics?.duration_ms) ?? 0,
    numTurns: readNumber(metrics?.turn_count) ?? 0,
    costUsd:
      readNumber(metrics?.total_cost_usd) ??
      (usageCostMicrousd === undefined ? 0 : usageCostMicrousd / 1_000_000),
  };
}

function tagHarnessParent(
  events: ConversationEvent[],
  event: HarnessRawEvent
): ConversationEvent[] {
  const parentToolUseId = readString(
    readRecord(event.correlation)?.parent_tool_call_id
  );
  if (parentToolUseId) {
    for (const parsed of events) parsed.parentToolUseId = parentToolUseId;
  }
  return events;
}

/**
 * Persistent sessions share a stream across turns. Dedupe state must therefore
 * be scoped to the emitted turn (or one-shot run), never the stream alone.
 * When neither identity is present, preserve all events rather than risking a
 * later turn being hidden.
 */
function harnessTurnKey(event: HarnessRawEvent): string | undefined {
  const correlation = readRecord(event.correlation);
  const turnId = readString(correlation?.turn_id);
  if (turnId) return `turn:${event.stream_id}:${turnId}`;
  const runId = readString(correlation?.run_id);
  if (runId) return `run:${event.stream_id}:${runId}`;
  return undefined;
}

function harnessItemId(event: HarnessRawEvent): string | undefined {
  return readString(readRecord(event.correlation)?.item_id);
}

function terminalAssistantLifecycle(
  status: string | undefined
): AssistantMessageLifecycle {
  return !status || status === "completed" ? "completed" : "interrupted";
}

/**
 * Projects persisted provider-neutral harness events onto the shared
 * conversation-event model.
 */
function parseHarnessEvent(
  raw: HarnessRawEvent,
  fallbackTimestamp: string,
  state: HarnessParseState,
  options: ConversationParseOptions
): ConversationEvent[] {
  const timestamp = readString(raw.timestamp) ?? fallbackTimestamp;
  const data = raw.data;
  const correlation = readRecord(raw.correlation);
  const turnKey = harnessTurnKey(raw);
  const events: ConversationEvent[] = [];

  switch (raw.type) {
    case "session_started": {
      const model =
        readString(data.model) ?? readString(data.provider) ?? "Unknown";
      const sessionId =
        readString(correlation?.session_id) ??
        readString(data.provider_resume_id) ??
        raw.stream_id;
      events.push({ kind: "session_start", timestamp, model, sessionId });
      break;
    }
    case "turn_input": {
      const provenance = readString(data.provenance);
      const text = readString(data.content);
      if (provenance === "human" || provenance === "agent") {
        const notification = options.preserveRawInputs
          ? undefined
          : text
            ? readHarnessNotificationText(text)
            : undefined;
        if (notification) {
          events.push({
            kind: "task_notification",
            timestamp,
            message: notification,
          });
        } else {
          const evaluation = text ? parseGateEvaluation(text) : null;
          if (evaluation) {
            events.push({ ...evaluation, timestamp });
          } else if (
            text &&
            (provenance === "agent" ||
              options.preserveRawInputs ||
              shouldKeepUserMessage(text))
          ) {
            const inputId = readString(correlation?.item_id);
            const turnId = readString(correlation?.turn_id);
            if (inputId?.startsWith("steer:")) {
              const key = JSON.stringify([raw.stream_id, inputId]);
              if (state.userInputIds.has(key)) break;
              state.userInputIds.add(key);
            }
            events.push({
              kind: "user_message",
              timestamp,
              text,
              ...(inputId?.startsWith("steer:") ? { inputId } : {}),
              ...(inputId?.startsWith("steer:") && turnId ? { turnId } : {}),
            });
          }
        }
      }
      break;
    }
    case "text": {
      const text = typeof data.text === "string" ? data.text : undefined;
      if (text) {
        if (turnKey) state.turnsWithText.add(turnKey);
        const itemId = harnessItemId(raw);
        const completionStatus = readString(
          data.completion_status
        )?.toLowerCase();
        const lifecycle =
          raw.semantics === "delta"
            ? "streaming"
            : completionStatus
              ? terminalAssistantLifecycle(completionStatus)
              : undefined;
        events.push({
          kind: "assistant_message",
          timestamp,
          text,
          ...(itemId ? { itemId } : {}),
          ...(raw.correlation?.turn_id
            ? { turnId: raw.correlation.turn_id }
            : {}),
          ...(itemId && lifecycle ? { lifecycle } : {}),
        });
      }
      break;
    }
    case "reasoning": {
      const text = typeof data.text === "string" ? data.text : undefined;
      if (text) {
        events.push({ kind: "thinking", timestamp, text });
      }
      break;
    }
    case "background_work": {
      const workId = readString(data.work_id);
      if (!workId) break;

      const optional = (key: string) => readString(data[key]) ?? null;

      events.push({
        kind: "background_work",
        timestamp,
        update: {
          eventId: readString(raw.event_id) ?? `${workId}:${timestamp}`,
          workId,
          generation: readNumber(data.generation) ?? 0,
          kind: backgroundWorkKind(readString(data.kind)),
          providerKind: optional("provider_kind"),
          status: backgroundWorkStatus(readString(data.status)),
          description: optional("description"),
          progress: optional("progress"),
          launchToolId: optional("launch_tool_call_id"),
          startedAt: optional("started_at"),
          finishedAt: optional("finished_at"),
          error: optional("error"),
          observedAt: timestamp,
          turnId: readString(correlation?.turn_id) ?? null,
          threadId: readString(correlation?.thread_id) ?? null,
        },
      });
      break;
    }
    case "background_roster": {
      const work = Array.isArray(data.work) ? data.work : [];

      events.push({
        kind: "background_roster",
        timestamp,
        roster: {
          eventId: readString(raw.event_id) ?? `roster:${timestamp}`,
          observedAt: timestamp,
          turnId: readString(correlation?.turn_id) ?? null,
          work: work.flatMap((entry) => {
            const record = readRecord(entry);
            const workId = readString(record?.work_id);
            if (!record || !workId) return [];

            return [
              {
                workId,
                kind: backgroundWorkKind(readString(record.kind)),
                providerKind: readString(record.provider_kind) ?? null,
                description: readString(record.description) ?? null,
              },
            ];
          }),
        },
      });
      break;
    }
    case "plan": {
      const entries = Array.isArray(data.entries) ? data.entries : [];
      const items = entries.flatMap((entry) => {
        const plan = readRecord(entry);
        const text = readString(plan?.text);
        if (!text) return [];
        const status = readString(plan?.status)?.toLowerCase();
        return [
          { text, completed: status === "completed" || status === "done" },
        ];
      });
      if (items.length > 0) {
        events.push({
          kind: "todo_list",
          timestamp,
          itemId: `harness-plan:${readString(correlation?.thread_id) ?? raw.stream_id}`,
          items,
        });
      }
      break;
    }
    case "tool_call": {
      const toolId = readString(data.tool_call_id);
      const toolName = readString(data.name);
      if (toolId && toolName) {
        const input = readRecord(data.input) ?? { raw: data.input };
        const reportedSummary = reportedToolSummary(
          toolName,
          input,
          readString(data.summary) ?? undefined
        );
        events.push({
          kind: "tool_call",
          timestamp,
          toolId,
          toolName,
          status: readString(data.status),
          rawInput: typeof data.input === "string" ? data.input : undefined,
          displayName: getToolDisplayName(toolName),
          icon: getToolIcon(toolName),
          summary: reportedSummary ?? getToolSummary(toolName, input),
          reportedSummary,
          input,
        });
      }
      break;
    }
    case "tool_output": {
      const toolUseId = readString(data.tool_call_id);
      if (toolUseId) {
        const status = readString(data.status);
        events.push({
          kind: "tool_result",
          timestamp,
          toolUseId,
          ...(status ? { status } : {}),
          isError:
            status === "failed" ||
            status === "declined" ||
            status === "cancelled",
          result: outputText(data.output),
        });
      }
      break;
    }
    case "file_change": {
      const changes = (Array.isArray(data.changes) ? data.changes : []).flatMap(
        (change) => {
          const file = readRecord(change);
          const path = readString(file?.path);
          if (!path) return [];
          const kind = readString(file?.kind)?.toLowerCase();
          return [
            {
              path,
              kind:
                kind === "add" || kind === "added"
                  ? "add"
                  : kind === "delete" || kind === "deleted"
                    ? "delete"
                    : kind === "rename" || kind === "renamed"
                      ? "rename"
                      : "update",
              diff: readString(file?.patch) ?? readString(file?.diff),
            },
          ];
        }
      );
      if (changes.length > 0) {
        events.push({
          kind: "file_edit",
          timestamp,
          toolId: readString(data.tool_call_id) ?? raw.event_id,
          status: readString(data.status) ?? "completed",
          changes,
        });
      }
      break;
    }
    case "turn_finished":
    case "run_finished": {
      const resultText = readString(data.result_text);
      const lifecycle = terminalAssistantLifecycle(
        readString(data.status)?.toLowerCase()
      );
      if (resultText && (!turnKey || !state.turnsWithText.has(turnKey))) {
        const itemId = harnessItemId(raw);
        events.push({
          kind: "assistant_message",
          timestamp,
          text: resultText,
          ...(itemId ? { itemId } : {}),
          ...(raw.correlation?.turn_id
            ? { turnId: raw.correlation.turn_id }
            : {}),
          ...(itemId || lifecycle === "interrupted" ? { lifecycle } : {}),
        });
      }
      events.push({
        kind: "session_end",
        timestamp,
        ...harnessOutcomeMetrics(data),
        successful: readString(data.status)?.toLowerCase() === "completed",
      });
      break;
    }
  }

  return tagHarnessParent(events, raw);
}

interface HarnessParseState {
  userInputIds: Set<string>;
  /** Current text/reasoning delta row, keyed by turn and payload type. */
  activeDeltaByPayloadKey: Map<string, number>;
  /** Terminal/streaming assistant rows keyed by provider item identity. */
  assistantIndexByItemId: Map<string, number>;
  /** Avoid duplicating a terminal result after provider text was already shown. */
  turnsWithText: Set<string>;
  /** Snapshot plans replace their prior version instead of growing the trace. */
  todoListByItemId: Map<string, number>;
}

function harnessDeltaPayloadKey(raw: HarnessRawEvent): string | undefined {
  if (raw.type !== "text" && raw.type !== "reasoning") return undefined;
  const turnKey = harnessTurnKey(raw);
  const itemId = harnessItemId(raw);
  if (!turnKey && !itemId) return undefined;
  return `${turnKey ?? `stream:${raw.stream_id}`}:${raw.type}:${itemId ?? "legacy"}`;
}

function mergeHarnessDeltaEvent(
  events: ConversationEvent[],
  event: ConversationEvent,
  raw: HarnessRawEvent,
  state: HarnessParseState
): boolean {
  const payloadKey = harnessDeltaPayloadKey(raw);
  const isDelta = raw.semantics === "delta";
  const isSnapshot = raw.semantics === "snapshot";

  if (
    (event.kind !== "assistant_message" && event.kind !== "thinking") ||
    (!isDelta && !isSnapshot)
  ) {
    return false;
  }

  if (event.kind === "assistant_message" && event.itemId) {
    const priorIndex = state.assistantIndexByItemId.get(event.itemId);
    if (priorIndex !== undefined) {
      const previous = events[priorIndex];
      if (previous?.kind !== "assistant_message") return true;
      if (previous.lifecycle !== "streaming") return true;
      if (isSnapshot && event.lifecycle && event.lifecycle !== "streaming") {
        events[priorIndex] = event;
        state.activeDeltaByPayloadKey.delete(payloadKey ?? "");
        return true;
      }
      if (isSnapshot) return true;
      if (isDelta) {
        events[priorIndex] = {
          ...previous,
          text: previous.text + event.text,
          timestamp: event.timestamp,
        };
        return true;
      }
    }
    state.assistantIndexByItemId.set(event.itemId, events.length);
  }

  if (!payloadKey) return false;

  const activeIndex = state.activeDeltaByPayloadKey.get(payloadKey);
  if (isDelta && activeIndex !== undefined) {
    const previous = events[activeIndex];
    if (previous?.kind === event.kind) {
      events[activeIndex] = {
        ...previous,
        text: previous.text + event.text,
        timestamp: event.timestamp,
      };
      return true;
    }
  }

  if (isSnapshot && activeIndex !== undefined) {
    const previous = events[activeIndex];
    if (previous?.kind === event.kind) {
      events[activeIndex] = event;
      state.activeDeltaByPayloadKey.delete(payloadKey);
      return true;
    }
  }

  if (isDelta) state.activeDeltaByPayloadKey.set(payloadKey, events.length);
  return false;
}

/** Controls data-retention policy while projecting harness session logs. */
export interface ConversationParseOptions {
  /**
   * Keep each stored `turn_input` verbatim, including environment and plugin
   * context. Historic conversation artifacts use this mode; live surfaces keep
   * their existing concise input filtering.
   */
  preserveRawInputs?: boolean;
}

interface HarnessEntry {
  toolKey?: string;
  raw: HarnessRawEvent;
  execution: string;
  stream: string;
  timestamp: string;
  /** Display position; events sort by it after sequence-ordered reduction. */
  rank: number;
}

/**
 * Deduplicated harness entries in stream sequence order, each with its
 * first-seen display rank.
 */
function orderedHarnessEntries(logs: SessionLog[]): HarnessEntry[] {
  const rows: (OrderRow & { entry: HarnessEntry })[] = [];
  const seen = new Set<string>();

  for (const log of logs) {
    if (log.format !== "harness") continue;

    let raw: unknown;
    try {
      raw = JSON.parse(log.content);
    } catch {
      continue;
    }
    if (!isHarnessRawEvent(raw)) continue;

    const id = JSON.stringify([log.step_execution_id, raw.event_id]);
    if (seen.has(id)) continue;
    seen.add(id);

    const stream = JSON.stringify([log.step_execution_id, raw.stream_id]);
    const execution = log.step_execution_id;
    rows.push({
      raw,
      execution,
      stream,
      createdAt: log.created_at,
      itemStartedAt: log.item_started_at ?? null,
      entry: { raw, execution, stream, timestamp: log.created_at, rank: 0 },
    });
  }

  const ranks = displayRanks(rows);
  return sequenceHarnessRows(rows).map((row, index) => {
    row.entry.rank = ranks.get(row) ?? index;
    return row.entry;
  });
}

function mergeToolInput(previous: unknown, update: unknown): unknown {
  if (typeof previous === "string" && typeof update === "string")
    return previous + update;
  if (Array.isArray(previous) && Array.isArray(update))
    return (previous as unknown[]).concat(update);

  const base = readRecord(previous);
  const patch = readRecord(update);
  if (!base || !patch) return update;

  return {
    ...base,
    ...Object.fromEntries(
      Object.entries(patch).map(([key, value]) => [
        key,
        mergeToolInput(base[key], value),
      ])
    ),
  };
}

const terminalStatuses = new Set([
  "completed",
  "failed",
  "cancelled",
  "declined",
]);

function appendOutput(previous: unknown, update: unknown) {
  return typeof previous === "string" && typeof update === "string"
    ? previous + update
    : update;
}

function mergeToolUpdate(previous: HarnessRawEvent, raw: HarnessRawEvent) {
  const prior = previous.data;
  const data = raw.data;
  const delta = (data.content_semantics ?? raw.semantics) === "delta";

  if (raw.type === "tool_call" && delta) {
    data.input = mergeToolInput(prior.input, data.input);
    data.name ??= prior.name;
  }

  if (raw.type === "tool_output" && delta) {
    data.output = appendOutput(prior.output, data.output);
  }

  if (
    raw.type === "file_change" &&
    Array.isArray(data.changes) &&
    !data.changes.length
  ) {
    data.changes = prior.changes;
  }
}

interface ToolProjection {
  parts: Map<string, HarnessEntry>;
  terminal: boolean;
}

function recordToolPart(tool: ToolProjection, entry: HarnessEntry) {
  const { raw } = entry;
  const previous = tool.parts.get(raw.type);
  const terminal = terminalStatuses.has(readString(raw.data.status) ?? "");

  if (tool.terminal && !terminal && (previous || raw.type === "tool_output"))
    return false;

  if (terminal) {
    tool.terminal = true;
    const output = tool.parts.get("tool_output");
    if (output && raw.type !== "tool_output")
      output.raw.data.status = raw.data.status;
  }

  if (!previous) {
    tool.parts.set(raw.type, entry);
    return true;
  }

  mergeToolUpdate(previous.raw, raw);
  previous.raw = raw;
  previous.timestamp = entry.timestamp;
  return false;
}

function projectToolUpdates(entries: HarnessEntry[]) {
  const tools = new Map<string, ToolProjection>();
  return entries.filter((entry) => {
    const { raw, stream } = entry;
    const id = readString(raw.data.tool_call_id);
    if (!id || !["tool_call", "tool_output", "file_change"].includes(raw.type))
      return true;

    const key = `tool:${stream}:${id}`;
    entry.toolKey = key;

    let tool = tools.get(key);
    if (!tool) {
      tool = { parts: new Map(), terminal: false };
      tools.set(key, tool);
    }
    return recordToolPart(tool, entry);
  });
}

/**
 * Parse normalized HarnessEventV1 SessionLog entries into conversation events.
 * Entries without format="harness" or with invalid event payloads are ignored.
 */
export function parseSessionLogs(
  logs: SessionLog[],
  options: ConversationParseOptions = {}
): ConversationEvent[] {
  const events: ConversationEvent[] = [];
  // Display rank of each event, parallel to `events`.
  const ranks: number[] = [];
  const stateByStream = new Map<string, HarnessParseState>();

  for (const { raw, stream, timestamp, toolKey, rank } of projectToolUpdates(
    orderedHarnessEntries(logs)
  )) {
    let state = stateByStream.get(stream);
    if (!state) {
      state = {
        activeDeltaByPayloadKey: new Map(),
        assistantIndexByItemId: new Map(),
        turnsWithText: new Set(),
        userInputIds: new Set(),
        todoListByItemId: new Map(),
      };
      stateByStream.set(stream, state);
    }

    const parsedHarnessEvents = parseHarnessEvent(
      raw,
      timestamp,
      state,
      options
    );
    for (const ev of parsedHarnessEvents) {
      if (
        toolKey &&
        (ev.kind === "tool_call" ||
          ev.kind === "tool_result" ||
          ev.kind === "file_edit")
      )
        ev.toolKey = toolKey;
      if (mergeHarnessDeltaEvent(events, ev, raw, state)) continue;
      if (ev.kind === "todo_list") {
        const priorIndex = state.todoListByItemId.get(ev.itemId);
        if (priorIndex !== undefined) {
          events[priorIndex] = ev;
          continue;
        }
        state.todoListByItemId.set(ev.itemId, events.length);
      }
      events.push(ev);
      ranks.push(rank);
    }

    const turnKey = harnessTurnKey(raw);
    if (
      turnKey &&
      (raw.type === "turn_finished" ||
        raw.type === "run_finished" ||
        raw.type === "error")
    ) {
      for (const payloadKey of state.activeDeltaByPayloadKey.keys()) {
        if (
          payloadKey.startsWith(turnKey + ":") &&
          (!harnessItemId(raw) ||
            payloadKey === harnessDeltaPayloadKey({ ...raw, type: "text" }))
        ) {
          const activeIndex = state.activeDeltaByPayloadKey.get(payloadKey);
          const active =
            activeIndex === undefined ? undefined : events[activeIndex];
          if (active?.kind === "assistant_message") {
            active.lifecycle =
              raw.type === "error"
                ? "interrupted"
                : terminalAssistantLifecycle(
                    readString(readRecord(raw.data)?.status)?.toLowerCase()
                  );
          }
          state.activeDeltaByPayloadKey.delete(payloadKey);
        }
      }
    }
  }

  // Reduction ran in stream sequence; show each item where it first appeared.
  return events
    .map((event, index) => ({ event, rank: ranks[index] ?? index, index }))
    .sort((a, b) => a.rank - b.rank || a.index - b.index)
    .map(({ event }) => event);
}

/**
 * Validate and project a newline-delimited normalized harness transcript.
 *
 * Artifact previews intentionally use this stricter entry point rather than
 * treating arbitrary JSON as a conversation: every nonblank line must be a
 * HarnessEventV1 envelope. A malformed or unsupported transcript returns
 * undefined so the caller can preserve and display the original raw body.
 */
export function parseHarnessJsonl(
  body: string
): ConversationEvent[] | undefined {
  const lines = body.split(/\r?\n/).filter((line) => line.trim().length > 0);
  if (lines.length === 0) return undefined;

  const logs: SessionLog[] = [];
  for (const [index, line] of lines.entries()) {
    let raw: unknown;
    try {
      raw = JSON.parse(line);
    } catch {
      return undefined;
    }
    if (!isHarnessRawEvent(raw)) return undefined;
    logs.push({
      id: `artifact-event-${index}`,
      step_execution_id: "artifact-preview",
      format: "harness",
      content: line,
      created_at: raw.timestamp ?? "",
    });
  }

  const events = parseSessionLogs(logs, { preserveRawInputs: true });
  return events.length > 0 ? events : undefined;
}

// ============================================================================
// Trace event metadata
// ============================================================================

/**
 * Conversation event tagged with the execution and task it originated from.
 * Used by UnifiedChatView to merge events across multiple executions in a
 * subtree while still being able to draw step boundaries and delegation
 * blocks per (execution, step) and (task) tuple.
 */
export interface TaggedConversationEvent {
  event: ConversationEvent;
  executionId: string;
  taskId: string;
  workflowId: string | null;
  stepName: string | null;
  /** Execution start time, used as a stable tie-breaker. */
  executionStartedAt: string | null;
  /** Original index of this event within its parent execution's stream. */
  eventIndex: number;
}
