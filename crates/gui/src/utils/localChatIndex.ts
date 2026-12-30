import { sessionLifecycle } from "../chat/chatSession";
import { localChatActivityStatus } from "./localChatActivity";
import type { ChatMessage, ChatSession, ChatTitleStatus, LocalChatLifecycle } from "../stores/chatStore";
import type { JsonValue, LocalChatHarnessKind, LocalChatSessionIndexEntry } from "../bindings";
import { normalizeDiscussionBinding } from "./localChatDiscussion";

export const DEFAULT_LOCAL_CHAT_HARNESS: LocalChatHarnessKind = "claude";
const FALLBACK_TIMESTAMP = "1970-01-01T00:00:00.000Z";
const VALID_TITLE_STATUSES: ReadonlySet<string> = new Set([
  "pending",
  "low_confidence",
  "generated",
  "manual",
]);

export interface LocalChatSessionSummary {
  activityStatus?: "working" | "idle";
  association?: JsonValue | null;
  id: string;
  label: string;
  title?: string | null;
  titleStatus?: ChatTitleStatus;
  titleConfidence?: number | null;
  titleUserMessageCount?: number;
  harness: LocalChatHarnessKind;
  providerId?: string | null;
  model?: string;
  selectedModelId?: string | null;
  selectedReasoningEffort?: string | null;
  selectedSpeedTier?: string | null;
  selectedPersonality?: string | null;
  createdAt: string;
  updatedAt: string;
  projectPath: string | null;
  providerResumeId: string | null;
  providerParentResumeId?: string | null;
  parentChatId?: string | null;
  threadTotalTokens?: number;
  messageCount: number;
  hasUserMessage?: boolean;
  lifecycle: LocalChatLifecycle;
}

function modelChoices(s: ChatSession) {
  return {
    ...(s.model !== undefined && { model: s.model }),
    ...(s.selectedModelId !== undefined && { selectedModelId: s.selectedModelId }),
    ...(s.selectedReasoningEffort !== undefined && { selectedReasoningEffort: s.selectedReasoningEffort }),
    ...(s.selectedSpeedTier !== undefined && { selectedSpeedTier: s.selectedSpeedTier }),
    ...(s.selectedPersonality !== undefined && { selectedPersonality: s.selectedPersonality }),
    ...(s.threadTotalTokens !== undefined && { threadTotalTokens: s.threadTotalTokens }),
  };
}

const titleStatusOf = (value: string | null, title: string | null): ChatTitleStatus =>
  value && VALID_TITLE_STATUSES.has(value) ? (value as ChatTitleStatus) : title ? "generated" : "pending";

const normalizedSteering = (ids: LocalChatSessionIndexEntry["steeringTurnIds"]) =>
  ids
    ? {
        steeringTurnIds: Object.fromEntries(
          Object.entries(ids).filter((e): e is [string, string] => typeof e[1] === "string")
        ),
      }
    : {};

const rowMeta = (row: LocalChatSessionIndexEntry) => ({
  lifecycle: row.status === "closed" || row.lifecycle === "closed" ? ("closed" as const) : ("idle" as const),
  titleStatus: titleStatusOf(row.titleStatus, row.title),
  hasUserMessage: row.hasUserMessage ?? (row.messageCount > 0 || !!row.providerResumeId),
  activityStatus: row.activityStatus ?? ("idle" as const),
});

export function normalizeLocalChatSession(row: LocalChatSessionIndexEntry): ChatSession | null {
  const { status, model, threadTotalTokens, steeringTurnIds, queuedMessages, discussionBinding, ...fields } = row;
  if (status !== "open" && status !== "closed") return null;
  const discussion = normalizeDiscussionBinding(discussionBinding ?? undefined);
  const queue = queuedMessages?.filter((m) => m.trim());
  return {
    ...fields,
    status,
    ...(model && { model }),
    ...(threadTotalTokens != null && { threadTotalTokens }),
    ...normalizedSteering(steeringTurnIds),
    ...(discussion && { discussion }),
    ...(queue && { queuedMessages: queue }),
    queuePaused: Boolean(queue?.length),
    messages: [],
    backendSessionId: null,
    ...rowMeta(row),
  };
}

export const durableMessages = (messages: ChatMessage[]): ChatMessage[] =>
  messages.filter((m) => m.kind !== "assistant" || !m.isPartial);

export function hasLocalChatUserMessage(
  session: Pick<ChatSession, "hasUserMessage" | "messages" | "messageCount" | "providerResumeId">
): boolean {
  if (typeof session.hasUserMessage === "boolean") return session.hasUserMessage;
  return session.messages.length > 0 || (session.messageCount ?? 0) > 0 || !!session.providerResumeId?.trim();
}

export const hasDurableLocalChatContent = (
  session: Pick<ChatSession, "messages" | "providerResumeId" | "messageCount">
): boolean =>
  (session.messageCount ?? 0) > 0 || durableMessages(session.messages).length > 0 || !!session.providerResumeId?.trim();

export const isAutomaticLocalChatLabel = (label: string): boolean => {
  const normalized = label.trim();
  return normalized === "New Chat" || normalized === "Project Chat";
};

const DRAFT_LABEL_PREFIX = "Draft: ";
const DRAFT_LABEL_LENGTH = 60;

/**
 * Names a chat that was left before its first message was sent. The label is
 * saved with the chat, so history keeps listing it, also after a restart.
 */
export function unsentDraftLabel(text: string): string {
  const line = text.trim().split(/\s*\n/, 1)[0] || "comments";
  const characters = Array.from(line);
  return DRAFT_LABEL_PREFIX + (characters.length > DRAFT_LABEL_LENGTH ? `${characters.slice(0, DRAFT_LABEL_LENGTH).join("")}…` : line);
}

export const isUnsentDraftLabel = (label: string): boolean => label.startsWith(DRAFT_LABEL_PREFIX);

/** Whether the app named the chat for want of a title. */
export const isPlaceholderLabel = (label: string): boolean => isAutomaticLocalChatLabel(label) || isUnsentDraftLabel(label);

export function discussedChatIds(sessions: Iterable<ChatSession>): ReadonlySet<string> {
  const parents = new Set<string>();
  for (const { discussion } of sessions) {
    if (discussion?.parentChatId) parents.add(discussion.parentChatId);
  }
  return parents;
}

export const isDefaultEmptyLocalChatSession = (
  session: Pick<ChatSession, "id" | "label" | "messages" | "providerResumeId" | "messageCount">,
  discussed: ReadonlySet<string>
): boolean =>
  isAutomaticLocalChatLabel(session.label) && !hasDurableLocalChatContent(session) && !discussed.has(session.id);

export const isDisposableClosedLocalChatSession = (
  session: Pick<ChatSession, "messages" | "providerResumeId" | "messageCount" | "phase" | "lifecycle" | "status">
): boolean =>
  (sessionLifecycle(session) === "closed" || session.status === "closed") && !hasDurableLocalChatContent(session);

const timestampMillis = (value: string | null | undefined): number => {
  const parsed = Date.parse(value ?? "");
  return Number.isNaN(parsed) ? 0 : parsed;
};

export function compareLocalChatSessionRecency(
  a: Pick<ChatSession, "createdAt" | "updatedAt" | "id">,
  b: Pick<ChatSession, "createdAt" | "updatedAt" | "id">
): number {
  return (
    timestampMillis(b.updatedAt) - timestampMillis(a.updatedAt) ||
    timestampMillis(b.createdAt) - timestampMillis(a.createdAt) ||
    b.id.localeCompare(a.id)
  );
}

const optionalSnapshotFields = (session: ChatSession, queue?: string[]) => ({
  ...(session.discussion && { discussion: session.discussion }),
  ...(session.tokenUsage && { tokenUsage: session.tokenUsage }),
  ...(session.steeringTurnIds && { steeringTurnIds: session.steeringTurnIds }),
  ...(queue && { queuedMessages: queue }),
});

const serializeTimes = (session: ChatSession, previous?: ChatSession | null) => {
  const createdAt = session.createdAt ?? previous?.createdAt ?? new Date().toISOString();
  return { createdAt, updatedAt: session.updatedAt ?? previous?.updatedAt ?? createdAt };
};

const acpPayload = (session: ChatSession, durable: ChatMessage[], previous?: ChatSession | null) => {
  if (session.harness !== "acp") return { messages: [] as ChatMessage[], queue: undefined };
  return {
    messages: durable.length ? durable : (previous?.messages ?? []),
    queue: session.queuedMessages,
  };
};

export function serializeSession(session: ChatSession, previous?: ChatSession | null): ChatSession {
  const durable = durableMessages(session.messages);
  const { messages, queue } = acpPayload(session, durable, previous);
  const messageCount = Math.max(durable.length, session.messageCount ?? 0, previous?.messageCount ?? 0);
  return {
    ...summarizeLocalChatSession(session),
    ...optionalSnapshotFields(session, queue),
    ...serializeTimes(session, previous),
    messages,
    status: session.status,
    activityStatus: localChatActivityStatus(session),
    backendSessionId: null,
    permissionMode: session.permissionMode ?? "default",
    lifecycle: sessionLifecycle(session) === "closed" ? "closed" : "idle",
    lifecycleError: null,
    streamingAssistant: null,
    messageCount,
    queuePaused: Boolean(queue?.length),
    gate: session.gate ?? null,
  };
}

// Only a chat's discussion is indexed: a review keeps its own.
const discussionField = ({ discussion }: ChatSession) =>
  discussion?.parentChatId ? { discussionBinding: discussion } : {};

export function toIndexEntry(session: ChatSession): LocalChatSessionIndexEntry {
  return {
    ...summarizeLocalChatSession(session),
    model: session.model ?? null,
    selectedModelId: session.selectedModelId ?? null,
    selectedReasoningEffort: session.selectedReasoningEffort ?? null,
    selectedPersonality: session.selectedPersonality ?? null,
    permissionMode: session.permissionMode ?? "default",
    threadTotalTokens: session.threadTotalTokens ?? null,
    status: session.status,
    ...(session.gate && { gate: session.gate }),
    ...(session.steeringTurnIds && { steeringTurnIds: session.steeringTurnIds }),
    ...discussionField(session),
  };
}

export function titleMetadata(session: ChatSession) {
  const title = session.title?.trim() ? session.title : null;
  return {
    title,
    titleStatus: session.titleStatus ?? titleStatusOf(null, title),
    titleConfidence: session.titleConfidence === undefined && title ? 1 : (session.titleConfidence ?? null),
    titleUserMessageCount: session.titleUserMessageCount ?? 0,
  };
}

const summaryTimes = (session: ChatSession) => ({
  createdAt: session.createdAt ?? FALLBACK_TIMESTAMP,
  updatedAt: session.updatedAt ?? session.createdAt ?? FALLBACK_TIMESTAMP,
});

export function summarizeLocalChatSession(session: ChatSession) {
  return {
    activityStatus: session.activityStatus ?? localChatActivityStatus(session),
    id: session.id,
    association: session.association ?? null,
    label: session.label,
    ...titleMetadata(session),
    harness: session.harness,
    providerId: session.providerId ?? null,
    ...modelChoices(session),
    ...summaryTimes(session),
    projectPath: session.projectPath ?? null,
    providerParentResumeId: session.providerParentResumeId ?? null,
    parentChatId: session.parentChatId ?? null,
    providerResumeId: session.providerResumeId,
    messageCount: session.messageCount ?? durableMessages(session.messages).length,
    hasUserMessage: hasLocalChatUserMessage(session),
    lifecycle: sessionLifecycle(session),
  } satisfies LocalChatSessionSummary;
}
