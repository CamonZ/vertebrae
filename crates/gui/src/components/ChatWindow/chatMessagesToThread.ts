/**
 * chatMessagesToThread — adapter: chatStore `ChatMessage[]` → canonical `Thread`.
 * Child-agent rows (`parentToolUseId`) are skipped; tool results correlate session-wide.
 */
import { parseSentComments } from "./sentCommentSet";
import { withFileReferenceReplyIds } from "../../utils/fileReferenceReplyIds";
import type { ChatMessage } from "../../stores/chatStore";
import type { LocalChatGateBinding } from "../../bindings";
import {
  parseGateDraftCommand,
  parseGateDraftSubmission,
  parseGateResolutionSubmission,
  type GateResolutionSubmission,
} from "../../utils/gateChat";
import {
  getToolIcon,
  reportedToolSummary,
  type ConversationEvent,
  type FileEditEvent,
  type ToolCallEvent,
  type ToolResultEvent,
} from "../../types/conversation";
import { chatTurnEventsToMessages } from "../thread/normalize";
import type { ErrorMessage, Message, Thread, Turn, UserMessage } from "../thread/types";

export interface ChatThreadOptions {
  onToggleTool?: (toolId: string) => void;
  collapsed?: Set<string>;
  expanded?: ReadonlySet<string>;
  isWaiting?: boolean;
  assistantLabel?: string;
  gate?: LocalChatGateBinding | null;
}

/** Stable thread id for the single local-chat thread. */
export const LOCAL_CHAT_THREAD_ID = "local-chat-thread";

function toolCommand(input: string): string | null {
  try {
    const parsed = JSON.parse(input) as { command?: unknown };
    return typeof parsed.command === "string" ? parsed.command : null;
  } catch {
    return input.includes("vtb artifact add") || input.includes("vtb gate ")
      ? input
      : null;
  }
}

function successfulGateSubmissions(
  messages: readonly ChatMessage[],
  gate: LocalChatGateBinding
): Map<string, GateResolutionSubmission> {
  const successfulResults = new Map(
    messages
      .filter(
        (m): m is Extract<ChatMessage, { kind: "tool_result" }> =>
          m.kind === "tool_result" && !m.isError
      )
      .map((m) => [m.toolId, m.result])
  );
  const submissions = new Map<string, GateResolutionSubmission>();
  for (const m of messages) {
    if (m.kind !== "tool_call") continue;
    const resultText = successfulResults.get(m.toolId);
    if (resultText === undefined) continue;
    const command = toolCommand(m.input);
    if (command === null) continue;
    const submission = parseGateResolutionSubmission(command, gate);
    if (submission) {
      submissions.set(m.toolId, submission);
      continue;
    }
    const draftCommand = parseGateDraftCommand(command);
    if (draftCommand?.action === "submit") {
      const snapshot = parseGateDraftSubmission(
        resultText,
        draftCommand.executionId,
        gate.artifact
      );
      if (snapshot) submissions.set(m.toolId, snapshot);
    }
  }
  return submissions;
}

interface TurnDraft {
  historyKey?: string;
  userText: string | null;
  events: ConversationEvent[];
  endsWithPartialAssistant: boolean;
  errorTitle?: string;
  errorSeverity?: "warning";
}

export function chatMessagesToThread(
  messages: readonly ChatMessage[],
  opts: ChatThreadOptions
): Thread {
  const { onToggleTool, collapsed, expanded, assistantLabel } = opts;
  const drafts: TurnDraft[] = [];
  const resultById = new Map<string, ToolResultEvent>();
  const seenToolCallIds = new Set<string>();
  const toolCallById = new Map<string, ToolCallEvent>();
  const fileEditIds = new Set(
    messages
      .filter(
        (m): m is Extract<ChatMessage, { kind: "file_edit" }> =>
          m.kind === "file_edit" && m.toolId.length > 0
      )
      .map((m) => m.toolId)
  );
  const submissionsByToolId = opts.gate
    ? successfulGateSubmissions(messages, opts.gate)
    : new Map<string, GateResolutionSubmission>();

  let current: TurnDraft | null = null;
  const openDraft = (): TurnDraft => {
    if (!current) {
      current = { userText: null, events: [], endsWithPartialAssistant: false };
      drafts.push(current);
    }
    return current;
  };
  const pushEvent = (event: ConversationEvent, keepStreaming = false) => {
    const draft = openDraft();
    draft.events.push(event);
    if (!keepStreaming) draft.endsWithPartialAssistant = false;
  };

  for (const m of withFileReferenceReplyIds(messages)) {
    switch (m.kind) {
      case "session_start":
      case "session_end":
      case "permission_request":
      case "user_question":
        continue;

      case "user":
        current = {
          historyKey: `user:${m.inputId ?? m.turnId ?? m.timestamp}`,
          userText: m.text,
          events: [],
          endsWithPartialAssistant: false,
        };
        drafts.push(current);
        continue;

      case "gate_evaluation":
        pushEvent({
          kind: "gate_evaluation",
          attempt: m.attempt,
          verdict: m.verdict,
          timestamp: m.timestamp,
        });
        continue;

      case "assistant": {
        if (m.parentToolUseId) continue;
        const draft = openDraft();
        draft.events.push({
          kind: "assistant_message",
          text: m.text,
          timestamp: m.timestamp,
          ...(m.referenceReplyId !== undefined ? { referenceReplyId: m.referenceReplyId } : {}),
          ...(m.parentToolUseId !== undefined ? { parentToolUseId: m.parentToolUseId } : {}),
          ...(m.itemId ? { itemId: m.itemId } : {}),
          ...(m.lifecycle
            ? { lifecycle: m.lifecycle }
            : m.isPartial
              ? { lifecycle: "streaming" as const }
              : {}),
        });
        draft.endsWithPartialAssistant =
          (m.lifecycle ?? (m.isPartial ? "streaming" : "completed")) === "streaming";
        continue;
      }

      case "tool_call": {
        if (m.parentToolUseId || fileEditIds.has(m.toolId)) continue;
        const submission = submissionsByToolId.get(m.toolId);
        if (submission) {
          pushEvent({
            kind: "resolution_submission",
            artifact: submission.artifact,
            executionId: submission.executionId,
            values: submission.values,
            timestamp: m.timestamp,
          });
          continue;
        }
        if (isNonSpawnAgentControlMessage(m)) continue;
        const ev = toToolCallEvent(m);
        if (seenToolCallIds.has(m.toolId)) {
          mergeToolCallEvent(toolCallById.get(m.toolId), ev, ev.reportedSummary);
          continue;
        }
        seenToolCallIds.add(m.toolId);
        toolCallById.set(m.toolId, ev);
        pushEvent(ev);
        continue;
      }

      case "tool_result": {
        if (m.parentToolUseId || fileEditIds.has(m.toolId) || submissionsByToolId.has(m.toolId))
          continue;
        const ev = toToolResultEvent(m);
        pushEvent(ev);
        resultById.set(ev.toolUseId, ev);
        continue;
      }

      case "file_edit": {
        if (m.parentToolUseId) continue;
        const ev: FileEditEvent = {
          kind: "file_edit",
          toolId: m.toolId,
          status: m.status,
          changes: m.changes,
          timestamp: m.timestamp,
          ...(m.parentToolUseId !== undefined ? { parentToolUseId: m.parentToolUseId } : {}),
        };
        pushEvent(ev);
        continue;
      }

      case "task_notification":
        pushEvent({ kind: "task_notification", message: m.message, timestamp: m.timestamp }, true);
        continue;

      case "background_outcome":
        pushEvent(
          {
            kind: "background_work",
            timestamp: m.timestamp,
            update: {
              eventId: `${m.workId}:${String(m.generation)}:${m.status}`,
              workId: m.workId,
              generation: m.generation,
              kind: m.workKind,
              providerKind: null,
              status: m.status,
              description: m.description,
              progress: m.summary,
              launchToolId: m.launchToolId,
              startedAt: null,
              finishedAt: null,
              error: m.error,
              observedAt: m.timestamp,
              turnId: null,
              threadId: null,
            },
          },
          true
        );
        continue;

      case "error":
      case "warning":
        drafts.push({
          userText: null,
          events: [],
          endsWithPartialAssistant: false,
          errorTitle: m.message,
          ...(m.kind === "warning" ? { errorSeverity: "warning" as const } : {}),
        });
        current = null;
        continue;
    }
  }

  const turnOptions = {
    ...(collapsed !== undefined ? { collapsed } : {}),
    ...(expanded !== undefined ? { expanded } : {}),
    ...(onToggleTool !== undefined ? { onToggleTool } : {}),
    ...(assistantLabel !== undefined ? { assistantLabel } : {}),
    resultById,
  };
  const turns: Turn[] = [];
  drafts.forEach((draft, index) => {
    const turnId = `chat-turn-${String(index)}`;
    if (draft.errorTitle !== undefined) {
      const err: ErrorMessage = {
        evt: `${turnId}-error`,
        type: "error",
        title: draft.errorTitle,
        ...(draft.errorSeverity ? { severity: draft.errorSeverity } : {}),
      };
      turns.push({ id: turnId, messages: [err] });
      return;
    }
    const grouped = chatTurnEventsToMessages(draft.events, turnOptions);
    stabilizeKeys(grouped, turnId);
    if (draft.endsWithPartialAssistant) markLastAgentStreaming(grouped);
    const userMsg: UserMessage | null =
      draft.userText !== null
        ? {
            evt: `${turnId}-user`,
            type: "user",
            role: "human",
            ...(draft.historyKey && { historyKey: draft.historyKey }),
            label: "You",
            text: draft.userText,
            textFormat: parseSentComments(draft.userText) ? "comments" : "markdown",
          }
        : null;
    const messagesOut: Message[] = userMsg ? [userMsg, ...grouped] : grouped;
    if (messagesOut.length > 0) turns.push({ id: turnId, messages: messagesOut });
  });

  return { id: LOCAL_CHAT_THREAD_ID, turns };
}

function stabilizeKeys(messages: Message[], prefix: string): void {
  messages.forEach((m, i) => {
    if (m.type !== "tool" && m.type !== "spawn") {
      m.evt =
        m.type === "agent" && m.itemId
          ? `${prefix}-item-${m.itemId}`
          : `${prefix}-m${String(i)}`;
    }
    if (m.type === "spawn") {
      m.thread.turns.forEach((t, ti) => {
        stabilizeKeys(t.messages, `${prefix}-s${String(i)}-${String(ti)}`);
      });
    }
  });
}

function markLastAgentStreaming(messages: Message[]): void {
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages.at(i);
    if (m?.type === "agent") {
      m.streaming = true;
      return;
    }
  }
}

function toToolCallEvent(m: Extract<ChatMessage, { kind: "tool_call" }>): ToolCallEvent {
  const input = parseToolInput(m.input);
  const reportedSummary = reportedToolSummary(m.toolName, input, m.summary);
  return {
    kind: "tool_call",
    rawInput: m.input,
    toolId: m.toolId,
    toolName: m.toolName,
    displayName: m.toolName,
    icon: getToolIcon(m.toolName),
    summary: reportedSummary ?? toolCallSummary(input),
    ...(reportedSummary !== undefined ? { reportedSummary } : {}),
    input,
    timestamp: m.timestamp,
    ...(m.parentToolUseId !== undefined ? { parentToolUseId: m.parentToolUseId } : {}),
  };
}

function mergeToolCallEvent(
  target: ToolCallEvent | undefined,
  incoming: ToolCallEvent,
  summary?: string
): void {
  if (!target) return;
  target.input = mergeToolCallInput(target.input, incoming.input);
  const rawInput = incoming.rawInput ?? target.rawInput;
  if (rawInput !== undefined) target.rawInput = rawInput;
  target.toolName = incoming.toolName;
  target.displayName = incoming.displayName;
  target.icon = incoming.icon;
  target.summary =
    summary ??
    target.reportedSummary ??
    (toolCallSummary(target.input) || incoming.summary || target.summary);
  const nextReported = summary ?? target.reportedSummary;
  if (nextReported !== undefined) target.reportedSummary = nextReported;
}

const isRecord = (v: unknown): v is Record<string, unknown> =>
  !!v && typeof v === "object" && !Array.isArray(v);

const mergeRecordField = (current: unknown, incoming: unknown): unknown =>
  isRecord(current) && isRecord(incoming) ? { ...current, ...incoming } : incoming ?? current;

const mergeToolCallInput = (
  current: Record<string, unknown>,
  incoming: Record<string, unknown>
): Record<string, unknown> => ({
  ...current,
  ...incoming,
  agents_states: mergeRecordField(current.agents_states, incoming.agents_states),
  agentsStates: mergeRecordField(current.agentsStates, incoming.agentsStates),
});

function toToolResultEvent(m: Extract<ChatMessage, { kind: "tool_result" }>): ToolResultEvent {
  return {
    kind: "tool_result",
    toolUseId: m.toolId,
    isError: m.isError,
    result: m.result,
    timestamp: m.timestamp,
    ...(m.parentToolUseId !== undefined ? { parentToolUseId: m.parentToolUseId } : {}),
  };
}

function parseToolInput(input: string): Record<string, unknown> {
  try {
    const parsed = JSON.parse(input) as unknown;
    if (isRecord(parsed)) return parsed;
  } catch {
    // Not JSON — fall through.
  }
  return input ? { command: input } : {};
}

function toolCallSummary(input: Record<string, unknown>): string {
  for (const key of ["description", "prompt"] as const) {
    const value = input[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return "";
}

function isNonSpawnAgentControlMessage(m: Extract<ChatMessage, { kind: "tool_call" }>): boolean {
  if (m.toolName !== "agent") return false;
  const input = parseToolInput(m.input);
  const collabTool = input.collab_tool ?? input.collabTool;
  return typeof collabTool === "string" && collabTool !== "spawnAgent";
}
