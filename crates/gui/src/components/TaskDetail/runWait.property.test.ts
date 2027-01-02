import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { AdmissionCategory, ResolvedPlacement, StartBlocker, TaskPlacement } from "../../bindings";
import { summarizeWaits, waitReason } from "./runWait";

const CATEGORIES: AdmissionCategory[] = [
  "dependency", "owner_conflict", "missing_evidence", "health", "capacity", "internal", "unrecognized",
];
const PLACES = ["Mac", "Omarchy"];

const place = (name: string): ResolvedPlacement => ({ daemon_id: `${name}-daemon`, location_id: name, name });

function drawWaiting(tc: hegel.TestCase): { placement: TaskPlacement; blocker: StartBlocker } {
  const somewhere = () => tc.draw(gs.sampledFrom([null, ...PLACES]));
  const [pin, workspace, expected] = [somewhere(), somewhere(), somewhere()];
  const blocker: StartBlocker = {
    code: "some_code",
    category: tc.draw(gs.sampledFrom(CATEGORIES)),
    expected: expected ? place(expected) : null,
    tasks: tc.draw(gs.arrays(gs.sampledFrom(["VTB-1", "VTB-2"]), { maxSize: 2 })).map((key) => ({ id: key, key, title: null })),
    next_action: "Do something",
    automatic_retry: tc.draw(gs.booleans()),
    since: "2027-01-02T10:00:00Z",
  };
  const placement: TaskPlacement = {
    task_id: "task", key: null, title: "Task",
    requested: pin ? { kind: "pinned", location_id: pin } : { kind: "automatic" },
    resolved: workspace ? place(workspace) : null,
    worktree_path: null, requirements: [], requirements_enforced: false, has_active_run: true,
    active_run: { id: "run", status: "queued", runs_at: null, wait: { kind: "blocked", blocker } },
    candidates: PLACES.map((name) => ({
      location_id: name, name, considered: true, last_reported_at: null, obstacles: [],
    })),
  };
  return { placement, blocker };
}

test("a reason names every task waited for, and only places that really disagree", () => {
  hegel.test((tc) => {
    const { placement, blocker } = drawWaiting(tc);
    const text = waitReason(placement, blocker);

    expect(text).not.toBe("");
    if (blocker.category === "dependency") {
      for (const { key } of blocker.tasks) expect(text).toContain(key);
    }
    if (blocker.category === "owner_conflict" && blocker.expected) {
      const start = blocker.expected.name;
      const pin = placement.requested.kind === "pinned" ? placement.requested.location_id : null;
      const elsewhere = [placement.resolved?.name, pin].find((name) => name && name !== start);

      expect(text).toContain(start);
      const other = PLACES.find((name) => name !== start) ?? "";
      expect(text.includes(other)).toBe(elsewhere !== undefined);
    }
  }, { testCases: 300 });
});

test("the summary counts every waiting task exactly once", () => {
  hegel.test((tc) => {
    const count = tc.draw(gs.integers({ minValue: 0, maxValue: 6 }));
    const placements = Array.from({ length: count }, () => drawWaiting(tc).placement);
    const running: TaskPlacement[] = placements.slice(0, 1).map((placement) => ({ ...placement, active_run: null }));

    const summary = summarizeWaits([...placements, ...running]);
    const [total, parts = summary] = summary.includes(": ") ? summary.split(": ") : [];
    const counted = (parts.match(/\d+/g) ?? []).map(Number);

    expect(counted.reduce((sum, part) => sum + part, 0)).toBe(count);
    expect(total).toBe(counted.length > 1 ? `${String(count)} cannot start yet` : undefined);
  }, { testCases: 200 });
});
