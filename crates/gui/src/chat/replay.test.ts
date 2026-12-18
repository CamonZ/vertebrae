import { expect, it } from "vitest";
import type { ChatMessage } from "./chatSession";
import {
  applyPage,
  initialProviderReplayState,
  mergeReplayMessages,
  isValidReplayPage,
  providerReplayErrorMessage,
  mergeProjectedReplay,
  prepareProviderReplay,
  type ReplayPreparation,
} from "./replay";

const timestamp = "2026-11-03T12:00:00Z";
const line = (id: string, sequence: number) =>
  JSON.stringify({
    version: 1,
    event_id: id,
    stream_id: "s",
    sequence,
    correlation: { item_id: id, turn_id: "turn" },
    timestamp,
    type: "text",
    semantics: "snapshot",
    data: { text: id, completion_status: "completed" },
  });
const user = (text: string): ChatMessage => ({ kind: "user", text, timestamp });
const tool = (toolId: string): ChatMessage => ({
  kind: "tool_call",
  toolId,
  toolName: "Bash",
  input: "{}",
  timestamp,
});

it.each<Pick<ReplayPreparation, "kind" | "refresh">>([
  { kind: "initial", refresh: false },
  { kind: "initial", refresh: true },
  { kind: "older", refresh: true },
])("rebasing a projection onto a newer transcript matches a fresh preparation (%o)", (mode) => {
  const installed = prepareProviderReplay({
    ...mode,
    kind: "initial",
    refresh: false,
    lines: [line("b", 2)],
    context: { id: "s", providerResumeId: null },
    previousInstalled: [],
    messages: [],
  }).messages;
  const base: ReplayPreparation = {
    ...mode,
    lines: [line("a", 1), line("b", 2)],
    context: { id: "s", providerResumeId: null },
    previousInstalled: mode.refresh ? installed : [],
    messages: [...installed, user("question")],
  };
  const newer = {
    ...base,
    messages: [...base.messages, tool("tool"), user("follow-up")],
  };

  const stale = prepareProviderReplay(base);
  const rebased = mergeProjectedReplay(stale.projected, newer);
  const fresh = prepareProviderReplay(newer);

  expect(rebased).toEqual({
    messages: fresh.messages,
    installedMessageCount: fresh.installedMessageCount,
  });
  expect(rebased.messages.map((message) => message.kind)).toContain("tool_call");
});

const background = (
  id: string,
  sequence: number,
  workId: string,
  status: string,
  extra: Record<string, unknown> = {}
) =>
  JSON.stringify({
    version: 1,
    event_id: id,
    stream_id: "s",
    sequence,
    correlation: { turn_id: "turn-1" },
    timestamp,
    type: "background_work",
    semantics: "snapshot",
    data: { work_id: workId, kind: "command", status, ...extra },
  });

it("replays background outcomes once and never claims work is running now", () => {
  const lines = [
    background("b1", 1, "agent", "running", { description: "Audit" }),
    background("b2", 2, "server", "running"),
    background("b3", 3, "agent", "completed", {
      progress: "2 outdated crates",
    }),
    background("b3", 3, "agent", "completed", {
      progress: "2 outdated crates",
    }),
  ];
  const project = (input: string[], previous: ChatMessage[] = []) =>
    prepareProviderReplay({
      kind: "initial",
      refresh: previous.length > 0,
      lines: input,
      context: { id: "s", providerResumeId: null },
      previousInstalled: previous,
      messages: previous,
    }).messages;
  const isOutcome = (message: ChatMessage) => message.kind === "background_outcome";

  const full = project(lines);

  expect(full.filter(isOutcome)).toEqual([
    expect.objectContaining({
      workId: "agent",
      status: "completed",
      description: "Audit",
      summary: "2 outdated crates",
    }),
  ]);

  const newestPage = project(lines.slice(2));
  const paged = project(lines, newestPage);

  expect(paged.filter(isOutcome)).toHaveLength(1);
});

it("projects old logs without background events unchanged", () => {
  const messages = prepareProviderReplay({
    kind: "initial",
    refresh: false,
    lines: [line("a", 1)],
    context: { id: "s", providerResumeId: null },
    previousInstalled: [],
    messages: [],
  }).messages;

  expect(messages.map((message) => message.kind)).toEqual(["assistant"]);
});

it.each([true, false])("keeps the live question before its reply and excludes later turns (%s)", (later) => {
  const reply = { kind: "assistant", text: "response", timestamp } as const;
  const current = [user("question"), reply, ...(later ? [user("next")] : [])];
  expect(mergeReplayMessages([reply], current)).toEqual({ messages: current, installedMessageCount: 2 });
});
it("matches completed items with streams by id even when their text differs", () => {
  const a = { kind: "assistant", itemId: "a", text: "done", timestamp, lifecycle: "completed" } as const;
  const b = { ...a, itemId: "b" };
  expect(mergeReplayMessages([a, b], [{ ...a, text: "draft", lifecycle: "streaming" }, b]).messages).toEqual([
    a,
    b,
  ]);
});
it("validates page metadata and stops on revision changes and repeated cursors", () => {
  const start = initialProviderReplayState();
  const page = { cache_key: "key", events: ["row"], has_more: true, next_cursor: "cursor" };
  expect(isValidReplayPage(page)).toBe(true);
  expect(isValidReplayPage({ ...page, next_cursor: null })).toBe(false);
  expect(isValidReplayPage({ ...page, cache_key: null })).toBe(false);
  const empty = { events: [], has_more: false, next_cursor: null, cache_key: null };
  expect(isValidReplayPage(empty)).toBe(true);
  expect(applyPage(start, empty).kind).toBe("missing");
  const loaded = applyPage(start, page);
  if (loaded.kind !== "loaded") throw Error("Expected history");
  for (const invalid of [page, { ...page, cache_key: "other" }]) {
    const rejected = applyPage(loaded, invalid, loaded);
    expect(rejected.error).toEqual(expect.any(String));
    expect(rejected).toMatchObject({
      paging: { kind: "complete" },
      lines: ["row"],
    });
  }
  expect(providerReplayErrorMessage({ message: "offline" })).toBe("offline");
  expect(providerReplayErrorMessage(null)).toContain("unavailable");
});
