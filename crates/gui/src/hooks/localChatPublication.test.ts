import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { materializeLiveAssistantMessages } from "../chat/liveAssistantMessages";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { useLocalChatEventRouter } from "./useLocalChatEventRouter";

const handlers = vi.hoisted(
  () => new Map<string, (event: { payload: unknown }) => void>()
);

vi.mock("../localServerClient", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../localServerClient")>()),
  makeLocalServerEvent: (name: string) => ({
    listen: (handler: (event: { payload: unknown }) => void) => {
      handlers.set(name, handler);
      return Promise.resolve(() => { handlers.delete(name); });
    },
  }),
}));

const EVENT_KEYS: Record<string, string> = {
  "turn-started": "chat:turn_started",
  "text": "chat:text",
  "tool-call": "chat:tool_call",
  "tool-result": "chat:tool_result",
  "session-end": "chat:session_end",
  "session-error": "chat:session_error",
  "session-init": "chat:session_init",
  "session-usage": "chat:session_usage",
  "session-warning": "chat:session_warning",
  "session-title": "chat:session_title",
  "steering-input": "chat:steering_input",
  "file-change": "chat:file_change",
  "compaction": "chat:compaction",
  "background-work": "chat:background_work",
  "background-roster": "chat:background_roster",
  "annotation": "chat:annotation",
};

const emit = (name: string, payload: unknown) => {
  const key = EVENT_KEYS[name] ?? `chat:${name.replace(/-/g, "_")}`;
  handlers.get(key)?.({ payload });
};

const sessionOf = (id: string): ChatSession => {
  const s = Object.entries(useChatStore.getState().sessions).find(([k]) => k === id)?.[1];
  if (!s) throw new Error(`Missing session ${id}`);
  return s;
};

const scope = {
  backend_session_id: "backend",
  harness: "codex",
  turn_id: "turn",
  is_root: true,
  thread_id: "thread",
};

async function mountRouter(label: string) {
  const store = useChatStore.getState();
  const id = store.openSession(label);
  store.setBackendSessionId(id, "backend");
  store.beginActiveTurn(id);
  const root = renderHook(useLocalChatEventRouter);
  await act(async () => { await Promise.resolve(); });
  vi.useFakeTimers();
  act(() => { emit("turn-started", scope); });
  return { id, root, store };
}

afterEach(() => {
  useChatStore.getState().reset();
  vi.useRealTimers();
});

it("flushes subscription callbacks before tools, cancellation, terminal events, and teardown", async () => {
  const { id, root, store } = await mountRouter("Publication");
  const text = (value: string, item_id = "a") => {
    emit("text", { ...scope, item_id, parent_tool_use_id: null, text: value, is_partial: true });
  };

  act(() => { text("x"); text("x"); });
  expect(sessionOf(id).messages).toEqual([]);

  act(() => { emit("tool-call", { ...scope, tool_id: "tool", tool_name: "Bash", input: "{}", parent_tool_use_id: null }); });
  expect(sessionOf(id).messages).toMatchObject([{ text: "xx", itemId: "a" }, { toolId: "tool" }]);

  act(() => { text("b", "b"); text("a"); store.markActiveTurnStopping(id); });
  expect(materializeLiveAssistantMessages(sessionOf(id)).messages).toMatchObject([
    { text: "xxa" },
    { toolId: "tool" },
    { text: "b" },
  ]);

  act(() => { text("last", "b"); store.interruptStreamingAssistant(id, "turn"); });
  expect(sessionOf(id).messages.at(-1)).toMatchObject({ text: "blast", lifecycle: "interrupted" });

  act(() => { text("late", "a"); });
  act(() => { emit("session-error", { ...scope, error: "failed" }); });
  expect(sessionOf(id).messages.filter((m) => m.kind === "assistant")).toHaveLength(2);

  root.unmount();
  expect(vi.getTimerCount()).toBe(0);
});

it("retires queued text when the backend session is replaced", async () => {
  const { id, root, store } = await mountRouter("Replaced");
  act(() => { emit("text", { ...scope, item_id: "a", text: "retired", is_partial: true, parent_tool_use_id: null }); });
  act(() => { store.setBackendSessionId(id, "replacement"); });
  act(() => { vi.advanceTimersByTime(32); });

  expect(sessionOf(id).messages).toEqual([]);
  root.unmount();
  expect(vi.getTimerCount()).toBe(0);
});
