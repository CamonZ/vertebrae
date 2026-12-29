import type { ProviderReplayState } from "./replay";
import type { AssistantMessageLifecycle } from "../types/conversation";
import type { ChatMessage, ChatSession, StreamingAssistantMessage } from "./chatSession";

type AssistantMessage = Extract<ChatMessage, { kind: "assistant" }>;
export type LiveAssistantMessages = Readonly<Record<string, AssistantMessage>>;

export function assistantLifecycle(
  message: Pick<AssistantMessage, "isPartial" | "lifecycle">
): AssistantMessageLifecycle {
  return message.lifecycle ?? (message.isPartial ? "streaming" : "completed");
}

export function liveAssistantKey(message: AssistantMessage): string {
  return JSON.stringify([message.turnId ?? null, message.itemId, message.parentToolUseId ?? null]);
}

export function indexLiveAssistantMessages(messages: readonly ChatMessage[]): LiveAssistantMessages {
  return Object.fromEntries(
    messages.flatMap((message) =>
      message.kind === "assistant" && message.itemId && assistantLifecycle(message) === "streaming"
        ? [[liveAssistantKey(message), message]]
        : []
    )
  );
}

/** Materialize at semantic boundaries, never on a text-only publication. */
export function materializeLiveAssistantMessages(session: ChatSession): ChatSession {
  const live = session.liveAssistantMessages;
  if (!live || Object.keys(live).length === 0) return session;

  return {
    ...session,
    messages: session.messages.map((message) =>
      message.kind === "assistant" && message.itemId ? (live[liveAssistantKey(message)] ?? message) : message
    ),
    liveAssistantMessages: undefined,
  };
}

/** Retain live text for unchanged slots across semantic transcript edits. */
export function reconcileLiveAssistantMessages(
  previous: ChatSession,
  messages: readonly ChatMessage[]
): LiveAssistantMessages | undefined {
  const live = indexLiveAssistantMessages(messages);
  if (Object.keys(live).length === 0) return undefined;

  const slots = new Map(
    previous.messages.flatMap((message) =>
      message.kind === "assistant" && message.itemId ? [[liveAssistantKey(message), message] as const] : []
    )
  );

  return Object.fromEntries(
    Object.entries(live).map(([key, message]) => [
      key,
      slots.get(key) === message ? (previous.liveAssistantMessages?.[key] ?? message) : message,
    ])
  );
}

export type ReplayEvent = {
  domain: "replay";
  kind: "initial" | "older";
  replay: ProviderReplayState;
  messages: ChatMessage[];
  installedMessageCount: number;
  recoveredSpeedTier: string | undefined;
};

export function installReplay(session: ChatSession, event: ReplayEvent): ChatSession {
  if (session.providerReplay?.generation !== event.replay.generation) return session;

  const messages = event.messages.map((row) =>
    row.kind === "assistant" && row.itemId && assistantLifecycle(row) === "streaming"
      ? (session.liveAssistantMessages?.[liveAssistantKey(row)] ?? row)
      : row
  );
  const recovered =
    session.selectedSpeedTier == null && event.recoveredSpeedTier !== undefined
      ? { selectedSpeedTier: event.recoveredSpeedTier }
      : {};

  const installed = { ...session };
  delete installed.awaitingTranscript;

  return {
    ...installed,
    ...recovered,
    messages,
    messageCount: Math.max(messages.length, session.messageCount ?? 0),
    ...(event.kind === "initial" && {
      hasUserMessage: session.hasUserMessage ?? messages.some((row) => row.kind === "user"),
    }),
    liveAssistantMessages: indexLiveAssistantMessages(messages),
    providerReplay: { ...event.replay, installedMessages: messages.slice(0, event.installedMessageCount) },
  };
}

export function lastCompleteAssistantHasText(
  messages: readonly ChatMessage[],
  text: string,
  parentToolUseId?: string
): boolean {
  const last = messages.at(-1);
  return (
    last?.kind === "assistant" &&
    last.isPartial !== true &&
    last.text === text &&
    (last.parentToolUseId ?? undefined) === parentToolUseId
  );
}

export function mergeAssistantPartialText(current: string, next: string): string {
  return next.startsWith(current) ? next : current + next;
}

export type StreamEvent = {
  kind: "text";
  text: string;
  itemId: string | null;
  turnId: string | null;
  timestamp: string;
};

export function stream(session: ChatSession, event: StreamEvent): ChatSession {
  if (!event.text) return session;
  const { itemId, turnId } = event;
  const draft = matchingDraft(session.streamingAssistant ?? null, event);
  return {
    ...session,
    streamingAssistant: {
      ...draft,
      timestamp: draft?.timestamp ?? event.timestamp,
      text: mergeAssistantPartialText(draft?.text ?? "", event.text),
      ...(itemId && { itemId }),
      ...(turnId && { turnId }),
    },
  };
}

function matchingDraft(previous: StreamingAssistantMessage | null, { itemId, turnId }: StreamEvent) {
  if (itemId && previous?.itemId !== itemId) return null;
  if (turnId && previous?.turnId && previous.turnId !== turnId) return null;
  return previous;
}

type Target = { turnId: string | null; itemId: string | null; timestamp: string };
type Terminal = Target & ({ kind: "complete"; text: string | null } | { kind: "interrupt" });

export type Completion =
  | Terminal
  | { kind: "final"; text: string; timestamp: string }
  | { kind: "clear"; commit: boolean; timestamp: string };

function matches(row: { itemId?: string; turnId?: string }, event: Target) {
  return (!event.itemId || row.itemId === event.itemId) && (!event.turnId || row.turnId === event.turnId);
}

function finishItems(session: ChatSession, event: Terminal): ChatSession {
  const messages = [...session.messages];
  let changed = false;
  for (const [index, row] of session.messages.entries()) {
    if (row.kind !== "assistant" || assistantLifecycle(row) !== "streaming" || !matches(row, event)) continue;
    changed = true;
    messages[index] = {
      ...row,
      ...(event.kind === "complete" && event.itemId && event.text !== null && { text: event.text }),
      isPartial: false,
      lifecycle: event.kind === "complete" ? "completed" : "interrupted",
    };
  }

  return changed ? { ...session, messages, updatedAt: event.timestamp } : session;
}

function interruptDraft(session: ChatSession, event: Target): ChatSession {
  const draft = session.streamingAssistant;
  if (!draft || !matches(draft, event)) return session;
  const cleared = { ...session, streamingAssistant: null };
  const committed = session.messages.some(
    (row) =>
      row.kind === "assistant" &&
      row.text === draft.text &&
      assistantLifecycle(row) === "interrupted" &&
      matches(row, event)
  );
  if (!draft.text || committed) return cleared;

  return {
    ...cleared,
    updatedAt: event.timestamp,
    messages: [
      ...session.messages,
      { ...draft, kind: "assistant", isPartial: false, lifecycle: "interrupted" },
    ],
  };
}

export function finishAssistant(session: ChatSession, event: Completion): ChatSession {
  if (event.kind === "complete" || event.kind === "interrupt") {
    const next = finishItems(materializeLiveAssistantMessages(session), event);
    return event.kind === "interrupt" ? interruptDraft(next, event) : next;
  }

  if (event.kind === "clear") {
    if (!session.streamingAssistant) return session;
    if (!event.commit || !session.streamingAssistant.text) return { ...session, streamingAssistant: null };
    return commitText(session, session.streamingAssistant.text, event.timestamp, false);
  }

  return commitText(session, event.text, event.timestamp, true);
}

function commitText(session: ChatSession, text: string, timestamp: string, replace: boolean): ChatSession {
  const next = { ...session, updatedAt: timestamp, streamingAssistant: null };
  const last = session.messages.at(-1);
  if (replace && last?.kind === "assistant" && last.isPartial && !last.parentToolUseId) {
    return { ...next, messages: [...session.messages.slice(0, -1), { ...last, text, isPartial: false }] };
  }
  if (lastCompleteAssistantHasText(session.messages, text)) return next;
  return {
    ...next,
    messages: [...session.messages, { kind: "assistant", text, timestamp, isPartial: false }],
  };
}
