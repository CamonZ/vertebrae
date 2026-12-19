import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { activityLabel, activitySummary, groupToolMessages } from "./grouping";
import type { Message } from "../types";
import type { ActivityAnalysis } from "./types";

const kinds = ["tool", "user", "agent", "system", "spawn", "error", "wait", "activity"] as const;

function mkMessage(kind: (typeof kinds)[number], idx: number): Message {
  const evt = `event-${String(idx)}`;
  if (kind === "spawn") return { type: kind, evt, thread: { id: evt, turns: [] } };
  if (kind === "activity") return { type: kind, evt, variant: "progress", label: "Work", text: "" };
  return { type: kind, evt };
}

test("grouping preserves identities, order, and maximal contiguous tool runs", () =>
  hegel.test((tc) => {
    const input = tc.draw(gs.arrays(gs.sampledFrom(kinds), { maxSize: 40 })).map(mkMessage);
    const groups = groupToolMessages(input);
    const flattened = groups.flatMap((g) => (Array.isArray(g) ? g : [g]));
    expect(flattened).toHaveLength(input.length);
    flattened.forEach((m, i) => { expect(m).toBe(input.at(i)); });
    let cursor = 0;
    for (const g of groups) {
      if (Array.isArray(g)) {
        expect(g.length).toBeGreaterThan(0);
        expect(cursor === 0 || input.at(cursor - 1)?.type !== "tool").toBe(true);
        for (const m of g) { expect(m.type).toBe("tool"); expect(m).toBe(input.at(cursor++)); }
        expect(cursor === input.length || input.at(cursor)?.type !== "tool").toBe(true);
      } else {
        expect(g.type).not.toBe("tool");
        expect(g).toBe(input.at(cursor++));
      }
    }
  }, { testCases: 25 }));

test("activitySummary deduplicates in order and reports exact overflow", () =>
  hegel.test((tc) => {
    const labels = tc.draw(gs.arrays(gs.sampledFrom(["checks", "edits", "Git", "docs", "search", "web"]), { maxSize: 12 }));
    const rows: ActivityAnalysis[] = labels.map((l) => ({ operations: [{ source: "x", activities: [l], relationships: [] }] }));
    const unique = [...new Set(labels)];
    const summary = activitySummary(rows);
    expect(summary.labels).toEqual(unique.slice(0, 4));
    expect(summary.overflow).toBe(Math.max(0, unique.length - 4));
    if (unique.length > 0) expect(activityLabel(rows)).toContain(unique.at(0) ?? "");
  }, { testCases: 25 }));
