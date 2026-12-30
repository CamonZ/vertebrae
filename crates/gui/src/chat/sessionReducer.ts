import { phaseActivity, runtimePhase } from "./chatSession";
import { phaseOf, reducePhase, type PhaseEvent, replayPhase } from "./sessionPhase";
import { reduceHistory, type HistoryEvent, reduceMetadata, type MetadataEvent } from "./sessionMetadata";
import { reduceRuntime, type RuntimeEvent } from "./sessionRuntime";
import { localChatActivityStatus } from "../utils/localChatActivity";
import type { ChatSession, ActiveChatTurn, LocalChatLifecycle, ChatMessage, SessionPhase, GateSteeringState } from "./chatSession";
import { isSameGateChatStatus, type GateChatStatus } from "../utils/gateChat";
import {
  applyBackgroundUpdate,
  applyBackgroundRoster,
  EMPTY_BACKGROUND_WORK,
  backgroundOutcomeMessages,
  type BackgroundWorkUpdate,
  type BackgroundRosterUpdate
} from "./backgroundWork";
import {
  reconcileLiveAssistantMessages,
  finishAssistant,
  type Completion,
  stream,
  type StreamEvent,
  materializeLiveAssistantMessages,
  installReplay,
  type ReplayEvent
} from "./liveAssistantMessages";
import { appendMessage } from "./chatMessagePolicy";
import { reduceSubmission, type SubmissionEvent } from "./submissions";
import { reconcileStaging, reduceStaging, type StagingEvent } from "./staging";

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
  answers?: Record<string, string>;
};

type ActivityEvent = { kind: "phase"; phase: Lifecycle } | { kind: "stream" } | { kind: "compaction"; active: boolean };

type WorkEvent = { kind: "background"; update: BackgroundWorkUpdate } | { kind: "roster"; roster: BackgroundRosterUpdate };

export type SessionEvent =
  | PhaseEvent
  | HistoryEvent
  | MetadataEvent
  | RuntimeEvent
  | SubmissionEvent
  | StagingEvent
  | ReplayEvent
  | ({ domain: "assistant" } & Completion)
  | ({ domain: "turn" } & TurnEvent)
  | ({ domain: "gate" } & GateEvent)
  | ({ domain: "request" } & RequestEvent)
  | ({ domain: "activity" } & ActivityEvent)
  | ({ domain: "work" } & WorkEvent)
  | ({ domain: "transcript" } & (StreamEvent | { kind: "message"; message: ChatMessage }));

function withTurn(s: ChatSession, turn: ActiveChatTurn | null): ChatSession {
  const p = phaseOf(s);
  if (p.kind === "closed") return s;
  const state = { ...p, turn, command: turn ? p.command : undefined };
  if (p.kind === "error" || p.kind === "replaying") return { ...s, phase: { ...p, turn, command: state.command } };
  return { ...s, phase: runtimePhase(state, p.kind === "unbound" ? p.activity : p.kind) };
}
function turn(s: ChatSession, e: TurnEvent): ChatSession {
  const active = phaseOf(s).turn;
  if (e.kind === "begin") {
    if (active) return s;
    return withTurn({ ...s, providerChildrenStopped: false }, { localId: e.localId, turnId: null, phase: "starting" });
  }
  if (!active) return s;
  if (e.kind === "bind") {
    if (!e.turnId || active.turnId === e.turnId) return s;
    return withTurn(s, { ...active, turnId: e.turnId, phase: active.phase === "stopping" ? "stopping" : "active" });
  }
  return settle(s, active, e);
}
function settle(s: ChatSession, active: ActiveChatTurn, event: Exclude<TurnEvent, { kind: "begin" | "bind" }>): ChatSession {
  switch (event.kind) {
    case "stop":
      return active.phase === "stopping" ? s : withTurn(s, { ...active, phase: "stopping" });
    case "restore":
      if (active.localId !== event.localId || active.phase !== "stopping") return s;
      return withTurn(
        s,
        active.turnId === null ? { ...active, phase: "starting", turnId: null } : { ...active, phase: "active", turnId: active.turnId }
      );
    case "settle":
      return event.turnId && active.turnId !== event.turnId ? s : withTurn(s, null);
  }
}

function hasGateBinding(session: ChatSession, binding: NonNullable<ChatSession["gate"]>): boolean {
  const current = session.gate;
  return (
    current?.execution_id === binding.execution_id &&
    current.step_id === binding.step_id &&
    current.project_id === binding.project_id
  );
}

function gate(session: ChatSession, event: GateEvent): ChatSession {
  switch (event.kind) {
    case "attach":
      if (!event.refresh && hasGateBinding(session, event.gate)) return session;
      return { ...session, gate: event.gate };
    case "detach":
      return session.gate ? { ...session, gate: null, gateStatus: null, gateSteering: null } : session;
    case "gateStatus":
      return isSameGateChatStatus(session.gateStatus, event.status) ? session : { ...session, gateStatus: event.status };
    case "steer":
      return {
        ...session,
        gateSteering: { softHintBaseline: null, resetAt: null, ...session.gateSteering, ...event.patch }
      };
  }
}

function matches(message: ChatMessage, event: RequestEvent): message is Extract<ChatMessage, { kind: RequestEvent["kind"] }> {
  if (message.kind !== event.kind) return false;
  if (event.requestId !== undefined) return message.requestId === event.requestId;
  return (message.kind === "user_question" || Boolean(message.requestId)) && (message.status ?? "pending") === "pending";
}

function answer(session: ChatSession, event: RequestEvent): ChatSession {
  const messages = [...session.messages];
  let changed = false;
  for (const [index, row] of session.messages.entries()) {
    if (!matches(row, event)) continue;
    if (row.status !== event.status || event.answers) {
      messages[index] = { ...row, status: event.status, ...(event.answers ? { answers: event.answers } : {}) };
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

function emptyPhase<K extends "idle" | "closed">(kind: K) {
  return { kind, backend: null, turn: null, compacting: false, summary: null } as const;
}
function lifecyclePhase(p: SessionPhase, e: Lifecycle): SessionPhase {
  if (e.lifecycle === "closed") return emptyPhase("closed");
  const base = clearsCompaction(e.lifecycle) ? { ...p, compacting: false, summary: null } : p;
  if (e.lifecycle === "error") return { ...base, kind: "error", error: e.lifecycleError, command: undefined };
  // Gate sends may be acknowledged without ever getting a provider turn id.
  if (e.lifecycle === "idle" && p.turn?.phase === "starting") return { ...base, kind: "idle", turn: null, command: undefined };
  return runtimePhase(base, e.lifecycle);
}
function changePhase(session: ChatSession, e: Lifecycle): ChatSession {
  const p = phaseOf(session);
  if (
    phaseActivity(p) === e.lifecycle &&
    (p.kind !== "error" || p.error === e.lifecycleError) &&
    !(clearsCompaction(e.lifecycle) && p.compacting)
  )
    return session;
  const keep = e.lifecycle === "streaming" || e.lifecycle === "closing";
  return { ...session, phase: lifecyclePhase(p, e), streamingAssistant: keep ? (session.streamingAssistant ?? null) : null };
}
function activity(session: ChatSession, event: ActivityEvent): ChatSession {
  const p = phaseOf(session);
  switch (event.kind) {
    case "phase":
      return changePhase(session, event.phase);
    case "stream":
      return phaseActivity(p) === "sending" ? changePhase(session, { lifecycle: "streaming", lifecycleError: null }) : session;
    case "compaction":
      return p.kind === "closed" || p.compacting === event.active
        ? session
        : { ...session, phase: { ...p, compacting: event.active } };
  }
}
function runtime(s: ChatSession, event: RuntimeEvent): ChatSession {
  const next = reduceRuntime(s, event);
  if (event.kind === "close" || event.kind === "reset")
    return { ...next, phase: emptyPhase(event.kind === "reset" ? "idle" : "closed") };
  if (event.kind !== "backend" || s === next) return next;
  const p = phaseOf(s);
  const base = p.kind === "closed" ? emptyPhase("idle") : p;
  const ownership = { backend: event.id, turn: null, routed: undefined, steering: undefined, command: undefined, delivery: undefined };
  if (base.kind === "error" || base.kind === "replaying") return { ...next, phase: { ...base, ...ownership } };
  return { ...next, phase: runtimePhase({ ...base, ...ownership }, base.kind === "unbound" ? base.activity : base.kind) };
}

function transition(session: ChatSession, event: Exclude<SessionEvent, PhaseEvent | ReplayEvent | HistoryEvent | SubmissionEvent | StagingEvent>): ChatSession {
  switch (event.domain) {
    case "metadata":
      return reduceMetadata(session, event);
    case "runtime":
      return runtime(session, event);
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

function unavailable(s: ChatSession, permissions: boolean) {
  const next = answer(s, { kind: "user_question", status: "unavailable" });
  return permissions ? answer(next, { kind: "permission_request", status: "unavailable" }) : next;
}
function withReplayPhase(previous: ChatSession, next: ChatSession) {
  if (previous === next) return previous;
  const phase = replayPhase(next);
  return next.phase === phase ? next : { ...next, phase };
}

export function normalizeSessionChange(previous: ChatSession, next: ChatSession): ChatSession {
  if (previous === next) return previous;

  next = withReplayPhase(previous, next);
  const activityStatus = localChatActivityStatus(next);
  if (previous.messages === next.messages) return { ...next, activityStatus };
  return {
    ...next,
    activityStatus,
    messageCount: next.messages.length,
    liveAssistantMessages: reconcileLiveAssistantMessages(previous, next.messages)
  };
}

export function reduceSession(session: ChatSession, event: SessionEvent): ChatSession {
  if (event.domain === "history") return withReplayPhase(session, reduceHistory(session, event));
  if (event.domain === "replay") return withReplayPhase(session, reconcileStaging(session, installReplay(session, event)));
  if (event.domain === "staging") return normalizeSessionChange(session, reduceStaging(session, event));
  if (event.domain === "submission") return normalizeSessionChange(session, reduceSubmission(session, event));
  return normalizeSessionChange(
    session,
    event.domain === "session" ? reducePhase(session, event, unavailable) : transition(session, event)
  );
}

function transcript(session: ChatSession, event: Extract<SessionEvent, { domain: "transcript" }>) {
  if (event.kind === "message") return appendMessage(session, event.message);
  const next = stream(session, event);
  return next === session ? session : changePhase(next, { lifecycle: "streaming", lifecycleError: null });
}

export function settleChild(session: ChatSession, turnId: string | null) {
  const inactive = reduceMetadata(session, { domain: "metadata", kind: "child", active: false, turnId });
  const answered = answer(inactive, { kind: "user_question", status: "unavailable" });
  const settled = answer(answered, { kind: "permission_request", status: "unavailable" });
  return normalizeSessionChange(session, settled);
}
