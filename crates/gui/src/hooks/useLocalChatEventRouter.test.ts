import { optionalPhase } from "../chat/chatSession";
import { commands } from "../bindings";
import { lookupChat } from "../stores/chatStore";
import { beforeEach, expect, it, vi, afterEach } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
import { useChatStore } from "../stores/chatStore";
import * as route from "./useLocalChatEventRouter";

const root = { backend_session_id: "backend", harness: "codex", turn_id: "turn", is_root: true } as const;
const text = { ...root, text: "answer", is_partial: true, parent_tool_use_id: null };
const end = {
  ...root,
  result: "answer",
  is_error: false,
  num_turns: 1,
  cost_usd: 0,
  duration_ms: 10,
  context_tokens: 40,
  context_window: 100
};
const store = useChatStore.getState;
let id: string;
beforeEach(() => {
  store().reset();
  id = store().openSession("Chat");
  store().setSessionHarness(id, "codex");
  store().setBackendSessionId(id, "backend");
  store().setSessionLifecycle(id, "streaming");
  store().beginActiveTurn(id);
  expect(route.routeLocalChatTurnStartedEvent(root)).toBe(true);
});
afterEach(() => {
  vi.restoreAllMocks();
});
it("routes only the active root turn and rejects late streaming deltas", () => {
  expect(route.routeLocalChatTextEvent({ ...text, turn_id: "old" })).toBe(false);
  expect(route.routeLocalChatSessionEndEvent({ ...end, turn_id: "old" })).toBe(false);
  expect(route.routeLocalChatTextEvent(text)).toBe(true);
  expect(lookupChat(id)?.streamingAssistant).toMatchObject({ text: "answer" });
  expect(route.routeLocalChatSessionEndEvent(end)).toBe(true);
  expect(route.routeLocalChatTextEvent(text)).toBe(false);
  expect(lookupChat(id)).toMatchObject({ phase: { kind: "idle", turn: null }, streamingAssistant: null });
});
it("routes scoped tools and approvals to a child without settling the parent", () => {
  const child = { ...root, is_root: false, thread_id: "child" };
  const tool = { ...child, tool_name: "Read", tool_id: "read", input: "{}", parent_tool_use_id: "parent" };
  expect(route.routeLocalChatToolCallEvent(tool)).toBe(true);
  expect(
    route.routePermissionRequestEvent({
      ...child,
      session_id: "backend",
      request_id: "approval",
      tool_name: "Read",
      tool_use_id: "read",
      input: {},
      message: null
    })
  ).toBe(true);
  expect(route.routeLocalChatToolResultEvent({ ...tool, is_error: false, result: "done" })).toBe(true);
  expect(route.routeLocalChatSessionEndEvent({ ...end, ...child })).toBe(true);
  expect(lookupChat(id)?.messages).toEqual([]);
  expect(optionalPhase(lookupChat(id))?.turn?.turnId).toBe("turn");
  const nested = Object.values(store().sessions).find((s) => s.providerChild);
  expect(nested?.messages.map((m) => m.kind)).toEqual(expect.arrayContaining(["tool_call", "permission_request", "tool_result"]));
});
it("routes session metadata and compaction independently of transcript content", () => {
  expect(route.routeLocalChatSessionInitEvent({ ...root, model: "gpt-test", tools: [], provider_resume_id: "thread" })).toBe(true);
  expect(route.routeLocalChatSessionUsageEvent({ ...end, model: "gpt-test", thread_total_tokens: 120 })).toBe(true);
  expect(route.routeLocalChatCompactionEvent({ ...root, state: "completed", trigger: "manual", pre_tokens: 40 })).toBe(true);
  expect(lookupChat(id)).toMatchObject({ phase: { summary: { trigger: "manual", preTokens: 40 } }, providerResumeId: "thread", threadTotalTokens: 120 });
});
it("only detaches a failed backend on a matching error", () => {
  const error = { ...root, error: "failed" };
  expect(route.routeLocalChatSessionErrorEvent({ ...error, backend_session_id: "unknown" })).toBe(false);
  expect(route.routeLocalChatSessionErrorEvent({ ...error, turn_id: "old" })).toBe(false);
  expect(route.routeLocalChatSessionErrorEvent(error)).toBe(true);
  expect(lookupChat(id)).toMatchObject({ phase: { kind: "error", backend: null } });
});
it("shares registrations and releases a listener resolving after both owners unmount", async () => {
  const stop = vi.fn();
  const listener = vi.mocked(listen).mockImplementation((name) => Promise.resolve(name === "local-chat-text-event" ? stop : () => {}));
  const a = renderHook(route.useLocalChatEventRouter);
  const b = renderHook(route.useLocalChatEventRouter);
  expect(listener.mock.calls.filter(([name]) => name === "local-chat-text-event")).toHaveLength(1);
  a.unmount();
  expect(stop).not.toHaveBeenCalled();
  b.unmount();
  await waitFor(() => {
    expect(stop).toHaveBeenCalledTimes(1);
  });
});
it("unwinds a partially registered bridge after a listener fails", async () => {
  const stop = vi.fn();
  const report = vi.spyOn(console, "error").mockImplementation(() => {});
  vi.mocked(listen).mockImplementation((name) =>
    name === "local-chat-session-init-event"
      ? Promise.reject(new Error("offline"))
      : Promise.resolve(name === "local-chat-text-event" ? stop : () => {})
  );
  const hook = renderHook(route.useLocalChatEventRouter);
  await waitFor(() => {
    expect(report).toHaveBeenCalledWith("Could not subscribe to local chat", expect.any(Error));
  });
  hook.unmount();
  expect(stop).toHaveBeenCalledTimes(1);
});

it("registers a fresh listener while a failed owner is still mounted", async () => {
  const report = vi.spyOn(console, "error").mockImplementation(() => {});
  const stop = vi.fn();
  const listener = vi
    .mocked(listen)
    .mockReset()
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValue(() => {});
  const old = renderHook(route.useLocalChatEventRouter);
  await waitFor(() => {
    expect(report).toHaveBeenCalled();
  });
  listener.mockImplementation((name) => Promise.resolve(name === "local-chat-text-event" ? stop : () => {}));
  const next = renderHook(route.useLocalChatEventRouter);
  old.unmount();
  const shared = renderHook(route.useLocalChatEventRouter);
  next.unmount();
  expect(stop).not.toHaveBeenCalled();
  shared.unmount();
  await waitFor(() => {
    expect(stop).toHaveBeenCalledTimes(1);
  });
  expect(listener.mock.calls.filter(([name]) => name === "local-chat-text-event")).toHaveLength(2);
});

const permission = {
  ...root,
  session_id: "backend",
  request_id: "question",
  tool_name: "AskUserQuestion",
  tool_use_id: "ask",
  message: null,
  input: { questions: [{ question: "Which branch?", multiSelect: false }] }
};
it("preserves raw question data and settles pending questions with the turn in a single publication", () => {
  const questions = [
    { header: "Branch", question: "Which branch?", options: [{ label: "Main", description: "Default branch" }], multi_select: false }
  ];
  expect(route.routePermissionRequestEvent({ ...permission, questions })).toBe(true);
  expect(lookupChat(id)?.messages[0]).toMatchObject({
    kind: "user_question",
    status: "pending",
    questions,
    originalQuestions: permission.input.questions,
    toolUseId: "ask"
  });
  const updates = vi.fn();
  const unsubscribe = useChatStore.subscribe(updates);
  try {
    expect(route.routeLocalChatSessionEndEvent(end)).toBe(true);
    expect(route.routeLocalChatSessionEndEvent(end)).toBe(false);
    expect(updates).toHaveBeenCalledTimes(1);
    expect(lookupChat(id)?.messages[0]).toMatchObject({ status: "unavailable" });
    expect(lookupChat(id)?.phase).toMatchObject({ kind: "idle", turn: null });
  } finally {
    unsubscribe();
  }
});
it("keeps a malformed question visible with its parse error", () => {
  route.routePermissionRequestEvent({ ...permission, input_error: "Invalid options" });
  expect(lookupChat(id)?.messages[0]).toMatchObject({ kind: "user_question", questions: [], inputError: "Invalid options" });
});
it("drops approvals from another connection even if the backend id matches", () => {
  const scope = { connection_id: "other", project_id: "project" };
  expect(route.routePermissionRequestEvent({ ...permission, scope, tool_name: "Read" })).toBe(false);
  expect(lookupChat(id)?.messages).toEqual([]);
});
it("preserves file edits, omits unavailable diffs and rejects edits for stale turns", () => {
  const event = {
    ...root,
    tool_id: "patch",
    status: "completed",
    parent_tool_use_id: "tool",
    changes: [
      { path: "a", kind: "add", diff: "+a" },
      { path: "b", kind: "delete", diff: null }
    ]
  };
  expect(route.routeLocalChatFileChangeEvent({ ...event, turn_id: "old" })).toBe(false);
  expect(route.routeLocalChatFileChangeEvent(event)).toBe(true);
  expect(lookupChat(id)?.messages).toMatchObject([
    {
      kind: "file_edit",
      parentToolUseId: "tool",
      toolId: "patch",
      changes: [
        { path: "a", kind: "add", diff: "+a" },
        { path: "b", kind: "delete" }
      ]
    }
  ]);
});
it("reserves the queue while steering changes into a follow-up turn", async () => {
  const send = vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({ status: "ok", data: null });
  store().enqueueQueuedMessage(id, "queued");
  vi.spyOn(commands, "steerLocalChatTurn").mockImplementation(() => {
    route.routeLocalChatSessionEndEvent(end);
    expect(send).not.toHaveBeenCalled();
    return Promise.resolve({ status: "ok", data: "next" });
  });
  await route.steerLocalChatTurn(id, "backend", "turn", "redirect");
  expect(optionalPhase(lookupChat(id))?.turn?.turnId).toBe("next");
  expect(send).not.toHaveBeenCalled();
  route.routeLocalChatSessionEndEvent({ ...end, turn_id: "next" });
  expect(send).toHaveBeenCalledTimes(1);
});
it("releases the queue after steering fails during turn completion", async () => {
  const send = vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({ status: "ok", data: null });
  store().enqueueQueuedMessage(id, "queued");
  vi.spyOn(commands, "steerLocalChatTurn").mockImplementation(() => {
    route.routeLocalChatSessionEndEvent(end);
    return Promise.reject(new Error("offline"));
  });
  await expect(route.steerLocalChatTurn(id, "backend", "turn", "redirect")).rejects.toThrow("offline");
  expect(send).toHaveBeenCalledTimes(1);
  expect(lookupChat(id)?.phase?.steering).toBeUndefined();
});
it("does not let a stale steering acknowledgement bind to a reused backend", async () => {
  vi.spyOn(commands, "steerLocalChatTurn").mockImplementation(() => {
    route.routeLocalChatSessionEndEvent(end);
    store().setBackendSessionId(id, null);
    store().setBackendSessionId(id, "backend");
    return Promise.resolve({ status: "ok", data: "late" });
  });
  await route.steerLocalChatTurn(id, "backend", "turn", "redirect");
  expect(optionalPhase(lookupChat(id))?.turn).toBeNull();
  expect(route.routeLocalChatTextEvent({ ...text, turn_id: "late" })).toBe(false);
});

it("retains a newer turn when steering settles after its start event", async () => {
  vi.spyOn(commands, "steerLocalChatTurn").mockImplementation(() => {
    route.routeLocalChatSessionEndEvent(end);
    route.routeLocalChatTurnStartedEvent({ ...root, turn_id: "newer" });
    return Promise.resolve({ status: "ok", data: "follow-up" });
  });
  await route.steerLocalChatTurn(id, "backend", "turn", "redirect");
  expect(optionalPhase(lookupChat(id))?.turn?.turnId).toBe("newer");
  expect(route.routeLocalChatSessionEndEvent({ ...end, turn_id: "follow-up" })).toBe(false);
  expect(route.routeLocalChatTextEvent({ ...text, turn_id: "newer" })).toBe(true);
});

it("rejects a second steering request without releasing the first one", async () => {
  const steer = vi.spyOn(commands, "steerLocalChatTurn").mockResolvedValue({ status: "ok", data: "turn" });
  const first = route.steerLocalChatTurn(id, "backend", "turn", "one");
  const duplicate = route.steerLocalChatTurn(id, "backend", "turn", "two");
  await expect(duplicate).rejects.toThrow("pending");
  await expect(first).resolves.toBe("turn");
  expect(steer).toHaveBeenCalledTimes(1);
  expect(lookupChat(id)?.phase?.steering).toBeUndefined();
});

it("forgets routing on reset even when a new chat reuses the backend id", () => {
  store().reset();
  const next = store().openSession("Replacement");
  store().setBackendSessionId(next, "backend");
  expect(route.routeLocalChatTextEvent(text)).toBe(false);
  expect(route.routeLocalChatSessionEndEvent(end)).toBe(false);
  expect(lookupChat(next)?.messages).toEqual([]);
  expect(route.routeLocalChatTurnStartedEvent(root)).toBe(true);
  expect(route.routeLocalChatTextEvent(text)).toBe(true);
  expect(lookupChat(next)?.streamingAssistant?.text).toBe("answer");
});
