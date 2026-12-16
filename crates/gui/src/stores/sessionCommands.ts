import type {
  ChatSession,
  ChatMessage,
  LocalChatLifecycle,
  ChatCompactionSummary,
  ChatTitleCandidate,
  TitleCandidateOptions,
  GateSteeringState,
} from "./chatSession";
import type { withPrCheckout, ChatPrLink } from "./prLinks";
import type {
  JsonValue,
  LocalChatAnnotation,
  LocalChatGateBinding,
  LocalChatHarnessKind,
  PermissionMode,
} from "../bindings";
import type { BackgroundRosterUpdate, BackgroundWorkUpdate } from "./backgroundWork";
import type { GateChatStatus } from "../utils/gateChat";
import { assistantLifecycle } from "./liveAssistantMessages";
import { type SessionEvent } from "./sessionReducer";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";
import {
  loadPersistedLocalChatSession,
  clearLastUsedLocalChatModelId,
  persistLastUsedLocalChatModelId,
} from "../query/localChatPersistence";
import { type ChatServices } from "./chatStoreTypes";

let activeTurnGeneration = 0;

const now = () => new Date().toISOString();

export function sessionCommands({ dispatch, lookup, updateSession, settleFamily }: ChatServices) {
  type Preference = Extract<SessionEvent, { kind: "preference" }>["key"];
  const preference = (key: Preference) => (id: string, value: string | null) => {
    dispatch(id, { domain: "runtime", kind: "preference", key, value });
  };
  const selectModel = preference("selectedModelId");

  return {
    setGateChatStatus: (id: string, status: GateChatStatus | null) => {
      dispatch(id, { domain: "gate", kind: "gateStatus", status });
    },
    setGateChatBinding: (id: string, gate: LocalChatGateBinding) => {
      dispatch(id, { domain: "gate", kind: "attach", gate });
    },
    detachGateChat: (id: string) => {
      dispatch(id, { domain: "gate", kind: "detach" });
    },
    setGateSteering: (id: string, patch: Partial<GateSteeringState>) => {
      dispatch(id, { domain: "gate", kind: "steer", patch });
    },

    applyToolAnnotation: (id: string, annotation: LocalChatAnnotation) => {
      dispatch(id, { domain: "history", kind: "annotation", annotation });
    },

    addMessage: (id: string, message: ChatMessage) => {
      dispatch(id, { domain: "transcript", kind: "message", message });
    },
    resolveUserQuestion: (id: string, requestId: string) => {
      dispatch(id, { domain: "request", kind: "user_question", requestId, status: "resolved" });
    },
    setPermissionRequestStatus: (id: string, requestId: string, status: "resolved" | "unavailable") => {
      dispatch(id, { domain: "request", kind: "permission_request", requestId, status });
    },
    markUserQuestionUnavailable: (id: string, requestId: string) => {
      dispatch(id, { domain: "request", kind: "user_question", requestId, status: "unavailable" });
    },
    markPendingPermissionsUnavailable: (id: string) => {
      dispatch(id, { domain: "request", kind: "permission_request", status: "unavailable" });
    },
    markPendingUserQuestionsUnavailable: (id: string) => {
      dispatch(id, { domain: "request", kind: "user_question", status: "unavailable" });
    },

    updateLastAssistantMessage: (
      id: string,
      text: string,
      itemId: string | null = null,
      turnId: string | null = null
    ) => {
      dispatch(id, { domain: "transcript", kind: "text", text, itemId, turnId, timestamp: now() });
    },

    completeAssistantMessage: (
      id: string,
      turnId: string | null = null,
      itemId: string | null = null,
      text: string | null = null
    ) => {
      flushPendingLocalChatText();
      dispatch(id, { domain: "assistant", kind: "complete", turnId, itemId, text, timestamp: now() });
    },
    finalizeLastAssistantMessage: (id: string, text: string) => {
      dispatch(id, { domain: "assistant", kind: "final", text, timestamp: now() });
    },

    setSessionLifecycle: (sessionId: string, lifecycle: LocalChatLifecycle, errorMessage: string | null = null) => {
      const phase =
        lifecycle === "error"
          ? { lifecycle, lifecycleError: errorMessage ?? "Chat session failed" }
          : { lifecycle, lifecycleError: null };
      const event: SessionEvent = { domain: "activity", kind: "phase", phase };
      if (
        lookup(sessionId)?.harness === "claude" &&
        (lifecycle === "closed" || lifecycle === "closing" || lifecycle === "error")
      )
        settleFamily(sessionId, event);
      else dispatch(sessionId, event);
    },

    beginActiveTurn: (id: string) => {
      const session = lookup(id);
      if (!session) return null;
      if (session.activeTurn) return session.activeTurn.localId;

      const localId = `local-turn-${String(Date.now())}-${String(++activeTurnGeneration)}`;
      dispatch(id, { domain: "turn", kind: "begin", localId });
      return localId;
    },
    bindActiveTurn: (id: string, turnId: string) => dispatch(id, { domain: "turn", kind: "bind", turnId }),
    markActiveTurnStopping: (id: string) => {
      flushPendingLocalChatText();
      return dispatch(id, { domain: "turn", kind: "stop" });
    },
    setSessionCompaction: (id: string, active: boolean) => {
      dispatch(id, { domain: "activity", kind: "compaction", active });
    },
    setCompactionSummary: (id: string, summary: ChatCompactionSummary | null) => {
      dispatch(id, { domain: "activity", kind: "summary", summary });
    },
    restoreActiveTurn: (id: string, localId: string) => dispatch(id, { domain: "turn", kind: "restore", localId }),
    settleActiveTurn: (id: string, turnId: string | null = null) =>
      dispatch(id, { domain: "turn", kind: "settle", turnId }),
    markStreamingIfSending: (id: string) => {
      dispatch(id, { domain: "activity", kind: "stream" });
    },

    clearStreamingAssistant: (id: string, commit = false) => {
      dispatch(id, { domain: "assistant", kind: "clear", commit, timestamp: now() });
    },
    interruptStreamingAssistant: (id: string, turnId: string | null = null, itemId: string | null = null) => {
      flushPendingLocalChatText();
      dispatch(id, { domain: "assistant", kind: "interrupt", turnId, itemId, timestamp: now() });
    },

    enqueueQueuedMessage: (id: string, content: string) => {
      dispatch(id, { domain: "runtime", kind: "enqueue", content });
    },
    shiftQueuedMessage: (id: string) => {
      const head = lookup(id)?.queuedMessages?.[0];
      if (!head) return null;
      dispatch(id, { domain: "runtime", kind: "shift" });
      return head;
    },
    clearQueuedMessages: (id: string) => {
      dispatch(id, { domain: "runtime", kind: "discard" });
    },
    setQueuePaused: (id: string, paused: boolean) => {
      dispatch(id, { domain: "runtime", kind: "pause", paused });
    },

    applyBackgroundWork: (id: string, update: BackgroundWorkUpdate) => {
      dispatch(id, { domain: "work", kind: "background", update });
    },
    applyBackgroundRoster: (id: string, roster: BackgroundRosterUpdate) => {
      dispatch(id, { domain: "work", kind: "roster", roster });
    },

    setBackendSessionId: (sessionId: string, id: string | null) => {
      dispatch(sessionId, { domain: "runtime", kind: "backend", id });
    },
    setProviderResumeId: (sessionId: string, id: string | null) => {
      dispatch(sessionId, { domain: "runtime", kind: "resumeId", id });
    },

    setSessionTitle: (id: string, title: string | null) => {
      dispatch(id, {
        domain: "metadata",
        kind: "title",
        title: title?.replace(/\s+/g, " ").trim() ?? "",
        manual: false,
      });
    },

    setSessionManualTitle: async (id: string, input: string) => {
      const title = input.replace(/\s+/g, " ").trim();
      const previous = lookup(id);
      if (!title || !previous) return false;

      const saved = await updateSession(id, { domain: "metadata", kind: "title", title, manual: true });
      if (!saved) dispatch(id, { domain: "metadata", kind: "restoreTitle", expected: title, previous });
      return saved;
    },

    setSessionAssociation: (id: string, association: JsonValue) => {
      dispatch(id, { domain: "metadata", kind: "association", association });
    },
    setSessionPrCheckout: (
      id: string,
      worktreePath: string,
      branch: string,
      github: Parameters<typeof withPrCheckout>[3]
    ) => {
      dispatch(id, { domain: "metadata", kind: "checkout", worktreePath, branch, github });
    },
    setSessionPrLink: (id: string, link: ChatPrLink) => {
      dispatch(id, { domain: "metadata", kind: "link", link });
    },
    setSessionAssociationDiagnostic: (id: string, diagnostic: string | null) => {
      dispatch(id, { domain: "metadata", kind: "diagnostic", diagnostic });
    },

    setSessionTitleCandidate: (id: string, candidate: ChatTitleCandidate, options?: TitleCandidateOptions) => {
      dispatch(id, { domain: "runtime", kind: "titleCandidate", candidate, options });
    },
    setSessionModel: (id: string, model: string) => {
      dispatch(id, { domain: "runtime", kind: "model", model });
    },
    setSessionHarness: (id: string, harness: LocalChatHarnessKind, providerId: string | null = null) => {
      dispatch(id, { domain: "runtime", kind: "harness", harness, providerId });
      clearLastUsedLocalChatModelId();
    },

    setSessionSelectedModel: (id: string, value: string | null) => {
      selectModel(id, value);
      if (value?.trim()) persistLastUsedLocalChatModelId(value.trim());
      else clearLastUsedLocalChatModelId();
    },
    setSessionReasoningEffort: preference("selectedReasoningEffort"),
    setSessionSpeedTier: preference("selectedSpeedTier"),
    setSessionPersonality: preference("selectedPersonality"),
    setSessionPermissionMode: (id: string, mode: PermissionMode | null) => {
      dispatch(id, { domain: "runtime", kind: "permission", mode });
    },
    setSessionTokenUsage: (id: string, usage: { used: number; max: number }) => {
      dispatch(id, { domain: "runtime", kind: "usage", usage });
    },
    setSessionUsage: (id: string, model: string, usage: { used: number; max: number }, total?: number) => {
      dispatch(id, { domain: "runtime", kind: "usage", model, usage, total });
    },
  };
}

const runtimePersistence = {
  backend: false,
  pause: false,
  reset: false,
  preference: true,
  harness: true,
  model: true,
  usage: true,
  permission: true,
  titleCandidate: true,
  resumeId: true,
  close: true,
  enqueue: "queue",
  shift: "queue",
  discard: "queue",
} satisfies Record<Extract<SessionEvent, { domain: "runtime" }>["kind"], boolean | "queue">;

function persistMetadata(
  event: Extract<SessionEvent, { domain: "metadata" }>,
  session: ChatSession,
  next: ChatSession
) {
  if (event.kind === "thread")
    return (
      session.providerParentResumeId !== next.providerParentResumeId &&
      Boolean(loadPersistedLocalChatSession(session.id))
    );
  const durable = {
    child: false,
    stopChildren: false,
    diagnostic: false,
    title: true,
    restoreTitle: true,
    history: true,
    association: true,
    link: true,
    checkout: true,
  };
  return durable[event.kind];
}

export function shouldPersist(event: SessionEvent, session: ChatSession, next: ChatSession): boolean {
  if (event.domain === "metadata") return persistMetadata(event, session, next);
  if (event.domain === "runtime") {
    const policy = runtimePersistence[event.kind];
    return policy === "queue" ? session.harness === "acp" : policy;
  }
  if (event.domain === "transcript") {
    if (event.kind === "text") return false;
    const message = event.message;
    return message.kind === "user" || (message.kind === "assistant" && assistantLifecycle(message) !== "streaming");
  }
  return persistTransition(event);
}

function persistTransition(event: Exclude<SessionEvent, { domain: "metadata" | "runtime" | "transcript" }>): boolean {
  switch (event.domain) {
    case "assistant":
      return event.kind === "clear" ? event.commit : true;
    case "gate":
      return { attach: true, detach: true, gateStatus: false, steer: false }[event.kind];
    case "request":
      return true;
    case "work":
    case "history":
    case "replay":
    case "activity":
    case "turn":
      return false;
  }
}
