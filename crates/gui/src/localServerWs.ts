/**
 * Authenticated loopback WebSocket manager and event dispatcher for
 * `vtb-daemon`'s `local-server`.
 */

import { getLocalServerConnection } from "./localServerClient";

export type WsTopic = "chat" | "realtime" | "workflow_host";

export interface WsEventEnvelope {
  topic: string;
  payload: unknown;
}

type UnlistenFn = () => void;
type EventEnvelope<T = unknown> = { event: string; id: number; payload: T };
type EventListener = (event: EventEnvelope) => void;

const INITIAL_RECONNECT_MS = 250;
const MAX_RECONNECT_MS = 2000;

let activeSocket: WebSocket | null = null;
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
let reconnectDelayMs = INITIAL_RECONNECT_MS;
let wsEpoch = 0;
let wsStarted = false;
let wsChatSubscribed = false;
const chatReadyWaiters = new Set<() => void>();

function resolveChatReadyWaiters(): void {
  wsChatSubscribed = true;
  for (const resolve of Array.from(chatReadyWaiters)) {
    resolve();
  }
  chatReadyWaiters.clear();
}

export function waitForLocalServerChatReady(timeoutMs = 2000): Promise<void> {
  if (wsChatSubscribed) return Promise.resolve();
  ensureLocalServerWebSocket();
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      chatReadyWaiters.delete(onReady);
      resolve();
    }, timeoutMs);
    const onReady = () => {
      clearTimeout(timer);
      resolve();
    };
    chatReadyWaiters.add(onReady);
  });
}

function isWsStarted(): boolean {
  return wsStarted;
}

const topicListeners = new Map<string, Set<EventListener>>();

export function clearWsListenersForTests(): void {
  stopLocalServerWebSocket();
  topicListeners.clear();
  reconnectDelayMs = INITIAL_RECONNECT_MS;
  wsEpoch = 0;
}

export function emitLocalServerEvent(key: string, payload: unknown): void {
  const listeners = topicListeners.get(key);
  if (!listeners) return;
  for (const listener of Array.from(listeners)) {
    listener({ event: key, id: 0, payload });
  }
}

const CHAT_EVENT_KIND_ALIASES: Record<string, string> = {
  init: "session_init", title: "session_title", usage: "session_usage",
  end: "session_end", error: "session_error", warning: "session_warning",
};

const REALTIME_EVENT_KEYS: Record<string, string> = {
  "workflow-changed-event": "realtime:workflow_changed",
  "step-changed-event": "realtime:step_changed",
  "section-changed-event": "realtime:section_changed",
  "notification-changed-event": "realtime:notification_changed",
  "session-log-created-event": "realtime:session_log_created",
  "session-log-updated-event": "realtime:session_log_updated",
  "task-changed-event": "realtime:task_changed",
  "task-relations-changed-event": "realtime:task_relations_changed",
  "artifact-changed-event": "realtime:artifact_changed",
  "step-execution-changed-event": "realtime:step_execution_changed",
  "task-run-changed-event": "realtime:task_run_changed",
  "step-transition-changed-event": "realtime:step_transition_changed",
  "workflow-transition-changed-event": "realtime:workflow_transition_changed",
  "task-step-changed-event": "realtime:task_step_changed",
  "task-run-step-changed-event": "realtime:task_run_step_changed",
  "daemon-changed-event": "realtime:daemon_changed",
  "daemon-metrics-event": "realtime:daemon_metrics",
  "permission-request-event": "chat:permission_request",
};

function dispatchChatEvent(raw: unknown): void {
  if (!raw || typeof raw !== "object") return;
  const record = raw as Record<string, unknown>;
  const { kind, data } = record;
  if (kind === "local_chat" && data && typeof data === "object") {
    const inner = data as Record<string, unknown>;
    if (typeof inner.event_kind === "string") {
      const mapped = CHAT_EVENT_KIND_ALIASES[inner.event_kind] ?? inner.event_kind;
      emitLocalServerEvent(`chat:${mapped}`, inner.data);
    }
  } else if (kind === "permission_request" || kind === "permission_dismissed") {
    emitLocalServerEvent(`chat:${kind}`, data);
  }
  emitLocalServerEvent("chat:*", record);
}

function emitProjectedRealtimeEvent(record: Record<string, unknown>): void {
  const projected = record.event as Record<string, unknown> | undefined;
  const eventName = projected?.event_name;
  const body = projected?.body;
  if (typeof eventName !== "string" || typeof body !== "string") return;
  const key = REALTIME_EVENT_KEYS[eventName];
  if (!key) return;
  try {
    emitLocalServerEvent(key, JSON.parse(body));
  } catch {
    return;
  }
}

function dispatchRealtimeEvent(raw: unknown): void {
  if (!raw || typeof raw !== "object") return;
  const record = raw as Record<string, unknown>;
  const kind = record.kind;

  if (kind === "projected") {
    emitProjectedRealtimeEvent(record);
  } else if (kind === "state_changed") {
    emitLocalServerEvent("realtime:state_changed", record);
    emitLocalServerEvent("websocket-state-changed", record.state);
  } else if (kind === "resync_required") {
    emitLocalServerEvent("realtime:resync_required", record);
  }
  emitLocalServerEvent("realtime:*", record);
}

const DIRECT_TOPIC_EVENTS: Record<string, string> = {
  chat_catalog_entry_changed: "chat-catalog-entry-changed",
  chat_catalog_changed: "chat-catalog-changed",
  review_thread_changed: "review-thread-changed",
  review_thread_catalog_recovered: "review-thread-catalog-recovered",
  review_thread_catalog_recovery_needed:
    "review-thread-catalog-recovery-needed",
  review_story_progress: "review-story-progress",
  comparison_score: "comparison-score",
  branch_review_changed: "branch-review-changed",
  workflow_host: "workflow-host",
};

export function dispatchWsEventPayload(event: WsEventEnvelope): void {
  const directKey = DIRECT_TOPIC_EVENTS[event.topic];
  if (directKey) {
    emitLocalServerEvent(directKey, event.payload);
    return;
  }
  if (event.topic === "realtime") {
    dispatchRealtimeEvent(event.payload);
    return;
  }
  if (event.topic === "chat") {
    dispatchChatEvent(event.payload);
    return;
  }
  emitLocalServerEvent(event.topic, event.payload);
}

export function subscribeLocalServerEvent(
  key: string,
  listener: EventListener,
): Promise<UnlistenFn> {
  ensureLocalServerWebSocket();
  let listeners = topicListeners.get(key);
  if (!listeners) {
    listeners = new Set();
    topicListeners.set(key, listeners);
  }
  listeners.add(listener);
  return Promise.resolve(() => {
    const current = topicListeners.get(key);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) {
      topicListeners.delete(key);
    }
  });
}

function scheduleReconnect(): void {
  if (!wsStarted || reconnectTimer !== null) return;
  const delay = reconnectDelayMs;
  reconnectDelayMs = Math.min(reconnectDelayMs * 2, MAX_RECONNECT_MS);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    void connectWebSocket();
  }, delay);
}

function emitReconnecting(reason: string): void {
  emitLocalServerEvent("daemon-connection-state-event", {
    kind: "reconnecting",
    attempt: 1,
    reason,
  });
}

function handleSocketFrame(
  socket: WebSocket,
  frame: Record<string, unknown>,
  onAuthError: () => void,
): void {
  if (frame.type === "auth_ok") {
    reconnectDelayMs = INITIAL_RECONNECT_MS;
    wsEpoch += 1;
    emitLocalServerEvent("daemon-connection-state-event", {
      kind: "connected",
      epoch: wsEpoch,
    });
    for (const topic of ["chat", "realtime", "workflow_host"] as WsTopic[]) {
      socket.send(JSON.stringify({ type: "subscribe", topic }));
    }
    return;
  }
  if (frame.type === "subscribed" && frame.topic === "chat") {
    resolveChatReadyWaiters();
    return;
  }
  if (frame.type === "auth_error") {
    onAuthError();
    socket.close();
    return;
  }
  if (frame.type === "event") {
    const event = frame.event as WsEventEnvelope | undefined;
    if (event && typeof event.topic === "string") {
      dispatchWsEventPayload(event);
    }
  }
}

async function fetchWsCredentials(): Promise<{
  wsUrl: string;
  bearerToken: string;
}> {
  const conn = await getLocalServerConnection(true);
  return { wsUrl: conn.wsUrl, bearerToken: conn.bearerToken };
}

async function connectWebSocket(): Promise<void> {
  if (!wsStarted || activeSocket || typeof globalThis.WebSocket !== "function") {
    return;
  }

  let creds: { wsUrl: string; bearerToken: string };
  try {
    creds = await fetchWsCredentials();
  } catch (error) {
    emitReconnecting(error instanceof Error ? error.message : String(error));
    scheduleReconnect();
    return;
  }

  if (!isWsStarted()) return;

  const { wsUrl, bearerToken } = creds;

  const socket = new globalThis.WebSocket(wsUrl);
  activeSocket = socket;
  socket.onopen = () => {
    socket.send(JSON.stringify({ type: "auth", token: bearerToken }));
  };
  socket.onmessage = (msg) => {
    if (typeof msg.data !== "string") return;
    try {
      const frame = JSON.parse(msg.data) as Record<string, unknown>;
      handleSocketFrame(socket, frame, () => {
        void getLocalServerConnection(true).catch(() => undefined);
      });
    } catch {
      return;
    }
  };
  socket.onerror = () => {
    socket.close();
  };
  socket.onclose = () => {
    if (activeSocket === socket) activeSocket = null;
    wsChatSubscribed = false;
    if (wsStarted) {
      emitReconnecting("Local server WebSocket disconnected");
      scheduleReconnect();
    }
  };
}

export function ensureLocalServerWebSocket(): void {
  if (wsStarted) return;
  wsStarted = true;
  void connectWebSocket();
}

export function stopLocalServerWebSocket(): void {
  wsStarted = false;
  wsChatSubscribed = false;
  resolveChatReadyWaiters();
  wsChatSubscribed = false;
  if (reconnectTimer !== null) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  if (activeSocket) {
    activeSocket.close();
    activeSocket = null;
  }
}

export interface LocalServerEventHandle<T> {
  listen: (cb: (event: EventEnvelope<T>) => void) => Promise<UnlistenFn>;
}

export function makeLocalServerEvent<T>(key: string): LocalServerEventHandle<T> {
  return {
    listen(cb) {
      return subscribeLocalServerEvent(key, cb as EventListener);
    },
  };
}
