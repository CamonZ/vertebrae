import { phaseOf, optionalPhase } from "../chat/chatSession";
import { flushNextQueuedMessage } from "./localChatTurnDelivery";
import { act, renderHook } from "@testing-library/react";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { commands } from "../bindings";
import { lookupChat, useChatStore } from "../stores/chatStore";
import * as selection from "../stores/projectSelection";
import { doRegenerateSessionTitle, inferSessionTitleInBackground } from "./localChatTitles";
import { useLocalChat, dispatchChatCommand, useOpenChat } from "./useLocalChat";

const store = useChatStore.getState;
const ok = { status: "ok", data: null } as const;
const inferred = { status: "ok", data: { title: "Inferred", confidence: 1, sufficient_signal: true } } as const;
let id: string;

const current = () => {
  const s = lookupChat(id);
  if (!s) throw new Error("Missing session");
  return s;
};
const setProvider = (harness: "claude" | "codex" | "acp", backend: string | null = "backend") => {
  store().setBackendSessionId(id, null);
  store().setSessionHarness(id, harness);
  if (backend) store().setBackendSessionId(id, backend);
  store().setSessionLifecycle(id, "idle");
};

beforeEach(() => {
  store().reset();
  id = store().openSession("Test", "/repo");
  setProvider("claude", "backend");
});
afterEach(() => { vi.restoreAllMocks(); });

const QUEUED = { status: "ok", data: { request_id: "r", state: { kind: "queued", request_id: "r" }, deduplicated: false } } as const;

it("handles start failure, send queueing, settled-before-reply, missing backend, interrupt failure, and delayed close", async () => {
  store().setBackendSessionId(id, null);
  const { result } = renderHook(() => useLocalChat(id));

  const create = vi.spyOn(commands, "createLocalChatSession").mockResolvedValue({ status: "error", error: { StartFailed: "unavailable" } });
  await act(async () => { await result.current.startSession("  hello  "); });
  expect(create).toHaveBeenCalledWith(expect.objectContaining({ initial_prompt: "hello" }));
  expect(result.current.session).toMatchObject({ phase: { kind: "error", backend: null, turn: null } });

  act(() => { store().setBackendSessionId(id, "backend"); store().setSessionLifecycle(id, "idle"); store().setSessionSelectedModel(id, "model"); });
  const send = vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({ status:"ok", data:true } as const);
  const queue = vi.spyOn(commands, "submitLocalChatMessage").mockResolvedValue(QUEUED);
  await act(async () => { await result.current.sendMessage("one"); await result.current.sendMessage("two"); });
  expect(send).toHaveBeenCalledExactlyOnceWith("backend", "one", expect.objectContaining({ model_id: "model" }));
  expect(queue).toHaveBeenCalledExactlyOnceWith("backend", expect.any(String), "two", expect.objectContaining({ model_id: "model" }));
  expect(current().queuedMessages ?? []).toEqual([]);
  expect(current().messages.at(-1)).toMatchObject({ kind: "user", text: "one" });
  expect(current().staging?.items).toMatchObject([{ kind: "queued", text: "two", id: queue.mock.calls[0]?.[1] }]);
  expect(await flushNextQueuedMessage(id)).toBe(false);

  act(() => { store().clearMessages(id); store().setBackendSessionId(id, "backend"); store().setSessionLifecycle(id, "idle"); });
  send.mockImplementationOnce(() => { store().settleActiveTurn(id); store().setSessionLifecycle(id, "idle"); return Promise.resolve({ status:"ok", data:true } as const); });
  await act(async () => { await result.current.sendMessage("hello"); });
  expect(result.current.session).toMatchObject({ phase: { kind: "idle", turn: null, backend: "backend" } });

  send.mockResolvedValueOnce({ status: "error", error: { SessionNotFound: "gone" } });
  await act(async () => { await result.current.sendMessage("hello"); });
  expect(result.current.session).toMatchObject({ phase: { kind: "error", turn: null, backend: null } });

  act(() => { store().setBackendSessionId(id, "backend"); store().beginActiveTurn(id); store().bindActiveTurn(id, "turn"); });
  const interrupt = vi.spyOn(commands, "interruptLocalChatTurn").mockRejectedValue(new Error("offline"));
  await act(async () => { expect(await result.current.stopActiveTurn()).toBe(false); });
  expect(interrupt).toHaveBeenCalledWith("backend", "turn");
  expect(optionalPhase(result.current.session)?.turn?.phase).toBe("active");

  vi.spyOn(commands, "closeLocalChatSession").mockImplementation(() => { store().setBackendSessionId(id, "replacement"); return Promise.resolve(ok); });
  await act(async () => { await result.current.closeLocalChatSession(); });
  expect(optionalPhase(result.current.session)?.backend).toBe("replacement");
});

it("handles Codex slash commands, queueing/backend guards, atomic compaction, failed compaction, and delayed clear", async () => {
  expect(await dispatchChatCommand(id, "/compact")).toBe(false);

  setProvider("codex", null);
  const compact = vi.spyOn(commands, "compactLocalChatSession");
  const close = vi.spyOn(commands, "closeLocalChatSession");
  vi.spyOn(commands, "localChatDeliveryQueue").mockResolvedValue({ status: "ok", data: { waiting: [], uncertain: null, active: false, paused: false, reason: null, dispatched: null, cancelled: [] } });
  expect(await dispatchChatCommand(id, "/compact")).toBe(true);
  expect(compact).not.toHaveBeenCalled();
  expect(current().messages.at(-1)).toMatchObject({ kind: "error", message: "Start the Codex conversation before compacting it." });

  setProvider("codex", "backend");
  store().enqueueQueuedMessage(id, "wait");
  for (const cmd of ["/compact", "/clear"]) {
    expect(await dispatchChatCommand(id, cmd)).toBe(true);
    expect(current().messages.at(-1)).toMatchObject({ kind: "error", message: "Wait until the conversation is idle before using this command." });
  }
  expect(current().queuedMessages).toEqual(["wait"]);
  expect(compact).not.toHaveBeenCalled();
  expect(close).not.toHaveBeenCalled();
  store().clearQueuedMessages(id);

  compact.mockResolvedValueOnce(ok);
  const states: unknown[] = [];
  const unsub = useChatStore.subscribe(() => { states.push([phaseOf(current()).kind, phaseOf(current()).compacting]); });
  try { await dispatchChatCommand(id, "/compact"); } finally { unsub(); }
  expect(states).toEqual([["compacting", true], ["idle", false]]);

  store().addMessage(id, { kind: "user", text: "keep", timestamp: "now" });
  close.mockImplementationOnce(() => { store().setBackendSessionId(id, "replacement"); return Promise.resolve(ok); });
  await dispatchChatCommand(id, "/clear");
  expect(phaseOf(current()).backend).toBe("replacement");
  expect(current().messages.some((m) => m.kind === "user" && m.text === "keep")).toBe(true);

  setProvider("codex", "live");
  compact.mockResolvedValueOnce({ status: "error", error: { CompactionFailed: "failed" } });
  const send = vi.spyOn(commands, "sendLocalChatMessage");
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => { await result.current.sendMessage("/compact"); });
  expect(compact).toHaveBeenCalledWith("live");
  expect(send).not.toHaveBeenCalled();
  expect(result.current.session).toMatchObject({ phase: { backend: null, kind: "error" } });
});

it("guards open, title inference/regeneration across project generations, and ACP queue replacement", async () => {
  const generation = vi.spyOn(selection, "getProjectScopeGeneration").mockReturnValue(1);
  vi.spyOn(commands, "getCurrentProjectPath").mockImplementation(() => { generation.mockReturnValue(2); return Promise.resolve({ status: "ok", data: null }); });
  expect(await renderHook(useOpenChat).result.current("Other")).toBeUndefined();
  expect(Object.keys(store().sessions)).toEqual([id]);

  generation.mockReturnValue(1);
  const infer = vi.spyOn(commands, "inferLocalChatSessionTitle").mockResolvedValue(inferred);
  const untitled = { ...current(), label: "New Chat" };
  inferSessionTitleInBackground(current(), "prompt", null);
  inferSessionTitleInBackground({ ...untitled, titleStatus: "manual" }, "prompt", null);
  inferSessionTitleInBackground({ ...untitled, titleUserMessageCount: 1 }, "prompt", null);
  inferSessionTitleInBackground(untitled, null, null);
  expect(infer).not.toHaveBeenCalled();

  inferSessionTitleInBackground(untitled, "First prompt", "/repo");
  generation.mockReturnValue(2);
  await Promise.resolve();
  expect(infer).toHaveBeenCalledTimes(1);
  expect(current().title).not.toBe("Inferred");

  generation.mockReturnValue(1);
  const save = vi.fn();
  store().addMessage(id, { kind: "user", text: "prompt", timestamp: "now" });
  await doRegenerateSessionTitle({ ...current(), titleStatus: "manual" }, id, save);
  expect(infer).toHaveBeenCalledTimes(1);
  const pending = doRegenerateSessionTitle(current(), id, save);
  generation.mockReturnValue(2);
  await pending;
  expect(save).not.toHaveBeenCalled();

  await doRegenerateSessionTitle({ ...current(), updatedAt: "start" }, id, save);
  expect(save).toHaveBeenCalledWith(id, expect.objectContaining({ title: "Inferred", userMessageCount: 1 }), { replaceGenerated: true, expectedMessageCount: 1, expectedUpdatedAt: "start" });

  setProvider("acp", "backend");
  store().enqueueQueuedMessage(id, "first");
  const send = vi.spyOn(commands, "sendLocalChatMessage").mockImplementation(() => { store().clearQueuedMessages(id); store().enqueueQueuedMessage(id, "first"); return Promise.resolve({ status:"ok", data:true } as const); });
  const first = flushNextQueuedMessage(id);
  expect(await flushNextQueuedMessage(id)).toBe(false);
  expect(await first).toBe(true);
  expect(send).toHaveBeenCalledTimes(1);
  expect(current().queuedMessages).toEqual(["first"]);
  expect(current().phase?.delivery).toBeUndefined();
});

it("waits for launch and keeps a rejected follow-up recoverable without replacing the active turn", async () => {
  setProvider("claude", null);
  let finishLaunch: () => void = () => { throw new Error("launch not started"); };
  const started = new Promise<typeof ok>((resolve) => { finishLaunch = () => { resolve(ok); }; });
  vi.spyOn(commands, "createLocalChatSession").mockReturnValue(started);
  const send = vi.spyOn(commands, "submitLocalChatMessage").mockResolvedValue({ status: "error", error: { SendFailed: "offline" } });
  const { result } = renderHook(() => useLocalChat(id));
  await act(async () => {
    const launch = result.current.startSession("first");
    await Promise.resolve();
    const followup = result.current.sendMessage("next");
    await Promise.resolve();
    expect(send).not.toHaveBeenCalled();
    finishLaunch();
    await Promise.all([launch, followup]);
  });
  expect(send).toHaveBeenCalledTimes(1);
  expect(current().submissions).toMatchObject([{ kind: "unsent", text: "next", reason: "offline", uncertain: false }]);
  expect(current().messages.map((m) => m.kind)).toEqual(["user"]);
  expect(phaseOf(current()).kind).toBe("streaming");
  expect(current().queuedMessages ?? []).toEqual([]);
});

it("settles a queued daemon acknowledgement without starting generation", async () => {
  vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({status:"ok", data:false});
  const {result} = renderHook(() => useLocalChat(id));
  await act(async () => { await result.current.sendMessage("waiting"); });
  expect(current().phase).toMatchObject({kind:"idle",turn:null});
  expect(current().queuedMessages ?? []).toEqual([]);
});

it("releases a restored draft once the paused daemon owns it", async () => {
  setProvider("acp", "backend");
  store().enqueueQueuedMessage(id, "restored");
  const send = vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({status:"ok", data:false});
  expect(await flushNextQueuedMessage(id, true)).toBe(true);
  expect(current().queuedMessages ?? []).toEqual([]);
  expect(await flushNextQueuedMessage(id, true)).toBe(false);
  expect(send).toHaveBeenCalledTimes(1);
  expect(current().phase).toMatchObject({kind:"idle",turn:null});
});
