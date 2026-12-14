import { test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { SessionLog } from "../bindings";
import { conversationEventsToThread } from "../components/thread/normalize";
import { mergeFetchedSessionLogs } from "../stores/mergeFetchedSessionLogs";
import {
  type ScriptEvent,
  acceptedAt,
  scriptLogs,
} from "../test/harnessScript";
import { parseSessionLogs } from "./conversation";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const same = (a: unknown[], b: unknown[]) =>
  a.length === b.length && a.every((value, index) => value === b[index]);

function clockedLogs(tc: hegel.TestCase, script: readonly ScriptEvent[]) {
  const legacy = tc.draw(gs.booleans());
  return legacy
    ? scriptLogs(script, {
        legacy: true,
        createdAt: () =>
          acceptedAt(tc.draw(gs.integers({ minValue: 0, maxValue: 30 }))),
      })
    : scriptLogs(script);
}

function deliveryPaths(tc: hegel.TestCase, logs: SessionLog[]) {
  const reload = [...logs].sort((a, b) =>
    a.created_at.localeCompare(b.created_at)
  );
  const cut = tc.draw(gs.integers({ minValue: 0, maxValue: logs.length }));
  return [
    ["live", logs],
    ["reload", reload],
    ["overlap", mergeFetchedSessionLogs(reload, logs, logs.slice(0, cut))],
  ] as const;
}

function renderedTurns(logs: SessionLog[]) {
  return conversationEventsToThread(parseSessionLogs(logs)).turns.map(
    (turn) => {
      const prompts: string[] = [];
      const tools: string[] = [];
      for (const message of turn.messages) {
        if (message.type === "user") prompts.push(message.text ?? "");
        if (message.type === "tool" && message.toolId)
          tools.push(message.toolId);
      }
      return JSON.stringify([...prompts, ...tools.sort()]);
    }
  );
}

function drawTurnScript(tc: hegel.TestCase) {
  const steps = tc.draw(
    gs.arrays(gs.integers({ minValue: 0, maxValue: 3 }), {
      minSize: 1,
      maxSize: 14,
    })
  );
  const turnIds = tc.draw(gs.booleans());
  const turnOfTool = new Map<string, number>();
  const updates = new Map<string, number>();
  let turn = 0;
  const script: ScriptEvent[] = steps.map((step) => {
    if (step === 0) {
      turn += 1;
      return {
        type: "turn_input",
        data: { provenance: "human", content: `prompt ${String(turn)}` },
        ...(turnIds ? { turn: `turn-${String(turn)}` } : {}),
      };
    }
    const tool = `tool-${String(step)}`;
    const owner = turnOfTool.get(tool) ?? turn;
    turnOfTool.set(tool, owner);
    const version = updates.get(tool) ?? 0;
    updates.set(tool, version + 1);
    return {
      type: "tool_call",
      data: {
        tool_call_id: tool,
        name: "Read",
        input: { path: `v${String(version)}` },
        status: "running",
      },
      ...(turnIds ? { turn: `turn-${String(owner)}` } : {}),
    };
  });
  const expected = new Map<number, string[]>();
  for (let index = 0; index <= turn; index++)
    expected.set(index, index ? [`prompt ${String(index)}`] : []);
  for (const [tool, owner] of [...turnOfTool].sort())
    expected.get(owner)?.push(tool);
  return {
    logs: clockedLogs(tc, script),
    finals: [...updates].map(([tool, count]): [string, string] => [
      tool,
      `v${String(count - 1)}`,
    ]),
    turns: [...expected.values()]
      .filter((members, index) => index > 0 || members.length > 0)
      .map((members) => JSON.stringify(members)),
  };
}

test("tools stay in their prompt's turn, with their latest arguments, whatever the clocks", () => {
  hegel.test((tc) => {
    const { logs, finals, turns } = drawTurnScript(tc);
    for (const [path, view] of deliveryPaths(tc, logs)) {
      check(same(renderedTurns([...view]), turns), `${path} turns differ`);
      const inputs = new Map(
        parseSessionLogs([...view]).flatMap((event) =>
          event.kind === "tool_call"
            ? [[event.toolId, JSON.stringify(event.input)] as const]
            : []
        )
      );
      check(
        finals.every(
          ([tool, version]) =>
            inputs.get(tool) === JSON.stringify({ path: version })
        ),
        `${path} lost a tool's latest arguments`
      );
    }
  });
});

const TERMINALS = [
  undefined,
  ["turn_finished", { status: "completed" }, "completed"],
  ["turn_finished", { status: "cancelled" }, "interrupted"],
  ["error", { message: "provider failed" }, "interrupted"],
] as const;

function appendLifecycleTurn(
  tc: hegel.TestCase,
  turn: number,
  script: ScriptEvent[]
) {
  const turnId = `turn-${String(turn)}`;
  script.push({
    type: "turn_input",
    data: { provenance: "human", content: `prompt ${String(turn)}` },
    turn: turnId,
  });
  const body = tc.draw(
    gs.arrays(gs.integers({ minValue: 0, maxValue: 2 }), { maxSize: 6 })
  );
  let text = "";
  for (const [index, part] of body.entries()) {
    if (part === 0) {
      script.push({
        type: "tool_call",
        data: {
          tool_call_id: `tool-${String(turn)}-${String(index % 2)}`,
          name: "Read",
          input: {},
        },
        turn: turnId,
      });
      continue;
    }
    const delta = `${String(turn)}.${String(index)} `;
    text += delta;
    script.push({
      type: "text",
      data: { text: delta },
      turn: turnId,
      item: `message-${String(turn)}`,
    });
  }
  const terminal =
    TERMINALS[tc.draw(gs.integers({ minValue: 0, maxValue: 3 }))];
  if (terminal)
    script.push({ type: terminal[0], data: terminal[1], turn: turnId });
  return text ? { text, lifecycle: terminal?.[2] } : undefined;
}

test("text keeps its deltas and terminal lifecycle whatever the clocks", () => {
  hegel.test((tc) => {
    const count = tc.draw(gs.integers({ minValue: 1, maxValue: 3 }));
    const script: ScriptEvent[] = [];
    const messages: { text: string; lifecycle?: string | undefined }[] = [];
    for (let turn = 1; turn <= count; turn++) {
      const message = appendLifecycleTurn(tc, turn, script);
      if (message) messages.push(message);
    }
    for (const [path, view] of deliveryPaths(tc, clockedLogs(tc, script))) {
      const shown = parseSessionLogs([...view]).flatMap((event) =>
        event.kind === "assistant_message" ? [event] : []
      );
      check(shown.length === messages.length, `${path} message count`);
      for (const [index, expected] of messages.entries()) {
        const message = shown.shift();
        check(message?.text === expected.text, `${path} text ${String(index)}`);
        if (expected.lifecycle)
          check(
            message?.lifecycle === expected.lifecycle,
            `${path} lifecycle ${String(index)}: ${String(message?.lifecycle)}`
          );
      }
    }
  });
});
