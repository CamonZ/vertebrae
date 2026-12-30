import { phaseOf, phaseActivity, runtimePhase } from "./chatSession";
export { phaseOf } from "./chatSession";
import type { ChatSession, ActiveChatTurn, ChatCompactionSummary, ChatMessage, SessionPhase } from "./chatSession";
import { reduceRuntime } from "./sessionRuntime";
import { reduceMetadata } from "./sessionMetadata";
import { finishAssistant, stream } from "./liveAssistantMessages";
import { appendMessage } from "./chatMessagePolicy";
import { holdSubmissions, isUndelivered, markInTranscript, submissionsOf } from "./submissions";
import { stagedMessages } from "./stagingState";
import { endSteering } from "./stagedSteering";

type Reply = { localId: string; backend: string };
type Terminal = { turnId: string | null; itemId: string | null; timestamp: string };
type End = Terminal & {
  kind: "turnEnded";
  result: string;
  failed: boolean;
  interrupted: boolean;
  cancelChildren: boolean;
  summary: Extract<ChatMessage, { kind: "session_end" }>;
};
export type PhaseEvent = { domain: "session"; childThread?: string } & (
  | { kind: "initialized"; resume: string | null; model: string; tier: string | null | undefined }
  | { kind: "turnStarted"; turnId: string }
  | End
  | (Terminal & { kind: "sessionErrored"; error: string })
  | { kind: "sessionClosed"; closed: boolean; interrupt: boolean; timestamp: string }
  | { kind: "closing" }
  | { kind: "compactionChanged"; manual?: boolean; active: boolean; summary: ChatCompactionSummary | null | undefined }
  | (Reply & { kind: "sendStarted"; mode: "sending" | "starting" | "resuming"; text: string | null; timestamp: string; echo: boolean; submission?: string | undefined })
  | (Reply & { kind: "sendAccepted"; streaming: boolean })
  | (Reply & { kind: "sendFailed"; error: string; detach: boolean; launch: boolean; timestamp: string })
  | { kind: "steeringStarted"; request: object; turnId: string; backend: string }
  | { kind: "steeringSettled"; request: object; turnId: string | null }
  | { kind: "queueDelivery"; request: object }
  | { kind: "queueSettled"; request: object; revision: number | undefined; content: string; delivered: boolean }
  | { kind: "queued"; text: string; timestamp: string }
  | { kind: "content"; message: ChatMessage; turnId: string | null; activate: boolean }
  | { kind: "text"; text: string; partial: boolean; turnId: string | null; timestamp: string }
);

/** The session that ends with the chat, even if the chat gave up on it after an error. */
export function sessionToEnd(s: ChatSession) {
  const phase = phaseOf(s);
  return phase.backend ?? (phase.kind === "error" ? phase.left : null) ?? null;
}

function change(s: ChatSession, phase: SessionPhase): ChatSession {
  return { ...s, phase };
}
/** Whether a message sent now waits behind a turn. */
export function isRunning(s: ChatSession) {
  const phase = phaseOf(s);
  return ["starting", "resuming", "sending", "streaming"].includes(phaseActivity(phase)) || !!phase.turn || !!phase.steering;
}
/** The message that opens the next turn. It is drawn in the transcript at once; the others are staged. */
export function openingSubmission(s: ChatSession) {
  if (isRunning(s) || stagedMessages(s).length) return undefined;
  const next = submissionsOf(s).find(isUndelivered);
  return next?.inTranscript ? undefined : next;
}
function canSend(p: SessionPhase) {
  return ["idle", "error", "closed", "replaying"].includes(p.kind);
}
function begin(s: ChatSession, p: SessionPhase, e: Extract<PhaseEvent, { kind: "sendStarted" }>) {
  if (!canSend(p) || p.steering || p.turn) return s;
  if (e.mode === "sending" && p.backend !== e.backend) return s;
  const turn: ActiveChatTurn | null = e.text !== null ? { phase: "starting", localId: e.localId, turnId: null } : null;
  const next = reduceRuntime(s, { domain: "runtime", kind: "backend", id: e.backend });
  const phase = runtimePhase({
    turn,
    backend: e.backend,
    compacting: false,
    summary: null,
    delivery: p.delivery,
    command: e.localId
  }, e.mode);
  const started = { ...next, phase, providerChildrenStopped: false, streamingAssistant: null };
  delete started.restoredGateOwner;
  if (!e.echo || !e.text) return started;
  const echoed = appendMessage(started, { kind: "user", text: e.text, timestamp: e.timestamp });
  return e.submission ? markInTranscript(echoed, e.submission) : echoed;
}

function reply(s: ChatSession, p: SessionPhase, e: Extract<PhaseEvent, { kind: "sendAccepted" | "sendFailed" }>) {
  if (p.command !== e.localId || p.backend !== e.backend || p.kind === "closing") return s;
  if (e.kind === "sendAccepted") {
    const turn = e.streaming ? p.turn : null;
    return change(s, runtimePhase({ ...p, turn, command: undefined }, e.streaming ? "streaming" : "idle"));
  }
  const next = e.launch ? appendMessage(s, { kind: "error", message: e.error, timestamp: e.timestamp }) : s;
  return change(
    { ...next, streamingAssistant: null },
    {
      kind: "error",
      error: e.error,
      turn: null,
      backend: e.detach ? null : p.backend,
      compacting: false,
      summary: null,
      delivery: p.delivery
    }
  );
}

function startedKind(p: SessionPhase) {
  const kind = phaseActivity(p);
  return kind === "closing" || kind === "starting" || kind === "resuming" ? kind : "streaming";
}
function started(s: ChatSession, p: SessionPhase, turnId: string) {
  if (!turnId || p.kind === "closed") return s;
  if (s.providerChild) return child(s, true, turnId);
  if (p.routed?.id === turnId) return s;
  const localId = p.turn?.localId ?? turnId;
  const turn: ActiveChatTurn = { localId, turnId, phase: p.turn?.phase === "stopping" ? "stopping" : "active" };
  return change(s, runtimePhase({ ...p, turn, routed: { id: turnId, settled: false } }, startedKind(p)));
}
function child(s: ChatSession, active: boolean, turnId: string | null) {
  return s.providerChild ? reduceMetadata(s, { domain: "metadata", kind: "child", active, turnId }) : s;
}
function matches(p: SessionPhase, id: string | null) {
  if (!id) return false;
  if (p.turn) return p.turn.turnId === id;
  return p.routed?.id === id && !p.routed.settled;
}
function finish(s: ChatSession, e: End) {
  const target = { turnId: e.turnId, itemId: e.itemId, timestamp: e.timestamp };
  if (e.interrupted) return finishAssistant(s, { ...target, kind: "interrupt" });
  const done = finishAssistant(s, { ...target, kind: "complete", text: e.result || null });
  return finishAssistant(done, { kind: "clear", commit: true, timestamp: e.timestamp });
}

type Unavailable = (s: ChatSession, permissions: boolean) => ChatSession;
function end(s: ChatSession, p: SessionPhase, e: End, unavailable: Unavailable) {
  if (s.providerChild) return finish(unavailable(child(s, false, e.turnId), false), e);
  if (!matches(p, e.turnId) || !e.turnId) return s;
  const stopping = p.turn?.phase === "stopping";
  const closing = p.kind === "closing";
  const done = finish(unavailable(s, e.cancelChildren), e);
  const next = done.discussion
    ? done
    : appendMessage(done, { ...e.summary, successful: !!e.summary.successful && !(closing && stopping) });
  const base = {
    backend: p.backend,
    turn: null,
    compacting: false,
    summary: p.summary,
    routed: { id: e.turnId, settled: true },
    steering: p.steering,
    delivery: p.delivery
  };
  return change(settleQueue(endSteering(next, e.turnId), stopping, e.failed), terminalPhase(base, closing, stopping, e));
}
function terminalPhase(base: Omit<SessionPhase, "kind">, closing: boolean, stopping: boolean, e: End): SessionPhase {
  if (closing) return { ...base, kind: "closing" };
  if (!stopping && (e.failed || e.interrupted))
    return { ...base, kind: "error", error: e.result || "Local chat session ended with an error", summary: null };
  return { ...base, kind: "idle" };
}
function settleQueue(s: ChatSession, stopping: boolean, failed: boolean) {
  if (s.harness === "acp" && (stopping || failed)) return reduceRuntime(s, { domain: "runtime", kind: "pause", paused: true });
  return stopping ? reduceRuntime(s, { domain: "runtime", kind: "discard" }) : s;
}
function fail(s: ChatSession, p: SessionPhase, e: Extract<PhaseEvent, { kind: "sessionErrored" }>, unavailable: Unavailable) {
  if (!s.providerChild && e.turnId && !matches(p, e.turnId)) return s;
  const next = unavailable(child(s, false, e.turnId), false);
  const interrupted = finishAssistant(next, { kind: "interrupt", turnId: e.turnId, itemId: e.itemId, timestamp: e.timestamp });
  const row = appendMessage(interrupted, { kind: "error", message: e.error, timestamp: e.timestamp });
  if (s.providerChild) return row;
  const detached = reduceRuntime(row, { domain: "runtime", kind: "backend", id: null });
  return change(settleQueue(detached, true, true), {
    kind: "error",
    error: e.error,
    turn: null,
    backend: null,
    left: sessionToEnd(s),
    compacting: false,
    summary: null,
    delivery: p.delivery
  });
}
function initialized(s: ChatSession, e: Extract<PhaseEvent, { kind: "initialized" }>) {
  let next = e.resume ? reduceRuntime(s, { domain: "runtime", kind: "resumeId", id: e.resume }) : s;
  if (e.model) next = reduceRuntime(next, { domain: "runtime", kind: "model", model: e.model });
  return s.selectedSpeedTier == null && e.tier !== undefined
    ? reduceRuntime(next, { domain: "runtime", kind: "preference", key: "selectedSpeedTier", value: e.tier })
    : next;
}
function close(s: ChatSession, e: Extract<PhaseEvent, { kind: "sessionClosed" }>, unavailable: Unavailable) {
  const finished = finishAssistant(
    s,
    e.interrupt
      ? { kind: "interrupt", turnId: null, itemId: null, timestamp: e.timestamp }
      : { kind: "clear", commit: true, timestamp: e.timestamp }
  );
  const next = reduceRuntime(unavailable(finished, true), { domain: "runtime", kind: "close" });
  const held = e.closed ? holdSubmissions(next, "The chat was closed before this message was sent.") : next;
  return change(held, { kind: e.closed ? "closed" : "idle", turn: null, backend: null, compacting: false, summary: null });
}
function followUp(p: SessionPhase, id: string, original: string) {
  return p.kind === "idle" && p.routed?.id === original && id !== original;
}
function steer(s: ChatSession, p: SessionPhase, e: Extract<PhaseEvent, { kind: "steeringStarted" | "steeringSettled" }>) {
  if (p.kind === "closed") return s;
  if (e.kind === "steeringStarted") {
    if (p.steering || p.backend !== e.backend || !matches(p, e.turnId)) return s;
    return change(s, { ...p, steering: { request: e.request, id: e.turnId } });
  }
  if (p.steering?.request !== e.request) return s;
  const released = { ...p, steering: undefined };
  if (e.turnId && followUp(p, e.turnId, p.steering.id)) return started(s, released, e.turnId);
  return change(s, released);
}

export function reducePhase(s: ChatSession, e: PhaseEvent, unavailable: Unavailable): ChatSession {
  const p = phaseOf(s);

  if (e.kind === "queueSettled") return settleDelivery(s, p, e);
  if (e.kind === "sendStarted") return begin(s, p, e);
  if (e.kind === "sendAccepted" || e.kind === "sendFailed") return reply(s, p, e);
  if (e.kind === "turnStarted") return started(s, p, e.turnId);
  if (e.kind === "turnEnded") return end(s, p, e, unavailable);
  if (e.kind === "sessionErrored") return fail(s, p, e, unavailable);
  if (e.kind === "sessionClosed") return close(s, e, unavailable);
  return live(s, p, e);
}
type Live = Exclude<
  PhaseEvent,
  {
    kind:
      | "queueSettled"
      | "sendStarted"
      | "sendAccepted"
      | "sendFailed"
      | "turnStarted"
      | "turnEnded"
      | "sessionErrored"
      | "sessionClosed";
  }
>;
function text(s: ChatSession, p: SessionPhase, e: Extract<PhaseEvent, { kind: "text" }>) {
  // A child chat has no session of its own, so its owner decides what still arrives.
  if (p.kind === "closed" && !s.providerChild) return s;
  return receiveText(child(s, true, e.turnId), e);
}
function live(s: ChatSession, p: SessionPhase, e: Live): ChatSession {
  if (e.kind === "content") return content(s, e);
  if (e.kind === "text") return text(s, p, e);
  if (e.kind === "queued") {
    const next = reduceRuntime(s, { domain: "runtime", kind: "enqueue", content: e.text });
    return appendMessage(next, { kind: "user", text: e.text, timestamp: e.timestamp });
  }
  switch (e.kind) {
    case "initialized":
      return initialized(s, e);
    case "closing":
      return change(s, { ...p, kind: "closing", compacting: false, summary: null, command: undefined });
    case "compactionChanged":
      return compaction(s, p, e);
    case "steeringStarted":
    case "steeringSettled":
      return steer(s, p, e);
    case "queueDelivery":
      return change(s, { ...p, delivery: e.request });
  }
}
function content(s: ChatSession, e: Extract<Live, { kind: "content" }>) {
  return appendMessage(e.activate ? child(s, true, e.turnId) : s, e.message);
}
function receiveText(s: ChatSession, e: Extract<Live, { kind: "text" }>) {
  if (!e.partial) return finishAssistant(s, { kind: "final", text: e.text, timestamp: e.timestamp });
  const next = stream(s, { ...e, itemId: null });
  const phase = phaseOf(s);
  return change(next, runtimePhase(phase, startedKind(phase)));
}

function compaction(s: ChatSession, p: SessionPhase, e: Extract<PhaseEvent, { kind: "compactionChanged" }>) {
  if (p.kind === "closed") return s;
  const summary = e.summary === undefined ? p.summary : e.summary;
  if (e.manual) return change(s, { ...p, kind: e.active ? "compacting" : "idle", compacting: e.active, summary });
  return change(s, { ...p, compacting: e.active, summary });
}

export function replayPhase(s: ChatSession): SessionPhase {
  const p = phaseOf(s);
  if (p.kind !== "idle" && p.kind !== "replaying") return p;
  if (s.providerReplay?.kind === "loading_initial") return { ...p, kind: "replaying", generation: s.providerReplay.generation };
  return p.kind === "replaying" ? { ...p, kind: "idle" } : p;
}
function settleDelivery(s: ChatSession, p: SessionPhase, e: Extract<PhaseEvent, { kind: "queueSettled" }>) {
  if (p.delivery !== e.request) return s;
  const released = change(s, { ...p, delivery: undefined });
  if (s.queueRevision !== e.revision || s.queuedMessages?.[0] !== e.content) return released;
  const next = e.delivered ? reduceRuntime(released, { domain: "runtime", kind: "shift" }) : released;
  return reduceRuntime(next, { domain: "runtime", kind: "pause", paused: !e.delivered });
}
