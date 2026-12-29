import { expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ChatMessage } from "../../stores/chatStore";
import { required } from "../../test/required";
import { chatMessagesToThread } from "./chatMessagesToThread";
import {
  countRows,
  findRow,
  sliceRows,
  type TranscriptItem,
} from "./transcriptRows";

type Kind = "user" | "assistant" | "tool" | "permission";

const at = "2026-01-01T00:00:00Z";
const message = (kind: Exclude<Kind, "permission">, n: number): ChatMessage =>
  kind === "user"
    ? {
        kind,
        inputId: `input-${String(n)}`,
        text: `row ${String(n)}`,
        timestamp: at,
      }
    : kind === "assistant"
      ? {
          kind,
          itemId: `item-${String(n)}`,
          text: `row ${String(n)}`,
          timestamp: at,
        }
      : {
          kind: "tool_call",
          toolName: "Read",
          toolId: `row ${String(n)}`,
          input: "{}",
          timestamp: at,
        };

/** Permissions stand alone and split the rows around them into threads. */
function transcript(kinds: readonly Kind[]): TranscriptItem[] {
  const items: TranscriptItem[] = [];
  let run: ChatMessage[] = [];
  const flush = () => {
    if (run.length)
      items.push({
        kind: "thread",
        thread: chatMessagesToThread(run, { assistantLabel: "Agent" }),
      });
    run = [];
  };
  kinds.forEach((kind, n) => {
    if (kind !== "permission") run.push(message(kind, n));
    else {
      flush();
      items.push({ kind });
    }
  });
  flush();
  return items;
}
const rows = (items: readonly TranscriptItem[]) =>
  items.flatMap((item): unknown[] =>
    item.kind === "thread"
      ? item.thread.turns.flatMap((turn) => turn.messages)
      : [item]
  );
const isTool = (row: unknown) =>
  (row as { type?: string } | undefined)?.type === "tool";

it("a slice is one run of rows that covers its range and never cuts a tool group", () => {
  hegel.test(
    (tc) => {
      const kinds = tc.draw(
        gs.arrays(
          gs.sampledFrom(["user", "assistant", "tool", "permission"] as const),
          { maxSize: 40 }
        )
      );
      const items = transcript(kinds);
      const all = rows(items);
      expect(countRows(items)).toBe(all.length);
      const start = tc.draw(gs.integers({ minValue: -3, maxValue: 42 }));
      const end = tc.draw(gs.booleans())
        ? Infinity
        : start + tc.draw(gs.integers({ minValue: 0, maxValue: 42 }));

      const sliced = sliceRows(items, { start, end });
      const shown = rows(sliced);
      const wanted = all.slice(Math.max(0, start), Math.max(0, end));
      if (wanted.length === 0) {
        expect(shown).toEqual([]);
        return;
      }
      const first = all.indexOf(required(shown[0]));
      expect(shown).toEqual(all.slice(first, first + shown.length));
      for (const row of wanted) expect(shown).toContain(row);
      // Only tool rows are added, and only to finish a group.
      for (const row of shown)
        if (!wanted.includes(row)) expect(isTool(row)).toBe(true);
      const turnOf = (row: unknown) =>
        items
          .flatMap((item) => (item.kind === "thread" ? item.thread.turns : []))
          .find((turn) => turn.messages.some((other) => other === row));
      for (const [inside, outside] of [
        [first, first - 1],
        [first + shown.length - 1, first + shown.length],
      ] as const)
        if (isTool(all[inside]) && isTool(all[outside]))
          expect(turnOf(all[inside])).not.toBe(turnOf(all[outside]));
    },
    { testCases: 300 }
  );
});

it("whole turns keep their identity, so mounting more rows does not render them again", () => {
  const items = transcript(
    Array.from({ length: 30 }, (_, n) => (n % 2 ? "assistant" : "user"))
  );
  const turns = (sliced: readonly TranscriptItem[]) =>
    sliced.flatMap((item) => (item.kind === "thread" ? item.thread.turns : []));
  const small = turns(sliceRows(items, { start: 20, end: Infinity }));
  const large = turns(sliceRows(items, { start: 10, end: Infinity }));
  expect(small.length).toBeGreaterThan(3);
  for (const turn of small.slice(1)) expect(large).toContain(turn);
  expect(sliceRows(items, { start: 0, end: Infinity })).toEqual(items);
});

it("finds rows by the key they render with", () => {
  const items = transcript([
    "user",
    "assistant",
    "permission",
    "tool",
    "assistant",
  ]);
  expect(findRow(items, "agent:item-1")).toBe(1);
  expect(findRow(items, "agent:item-4")).toBe(4);
  expect(findRow(items, "user:input-0")).toBe(0);
  expect(findRow(items, "agent:missing")).toBe(-1);
});
