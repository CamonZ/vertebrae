import type { ChatMessage, ChatSession } from "./chatSession";
import { isUnsentDraftLabel } from "../utils/localChatIndex";
import {
  assistantLifecycle,
  liveAssistantKey,
  materializeLiveAssistantMessages,
  lastCompleteAssistantHasText,
  mergeAssistantPartialText,
} from "./liveAssistantMessages";

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function references(input: Record<string, unknown>, threadId: string) {
  return ["thread_id", "threadId", "agent_path", "agentPath"].some((key) => contains(input[key], threadId));
}

function contains(value: unknown, threadId: string) {
  return Array.isArray(value) ? value.includes(threadId) : value === threadId;
}

function toolCallReferencesThread(inputText: string, threadId: string) {
  const input = parseJsonObjectInput(inputText);
  if (!input) return false;
  const agents = input.receiver_agents ?? input.receiverAgents;
  return (
    references(input, threadId) ||
    contains(input.receiver_thread_ids, threadId) ||
    contains(input.receiverThreadIds, threadId) ||
    (Array.isArray(agents) && agents.some((agent) => record(agent) && references(agent, threadId)))
  );
}

function isSelfProviderAgentToolCall(
  message: ChatMessage,
  providerResumeId: string | null | undefined
): boolean {
  return (
    !!providerResumeId &&
    message.kind === "tool_call" &&
    !message.parentToolUseId &&
    /^(agent|task)$/i.test(message.toolName.trim()) &&
    toolCallReferencesThread(message.input, providerResumeId)
  );
}

function hiddenChild(row: ChatMessage, self: ReadonlySet<string>) {
  if (row.kind !== "tool_call" && row.kind !== "tool_result" && row.kind !== "assistant") return false;
  return Boolean(row.parentToolUseId && self.has(row.parentToolUseId));
}

export function sanitizeSessionMessages(
  messages: ChatMessage[],
  providerResumeId: string | null | undefined
): ChatMessage[] {
  const questions = new Set<string>();
  for (const row of messages) {
    if (row.kind === "tool_call" && row.toolName === "AskUserQuestion") questions.add(row.toolId);
  }

  const self = new Set<string>();
  const filtered = messages.filter((row) => {
    if (row.kind === "tool_call" && isSelfProviderAgentToolCall(row, providerResumeId)) {
      self.add(row.toolId);
      return false;
    }
    if (row.kind === "tool_call" || row.kind === "tool_result") {
      if (questions.has(row.toolId)) return false;
      if (row.kind === "tool_result" && self.has(row.toolId)) return false;
    }
    return !hiddenChild(row, self);
  });
  return filtered.length === messages.length ? messages : filtered;
}

function parseJsonObjectInput(input: string): Record<string, unknown> | null {
  try {
    const value: unknown = JSON.parse(input);
    return record(value) ? value : null;
  } catch {
    return null;
  }
}

function mergeToolCallInput(previous: string, next: string): string {
  const previousObject = parseJsonObjectInput(previous);
  const nextObject = parseJsonObjectInput(next);
  if (!previousObject || !nextObject) return next;
  const merged: Record<string, unknown> = { ...previousObject };
  for (const [key, value] of Object.entries(nextObject)) {
    if (value === null || value === "") continue;
    merged[key] = value;
  }
  return JSON.stringify(merged);
}

type AssistantChatMessage = Extract<ChatMessage, { kind: "assistant" }>;

function sameParentToolUseId(message: AssistantChatMessage, parentToolUseId: string | undefined): boolean {
  return (message.parentToolUseId ?? undefined) === parentToolUseId;
}

function coalesceParentAssistantMessage(
  messages: readonly ChatMessage[],
  message: AssistantChatMessage
): ChatMessage[] | null {
  const parentToolUseId = message.parentToolUseId;
  const last = messages.at(-1);
  if (
    message.isPartial &&
    last?.kind === "assistant" &&
    last.isPartial &&
    sameParentToolUseId(last, parentToolUseId)
  ) {
    return [
      ...messages.slice(0, -1),
      { ...last, text: mergeAssistantPartialText(last.text, message.text), timestamp: message.timestamp },
    ];
  }

  if (message.isPartial) {
    return [...messages, message];
  }

  if (lastCompleteAssistantHasText(messages, message.text, parentToolUseId)) {
    return null;
  }

  return finalizeChild(messages, message);
}

function finalizeChild(messages: readonly ChatMessage[], message: AssistantChatMessage) {
  const { parentToolUseId } = message;
  const partials = messages.filter(
    (row): row is AssistantChatMessage =>
      row.kind === "assistant" && Boolean(row.isPartial) && sameParentToolUseId(row, parentToolUseId)
  );
  const final = { ...message, isPartial: false };
  if (partials.length && partials.map((row) => row.text).join("") === message.text) {
    const replaced = new Set<ChatMessage>(partials);
    return [...messages.filter((row) => !replaced.has(row)), final];
  }

  const tail = partials.at(-1);
  if (tail?.text === message.text) return messages.map((row) => (row === tail ? final : row));
  return [...messages, message];
}

function replaceAt(messages: readonly ChatMessage[], index: number, replacement: ChatMessage) {
  return messages.map((row, i) => (i === index ? replacement : row));
}

function assistant(messages: readonly ChatMessage[], message: AssistantChatMessage) {
  if (!message.itemId) {
    return message.parentToolUseId
      ? coalesceParentAssistantMessage(messages, message)
      : [...messages, message];
  }

  const lifecycle = assistantLifecycle(message);
  const next = { ...message, lifecycle, isPartial: lifecycle === "streaming" };
  const key = liveAssistantKey(message);
  const index = messages.findIndex((row) => row.kind === "assistant" && liveAssistantKey(row) === key);
  const previous = index < 0 ? undefined : messages.at(index);
  if (previous?.kind !== "assistant") return [...messages, next];
  if (assistantLifecycle(previous) !== "streaming") return null;

  return replaceAt(
    messages,
    index,
    next.isPartial
      ? { ...previous, ...next, text: previous.text + next.text }
      : { ...previous, ...next, timestamp: previous.timestamp }
  );
}

function upsert(messages: readonly ChatMessage[], message: ChatMessage): ChatMessage[] | null {
  if (message.kind === "assistant") return assistant(messages, message);
  if (message.kind === "user_question")
    return [
      ...messages.filter(
        (row) =>
          !(
            row.kind === "tool_call" &&
            row.toolId === message.toolUseId &&
            row.toolName === "AskUserQuestion"
          )
      ),
      message,
    ];
  return upsertTool(messages, message);
}

function upsertTool(messages: readonly ChatMessage[], message: ChatMessage) {
  if (message.kind === "tool_call") {
    const index = messages.findIndex((row) => row.kind === "tool_call" && row.toolId === message.toolId);
    const old = index < 0 ? undefined : messages.at(index);
    if (old?.kind !== "tool_call") return [...messages, message];
    return replaceAt(messages, index, {
      ...old,
      ...message,
      timestamp: old.timestamp,
      input: mergeToolCallInput(old.input, message.input),
    });
  }
  if (message.kind === "file_edit") {
    if (!message.toolId) return [...messages, message];
    const index = messages.findIndex((row) => row.kind === "file_edit" && row.toolId === message.toolId);
    const old = index < 0 ? undefined : messages.at(index);
    if (old?.kind !== "file_edit") return [...messages, message];
    return replaceAt(messages, index, { ...old, ...message, timestamp: old.timestamp });
  }

  return [...messages, message];
}

function append(session: ChatSession, message: ChatMessage): ChatSession {
  if (isSelfProviderAgentToolCall(message, session.providerResumeId)) return session;
  if (
    (message.kind === "tool_call" || message.kind === "tool_result") &&
    session.messages.some((row) => row.kind === "user_question" && row.toolUseId === message.toolId)
  )
    return session;

  const existing = reconcileInput(session, message);
  if (existing) return existing;

  return insert(session, message);
}

function insert(session: ChatSession, message: ChatMessage) {
  const messages = upsert(session.messages, message);
  if (!messages) return session;
  return {
    ...session,
    messages,
    updatedAt: message.timestamp,
    hasUserMessage: session.hasUserMessage || message.kind === "user",
    ...(message.kind === "user" && isUnsentDraftLabel(session.label) && { label: "New Chat" }),
    ...(message.kind === "user" &&
      message.inputId &&
      message.turnId && {
        steeringTurnIds: { ...session.steeringTurnIds, [message.inputId]: message.turnId },
      }),
  };
}

export function appendMessage(session: ChatSession, message: ChatMessage): ChatSession {
  if (message.kind === "assistant" && message.itemId && assistantLifecycle(message) === "streaming") {
    const key = liveAssistantKey(message);
    const live = session.liveAssistantMessages?.[key];
    if (live)
      return {
        ...session,
        updatedAt: message.timestamp,
        liveAssistantMessages: {
          ...session.liveAssistantMessages,
          [key]: { ...live, text: live.text + message.text },
        },
      };
  }

  return append(materializeLiveAssistantMessages(session), message);
}

function reconcileInput(session: ChatSession, message: ChatMessage) {
  if (message.kind === "user" && message.inputId) {
    const { inputId, turnId } = message;
    const existing = session.messages.find((row) => row.kind === "user" && row.inputId === inputId);
    if (existing) {
      if (!turnId || session.steeringTurnIds?.[inputId]) return session;
      return {
        ...session,
        steeringTurnIds: { ...session.steeringTurnIds, [inputId]: turnId },
        messages: session.messages.map((row) => (row === existing ? { ...row, turnId } : row)),
      };
    }
  }

  return null;
}
