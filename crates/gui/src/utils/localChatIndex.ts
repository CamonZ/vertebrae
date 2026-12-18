import { sessionLifecycle } from "../chat/chatSession";
import { localChatActivityStatus } from "./localChatActivity";
import type { ChatMessage, ChatSession, ChatTitleStatus, LocalChatLifecycle } from "../stores/chatStore";
import type { JsonValue, LocalChatHarnessKind, LocalChatSessionIndexEntry } from "../bindings";
import { normalizeDiscussionBinding } from "./localChatDiscussion";
export const DEFAULT_LOCAL_CHAT_HARNESS: LocalChatHarnessKind = "claude";
const FALLBACK_TIMESTAMP = "1970-01-01T00:00:00.000Z";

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
  /** Whether the user has sent at least one message in this session. */
  hasUserMessage?: boolean;
  lifecycle: LocalChatLifecycle;
}

function modelChoices({
  model,
  selectedModelId,
  selectedReasoningEffort,
  selectedSpeedTier,
  selectedPersonality,
  threadTotalTokens,
}: ChatSession) {
  return {
    ...(model !== undefined && { model }),
    ...(selectedModelId !== undefined && { selectedModelId }),
    ...(selectedReasoningEffort !== undefined && { selectedReasoningEffort }),
    ...(selectedSpeedTier !== undefined && { selectedSpeedTier }),
    ...(selectedPersonality !== undefined && { selectedPersonality }),
    ...(threadTotalTokens !== undefined && { threadTotalTokens }),
  };
}

function titleStatusOf(value: string | null, title: string | null): ChatTitleStatus {
  switch (value) {
    case null:
      return title ? "generated" : "pending";
    case "pending":
    case "low_confidence":
    case "generated":
    case "manual":
      return value;
    default:
      return title ? "generated" : "pending";
  }
}

export function normalizeLocalChatSession(row: LocalChatSessionIndexEntry): ChatSession | null {
  const { status, model, threadTotalTokens, steeringTurnIds, queuedMessages, discussionBinding, ...fields } =
    row;
  if (status !== "open" && status !== "closed") return null;
  const discussion = normalizeDiscussionBinding(discussionBinding ?? undefined);
  const queue = queuedMessages?.filter((message) => message.trim());
  return {
    ...fields,
    status,
    ...(model && { model }),
    ...(threadTotalTokens != null && { threadTotalTokens }),
    ...(steeringTurnIds && {
      steeringTurnIds: Object.fromEntries(
        Object.entries(steeringTurnIds).filter(
          (entry): entry is [string, string] => typeof entry[1] === "string"
        )
      ),
    }),
    ...(discussion && { discussion }),
    messages: [],
    backendSessionId: null,
    ...queueState(queue),
    ...rowMetadata(row),
  };
}

function queueState(queue?: string[]) {
  return { ...(queue && { queuedMessages: queue }), queuePaused: !!queue?.length };
}

function rowMetadata(row: LocalChatSessionIndexEntry) {
  return {
    lifecycle: row.status === "closed" || row.lifecycle === "closed" ? "closed" : "idle",
    titleStatus: titleStatusOf(row.titleStatus, row.title),
    hasUserMessage: row.hasUserMessage ?? (row.messageCount > 0 || !!row.providerResumeId),
    activityStatus: row.activityStatus ?? "idle",
  } satisfies Partial<ChatSession>;
}

export function durableMessages(messages: ChatMessage[]): ChatMessage[] {
  return messages.filter((message) => message.kind !== "assistant" || !message.isPartial);
}

export function hasLocalChatUserMessage(
  session: Pick<ChatSession, "hasUserMessage" | "messages" | "messageCount" | "providerResumeId">
): boolean {
  if (typeof session.hasUserMessage === "boolean") {
    return session.hasUserMessage;
  }
  return session.messages.length > 0 || (session.messageCount ?? 0) > 0 || !!session.providerResumeId?.trim();
}

export function hasDurableLocalChatContent(
  session: Pick<ChatSession, "messages" | "providerResumeId" | "messageCount">
): boolean {
  return (
    (session.messageCount ?? 0) > 0 ||
    durableMessages(session.messages).length > 0 ||
    !!session.providerResumeId?.trim()
  );
}

export function isAutomaticLocalChatLabel(label: string): boolean {
  const normalized = label.trim();
  return normalized === "New Chat" || normalized === "Project Chat";
}

export function discussedChatIds(sessions: Iterable<ChatSession>): ReadonlySet<string> {
  const parents = new Set<string>();
  for (const { discussion } of sessions) {
    if (discussion) parents.add(discussion.parentChatId);
  }

  return parents;
}

/** Automatic placeholders are safe to reuse or deduplicate. Explicitly named
 * empty sessions, and chats worked in through their discussions, remain
 * user-owned and are not treated as disposable. */
export function isDefaultEmptyLocalChatSession(
  session: Pick<ChatSession, "id" | "label" | "messages" | "providerResumeId" | "messageCount">,
  discussed: ReadonlySet<string>
): boolean {
  return (
    isAutomaticLocalChatLabel(session.label) &&
    !hasDurableLocalChatContent(session) &&
    !discussed.has(session.id)
  );
}

export function isDisposableClosedLocalChatSession(
  session: Pick<ChatSession, "messages" | "providerResumeId" | "messageCount" | "phase" | "lifecycle" | "status">
): boolean {
  return (
    (sessionLifecycle(session) === "closed" || session.status === "closed") && !hasDurableLocalChatContent(session)
  );
}

function timestampMillis(value: string | null | undefined): number {
  const parsed = Date.parse(value ?? "");
  return Number.isNaN(parsed) ? 0 : parsed;
}

export function compareLocalChatSessionRecency(
  a: Pick<ChatSession, "createdAt" | "updatedAt" | "id">,
  b: Pick<ChatSession, "createdAt" | "updatedAt" | "id">
): number {
  const updatedDelta = timestampMillis(b.updatedAt) - timestampMillis(a.updatedAt);
  if (updatedDelta !== 0) return updatedDelta;

  const createdDelta = timestampMillis(b.createdAt) - timestampMillis(a.createdAt);
  if (createdDelta !== 0) return createdDelta;

  return b.id.localeCompare(a.id);
}

export function serializeSession(session: ChatSession, previous?: ChatSession | null): ChatSession {
  const durable = durableMessages(session.messages);
  const messages = session.harness === "acp" ? (durable.length ? durable : (previous?.messages ?? [])) : [];
  const messageCount = Math.max(durable.length, session.messageCount ?? 0, previous?.messageCount ?? 0);
  return { ...snapshot(session, messages, messageCount), ...timestamps(session, previous) };
}

function timestamps(session: ChatSession, previous?: ChatSession | null) {
  const createdAt = session.createdAt ?? previous?.createdAt ?? new Date().toISOString();
  const updatedAt = session.updatedAt ?? previous?.updatedAt ?? createdAt;

  return { createdAt, updatedAt };
}

function snapshot(session: ChatSession, messages: ChatMessage[], messageCount: number): ChatSession {
  const queue = session.harness === "acp" ? session.queuedMessages : undefined;
  return {
    ...summarizeLocalChatSession(session),
    ...(session.discussion && { discussion: session.discussion }),
    ...(session.tokenUsage && { tokenUsage: session.tokenUsage }),
    ...(session.steeringTurnIds && {
      steeringTurnIds: session.steeringTurnIds,
    }),
    ...(queue && { queuedMessages: queue }),
    messages,
    status: session.status,
    activityStatus: localChatActivityStatus(session),
    backendSessionId: null,
    permissionMode: session.permissionMode ?? "default",
    lifecycle: sessionLifecycle(session) === "closed" ? "closed" : "idle",
    lifecycleError: null,
    streamingAssistant: null,
    messageCount,
    queuePaused: !!queue?.length,
    gate: session.gate ?? null,
  };
}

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
    ...(session.steeringTurnIds && {
      steeringTurnIds: session.steeringTurnIds,
    }),
    ...(session.discussion && { discussionBinding: session.discussion }),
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

function summaryTimes(session: ChatSession) {
  return {
    createdAt: session.createdAt ?? FALLBACK_TIMESTAMP,
    updatedAt: session.updatedAt ?? session.createdAt ?? FALLBACK_TIMESTAMP,
  };
}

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
