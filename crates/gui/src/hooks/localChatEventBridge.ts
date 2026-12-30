import type { ChatSession, ChatMessage } from "../chat/chatSession";
import type { SessionEvent } from "../chat/sessionReducer";
import type * as Wire from "../bindings";
import * as chat from "../stores/chatStore";
import { phaseOf, type PhaseEvent } from "../chat/sessionPhase";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { backgroundRosterFromEvent, backgroundUpdateFromEvent } from "../chat/backgroundWork";
import { recoveredSpeedTier } from "../utils/localChatSpeedTier";
import { resolveContextWindow } from "../utils/modelContextWindow";

type Scope = { backend_session_id: string; is_root?: boolean; turn_id?: string | null; thread_id?: string | null };
const now = () => new Date().toISOString();
const store = chat.useChatStore.getState;

function owner(backend: string | null) {
  const id = chat.findSessionIdByBackendSessionId(store().sessions, backend);
  return id ? chat.lookupChat(id) : undefined;
}
export function routeChatOwner([id, backend, active]: [string, string, boolean]) {
  const session = chat.lookupChat(id);
  if (!session || phaseOf(session).backend || phaseOf(session).kind === "closed") return;
  // Keep the owner for routing, even when Resolve must continue an idle gate from its draft.
  store().dispatch(id, { domain: "runtime", kind: "backend", id: backend, restoredGateOwner: !!session.gate && !active });
}

export function retireChatRequest([backend, requestId]: [string, string]) {
  const session = owner(backend);
  if (!session) return;
  for (const kind of ["permission_request", "user_question"] as const) {
    store().dispatch(session.id, { domain: "request", kind, requestId, status: "resolved" });
  }
}

function routeToOwner(p: Scope, event: SessionEvent) {
  const s = owner(p.backend_session_id);
  if (!s) return false;
  store().dispatch(s.id, event);
  return true;
}
function acceptsUnscoped(s: ChatSession, p: Scope) {
  const route = phaseOf(s).routed;
  return p.is_root === undefined || (p.is_root && !!route && !route.settled && chat.isLocalChatLifecycleBusy(chat.getLocalChatLifecycle(s)));
}
function accepts(s: ChatSession, p: Scope, final = false) {
  if (!p.turn_id) return acceptsUnscoped(s, p);
  const phase = phaseOf(s), route = phase.routed;
  return !!p.is_root && route?.id === p.turn_id && (!route.settled || (final && phase.kind === "idle"));
}
function dispatchRoot(id: string, event: PhaseEvent, terminal: boolean) {
  const changed = store().dispatch(id, event);
  return !terminal || changed;
}
function deliver(p: Scope, event: PhaseEvent, check: "content" | "final" | "terminal" = "content") {
  const s = owner(p.backend_session_id);
  if (!s) return false;
  if (p.is_root === false) return p.thread_id ? store().dispatch(s.id, { ...event, childThread: p.thread_id }) : false;
  if (check === "terminal" ? !!p.turn_id && !p.is_root : !accepts(s, p, check === "final")) return false;
  return dispatchRoot(s.id, event, check === "terminal");
}
const message = (p: Scope, row: ChatMessage, activate = false, final = false) =>
  deliver(p, { domain: "session", kind: "content", message: row, activate, turnId: p.turn_id ?? null }, final ? "final" : "content");
const parent = (p: Scope & { parent_tool_use_id: string | null }) =>
  p.is_root !== false && p.parent_tool_use_id ? { parentToolUseId: p.parent_tool_use_id } : {};

export const routeLocalChatTurnStartedEvent = (p: Wire.LocalChatTurnStartedEvent) =>
  deliver(p, { domain: "session", kind: "turnStarted", turnId: p.turn_id }, "terminal");

export function routeLocalChatTextEvent(p: Wire.LocalChatTextEvent) {
  const link = parent(p);
  if (!p.item_id && !link.parentToolUseId) {
    return deliver(p, { domain: "session", kind: "text", text: p.text, partial: p.is_partial, turnId: p.turn_id ?? null, timestamp: now() }, p.is_partial ? "content" : "final");
  }
  const lifecycle = p.is_partial ? "streaming" : p.completion_status && p.completion_status !== "completed" ? "interrupted" : "completed";
  return message(p, {
    kind: "assistant", text: p.text, isPartial: p.is_partial, timestamp: now(), ...link,
    ...(p.item_id ? { itemId: p.item_id, lifecycle } : {}),
    ...(p.turn_id ? { turnId: p.turn_id } : {}),
  }, true, !p.is_partial);
}
export const routeLocalChatToolCallEvent = (p: Wire.LocalChatToolCallEvent) =>
  message(p, { kind: "tool_call", toolName: p.tool_name, toolId: p.tool_id, input: p.input, timestamp: now(), ...parent(p), ...(p.summary ? { summary: p.summary } : {}) }, true);
export const routeLocalChatToolResultEvent = (p: Wire.LocalChatToolResultEvent) =>
  message(p, { kind: "tool_result", toolId: p.tool_id, result: p.result, isError: p.is_error, timestamp: now(), ...parent(p) });
export const routeLocalChatFileChangeEvent = (p: Wire.LocalChatFileChangeEvent) =>
  message(p, { kind: "file_edit", toolId: p.tool_id, status: p.status, changes: p.changes.map(({ path, kind, diff }) => (diff === null ? { path, kind } : { path, kind, diff })), timestamp: now(), ...parent(p) });
export const routeLocalChatSessionWarningEvent = (p: Wire.LocalChatSessionWarningEvent) =>
  message(p, { kind: "warning", message: p.warning, timestamp: now() });

function extractQuestions(input: Wire.PermissionRequestEvent["input"]) {
  return input && typeof input === "object" && !Array.isArray(input) && "questions" in input ? (input.questions ?? []) : [];
}
function permissionMessage(p: Wire.PermissionRequestEvent): ChatMessage {
  const common = { timestamp: now(), requestId: p.request_id };
  if (p.tool_name !== "AskUserQuestion") {
    return { ...common, kind: "permission_request", toolName: p.tool_name, message: p.message ?? `${p.tool_name} needs approval`, input: JSON.stringify(p.input, null, 2) };
  }
  const error = p.input_error ?? (p.questions ? undefined : "AskUserQuestion payload could not be parsed");
  return {
    ...common, kind: "user_question", toolUseId: p.tool_use_id, questions: p.questions ?? [],
    originalQuestions: extractQuestions(p.input),
    ...(p.question_presentation ? { presentation: p.question_presentation } : {}),
    ...(error !== undefined ? { inputError: error } : {}),
    status: "pending",
  };
}
export function routePermissionRequestEvent(p: Wire.PermissionRequestEvent) {
  if (!p.session_id || (p.scope && p.scope.connection_id !== getSelectedProjectScope()?.connection_id)) return false;
  const scope = p.is_root === false && !p.thread_id ? { backend_session_id: p.session_id } : { ...p, backend_session_id: p.session_id };
  return message(scope, permissionMessage(p), true);
}
export function routeLocalChatSessionEndEvent(p: Wire.LocalChatSessionEndEvent) {
  const timestamp = now();
  const interrupted = p.completion_status === undefined ? p.is_error : p.completion_status !== "completed";
  const cancelChildren = p.harness === "claude" && ["interrupted", "cancelled"].includes(p.completion_status ?? "");
  return deliver(p, {
    domain: "session", kind: "turnEnded", timestamp, turnId: p.turn_id, itemId: p.item_id ?? null,
    result: p.result, failed: p.is_error, interrupted, cancelChildren,
    summary: { kind: "session_end", timestamp, durationMs: p.duration_ms, costUsd: p.cost_usd, numTurns: p.num_turns, successful: !p.is_error && !interrupted },
  }, "terminal");
}
export const routeLocalChatSessionErrorEvent = (p: Wire.LocalChatSessionErrorEvent) =>
  deliver(p, { domain: "session", kind: "sessionErrored", turnId: p.turn_id ?? null, itemId: p.item_id ?? null, timestamp: now(), error: p.error }, "terminal");
export const routeLocalChatSessionInitEvent = (p: Wire.LocalChatSessionInitEvent) =>
  routeToOwner(p, { domain: "session", kind: "initialized", resume: p.provider_resume_id, model: p.model, tier: recoveredSpeedTier(p.speed_tier_status) });
export function routeLocalChatSessionTitleEvent(p: Wire.LocalChatSessionTitleEvent) {
  const s = owner(p.backend_session_id);
  if (!s || !p.title.trim()) return false;
  store().dispatch(s.id, {
    domain: "runtime", kind: "titleCandidate",
    candidate: { title: p.title, confidence: 1, sufficientSignal: true, userMessageCount: s.titleUserMessageCount ?? 0 },
    options: { replaceGenerated: p.harness === "acp" },
  });
  return true;
}
function isUsageSnapshot(s: ChatSession, p: Wire.LocalChatSessionUsageEvent) {
  if (!p.is_root || p.turn_id) return false;
  const phase = phaseOf(s);
  return p.harness === "acp" || phase.kind === "compacting" || phase.summary?.trigger === "manual";
}
export function routeLocalChatSessionUsageEvent(p: Wire.LocalChatSessionUsageEvent) {
  const s = owner(p.backend_session_id);
  if (!s || (!isUsageSnapshot(s, p) && !accepts(s, p))) return false;
  const acp = p.harness === "acp";
  const max = acp ? p.context_window : resolveContextWindow(p.model, p.context_window);
  if (max && max > 0) {
    store().dispatch(s.id, { domain: "runtime", kind: "usage", usage: { used: p.context_tokens, max }, ...(acp ? {} : { model: p.model, total: p.thread_total_tokens }) });
  }
  return true;
}
export function routeLocalChatCompactionEvent(p: Wire.LocalChatCompactionEvent) {
  const s = owner(p.backend_session_id);
  if (!s || (p.turn_id && !accepts(s, p, true))) return false;
  const summary = p.state === "completed" ? { trigger: p.trigger ?? null, preTokens: p.pre_tokens ?? null } : ["active", "cleared"].includes(p.state) ? null : undefined;
  store().dispatch(s.id, { domain: "session", kind: "compactionChanged", active: p.state === "active", summary });
  return true;
}
export const routeLocalChatSteeringInputEvent = (p: Wire.LocalChatSteeringInputEvent) =>
  routeToOwner(p, { domain: "staging", kind: "steerApplied", row: { kind: "user", text: p.content, timestamp: p.observed_at, inputId: p.input_id, turnId: p.turn_id } });
export const routeLocalChatDeliveredInputEvent = (p: Wire.LocalChatDeliveredInputEvent) =>
  routeToOwner(p, { domain: "staging", kind: "delivered", id: p.request_id, text: p.content, queued: p.queued, timestamp: p.observed_at });
export const routeLocalChatBackgroundWorkEvent = (p: Wire.LocalChatBackgroundWorkEvent) =>
  routeToOwner(p, { domain: "work", kind: "background", update: backgroundUpdateFromEvent(p) });
export const routeLocalChatBackgroundRosterEvent = (p: Wire.LocalChatBackgroundRosterEvent) =>
  routeToOwner(p, { domain: "work", kind: "roster", roster: backgroundRosterFromEvent(p) });
export function routeLocalChatAnnotationEvent(p: Wire.LocalChatAnnotationEvent) {
  if (!chat.lookupChat(p.session_id) || p.annotation.session_id !== p.session_id) return false;
  store().dispatch(p.session_id, { domain: "history", kind: "annotation", annotation: p.annotation });
  return true;
}
