import { optionalPhase } from "../chat/chatSession";
import { commands } from "../bindings";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { beforeEach, expect, it, vi, afterEach } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { subscribeLocalServerEvent } from "../localServerClient";
vi.mock("../localServerClient", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../localServerClient")>();
  const subscribe = vi.fn();
  return {
    ...actual,
    subscribeLocalServerEvent: subscribe,
    makeLocalServerEvent: (name: string) => ({
      listen: (cb: (event: { event: string; id: number; payload: unknown }) => void) =>
        subscribe(name, cb) as Promise<() => void>,
    }),
  };
});
import { emit } from "@tauri-apps/api/event";
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(), emit: vi.fn().mockResolvedValue(undefined) }));
import * as route from "./useLocalChatEventRouter";

const root = { backend_session_id: "backend", harness: "codex", turn_id: "turn", is_root: true } as const;
const text = { ...root, text: "answer", is_partial: true, parent_tool_use_id: null };
const end = { ...root, result: "answer", is_error: false, num_turns: 1, cost_usd: 0, duration_ms: 10, context_tokens: 40, context_window: 100 };
const permission = { ...root, session_id: "backend", request_id: "question", tool_name: "AskUserQuestion", tool_use_id: "ask", message: null, input: { questions: [{ question: "Which branch?", multiSelect: false }] } };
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
afterEach(() => { vi.restoreAllMocks(); });

it("routes active root turns, metadata, compaction, errors, and forgets state on reset", () => {
  expect(route.routeLocalChatTextEvent({ ...text, turn_id: "old" })).toBe(false);
  expect(route.routeLocalChatSessionEndEvent({ ...end, turn_id: "old" })).toBe(false);
  expect(route.routeLocalChatTextEvent(text)).toBe(true);
  expect(lookupChat(id)?.streamingAssistant).toMatchObject({ text: "answer" });
  expect(route.routeLocalChatSessionInitEvent({ ...root, model: "gpt-test", tools: [], provider_resume_id: "thread" })).toBe(true);
  expect(route.routeLocalChatSessionUsageEvent({ ...end, model: "gpt-test", thread_total_tokens: 120 })).toBe(true);
  expect(route.routeLocalChatCompactionEvent({ ...root, state: "completed", trigger: "manual", pre_tokens: 40 })).toBe(true);
  expect(lookupChat(id)).toMatchObject({ phase: { summary: { trigger: "manual", preTokens: 40 } }, providerResumeId: "thread", threadTotalTokens: 120 });

  expect(route.routeLocalChatSessionErrorEvent({ ...root, error: "x", backend_session_id: "unknown" })).toBe(false);
  expect(route.routeLocalChatSessionErrorEvent({ ...root, error: "x", turn_id: "old" })).toBe(false);
  expect(route.routeLocalChatSessionEndEvent(end)).toBe(true);
  expect(route.routeLocalChatTextEvent(text)).toBe(false);
  expect(lookupChat(id)).toMatchObject({ phase: { kind: "idle", turn: null }, streamingAssistant: null });

  store().beginActiveTurn(id);
  expect(route.routeLocalChatTurnStartedEvent({ ...root, turn_id: "turn-2" })).toBe(true);
  expect(route.routeLocalChatSessionErrorEvent({ ...root, turn_id: "turn-2", error: "failed" })).toBe(true);
  expect(lookupChat(id)).toMatchObject({ phase: { kind: "error", backend: null } });

  store().reset();
  const next = store().openSession("Replacement");
  store().setBackendSessionId(next, "backend");
  expect(route.routeLocalChatTextEvent(text)).toBe(false);
  expect(route.routeLocalChatSessionEndEvent(end)).toBe(false);
  expect(route.routeLocalChatTurnStartedEvent(root)).toBe(true);
  expect(route.routeLocalChatTextEvent(text)).toBe(true);
  expect(lookupChat(next)?.streamingAssistant?.text).toBe("answer");
});

it("routes scoped child tools, file edits, and questions/approvals with scope & atomic settlement", () => {
  const child = { ...root, is_root: false, thread_id: "child" };
  const tool = { ...child, tool_name: "Read", tool_id: "read", input: "{}", parent_tool_use_id: "parent" };
  expect(route.routeLocalChatToolCallEvent(tool)).toBe(true);
  expect(route.routePermissionRequestEvent({ ...child, session_id: "backend", request_id: "approval", tool_name: "Read", tool_use_id: "read", input: {}, message: null })).toBe(true);
  expect(route.routeLocalChatToolResultEvent({ ...tool, is_error: false, result: "done" })).toBe(true);
  expect(route.routeLocalChatSessionEndEvent({ ...end, ...child })).toBe(true);
  expect(lookupChat(id)?.messages).toEqual([]);
  expect(optionalPhase(lookupChat(id))?.turn?.turnId).toBe("turn");
  expect(Object.values(store().sessions).find((s) => s.providerChild)?.messages.map((m) => m.kind)).toEqual(expect.arrayContaining(["tool_call", "permission_request", "tool_result"]));

  const edit = { ...root, tool_id: "patch", status: "completed", parent_tool_use_id: "tool", changes: [{ path: "a", kind: "add", diff: "+a" }, { path: "b", kind: "delete", diff: null }] };
  expect(route.routeLocalChatFileChangeEvent({ ...edit, turn_id: "old" })).toBe(false);
  expect(route.routeLocalChatFileChangeEvent(edit)).toBe(true);
  expect(lookupChat(id)?.messages).toMatchObject([{ kind: "file_edit", parentToolUseId: "tool", toolId: "patch", changes: [{ path: "a", kind: "add", diff: "+a" }, { path: "b", kind: "delete" }] }]);

  expect(route.routePermissionRequestEvent({ ...permission, scope: { connection_id: "other", project_id: "project" }, tool_name: "Read" })).toBe(false);
  const questions = [{ header: "Branch", question: "Which branch?", options: [{ label: "Main", description: "Default branch" }], multi_select: false }];
  expect(route.routePermissionRequestEvent({ ...permission, questions })).toBe(true);
  expect(lookupChat(id)?.messages.at(-1)).toMatchObject({ kind: "user_question", status: "pending", questions, originalQuestions: permission.input.questions, toolUseId: "ask" });
  route.routePermissionRequestEvent({ ...permission, request_id: "q2", input_error: "Invalid options" });
  expect(lookupChat(id)?.messages.at(-1)).toMatchObject({ kind: "user_question", questions: [], inputError: "Invalid options" });

  const updates = vi.fn();
  const unsub = useChatStore.subscribe(updates);
  try {
    expect(route.routeLocalChatSessionEndEvent(end)).toBe(true);
    expect(route.routeLocalChatSessionEndEvent(end)).toBe(false);
    expect(updates).toHaveBeenCalledTimes(1);
    expect(lookupChat(id)?.messages[1]).toMatchObject({ status: "unavailable" });
    expect(lookupChat(id)?.phase).toMatchObject({ kind: "idle", turn: null });
  } finally { unsub(); }
});

it("shares listener registrations, unwinds partial failures, and recovers with a fresh owner", async () => {
  const stop = vi.fn();
  const listener = vi.mocked(subscribeLocalServerEvent).mockImplementation((name) => Promise.resolve(name === "chat:text" ? stop : () => {}));
  const a = renderHook(route.useLocalChatEventRouter);
  const b = renderHook(route.useLocalChatEventRouter);
  await waitFor(() => { expect(emit).toHaveBeenCalledWith("local-chat-owners", [id]); });
  expect(listener.mock.calls.filter(([name]) => name === "chat:text")).toHaveLength(1);
  a.unmount();
  expect(stop).not.toHaveBeenCalled();
  b.unmount();
  await waitFor(() => { expect(stop).toHaveBeenCalledTimes(1); });

  stop.mockClear();
  const report = vi.spyOn(console, "error").mockImplementation(() => {});
  listener.mockImplementation((name) => name === "chat:session_init" ? Promise.reject(new Error("offline")) : Promise.resolve(name === "chat:text" ? stop : () => {}));
  const failed = renderHook(route.useLocalChatEventRouter);
  await waitFor(() => { expect(report).toHaveBeenCalledWith("Could not subscribe to local chat", expect.any(Error)); });
  failed.unmount();
  expect(stop).toHaveBeenCalledTimes(1);

  stop.mockClear();
  listener.mockReset().mockImplementation(() => Promise.resolve(() => {})).mockRejectedValueOnce(new Error("offline"));
  const old = renderHook(route.useLocalChatEventRouter);
  await waitFor(() => { expect(report.mock.calls.filter(([msg]) => msg === "Could not subscribe to local chat")).toHaveLength(2); });
  listener.mockImplementation((name) => Promise.resolve(name === "chat:text" ? stop : () => {}));
  const next = renderHook(route.useLocalChatEventRouter);
  old.unmount();
  const shared = renderHook(route.useLocalChatEventRouter);
  next.unmount();
  expect(stop).not.toHaveBeenCalled();
  shared.unmount();
  await waitFor(() => { expect(stop).toHaveBeenCalledTimes(1); });
  expect(listener.mock.calls.filter(([name]) => name === "chat:text")).toHaveLength(2);
});

it("manages steering queue reservation, failure release, stale/newer turns, and duplicate rejection", async () => {
  const send = vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({ status: "ok", data: true });
  const steer = vi.spyOn(commands, "steerLocalChatTurn");
  const startTurn = () => { store().beginActiveTurn(id); route.routeLocalChatTurnStartedEvent(root); };

  store().enqueueQueuedMessage(id, "queued");
  steer.mockImplementationOnce(() => { route.routeLocalChatSessionEndEvent(end); expect(send).not.toHaveBeenCalled(); return Promise.resolve({ status: "ok", data: "next" }); });
  await route.steerLocalChatTurn(id, "backend", "turn", "redirect");
  expect(optionalPhase(lookupChat(id))?.turn?.turnId).toBe("next");
  expect(send).not.toHaveBeenCalled();
  route.routeLocalChatSessionEndEvent({ ...end, turn_id: "next" });
  expect(send).not.toHaveBeenCalled();

  startTurn();
  store().enqueueQueuedMessage(id, "queued-2");
  steer.mockImplementationOnce(() => { route.routeLocalChatSessionEndEvent(end); return Promise.reject(new Error("offline")); });
  await expect(route.steerLocalChatTurn(id, "backend", "turn", "redirect")).rejects.toThrow("offline");
  expect(send).toHaveBeenCalledTimes(1);
  expect(lookupChat(id)?.phase?.steering).toBeUndefined();

  startTurn();
  steer.mockImplementationOnce(() => { route.routeLocalChatSessionEndEvent(end); store().setBackendSessionId(id, null); store().setBackendSessionId(id, "backend"); return Promise.resolve({ status: "ok", data: "late" }); });
  await route.steerLocalChatTurn(id, "backend", "turn", "redirect");
  expect(optionalPhase(lookupChat(id))?.turn).toBeNull();
  expect(route.routeLocalChatTextEvent({ ...text, turn_id: "late" })).toBe(false);

  startTurn();
  steer.mockImplementationOnce(() => { route.routeLocalChatSessionEndEvent(end); route.routeLocalChatTurnStartedEvent({ ...root, turn_id: "newer" }); return Promise.resolve({ status: "ok", data: "follow-up" }); });
  await route.steerLocalChatTurn(id, "backend", "turn", "redirect");
  expect(optionalPhase(lookupChat(id))?.turn?.turnId).toBe("newer");
  expect(route.routeLocalChatSessionEndEvent({ ...end, turn_id: "follow-up" })).toBe(false);
  expect(route.routeLocalChatTextEvent({ ...text, turn_id: "newer" })).toBe(true);

  steer.mockClear().mockResolvedValue({ status: "ok", data: "newer" });
  const first = route.steerLocalChatTurn(id, "backend", "newer", "one");
  await expect(route.steerLocalChatTurn(id, "backend", "newer", "two")).rejects.toThrow("pending");
  await expect(first).resolves.toBe("newer");
  expect(steer).toHaveBeenCalledTimes(1);
  expect(lookupChat(id)?.phase?.steering).toBeUndefined();
});

it("attaches a hydrated chat to its daemon owner and retires only the answered request", () => {
  store().setBackendSessionId(id, null);
  route.routeChatOwner([id, "backend", false]);
  route.routeChatOwner([id, "competing", false]);
  expect(route.routeLocalChatTurnStartedEvent(root)).toBe(true);
  expect(route.routePermissionRequestEvent(permission)).toBe(true);
  route.retireChatRequest(["competing", "question"]);
  expect(lookupChat(id)?.messages.at(-1)).toMatchObject({ status: "pending" });
  route.retireChatRequest(["backend", "question"]);
  expect(lookupChat(id)?.messages.at(-1)).toMatchObject({ status: "resolved" });
});
