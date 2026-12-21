import { waitFor } from "@testing-library/react";
import { commands } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { required } from "../test/required";
import { afterEach, expect, it, vi } from "vitest";
import { prepareProviderReplay, type ReplayPreparation } from "../chat/replay";
import { MAX_JOB_BYTES, dataWeight, taskWeight } from "./budget";
import { createReplayBuffer, executeBackgroundTask } from "./execute";
import { projectLargeReplay } from "./largeReplay";
import type { WorkerRequest, WorkerResponse } from "./types";

const weights: number[] = [];

class ReplayWorker {
  buffer = createReplayBuffer();
  onmessage?: (event: MessageEvent<WorkerResponse>) => void;
  terminate = vi.fn();

  async postMessage({ id, task }: WorkerRequest) {
    weights.push(taskWeight(task, Infinity));
    const result = await executeBackgroundTask(structuredClone(task), this.buffer);
    weights.push(dataWeight(result, Infinity));
    this.onmessage?.(new MessageEvent("message", { data: { id, status: "ok", result } }));
  }
}

afterEach(() => {
  weights.length = 0;
  useChatStore.getState().reset();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function line(sequence: number, padding = "") {
  return JSON.stringify({
    version: 1,
    event_id: String(sequence),
    stream_id: "stream",
    sequence,
    timestamp: "2026-11-03T12:00:00Z",
    correlation: { turn_id: "turn", item_id: String(sequence) },
    semantics: "snapshot",
    type: "text",
    data: { text: "same text", completion_status: "completed" },
    padding,
  });
}

const plan: ReplayPreparation = {
  kind: "initial",
  refresh: false,
  lines: [],
  context: { id: "session", providerResumeId: null },
  messages: [],
  previousInstalled: [],
};

it("matches whole-history projection across transfer boundaries and older pages", async () => {
  vi.stubGlobal("Worker", ReplayWorker);
  const padding = "x".repeat(6_000_000);
  const initial = { ...plan, lines: [line(2, padding), line(3, padding), line(4, padding)] };
  const signal = new AbortController().signal;
  const result = await projectLargeReplay(initial, signal);

  expect(result).toEqual(prepareProviderReplay(initial));
  expect(result.messages).toHaveLength(3);

  const older: ReplayPreparation = {
    ...plan,
    kind: "older",
    refresh: true,
    lines: [1, 2, 3, 4].map(sequence => line(sequence)),
    previousInstalled: result.messages,
    messages: [...result.messages, { kind: "user", text: "x".repeat(MAX_JOB_BYTES / 2), timestamp: "" }],
  };

  expect(taskWeight({ kind: "replay", input: older }, Infinity)).toBeGreaterThan(MAX_JOB_BYTES);
  expect(await projectLargeReplay(older, signal)).toEqual(prepareProviderReplay(older));
  expect(Math.max(...weights)).toBeLessThanOrEqual(MAX_JOB_BYTES);
});

it("round-trips an oversized message across multiple requests and results", async () => {
  vi.stubGlobal("Worker", ReplayWorker);
  const text = "a".repeat(MAX_JOB_BYTES + 1) + "🌍";
  const input = { ...plan, lines: [line(1), line(2).replace("same text", text), line(3)] };

  const result = await projectLargeReplay(input, new AbortController().signal);

  expect(result).toEqual(prepareProviderReplay(input));
  expect(result.messages).toHaveLength(3);
  expect(Math.max(...weights)).toBeLessThanOrEqual(MAX_JOB_BYTES);
});

it("transfers only the prepended page while warm and rebuilds after idle retirement", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("Worker", ReplayWorker);
  const signal = new AbortController().signal;
  const lines = [line(3, "x".repeat(17_000_000))];

  try {
    await projectLargeReplay({ ...plan, lines }, signal, undefined, true);
    weights.length = 0;

    const older = { ...plan, lines: [line(2), ...lines] };
    expect(await projectLargeReplay(older, signal, lines, true)).toEqual(prepareProviderReplay(older));
    expect(Math.max(...weights)).toBeLessThan(4096);

    await vi.runAllTimersAsync();
    const oldest = { ...plan, lines: [line(1), ...older.lines] };
    expect(await projectLargeReplay(oldest, signal, older.lines)).toEqual(prepareProviderReplay(oldest));
    expect(Math.max(...weights)).toBeLessThanOrEqual(MAX_JOB_BYTES);
  } finally {
    vi.useRealTimers();
  }
});

it("retries an interrupted older page without replacing or duplicating installed history", async () => {
  vi.stubGlobal("Worker", ReplayWorker);
  const padding = "x".repeat(6_000_000);
  const events = [2, 3, 4].map(sequence => line(sequence, padding));
  const load = vi.spyOn(commands, "loadLocalChatSessionReplay").mockResolvedValueOnce({
    status: "ok",
    data: { events, cache_key: "revision", has_more: true, next_cursor: "older" },
  });

  const store = useChatStore.getState();
  const id = required(await store.selectProviderThreadSession({ harness: "codex", providerResumeId: "thread" }));
  const session = () => required(useChatStore.getState().sessions[id]);
  await waitFor(() => {
    expect(session().providerReplay?.kind).toBe("loaded");
  });

  expect(session().messages).toHaveLength(3);

  load.mockResolvedValue({
    status: "ok",
    data: { events: [line(1)], cache_key: "revision", has_more: false, next_cursor: null },
  });
  vi.spyOn(ReplayWorker.prototype, "postMessage").mockImplementationOnce(() => {
    throw new Error("Interrupted");
  });

  await expect(store.loadOlderReplayMessages(id)).resolves.toBe(false);
  expect(session().providerReplay?.error).toBe("Interrupted");
  expect(session().messages).toHaveLength(3);

  await expect(store.loadOlderReplayMessages(id)).resolves.toBe(true);
  expect(session().providerReplay?.error).toBeNull();
  expect(session().messages).toMatchObject([1, 2, 3, 4].map(item => ({ itemId: String(item) })));
});
