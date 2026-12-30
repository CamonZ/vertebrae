import { phaseOf } from "./chatSession";
import { markBackgroundWorkStale } from "./backgroundWork";
import { endSteering } from "./stagedSteering";
import { harnessPermissionMode } from "../utils/permissionMode";
import type { ChatSession, ChatTitleCandidate, TitleCandidateOptions } from "../stores/chatStore";

type Preference = "selectedReasoningEffort" | "selectedPersonality" | "selectedSpeedTier" | "selectedModelId";
type Usage = NonNullable<ChatSession["tokenUsage"]>;

type SettingsEvent =
  | { kind: "preference"; key: Preference; value: string | null }
  | { kind: "usage"; usage: Usage; model?: string; total?: number | undefined }
  | { kind: "model"; model: string }
  | { kind: "permission"; mode: NonNullable<ChatSession["permissionMode"]> | null }
  | { kind: "harness"; harness: ChatSession["harness"]; providerId: string | null }
  | { kind: "titleCandidate"; candidate: ChatTitleCandidate; options: TitleCandidateOptions | undefined };

export type RuntimeEvent = { domain: "runtime" } & (
  | SettingsEvent
  | { kind: "enqueue"; content: string }
  | { kind: "shift" }
  | { kind: "discard" }
  | { kind: "pause"; paused: boolean }
  | { kind: "backend"; id: string | null; restoredGateOwner?: boolean }
  | { kind: "resumeId"; id: string | null }
  | { kind: "close" }
  | { kind: "reset"; timestamp: string }
);

function discard(session: ChatSession, force = false): ChatSession {
  if (!force && !session.queuedMessages?.length) return session;
  const next = { ...session, queuePaused: false, queueRevision: (session.queueRevision ?? 0) + 1 };
  delete next.queuedMessages;
  return next;
}

function withBackend(session: ChatSession, backendSessionId: string | null, restoredGateOwner = false): ChatSession {
  const next = { ...session };
  if (restoredGateOwner) next.restoredGateOwner = true;
  else delete next.restoredGateOwner;
  if (next.backgroundWork) next.backgroundWork = markBackgroundWorkStale(next.backgroundWork);
  if (backendSessionId && next.harness === "acp") delete next.tokenUsage;
  return endSteering(next, null);
}

function close(session: ChatSession): ChatSession {
  return {
    ...discard(withBackend(session, null), true),
    status: "open",
    streamingAssistant: null,
  };
}

function reset(session: ChatSession, updatedAt: string): ChatSession {
  const next = close(session);
  delete next.steeringTurnIds;
  delete next.model;
  delete next.tokenUsage;
  delete next.providerReplay;
  delete next.awaitingTranscript;
  delete next.backgroundWork;
  delete next.submissions;
  delete next.staging;

  return {
    ...next,
    updatedAt,
    messages: [],
    association: (session.gate && session.association) || null,
    hasUserMessage: false,
    title: null,
    titleStatus: "pending",
    titleConfidence: null,
    titleUserMessageCount: 0,
    providerResumeId: null,
    selectedModelId: session.selectedModelId ?? null,
  };
}

function enqueue(session: ChatSession, content: string) {
  return { ...session, queuedMessages: [...(session.queuedMessages ?? []), content] };
}

function shift(session: ChatSession): ChatSession {
  const [head, ...remaining] = session.queuedMessages ?? [];
  if (!head) return session;
  if (remaining.length) return { ...session, queuedMessages: remaining };
  const next = { ...session, queuePaused: false };
  delete next.queuedMessages;
  return next;
}

function resume(session: ChatSession, providerResumeId: string | null) {
  if (session.providerResumeId === providerResumeId) return session;
  const next = { ...session, providerResumeId };
  delete next.providerReplay;
  return next;
}

function pause(session: ChatSession, paused: boolean) {
  const queuePaused = paused && Boolean(session.queuedMessages?.length);
  return Boolean(session.queuePaused) === queuePaused ? session : { ...session, queuePaused };
}

export function reduceRuntime(session: ChatSession, event: RuntimeEvent): ChatSession {
  if (event.kind === "enqueue") return enqueue(session, event.content);
  if (event.kind === "shift") return shift(session);
  if (event.kind === "discard") return discard(session);
  if (event.kind === "pause") return pause(session, event.paused);

  if (event.kind === "backend")
    return phaseOf(session).backend === event.id ? session : withBackend(session, event.id, event.restoredGateOwner);
  if (event.kind === "resumeId") return resume(session, event.id);
  if (event.kind === "close") return close(session);
  if (event.kind === "reset") return reset(session, event.timestamp);
  return settings(session, event);
}

function settings(session: ChatSession, event: SettingsEvent): ChatSession {
  switch (event.kind) {
    case "model":
      return session.model === event.model ? session : { ...session, model: event.model };
    case "permission":
      return session.permissionMode === event.mode ? session : { ...session, permissionMode: event.mode };
    case "usage":
      return usage(session, event);
    case "preference":
      return preference(session, event.key, event.value);
    case "harness":
      return changeHarness(session, event.harness, event.providerId);
    case "titleCandidate":
      return title(session, event.candidate, event.options);
  }
}

function usage(session: ChatSession, event: Extract<SettingsEvent, { kind: "usage" }>): ChatSession {
  const { usage, model, total } = event;
  const same = session.tokenUsage?.used === usage.used && session.tokenUsage.max === usage.max;
  if (
    same &&
    (model === undefined || session.model === model) &&
    (total === undefined || session.threadTotalTokens === total)
  )
    return session;
  const next = { ...session, tokenUsage: usage };
  if (model !== undefined) next.model = model;
  if (total !== undefined) next.threadTotalTokens = total;
  return next;
}

function preference(session: ChatSession, key: Preference, value: string | null) {
  const normalized = value?.trim() || null;
  if (session[key] === normalized) return session;
  const next = { ...session, [key]: normalized };
  if (key === "selectedModelId" && session.harness === "acp") delete next.tokenUsage;
  return next;
}

function changeHarness(
  session: ChatSession,
  harness: ChatSession["harness"],
  providerId: string | null
): ChatSession {
  if (phaseOf(session).backend || session.providerResumeId) return session;
  if (session.harness === harness && (session.providerId ?? null) === providerId) return session;

  const keepsPermissions = session.gate && harness !== "acp";

  return {
    ...session,
    harness,
    providerId,
    permissionMode: keepsPermissions ? harnessPermissionMode(harness, session.permissionMode) : "default",
    selectedModelId: undefined,
    selectedReasoningEffort: undefined,
    selectedSpeedTier: undefined,
    selectedPersonality: undefined,
    model: undefined,
    tokenUsage: undefined,
  };
}

function acceptsTitle(session: ChatSession, options: TitleCandidateOptions, confident: boolean) {
  const { expectedUpdatedAt, expectedMessageCount, replaceGenerated } = options;
  if (expectedUpdatedAt !== undefined && session.updatedAt !== expectedUpdatedAt) return false;
  if (expectedMessageCount !== undefined && session.messages.length !== expectedMessageCount) return false;
  if (session.titleStatus === "generated") return replaceGenerated && confident;
  return session.titleStatus !== "manual" && !session.title?.trim();
}

function title(
  session: ChatSession,
  candidate: ChatTitleCandidate,
  options: TitleCandidateOptions = {}
): ChatSession {
  const normalized = candidate.title?.replace(/\s+/g, " ").trim() || null;
  const confidence = Number.isFinite(candidate.confidence)
    ? Math.max(0, Math.min(1, candidate.confidence))
    : 0;
  const confident = Boolean(normalized) && candidate.sufficientSignal && confidence >= 0.72;
  if (!acceptsTitle(session, options, confident)) return session;

  return {
    ...session,
    title: confident ? normalized : null,
    titleStatus: confident ? "generated" : "low_confidence",
    titleConfidence: confidence,
    titleUserMessageCount: candidate.userMessageCount,
  };
}
