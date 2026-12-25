import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, it, vi } from "vitest";
import type { LocalChatSessionIndexEntry } from "../bindings";
import type { ChatSession } from "../stores/chatStore";

const io = vi.hoisted(() => ({
  catalog: null as LocalChatSessionIndexEntry | null,
  queue: null as LocalChatSessionIndexEntry | null,
  locked: false,
  send: vi.fn(),
}));

vi.mock("../bindings", () => ({
  events: {},
  commands: {
    sendLocalChatMessage: io.send,
    createLocalChatSession: io.send,
    loadLocalChatSessionIndex: () =>
      Promise.resolve(
        io.locked
          ? { status: "error", error: { message: "Index locked" } }
          : { status: "ok", data: io.catalog ? [structuredClone(io.catalog)] : [] }
      ),
    loadLocalChatQueues: () =>
      Promise.resolve({ status: "ok", data: io.queue ? [structuredClone(io.queue)] : [] }),
    saveLocalChatQueue: (_id: string, entry: LocalChatSessionIndexEntry | null) => {
      io.queue = structuredClone(entry);
      return Promise.resolve({ status: "ok", data: null });
    },
    saveLocalChatSessionIndex: (input: { sessions: LocalChatSessionIndexEntry[] }) => {
      io.catalog = structuredClone(input.sessions.at(0) ?? null);
      return Promise.resolve({ status: "ok", data: null });
    },
  },
}));

async function boot() {
  vi.resetModules();
  const storage = await import("../query/localChatPersistence");
  const { useChatStore } = await import("../stores/chatStore");
  const { flushNextQueuedMessage } = await import("../hooks/localChatTurnDelivery");
  const router = await import("../hooks/useLocalChatEventRouter");
  useChatStore.setState(await storage.hydrateLocalChatSessionIndex());
  return { storage, useChatStore, flushNextQueuedMessage, router };
}

type App = Awaited<ReturnType<typeof boot>>;
const id = "acp-property-chat";
const backend = "acp-property-backend";
const baseSession: ChatSession = {
  id,
  label: "ACP property chat",
  harness: "acp",
  status: "open",
  lifecycle: "idle",
  backendSessionId: backend,
  providerResumeId: "provider-thread",
  providerId: "local:acp:property",
  projectPath: "/test/project",
  messages: [],
  hasUserMessage: true,
  queuePaused: false,
};

const sessionOf = (app: App): ChatSession | undefined =>
  Object.entries(app.useChatStore.getState().sessions).find(([k]) => k === id)?.[1];
const sentTexts = (from: number) =>
  (io.send.mock.calls.slice(from) as unknown[][]).map((c) => c.at(1));
const catalogSnapshot = (): LocalChatSessionIndexEntry | null => io.catalog;

function runTerminalTurn(
  app: App,
  action: "session-error" | "completed" | "stopped" | "turn-error",
  turn: string
) {
  const store = app.useChatStore.getState();
  store.setBackendSessionId(id, backend);
  store.beginActiveTurn(id);
  app.router.routeLocalChatTurnStartedEvent({ backend_session_id: backend, harness: "acp", is_root: true, turn_id: turn });
  if (action === "session-error") {
    app.router.routeLocalChatSessionErrorEvent({ backend_session_id: backend, harness: "acp", is_root: true, turn_id: turn, error: "Provider disconnected" });
    return;
  }
  if (action === "stopped") store.markActiveTurnStopping(id);
  app.router.routeLocalChatSessionEndEvent({
    backend_session_id: backend, harness: "acp", is_root: true, turn_id: turn,
    duration_ms: 0, cost_usd: 0, num_turns: 1, result: "", is_error: action !== "completed",
    context_tokens: 0, context_window: 0,
    completion_status: action === "completed" ? "completed" : action === "stopped" ? "interrupted" : "failed",
  });
}

async function applyRemoteDelete(app: App, current: ChatSession) {
  await app.storage.persistLocalChatSession(current);
  if (io.locked) {
    io.locked = false;
    await app.storage.hydrateLocalChatSessionIndex();
    await app.storage.persistLocalChatSession(current);
  }
  await app.storage.retryCatalogSave();
  await vi.waitFor(() => { expect(app.storage.applyRemoteLocalChatSession(id, null)).toBeNull(); });
  io.catalog = null;
  app.useChatStore.setState({ sessions: {} });
}

const ACTIONS = [
  "enqueue", "enqueue", "enqueue-other", "completed", "stopped", "turn-error",
  "session-error", "resume", "command-error", "reject", "discard", "clear",
  "remote-delete", "remote-update", "restart", "restart-locked",
] as const;
type Action = (typeof ACTIONS)[number];

interface ModelState { app: App; queue: string[]; paused: boolean; deleted: boolean }

async function stepDelete(state: ModelState, action: "discard" | "clear" | "remote-delete", current: ChatSession) {
  state.queue = [];
  state.paused = false;
  if (action === "discard") state.app.useChatStore.getState().clearQueuedMessages(id);
  else if (action === "clear") { state.app.useChatStore.getState().clearMessages(id); state.deleted = true; }
  else { await applyRemoteDelete(state.app, current); state.deleted = true; }
}

async function stepResume(state: ModelState, action: "resume" | "command-error" | "reject", before: number) {
  if (!state.queue.length) return;
  const store = state.app.useChatStore.getState();
  store.setBackendSessionId(id, backend);
  store.setSessionLifecycle(id, "idle");
  if (action === "command-error") io.send.mockResolvedValueOnce({ status: "error", error: { SendFailed: "Rejected" } });
  if (action === "reject") io.send.mockRejectedValueOnce(new Error("Disconnected"));
  const head = state.queue.at(0);
  const results = await Promise.all([state.app.flushNextQueuedMessage(id, true), state.app.flushNextQueuedMessage(id, true)]);
  expect(sentTexts(before)).toEqual([head]);
  expect(results).toEqual([action === "resume", false]);
  if (action === "resume") state.queue.shift();
  state.paused = action !== "resume";
}

function stepTerminal(state: ModelState, action: "session-error" | "completed" | "stopped" | "turn-error", index: number, before: number) {
  runTerminalTurn(state.app, action, `turn-${String(index)}`);
  // Automatic queue draining on turn completion is owned by Rust
  // TurnDeliveryCoordinator; React no longer drains on turnEnded.
  expect(sentTexts(before)).toEqual([]);
  if (action !== "completed") {
    state.paused = state.queue.length > 0;
  }
}

async function stepAction(state: ModelState, action: Action, index: number) {
  const before = io.send.mock.calls.length;
  if (action === "restart" || action === "restart-locked") {
    io.locked = action === "restart-locked";
    state.app = await boot();
    state.paused = state.queue.length > 0;
    return;
  }
  const current = sessionOf(state.app);
  if (state.deleted || !current) return;
  const handlers: Record<Exclude<Action, "restart" | "restart-locked">, () => Promise<void> | void> = {
    enqueue: () => { state.queue.push("duplicate"); state.app.useChatStore.getState().enqueueQueuedMessage(id, "duplicate"); },
    "enqueue-other": () => { state.queue.push("other"); state.app.useChatStore.getState().enqueueQueuedMessage(id, "other"); },
    discard: () => stepDelete(state, "discard", current),
    clear: () => stepDelete(state, "clear", current),
    "remote-delete": () => stepDelete(state, "remote-delete", current),
    "remote-update": () => {
      const snap = catalogSnapshot();
      if (snap) state.app.storage.applyRemoteLocalChatSession(id, { ...snap, title: "Remote title" });
    },
    resume: () => stepResume(state, "resume", before),
    "command-error": () => stepResume(state, "command-error", before),
    reject: () => stepResume(state, "reject", before),
    completed: () => { stepTerminal(state, "completed", index, before); },
    stopped: () => { stepTerminal(state, "stopped", index, before); },
    "turn-error": () => { stepTerminal(state, "turn-error", index, before); },
    "session-error": () => { stepTerminal(state, "session-error", index, before); },
  };
  await handlers[action]();
}

it("matches a FIFO recovery model across delivery, deletion and app restart", () =>
  hegel.testAsync(
    async (tc) => {
      const actions = tc.draw(gs.arrays(gs.sampledFrom([...ACTIONS]), { minSize: 2, maxSize: 22 }));
      localStorage.clear();
      io.catalog = io.queue = null;
      io.locked = false;
      io.send.mockReset().mockResolvedValue({ status: "ok", data: null });
      const app = await boot();
      app.useChatStore.setState({ sessions: { [id]: baseSession } });
      await app.storage.persistLocalChatSession(baseSession);

      const state: ModelState = { app, queue: [], paused: false, deleted: false };
      for (const [index, action] of actions.entries()) {
        await stepAction(state, action, index);
        await vi.waitFor(() => { expect(io.queue?.queuedMessages ?? []).toEqual(state.queue); });
        const actual = sessionOf(state.app);
        expect(actual?.queuedMessages ?? []).toEqual(state.queue);
        expect(Boolean(actual?.queuePaused)).toBe(state.paused);
        if (state.deleted) expect(io.queue).toBeNull();
      }
    },
    { testCases: 35 }
  ), 30_000);

it("never consumes a replacement with the same text after an in-flight acknowledgement", () =>
  hegel.testAsync(
    async (tc) => {
      const text = tc.draw(gs.sampledFrom(["same", "重複", "🚀"]));
      localStorage.clear();
      io.queue = io.catalog = null;
      io.locked = false;
      io.send.mockReset();
      let acknowledge!: (value: unknown) => void;
      io.send.mockReturnValueOnce(new Promise((r) => { acknowledge = r; }));
      const app = await boot();
      app.useChatStore.setState({ sessions: { [id]: baseSession } });
      const store = app.useChatStore.getState();
      store.enqueueQueuedMessage(id, text);
      const inFlight = app.flushNextQueuedMessage(id, true);
      const overlapping = app.flushNextQueuedMessage(id, true);
      expect(io.send).toHaveBeenCalledTimes(1);
      store.clearQueuedMessages(id);
      store.enqueueQueuedMessage(id, text);
      acknowledge({ status: "ok", data: null });
      expect(await Promise.all([inFlight, overlapping])).toEqual([true, false]);
      expect(sessionOf(app)?.queuedMessages).toEqual([text]);
      await vi.waitFor(() => { expect(io.queue?.queuedMessages).toEqual([text]); });
    },
    { testCases: 12 }
  ), 15_000);

it.each(["clear", "discard"] as const)("%s removes a replacement queued after resuming from a locked restart", async (actionToTest) => {
  localStorage.clear();
  io.catalog = io.queue = null;
  io.locked = false;
  io.send.mockReset().mockResolvedValue({ status: "ok", data: null });
  const app = await boot();
  app.useChatStore.setState({ sessions: { [id]: baseSession } });
  await app.storage.persistLocalChatSession(baseSession);

  const state: ModelState = { app, queue: [], paused: false, deleted: false };
  const actions = ["enqueue", "restart-locked", "resume", "enqueue", actionToTest] as const;
  for (const [index, action] of actions.entries()) {
    await stepAction(state, action, index);
    await vi.waitFor(() => {
      expect(io.queue?.queuedMessages ?? [], action).toEqual(state.queue);
    });
    expect(sessionOf(state.app)?.queuedMessages ?? [], action).toEqual(state.queue);
    expect(Boolean(sessionOf(state.app)?.queuePaused), action).toBe(state.paused);
  }
  expect(io.queue).toBeNull();
});
