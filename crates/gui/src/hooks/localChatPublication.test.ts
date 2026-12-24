import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { materializeLiveAssistantMessages } from "../chat/liveAssistantMessages";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { useLocalChatEventRouter } from "./useLocalChatEventRouter";

const handlers = vi.hoisted(
  () => new Map<string, (event: { payload: unknown }) => void>()
);

vi.mock("@tauri-apps/api/event", () => ({
  emit: vi.fn().mockResolvedValue(undefined),
  listen: vi.fn((name: string, handler: (event: { payload: unknown }) => void) => {
    handlers.set(name, handler);
    return Promise.resolve(() => { handlers.delete(name); });
  }),
}));

const emit = (name: string, payload: unknown) => {
  handlers.get(`local-chat-${name}-event`)?.({ payload });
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
