import { describe, expect, it } from "vitest";
import type { SessionLog } from "../bindings";
import { mergeFetchedSessionLogs } from "../stores/mergeFetchedSessionLogs";
import {
  type ScriptEvent,
  rendered,
  scriptLogs,
  toolOrder,
} from "../test/harnessScript";
import { parseSessionLogs } from "./conversation";
import { BOUNDARY_EVENTS, logicalItem } from "./harnessOrder";

const call = (id: string, cwd: string): ScriptEvent => ({
  type: "tool_call",
  data: { tool_call_id: id, name: "Bash", input: { cwd }, status: "running" },
  turn: "t1",
});
const output = (id: string): ScriptEvent => ({
  type: "tool_output",
  data: {
    tool_call_id: id,
    output: `${id} done`,
    status: "completed",
    content_semantics: "snapshot",
  },
  turn: "t1",
});

/**
 * A starts before B; usage, background work and an uncorrelated event
 * arrive between B starting and A's mid-turn snapshot.
 */
const script: ScriptEvent[] = [
  {
    type: "turn_input",
    data: { provenance: "human", content: "go" },
    turn: "t1",
  },
  call("A", "/first"),
  call("B", "/b"),
  { type: "usage", data: { turn_delta: { output_tokens: 3 } }, turn: "t1" },
  {
    type: "background_work",
    data: { work_id: "w1", kind: "shell", status: "running" },
    turn: "t1",
  },
  { type: "text", data: { text: "uncorrelated note" } },
  call("A", "/updated"),
  output("B"),
  output("A"),
  {
    type: "turn_finished",
    data: { status: "completed" },
    turn: "t1",
  },
];

describe("first-seen item order with events between items", () => {
  const live = scriptLogs(script);
  // Compaction keeps A's latest snapshot only.
  const compacted = live.filter((log) => log.id !== "row-2");
  const byCreated = (logs: SessionLog[]) =>
    [...logs].sort((a, b) => a.created_at.localeCompare(b.created_at));
  const expected = rendered(live);

  it("shows A before B with A's latest arguments live", () => {
    expect(toolOrder(expected)).toEqual(["A", "B"]);
    expect(expected).toContain('call A {"cwd":"/updated"}');
    expect(
      expected.indexOf("assistant_message uncorrelated note")
    ).toBeGreaterThan(expected.indexOf('call B {"cwd":"/b"}'));
  });

  for (const cut of [0, 2, 3, 5, 6, 8])
    it(`keeps the live order after reconnecting at ${String(cut)}`, () => {
      expect(
        rendered(
          mergeFetchedSessionLogs(
            byCreated(compacted),
            live,
            live.slice(0, cut)
          )
        )
      ).toEqual(expected);
    });

  it("keeps the live order after refresh from compacted history", () => {
    expect(rendered(byCreated(compacted))).toEqual(expected);
    expect(rendered([...compacted].reverse())).toEqual(expected);
  });
});

describe("first-seen item order across a compacted lifecycle boundary", () => {
  // A and B start, a recoverable error ends their segment, then A's
  // snapshot and both finishes arrive after it.
  const live = scriptLogs([
    {
      type: "turn_input",
      data: { provenance: "human", content: "go" },
      turn: "t1",
    },
    call("A", "/first"),
    call("B", "/b"),
    { type: "error", data: { message: "recoverable" }, turn: "t1" },
    call("A", "/updated"),
    output("B"),
    output("A"),
  ]);
  const expected = rendered(live);
  // Compaction drops A's first snapshot; its replacement follows the error.
  const compacted = live.filter((log) => log.id !== "row-2");

  it("shows A before B with A's latest arguments", () => {
    expect(toolOrder(expected)).toEqual(["A", "B"]);
    expect(expected).toContain('call A {"cwd":"/updated"}');
  });

  it("keeps the live order after refresh and reconnect", () => {
    expect(rendered(compacted)).toEqual(expected);
    for (const cut of [0, 2, 4, 5])
      expect(
        rendered(mergeFetchedSessionLogs(compacted, live, live.slice(0, cut)))
      ).toEqual(expected);
  });
});

describe("reduction follows stream sequence across a boundary", () => {
  // A delta that arrives after the error must not be applied before it:
  // the error already ended the message.
  const live = scriptLogs([
    {
      type: "turn_input",
      data: { provenance: "human", content: "go" },
      turn: "t1",
    },
    { type: "text", data: { text: "before " }, turn: "t1", item: "m" },
    { type: "error", data: { message: "recoverable" }, turn: "t1" },
    { type: "text", data: { text: "after" }, turn: "t1", item: "m" },
  ]);
  const messages = (logs: SessionLog[]) =>
    parseSessionLogs(logs).flatMap((event) =>
      event.kind === "assistant_message" ? [[event.text, event.lifecycle]] : []
    );

  it("ends the message at the error live, on refresh and on reconnect", () => {
    const expected = [["before ", "interrupted"]];
    expect(messages(live)).toEqual(expected);
    expect(messages([...live].reverse())).toEqual(expected);
    expect(
      messages(mergeFetchedSessionLogs(live, live, live.slice(0, 2)))
    ).toEqual(expected);
  });
});

describe("ordering boundaries", () => {
  it("splits only at explicit turn and lifecycle events", () => {
    expect([...BOUNDARY_EVENTS].sort()).toEqual([
      "error",
      "run_finished",
      "session_closed",
      "session_started",
      "turn_finished",
      "turn_input",
      "turn_started",
    ]);
  });

  it("treats id-less and mid-turn events as items or followers, never boundaries", () => {
    const raw = (type: string, item?: string) => ({
      type,
      event_id: "e",
      data: {},
      ...(item ? { correlation: { item_id: item } } : {}),
    });
    expect(logicalItem(raw("text", "m1"), "s")).toBe('["item","s","m1"]');
    expect(logicalItem(raw("turn_input", "steer:1"), "s")).toBeUndefined();
    expect(logicalItem(raw("usage"), "s")).toBeUndefined();
  });
});
