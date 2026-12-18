import type { ChatSession, ChatMessage } from "../chat/chatSession";
import type { SessionEvent } from "../chat/sessionReducer";
import type * as Wire from "../bindings";
import * as chat from "../stores/chatStore";
import { phaseOf, type PhaseEvent } from "../chat/sessionPhase";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { backgroundRosterFromEvent, backgroundUpdateFromEvent } from "../chat/backgroundWork";
import { recoveredSpeedTier } from "../utils/localChatSpeedTier";
import { resolveContextWindow } from "../utils/modelContextWindow";
import { flushNextQueuedMessage } from "./localChatTurnDelivery";

type Scope = { backend_session_id: string; is_root?: boolean; turn_id?: string | null; thread_id?: string | null };
const now = () => new Date().toISOString();
const store = chat.useChatStore.getState;
function routeToOwner(p: Scope, event: SessionEvent) {
  const s = owner(p.backend_session_id);
  if (!s) return false;
  store().dispatch(s.id, event);
  return true;
}
function owner(backend: string | null) {
  const id = chat.findSessionIdByBackendSessionId(store().sessions, backend);
  return id ? chat.lookupChat(id) : undefined;
}
function unscoped(s: ChatSession, p: Scope) {
  const route = phaseOf(s).routed;
  return p.is_root === undefined || (p.is_root && !!route && !route.settled && chat.isLocalChatLifecycleBusy(chat.getLocalChatLifecycle(s)));
}
function accepts(s: ChatSession, p: Scope, final = false) {
  const phase = phaseOf(s),
    route = phase.routed;
  if (!p.turn_id) return unscoped(s, p);
  if (!p.is_root || route?.id !== p.turn_id) return false;
  return !route.settled || (final && phase.kind === "idle");
}
function deliver(p: Scope, event: PhaseEvent, check: "content" | "final" | "terminal" = "content") {
  const s = owner(p.backend_session_id);
  if (!s) return false;
  if (p.is_root === false) {
    if (!p.thread_id) return false;
    return store().dispatch(s.id, { ...event, childThread: p.thread_id });
  }
  if (check === "terminal" ? !!p.turn_id && !p.is_root : !accepts(s, p, check === "final")) return false;
  return dispatchRoot(s.id, event, check === "terminal");
}
function dispatchRoot(id: string, event: PhaseEvent, terminal: boolean) {
  const changed = store().dispatch(id, event);
  if (changed && event.kind === "turnEnded") void flushNextQueuedMessage(id);
  return !terminal || changed;
}
function message(p: Scope, row: ChatMessage, activate = false, final = false) {
  const event = { domain: "session", kind: "content", message: row, activate, turnId: p.turn_id ?? null } as const;
  return deliver(p, event, final ? "final" : "content");
}
function parent(p: Scope & { parent_tool_use_id: string | null }) {
  return p.is_root !== false && p.parent_tool_use_id ? { parentToolUseId: p.parent_tool_use_id } : {};
}
export function routeLocalChatTurnStartedEvent(p: Wire.LocalChatTurnStartedEvent) {
  return deliver(p, { domain: "session", kind: "turnStarted", turnId: p.turn_id }, "terminal");
}
export function routeLocalChatTextEvent(p: Wire.LocalChatTextEvent) {
  const link = parent(p);
  if (!p.item_id && !link.parentToolUseId)
    return deliver(
      p,
      { domain: "session", kind: "text", text: p.text, partial: p.is_partial, turnId: p.turn_id ?? null, timestamp: now() },
      p.is_partial ? "content" : "final"
    );
  return message(
    p,
    {
      kind: "assistant",
      text: p.text,
      isPartial: p.is_partial,
      timestamp: now(),
      ...link,
      ...(p.item_id ? { itemId: p.item_id, lifecycle: completion(p) } : {}),
      ...(p.turn_id ? { turnId: p.turn_id } : {})
    },
    true,
    !p.is_partial
  );
}
function completion(p: Wire.LocalChatTextEvent) {
  if (p.is_partial) return "streaming";
  return p.completion_status && p.completion_status !== "completed" ? "interrupted" : "completed";
}
export function routeLocalChatToolCallEvent(p: Wire.LocalChatToolCallEvent) {
  return message(
    p,
    {
      kind: "tool_call",
      toolName: p.tool_name,
      toolId: p.tool_id,
      input: p.input,
      timestamp: now(),
      ...parent(p),
      ...(p.summary ? { summary: p.summary } : {})
    },
    true
  );
}
export function routeLocalChatToolResultEvent(p: Wire.LocalChatToolResultEvent) {
  return message(p, { kind: "tool_result", toolId: p.tool_id, result: p.result, isError: p.is_error, timestamp: now(), ...parent(p) });
}
export function routeLocalChatFileChangeEvent(p: Wire.LocalChatFileChangeEvent) {
  const changes = p.changes.map(({ path, kind, diff }) => (diff === null ? { path, kind } : { path, kind, diff }));
  return message(p, { kind: "file_edit", toolId: p.tool_id, status: p.status, changes, timestamp: now(), ...parent(p) });
}
export function routeLocalChatSessionWarningEvent(p: Wire.LocalChatSessionWarningEvent) {
  return message(p, { kind: "warning", message: p.warning, timestamp: now() });
}
function questions(input: Wire.PermissionRequestEvent["input"]) {
  return input && typeof input === "object" && !Array.isArray(input) && "questions" in input ? (input.questions ?? []) : [];
}
function request(p: Wire.PermissionRequestEvent): ChatMessage {
  const common = { timestamp: now(), requestId: p.request_id };
  if (p.tool_name !== "AskUserQuestion")
    return {
      ...common,
      kind: "permission_request",
      toolName: p.tool_name,
      message: p.message ?? p.tool_name + " needs approval",
      input: JSON.stringify(p.input, null, 2)
    };
  const error = p.input_error ?? (p.questions ? undefined : "AskUserQuestion payload could not be parsed");
  return {
    ...common,
    kind: "user_question",
    toolUseId: p.tool_use_id,
    questions: p.questions ?? [],
    originalQuestions: questions(p.input),
    ...(p.question_presentation ? { presentation: p.question_presentation } : {}),
    ...(error !== undefined ? { inputError: error } : {}),
    status: "pending"
  };
}
export function routePermissionRequestEvent(p: Wire.PermissionRequestEvent) {
  if (!p.session_id || (p.scope && p.scope.connection_id !== getSelectedProjectScope()?.connection_id)) return false;
  const scope =
    p.is_root === false && !p.thread_id ? { backend_session_id: p.session_id } : { ...p, backend_session_id: p.session_id };
  return message(scope, request(p), true);
}
export function routeLocalChatSessionEndEvent(p: Wire.LocalChatSessionEndEvent) {
  const timestamp = now();
  const interrupted = p.completion_status === undefined ? p.is_error : p.completion_status !== "completed";
  const cancelChildren = p.harness === "claude" && ["interrupted", "cancelled"].includes(p.completion_status ?? "");
  return deliver(
    p,
    {
      domain: "session",
      kind: "turnEnded",
      timestamp,
      turnId: p.turn_id,
      itemId: p.item_id ?? null,
      result: p.result,
      failed: p.is_error,
      interrupted,
      cancelChildren,
      summary: {
        kind: "session_end",
        timestamp,
        durationMs: p.duration_ms,
        costUsd: p.cost_usd,
        numTurns: p.num_turns,
        successful: !p.is_error && !interrupted
      }
    },
    "terminal"
  );
}
export function routeLocalChatSessionErrorEvent(p: Wire.LocalChatSessionErrorEvent) {
  const target = { turnId: p.turn_id ?? null, itemId: p.item_id ?? null, timestamp: now() };
  return deliver(p, { domain: "session", kind: "sessionErrored", ...target, error: p.error }, "terminal");
}
export function routeLocalChatSessionInitEvent(p: Wire.LocalChatSessionInitEvent) {
  return routeToOwner(p, {
    domain: "session",
    kind: "initialized",
    resume: p.provider_resume_id,
    model: p.model,
    tier: recoveredSpeedTier(p.speed_tier_status)
  });
}
export function routeLocalChatSessionTitleEvent(p: Wire.LocalChatSessionTitleEvent) {
  const s = owner(p.backend_session_id);
  if (!s || !p.title.trim()) return false;
  store().dispatch(s.id, {
    domain: "runtime",
    kind: "titleCandidate",
    candidate: { title: p.title, confidence: 1, sufficientSignal: true, userMessageCount: s.titleUserMessageCount ?? 0 },
    options: { replaceGenerated: p.harness === "acp" }
  });
  return true;
}
function snapshot(s: ChatSession, p: Wire.LocalChatSessionUsageEvent) {
  if (!p.is_root || p.turn_id) return false;
  const phase = phaseOf(s);
  return p.harness === "acp" || phase.kind === "compacting" || phase.summary?.trigger === "manual";
}
export function routeLocalChatSessionUsageEvent(p: Wire.LocalChatSessionUsageEvent) {
  const s = owner(p.backend_session_id);
  if (!s || (!snapshot(s, p) && !accepts(s, p))) return false;
  const acp = p.harness === "acp";
  const max = acp ? p.context_window : resolveContextWindow(p.model, p.context_window);
  if (max && max > 0)
    store().dispatch(s.id, {
      domain: "runtime",
      kind: "usage",
      usage: { used: p.context_tokens, max },
      ...(acp ? {} : { model: p.model, total: p.thread_total_tokens })
    });
  return true;
}
export function routeLocalChatCompactionEvent(p: Wire.LocalChatCompactionEvent) {
  const s = owner(p.backend_session_id);
  if (!s || (p.turn_id && !accepts(s, p, true))) return false;
  const summary =
    p.state === "completed"
      ? { trigger: p.trigger ?? null, preTokens: p.pre_tokens ?? null }
      : ["active", "cleared"].includes(p.state)
        ? null
        : undefined;
  store().dispatch(s.id, { domain: "session", kind: "compactionChanged", active: p.state === "active", summary });
  return true;
}
export function routeLocalChatSteeringInputEvent(p: Wire.LocalChatSteeringInputEvent) {
  return routeToOwner(p, {
    domain: "transcript",
    kind: "message",
    message: { kind: "user", text: p.content, timestamp: p.observed_at, inputId: p.input_id, turnId: p.turn_id }
  });
}
export function routeLocalChatBackgroundWorkEvent(p: Wire.LocalChatBackgroundWorkEvent) {
  return routeToOwner(p, { domain: "work", kind: "background", update: backgroundUpdateFromEvent(p) });
}
export function routeLocalChatBackgroundRosterEvent(p: Wire.LocalChatBackgroundRosterEvent) {
  return routeToOwner(p, { domain: "work", kind: "roster", roster: backgroundRosterFromEvent(p) });
}
export function routeLocalChatAnnotationEvent(p: Wire.LocalChatAnnotationEvent) {
  if (!chat.lookupChat(p.session_id) || p.annotation.session_id !== p.session_id) return false;
  store().dispatch(p.session_id, { domain: "history", kind: "annotation", annotation: p.annotation });
  return true;
}
