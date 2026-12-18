import { phaseOf, optionalPhase } from "../chat/chatSession";
import { flushNextQueuedMessage } from "./localChatTurnDelivery";
import { act, renderHook } from "@testing-library/react";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { commands } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import * as selection from "../stores/projectSelection";
import { lookupChat } from "../stores/chatStore";
import { doRegenerateSessionTitle, inferSessionTitleInBackground } from "./localChatTitles";
import { useLocalChat, dispatchCodexChatCommand, useOpenChat } from "./useLocalChat";

const store = useChatStore.getState;
const ok = { status: "ok", data: null } as const;
let id: string;
beforeEach(() => {
  store().reset();
  id = store().openSession("Test", "/repo");
  store().setSessionHarness(id, "claude");
  store().setBackendSessionId(id, "backend");
  store().setSessionLifecycle(id, "idle");
});
afterEach(() => {
  vi.restoreAllMocks();
});
it("starts a session with the trimmed prompt and recovers from launch failure", async () => {
  store().setBackendSessionId(id, null);
  const create = vi
    .spyOn(commands, "createLocalChatSession")
    .mockResolvedValue({ status: "error", error: { StartFailed: "unavailable" } });
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => {
    await result.current.startSession("  hello  ");
  });
  expect(create).toHaveBeenCalledWith(expect.objectContaining({ initial_prompt: "hello" }));
  expect(result.current.session).toMatchObject({ phase: { kind: "error", backend: null, turn: null } });
});
it("sends selected settings and queues subsequent input until the turn ends", async () => {
  const send = vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue(ok);
  store().setSessionSelectedModel(id, "model");
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => {
    await result.current.sendMessage("one");
    await result.current.sendMessage("two");
  });
  expect(send).toHaveBeenCalledExactlyOnceWith("backend", "one", expect.objectContaining({ model_id: "model" }));
  expect(result.current.session?.queuedMessages).toHaveLength(1);
});
it("does not resurrect a turn settled before its send reply", async () => {
  vi.spyOn(commands, "sendLocalChatMessage").mockImplementation(() => {
    store().settleActiveTurn(id);
    store().setSessionLifecycle(id, "idle");
    return Promise.resolve(ok);
  });
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => {
    await result.current.sendMessage("hello");
  });
  expect(result.current.session).toMatchObject({ phase: { kind: "idle", turn: null, backend: "backend" } });
});
it("detaches a missing backend so the next prompt can resume", async () => {
  vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({ status: "error", error: { SessionNotFound: "gone" } });
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => {
    await result.current.sendMessage("hello");
  });
  expect(result.current.session).toMatchObject({ phase: { kind: "error", turn: null, backend: null } });
});
it("restores the same turn after an interrupt failure", async () => {
  store().beginActiveTurn(id);
  store().bindActiveTurn(id, "turn");
  const interrupt = vi.spyOn(commands, "interruptLocalChatTurn").mockRejectedValue(new Error("offline"));
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => {
    expect(await result.current.stopActiveTurn()).toBe(false);
  });
  expect(interrupt).toHaveBeenCalledWith("backend", "turn");
  expect(optionalPhase(result.current.session)?.turn?.phase).toBe("active");
});
it("leaves a replacement backend intact after a delayed close", async () => {
  vi.spyOn(commands, "closeLocalChatSession").mockImplementation(() => {
    store().setBackendSessionId(id, "replacement");
    return Promise.resolve(ok);
  });
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => {
    await result.current.closeLocalChatSession();
  });
  expect(optionalPhase(result.current.session)?.backend).toBe("replacement");
});

it("clears a failed Codex compaction backend without sending the slash command", async () => {
  store().setBackendSessionId(id, null);
  store().setSessionHarness(id, "codex");
  store().setBackendSessionId(id, "live");
  const compact = vi
    .spyOn(commands, "compactLocalChatSession")
    .mockResolvedValue({ status: "error", error: { CompactionFailed: "failed" } });
  const send = vi.spyOn(commands, "sendLocalChatMessage");
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => {
    await result.current.sendMessage("/compact");
  });
  expect(compact).toHaveBeenCalledWith("live");
  expect(send).not.toHaveBeenCalled();
  expect(result.current.session).toMatchObject({ phase: { backend: null, kind: "error" } });
});

function current() {
  const session = lookupChat(id);
  if (!session) throw new Error("Missing session");
  return session;
}
function codex() {
  store().setBackendSessionId(id, null);
  store().setSessionHarness(id, "codex");
  store().setBackendSessionId(id, "backend");
}
it.each(["/compact", "/clear"])("blocks %s while a queued message exists", async (command) => {
  codex();
  store().enqueueQueuedMessage(id, "wait");
  const compact = vi.spyOn(commands, "compactLocalChatSession");
  const close = vi.spyOn(commands, "closeLocalChatSession");
  expect(await dispatchCodexChatCommand(id, command)).toBe(true);
  expect(current().queuedMessages).toEqual(["wait"]);
  expect(current().messages.at(-1)).toMatchObject({
    kind: "error",
    message: "Wait until the conversation is idle before using this command."
  });
  expect(compact).not.toHaveBeenCalled();
  expect(close).not.toHaveBeenCalled();
});
it("does not interpret slash commands for other providers", async () => {
  expect(await dispatchCodexChatCommand(id, "/clear")).toBe(false);
  expect(await dispatchCodexChatCommand(id, "/compact")).toBe(false);
});
it("refuses compaction before the backend exists", async () => {
  codex();
  store().setBackendSessionId(id, null);
  const compact = vi.spyOn(commands, "compactLocalChatSession");
  expect(await dispatchCodexChatCommand(id, "/compact")).toBe(true);
  expect(compact).not.toHaveBeenCalled();
  expect(current().messages.at(-1)).toMatchObject({ kind: "error", message: "Start the Codex conversation before compacting it." });
});
it("publishes compaction state atomically and restores idle after success", async () => {
  codex();
  vi.spyOn(commands, "compactLocalChatSession").mockResolvedValue(ok);
  const states: unknown[] = [];
  const unsubscribe = useChatStore.subscribe(() => {
    states.push([phaseOf(current()).kind, phaseOf(current()).compacting]);
  });
  try {
    await dispatchCodexChatCommand(id, "/compact");
  } finally {
    unsubscribe();
  }
  expect(states).toEqual([
    ["compacting", true],
    ["idle", false]
  ]);
});
it("does not clear replacement history after a delayed close", async () => {
  codex();
  store().addMessage(id, { kind: "user", text: "keep", timestamp: "now" });
  vi.spyOn(commands, "closeLocalChatSession").mockImplementation(() => {
    store().setBackendSessionId(id, "replacement");
    return Promise.resolve(ok);
  });
  await dispatchCodexChatCommand(id, "/clear");
  expect(phaseOf(current()).backend).toBe("replacement");
  expect(current().messages[0]).toMatchObject({ text: "keep" });
});
it("drops a pending open when project selection changes", async () => {
  const generation = vi.spyOn(selection, "getProjectScopeGeneration").mockReturnValue(1);
  vi.spyOn(commands, "getCurrentProjectPath").mockImplementation(() => {
    generation.mockReturnValue(2);
    return Promise.resolve({ status: "ok", data: null });
  });
  const { result } = renderHook(useOpenChat);
  expect(await result.current("Other")).toBeUndefined();
  expect(Object.keys(store().sessions)).toEqual([id]);
});
const inferred = { status: "ok", data: { title: "Inferred", confidence: 1, sufficient_signal: true } } as const;
it("ignores an automatic title after a project generation change", async () => {
  const generation = vi.spyOn(selection, "getProjectScopeGeneration").mockReturnValue(1);
  const infer = vi.spyOn(commands, "inferLocalChatSessionTitle").mockResolvedValue(inferred);
  inferSessionTitleInBackground({ ...current(), label: "New Chat" }, "First prompt", "/repo");
  generation.mockReturnValue(2);
  await Promise.resolve();
  expect(infer).toHaveBeenCalledTimes(1);
  expect(current().title).not.toBe("Inferred");
});
it("infers only for untitled automatic labels with new input", () => {
  const infer = vi.spyOn(commands, "inferLocalChatSessionTitle").mockResolvedValue(inferred);
  const session = { ...current(), label: "New Chat" };
  inferSessionTitleInBackground(current(), "prompt", null);
  inferSessionTitleInBackground({ ...session, titleStatus: "manual" }, "prompt", null);
  inferSessionTitleInBackground({ ...session, titleUserMessageCount: 1 }, "prompt", null);
  inferSessionTitleInBackground(session, null, null);
  expect(infer).not.toHaveBeenCalled();
});
it("guards regeneration against project changes and manual titles", async () => {
  const generation = vi.spyOn(selection, "getProjectScopeGeneration").mockReturnValue(1);
  const infer = vi.spyOn(commands, "inferLocalChatSessionTitle").mockResolvedValue(inferred);
  const save = vi.fn();
  store().addMessage(id, { kind: "user", text: "prompt", timestamp: "now" });
  await doRegenerateSessionTitle({ ...current(), titleStatus: "manual" }, id, save);
  expect(infer).not.toHaveBeenCalled();
  const pending = doRegenerateSessionTitle(current(), id, save);
  generation.mockReturnValue(2);
  await pending;
  expect(infer).toHaveBeenCalledTimes(1);
  expect(save).not.toHaveBeenCalled();
});
it("includes the expected transcript revision when regenerating", async () => {
  const save = vi.fn();
  store().addMessage(id, { kind: "user", text: "prompt", timestamp: "now" });
  vi.spyOn(commands, "inferLocalChatSessionTitle").mockResolvedValue(inferred);
  await doRegenerateSessionTitle({ ...current(), updatedAt: "start" }, id, save);
  expect(save).toHaveBeenCalledWith(id, expect.objectContaining({ title: "Inferred", userMessageCount: 1 }), {
    replaceGenerated: true,
    expectedMessageCount: 1,
    expectedUpdatedAt: "start"
  });
});

it("keeps a replacement ACP queue even when the new head has the same text", async () => {
  store().setBackendSessionId(id, null);
  store().setSessionHarness(id, "acp");
  store().setBackendSessionId(id, "backend");
  store().enqueueQueuedMessage(id, "first");
  const send = vi.spyOn(commands, "sendLocalChatMessage").mockImplementation(() => {
    store().clearQueuedMessages(id);
    store().enqueueQueuedMessage(id, "first");
    return Promise.resolve(ok);
  });
  const first = flushNextQueuedMessage(id);
  expect(await flushNextQueuedMessage(id)).toBe(false);
  expect(await first).toBe(true);
  expect(send).toHaveBeenCalledTimes(1);
  expect(current().queuedMessages).toEqual(["first"]);
  expect(current().phase?.delivery).toBeUndefined();
});
