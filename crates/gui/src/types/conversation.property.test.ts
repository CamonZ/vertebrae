import { test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { SessionLog } from "../bindings";
import { mergeFetchedSessionLogs } from "../stores/mergeFetchedSessionLogs";
import { acceptedAt } from "../test/harnessScript";
import { parseSessionLogs } from "./conversation";

const EXECUTION = "exec";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

/** Every event lands in the same millisecond, so only microseconds order them. */
const at = acceptedAt;

type ToolItem = {
  stream: string;
  toolId: string;
  updates: number;
};

/** A drawn tool item with its label and its events still to emit. */
interface ModelItem extends ToolItem {
  label: string;
  emitted: number;
  startedAt?: string;
}

interface Emitted {
  log: SessionLog;
  item: ModelItem;
  type: "tool_call" | "tool_output";
}

/**
 * Model of Sacrum ingestion: each event is accepted at the next microsecond,
 * numbered per stream, and stamped with the acceptance time of its item's
 * first event.
 */
function emit(schedule: ModelItem[]): Emitted[] {
  const sequenceByStream = new Map<string, number>();
  return schedule.map((item, index) => {
    const step = item.emitted++;
    const sequence = (sequenceByStream.get(item.stream) ?? 0) + 1;
    sequenceByStream.set(item.stream, sequence);
    item.startedAt ??= at(index);
    const finished = step > item.updates;
    const type = finished ? "tool_output" : "tool_call";
    const data = finished
      ? { output: `result ${item.label}`, status: "completed" }
      : {
          name: "Search",
          input: { query: `${item.label} v${String(step)}` },
          status: "running",
        };
    return {
      item,
      type,
      log: {
        id: `row-${String(index)}`,
        step_execution_id: EXECUTION,
        format: "harness",
        logical_key: `harness:event-${String(index)}`,
        created_at: at(index),
        item_started_at: item.startedAt,
        content: JSON.stringify({
          version: 1,
          event_id: `event-${String(index)}`,
          stream_id: item.stream,
          sequence,
          semantics: "snapshot",
          type,
          data: { tool_call_id: item.toolId, ...data },
        }),
      },
    };
  });
}

/** Sacrum keeps a terminal tool item's latest snapshot per event type. */
function retained(events: Emitted[]): SessionLog[] {
  const latest = new Map<string, Emitted>();
  for (const event of events)
    latest.set(JSON.stringify([event.item.label, event.type]), event);
  return events
    .filter(
      (event) =>
        latest.get(JSON.stringify([event.item.label, event.type])) === event
    )
    .map((event) => event.log);
}

/** Visible tool rows with their arguments and results, in rendered order. */
function rows(logs: SessionLog[]) {
  const events = parseSessionLogs(logs);
  const results = new Map(
    events.flatMap((event) =>
      event.kind === "tool_result"
        ? [[event.toolKey, `${event.status ?? ""}:${event.result}`] as const]
        : []
    )
  );
  return events.flatMap((event) =>
    event.kind === "tool_call"
      ? [
          {
            key: event.toolKey,
            view: JSON.stringify([
              event.input,
              results.get(event.toolKey) ?? "pending",
            ]),
          },
        ]
      : []
  );
}

/** The spec: one row per item, in first-event order, in its final state. */
function expectedViews(events: Emitted[]) {
  return [...new Set(events.map((event) => event.item))].map((item) =>
    JSON.stringify([
      { query: `${item.label} v${String(item.updates)}` },
      `completed:result ${item.label}`,
    ])
  );
}

const views = (logs: SessionLog[]) => rows(logs).map((row) => row.view);
const keys = (logs: SessionLog[]) => rows(logs).map((row) => row.key);
const same = (a: unknown[], b: unknown[]) =>
  a.length === b.length && a.every((value, index) => value === b[index]);

const toolItems = gs
  .arrays(
    gs.record<ToolItem>({
      stream: gs.sampledFrom(["root", "child"]),
      toolId: gs.sampledFrom(["a", "b", "c"]),
      updates: gs.integers({ minValue: 0, maxValue: 2 }),
    }),
    { minSize: 2, maxSize: 4 }
  )
  .filter(
    (items) =>
      new Set(items.map((item) => `${item.stream}:${item.toolId}`)).size ===
      items.length
  );

/** Draw items and an interleaving of their start, updates and finish. */
function drawRun(tc: hegel.TestCase) {
  const items = tc.draw(toolItems).map(
    (item): ModelItem => ({
      ...item,
      label: `${item.stream}/${item.toolId}`,
      emitted: 0,
    })
  );
  const remaining = new Map(items.map((item) => [item, item.updates + 2]));
  const schedule: ModelItem[] = [];
  for (;;) {
    const open = [...remaining.keys()];
    if (!open.length) break;
    const pick = tc.draw(
      gs.integers({ minValue: 0, maxValue: open.length - 1 })
    );
    const item = open.at(pick);
    if (!item) throw new Error("pick out of range");
    const left = (remaining.get(item) ?? 1) - 1;
    if (left) remaining.set(item, left);
    else remaining.delete(item);
    schedule.push(item);
  }
  return { items, events: emit(schedule) };
}

test("live, reconnect and reload show each tool once, in first-seen order, with final state", () => {
  hegel.test((tc) => {
    const { items, events } = drawRun(tc);
    const live = events.map((event) => event.log);
    const history = retained(events);
    const expected = expectedViews(events);

    check(same(views(live), expected), "live differs from the spec");
    check(same(views(history), expected), "clean reload differs from the spec");
    check(
      same(views(mergeFetchedSessionLogs(history, live, live)), expected),
      "overlapping history on reconnect differs from the spec"
    );
    check(
      same(keys(history), keys(live)) &&
        new Set(keys(live)).size === items.length,
      "row keys are not stable and unique"
    );
  });
});

test("later events never move a tool row that is already shown", () => {
  hegel.test((tc) => {
    const live = drawRun(tc).events.map((event) => event.log);
    const final = keys(live);
    for (let cut = 1; cut < live.length; cut++) {
      const shown = keys(live.slice(0, cut));
      check(
        shown.every((key, index) => final[index] === key),
        `rows moved after event ${String(cut)}`
      );
    }
  });
});

test("each item reduces to its final state whatever its timestamps and legacy mix", () => {
  hegel.test((tc) => {
    const { events } = drawRun(tc);
    // Skewed clocks and legacy rows: any created_at, item start kept or not.
    const skewed = (logs: SessionLog[]) =>
      logs.map((log): SessionLog => {
        const created = at(tc.draw(gs.integers({ minValue: 0, maxValue: 30 })));
        const legacy: SessionLog = { ...log };
        delete legacy.item_started_at;
        return tc.draw(gs.booleans())
          ? { ...log, created_at: created }
          : { ...legacy, created_at: created };
      });
    const expected = expectedViews(events).sort();
    for (const logs of [
      skewed(events.map((event) => event.log)),
      skewed(retained(events)),
    ])
      check(
        same(views(logs).sort(), expected),
        "an item lost an update or duplicated"
      );
  });
});
