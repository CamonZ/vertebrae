import { reduceHistory, type HistoryEvent, reduceMetadata, type MetadataEvent } from "./sessionMetadata";
import { reduceRuntime, type RuntimeEvent } from "./sessionRuntime";
import { localChatActivityStatus } from "../utils/localChatActivity";
import type {
  ChatSession,
  ActiveChatTurn,
  LocalChatLifecycle,
  ChatMessage,
  ChatCompactionSummary,
  GateSteeringState,
} from "./chatSession";
import { isSameGateChatStatus, type GateChatStatus } from "../utils/gateChat";
import {
  applyBackgroundUpdate,
  applyBackgroundRoster,
  EMPTY_BACKGROUND_WORK,
  backgroundOutcomeMessages,
  type BackgroundWorkUpdate,
  type BackgroundRosterUpdate,
} from "./backgroundWork";
import {
  reconcileLiveAssistantMessages,
  finishAssistant,
  type Completion,
  stream,
  type StreamEvent,
  materializeLiveAssistantMessages,
  installReplay,
  type ReplayEvent,
} from "./liveAssistantMessages";
import { appendMessage } from "./chatMessagePolicy";

type Lifecycle =
  | { lifecycle: "error"; lifecycleError: string }
  | { lifecycle: Exclude<LocalChatLifecycle, "error">; lifecycleError: null };

type TurnEvent =
  | { kind: "begin"; localId: string }
  | { kind: "bind"; turnId: string }
  | { kind: "stop" }
  | { kind: "restore"; localId: string }
  | { kind: "settle"; turnId: string | null };

type GateEvent =
  | { kind: "gateStatus"; status: GateChatStatus | null }
  | { kind: "attach"; refresh?: boolean; gate: NonNullable<ChatSession["gate"]> }
  | { kind: "detach" }
  | { kind: "steer"; patch: Partial<GateSteeringState> };

type RequestEvent = {
  kind: "permission_request" | "user_question";
  requestId?: string;
  status: "resolved" | "unavailable";
};

type ActivityEvent =
  | { kind: "phase"; phase: Lifecycle }
  | { kind: "stream" }
  | { kind: "compaction"; active: boolean }
  | { kind: "summary"; summary: ChatCompactionSummary | null };

type WorkEvent =
  | { kind: "background"; update: BackgroundWorkUpdate }
  | { kind: "roster"; roster: BackgroundRosterUpdate };

export type SessionEvent =
  | HistoryEvent
  | MetadataEvent
  | RuntimeEvent
  | ReplayEvent
  | ({ domain: "assistant" } & Completion)
  | ({ domain: "turn" } & TurnEvent)
  | ({ domain: "gate" } & GateEvent)
  | ({ domain: "request" } & RequestEvent)
  | ({ domain: "activity" } & ActivityEvent)
  | ({ domain: "work" } & WorkEvent)
  | ({ domain: "transcript" } & (StreamEvent | { kind: "message"; message: ChatMessage }));

function turn(session: ChatSession, event: TurnEvent): ChatSession {
  const active = session.activeTurn;
  if (event.kind === "begin") {
    if (active) return session;
    return {
      ...session,
      providerChildrenStopped: false,
      activeTurn: { localId: event.localId, turnId: null, phase: "starting" },
    };
  }
  if (!active) return session;

  if (event.kind === "bind") return bind(session, active, event.turnId);
  return settle(session, active, event);
}

function bind(session: ChatSession, active: ActiveChatTurn, turnId: string): ChatSession {
  if (!turnId || active.turnId === turnId) return session;
  const phase = active.phase === "stopping" ? "stopping" : "active";
  return { ...session, activeTurn: { ...active, turnId, phase } };
}

function settle(
  session: ChatSession,
  active: ActiveChatTurn,
  event: Exclude<TurnEvent, { kind: "begin" | "bind" }>
): ChatSession {
  switch (event.kind) {
    case "stop":
      return active.phase === "stopping" ? session : { ...session, activeTurn: { ...active, phase: "stopping" } };
    case "restore":
      if (active.localId !== event.localId || active.phase !== "stopping") return session;
      return {
        ...session,
        activeTurn:
          active.turnId === null
            ? { phase: "starting", localId: active.localId, turnId: null }
            : { phase: "active", localId: active.localId, turnId: active.turnId },
      };
    case "settle":
      return event.turnId && active.turnId !== event.turnId ? session : { ...session, activeTurn: null };
  }
}

function gate(session: ChatSession, event: GateEvent): ChatSession {
  switch (event.kind) {
    case "attach":
      return !event.refresh && session.gate?.execution_id === event.gate.execution_id
        ? session
        : { ...session, gate: event.gate };
    case "detach":
      return session.gate ? { ...session, gate: null, gateStatus: null, gateSteering: null } : session;
    case "gateStatus":
      return isSameGateChatStatus(session.gateStatus, event.status)
        ? session
        : { ...session, gateStatus: event.status };
    case "steer":
      return {
        ...session,
        gateSteering: { softHintBaseline: null, resetAt: null, ...session.gateSteering, ...event.patch },
      };
  }
}

function matches(
  message: ChatMessage,
  event: RequestEvent
): message is Extract<ChatMessage, { kind: RequestEvent["kind"] }> {
  if (message.kind !== event.kind) return false;
  if (event.requestId !== undefined) return message.requestId === event.requestId;
  return (
    (message.kind === "user_question" || Boolean(message.requestId)) && (message.status ?? "pending") === "pending"
  );
}

function answer(session: ChatSession, event: RequestEvent): ChatSession {
  const messages = [...session.messages];
  let changed = false;
  for (const [index, row] of session.messages.entries()) {
    if (!matches(row, event)) continue;
    if (row.status !== event.status) {
      messages[index] = { ...row, status: event.status };
      changed = true;
    }
    if (event.kind === "permission_request" && event.requestId !== undefined) break;
  }

  return changed ? { ...session, messages } : session;
}

function background(session: ChatSession, event: WorkEvent): ChatSession {
  const current = session.backgroundWork ?? EMPTY_BACKGROUND_WORK;
  const { state, transitions } =
    event.kind === "background"
      ? applyBackgroundUpdate(current, event.update, { live: true })
      : applyBackgroundRoster(current, event.roster, { live: true });

  if (state === session.backgroundWork && !transitions.length) return session;
  const outcomes = backgroundOutcomeMessages(transitions);
  if (!outcomes.length) return { ...session, backgroundWork: state };

  const live = materializeLiveAssistantMessages(session);
  return { ...live, backgroundWork: state, messages: [...live.messages, ...outcomes] };
}

function clearsCompaction(lifecycle: LocalChatLifecycle) {
  return lifecycle !== "idle" && lifecycle !== "streaming" && lifecycle !== "compacting";
}

function changePhase(session: ChatSession, phase: Lifecycle): ChatSession {
  const clear = clearsCompaction(phase.lifecycle);
  if (
    session.lifecycle === phase.lifecycle &&
    session.lifecycleError === phase.lifecycleError &&
    !(clear && session.compactionActive)
  )
    return session;
  const keep = phase.lifecycle === "streaming" || phase.lifecycle === "closing";
  return {
    ...session,
    ...phase,
    streamingAssistant: keep ? (session.streamingAssistant ?? null) : null,
    ...(clear && { compactionActive: false, compactionSummary: null }),
  };
}

function activity(session: ChatSession, event: ActivityEvent): ChatSession {
  switch (event.kind) {
    case "phase":
      return changePhase(session, event.phase);
    case "stream":
      return session.lifecycle === "sending"
        ? changePhase(session, { lifecycle: "streaming", lifecycleError: null })
        : session;
    case "compaction":
      return session.compactionActive === event.active ? session : { ...session, compactionActive: event.active };
    case "summary":
      return session.compactionSummary === event.summary ? session : { ...session, compactionSummary: event.summary };
  }
}

function transition(session: ChatSession, event: Exclude<SessionEvent, ReplayEvent | HistoryEvent>): ChatSession {
  switch (event.domain) {
    case "metadata":
      return reduceMetadata(session, event);
    case "runtime":
      return reduceRuntime(session, event);
    case "turn":
      return turn(session, event);
    case "gate":
      return gate(session, event);
    case "request":
      return answer(session, event);
    case "work":
      return background(session, event);
    case "activity":
      return activity(session, event);
    case "assistant":
      return finishAssistant(session, event);
    case "transcript":
      return transcript(session, event);
  }
}

export function normalizeSessionChange(previous: ChatSession, next: ChatSession): ChatSession {
  if (previous === next) return previous;

  const activityStatus = localChatActivityStatus(next);
  if (previous.messages === next.messages) return { ...next, activityStatus };
  return {
    ...next,
    activityStatus,
    messageCount: next.messages.length,
    liveAssistantMessages: reconcileLiveAssistantMessages(previous, next.messages),
  };
}

export function reduceSession(session: ChatSession, event: SessionEvent): ChatSession {
  if (event.domain === "history") return reduceHistory(session, event);
  if (event.domain === "replay") return installReplay(session, event);
  return normalizeSessionChange(session, transition(session, event));
}

function transcript(session: ChatSession, event: Extract<SessionEvent, { domain: "transcript" }>) {
  return event.kind === "text" ? stream(session, event) : appendMessage(session, event.message);
}

export function settleChild(session: ChatSession, turnId: string | null) {
  const inactive = reduceMetadata(session, { domain: "metadata", kind: "child", active: false, turnId });
  const answered = answer(inactive, { kind: "user_question", status: "unavailable" });
  const settled = answer(answered, { kind: "permission_request", status: "unavailable" });
  return normalizeSessionChange(session, settled);
}
