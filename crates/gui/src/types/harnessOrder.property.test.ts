import { test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { mergeFetchedSessionLogs } from "../stores/mergeFetchedSessionLogs";
import {
  type ScriptEvent,
  rendered,
  scriptLogs,
  scriptRows,
  toolOrder,
} from "../test/harnessScript";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const same = (a: readonly string[], b: readonly string[]) =>
  a.length === b.length && a.every((value, index) => value === b[index]);

/** Events that arrive between items and never split the turn. */
function between(kind: number, turn: string, index: number): ScriptEvent {
  if (kind === 2)
    return { type: "usage", data: { turn_delta: { output_tokens: 1 } }, turn };
  if (kind === 3)
    return {
      type: "background_work",
      data: { work_id: `w${String(index)}`, kind: "shell", status: "running" },
      turn,
    };
  if (kind === 4) return { type: "warning", data: { message: "uncorrelated" } };
  return {
    type: "text",
    data: { text: `${turn}.${String(index)} ` },
    turn,
    item: `message-${turn}`,
  };
}

/**
 * Turns of tool starts, mid-turn snapshots and finishes interleaved with
 * usage, background work, uncorrelated events, message deltas and
 * recoverable errors, which are lifecycle boundaries a tool's updates can
 * span.
 */
interface Tools {
  firstSeen: string[];
  latest: Map<string, number>;
  finished: Set<string>;
}

/** A tool step: start or snapshot a tool, or finish one that started. */
function toolStep(step: number, turn: string, tools: Tools) {
  const id = `${turn}-${String(step % 3)}`;
  const version = tools.latest.get(id);
  if (tools.finished.has(id)) return undefined;
  if (step >= 7 && version !== undefined) {
    tools.finished.add(id);
    return {
      type: "tool_output",
      data: {
        tool_call_id: id,
        output: "done",
        status: "completed",
        content_semantics: "snapshot",
      },
      turn,
    };
  }
  if (version === undefined) tools.firstSeen.push(id);
  const next = (version ?? -1) + 1;
  tools.latest.set(id, next);
  return {
    type: "tool_call",
    data: {
      tool_call_id: id,
      name: "Bash",
      input: { cwd: `v${String(next)}` },
      status: "running",
    },
    turn,
  };
}

function drawScript(tc: hegel.TestCase) {
  const script: ScriptEvent[] = [];
  const tools: Tools = {
    firstSeen: [],
    latest: new Map(),
    finished: new Set(),
  };
  const turns = tc.draw(gs.integers({ minValue: 1, maxValue: 2 }));
  for (let index = 1; index <= turns; index++) {
    const turn = `t${String(index)}`;
    script.push({
      type: "turn_input",
      data: { provenance: "human", content: `prompt ${turn}` },
      turn,
    });
    const steps = tc.draw(
      gs.arrays(gs.integers({ minValue: 0, maxValue: 9 }), { maxSize: 14 })
    );
    for (const step of steps) {
      if (step === 9) {
        // A recoverable error: a lifecycle boundary inside the turn.
        script.push({ type: "error", data: { message: "recoverable" }, turn });
        continue;
      }
      if (step >= 3 && step <= 6) {
        script.push(between(step - 1, turn, script.length));
        continue;
      }
      const event = toolStep(step, turn, tools);
      if (event) script.push(event);
    }
    if (tc.draw(gs.booleans()))
      script.push({
        type: "turn_finished",
        data: { status: "completed" },
        turn,
      });
  }
  return { script, firstSeen: tools.firstSeen, latest: tools.latest };
}

/** History keeps only a compacted tool's latest call snapshot. */
function compact(tc: hegel.TestCase, script: ScriptEvent[]) {
  const compacted = new Set(
    [
      ...new Set(
        script.flatMap((event) =>
          event.type === "tool_call" ? [String(event.data.tool_call_id)] : []
        )
      ),
    ].filter(() => tc.draw(gs.booleans()))
  );
  const lastCall = new Map<string, number>();
  for (const [index, event] of script.entries())
    if (event.type === "tool_call")
      lastCall.set(String(event.data.tool_call_id), index);
  return scriptRows(script)
    .filter(({ event }, index) => {
      if (event.type !== "tool_call") return true;
      const id = String(event.data.tool_call_id);
      return !compacted.has(id) || lastCall.get(id) === index;
    })
    .map(({ log }) => log);
}

test("first-seen item order survives reconnect and compacted refresh", () => {
  hegel.test((tc) => {
    const { script, firstSeen, latest } = drawScript(tc);
    const live = scriptLogs(script);
    const expected = rendered(live);
    check(same(toolOrder(expected), firstSeen), "live tool order");
    for (const [id, version] of latest)
      check(
        expected.includes(`call ${id} {"cwd":"v${String(version)}"}`),
        `live lost ${id}'s latest arguments`
      );

    const history = compact(tc, script);
    const shuffled = tc.draw(gs.booleans())
      ? [...history].reverse()
      : [...history].sort((a, b) => a.created_at.localeCompare(b.created_at));
    const cut = tc.draw(gs.integers({ minValue: 0, maxValue: live.length }));
    for (const [path, view] of [
      ["refresh", shuffled],
      [
        "reconnect",
        mergeFetchedSessionLogs(shuffled, live, live.slice(0, cut)),
      ],
    ] as const)
      check(same(rendered(view), expected), `${path} differs from live`);
  });
});
