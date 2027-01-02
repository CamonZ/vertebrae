import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { BlockingStep, Obstacle, RequestedPlacement, TaskPlacement } from "../../bindings";
import { blockingStep } from "../../test/blockingStep";
import { changeFrom, eligibilityOf, explainObstacle, heldByWorktree, launchBlockers, obstaclesAt, reportAges, sharedRequirements } from "./placement";

const LOCATIONS = ["studio", "attic", "cellar"];
const OBSTACLES: Obstacle[] = [
  { kind: "offline" },
  { kind: "project_disabled" },
  { kind: "project_undecided" },
  { kind: "checkout_missing" },
  { kind: "checkout_not_ready" },
  { kind: "draining" },
  { kind: "degraded" },
  { kind: "missing_capability", requirement: "tool:xcode" },
  { kind: "cannot_launch", steps: [blockingStep()] },
  { kind: "saturated" },
  { kind: "resources_unknown", resources: ["memory_mib"] },
  { kind: "inputs_unavailable" },
  { kind: "insufficient_resources", resources: ["memory_mib", "accelerator:cuda"] },
];

function drawPlacement(tc: hegel.TestCase, id: string): TaskPlacement {
  const pin = tc.draw(gs.sampledFrom([null, ...LOCATIONS]));
  const owner = tc.draw(gs.sampledFrom([null, ...LOCATIONS]));

  return {
    task_id: id,
    key: null,
    title: id,
    requested: pin ? { kind: "pinned", location_id: pin } : { kind: "automatic" },
    resolved: owner ? { daemon_id: `${owner}-daemon`, location_id: owner, name: owner } : null,
    worktree_path: tc.draw(gs.sampledFrom([null, "/work"])),
    requirements: tc.draw(gs.sampledFrom([[], ["tool:xcode"], ["os:macos", "tool:xcode"], ["tool:xcode", "os:macos"]])),
    requirements_enforced: true,
    has_active_run: tc.draw(gs.booleans()),
    candidates: LOCATIONS.map((location) => ({
      location_id: location,
      name: location,
      considered: (!pin || pin === location) && (!owner || owner === location),
      last_reported_at: null,
      obstacles: tc.draw(gs.arrays(gs.sampledFrom(OBSTACLES), { maxSize: 2 })),
    })),
  };
}

function drawRequest(tc: hegel.TestCase): RequestedPlacement | null {
  const choice = tc.draw(gs.sampledFrom([null, "automatic", ...LOCATIONS]));
  if (!choice) return null;
  return choice === "automatic" ? { kind: "automatic" } : { kind: "pinned", location_id: choice };
}

describe("task placement", () => {
  test("names exactly the locations that can take the task, and never calls a task blocked that has one", () => {
    hegel.test((tc) => {
      const placement = drawPlacement(tc, "task");
      const open = placement.candidates.filter((each) => each.considered && each.obstacles.length === 0);

      const { state, text } = eligibilityOf(placement);

      if (placement.has_active_run) {
        expect(state).toBe("locked");
      } else {
        expect(state).toBe(open.length > 0 ? "eligible" : "blocked");
        const named = LOCATIONS.filter((name) => text.includes(name));
        const allowed = placement.candidates.filter((each) => each.considered);
        const hopeless = ["project_disabled", "checkout_missing"];
        const hosting = allowed.filter((each) => each.obstacles.every(({ kind }) => !hopeless.includes(kind)));
        const closest = hosting.length > 0 ? hosting : allowed;
        expect(named).toEqual((open.length > 0 ? open : closest).map(({ name }) => name));
      }
    }, { testCases: 200 });
  });

  test("an active run only reports launch problems while no location can go on", () => {
    hegel.test((tc) => {
      const placement = drawPlacement(tc, "task");
      const allowed = placement.candidates.filter((each) => each.considered);
      const held = placement.has_active_run && allowed.every(({ obstacles }) => obstacles.length > 0);

      const text = launchBlockers(placement);

      for (const { name, obstacles, considered } of placement.candidates) {
        const unable = obstacles.some(({ kind }) => kind === "cannot_launch");
        expect(text.includes(`${name} (Ticket › Implement: `)).toBe(held && considered && unable);
      }
    }, { testCases: 200 });
  });

  test("names each step a location cannot launch once, grouped by the reason", () => {
    const explain = (...steps: Partial<BlockingStep>[]) =>
      explainObstacle({ kind: "cannot_launch", steps: steps.map(blockingStep) });

    expect(explain({}, { step_name: "Review" }, {}, { step_name: "Ship", problem: "model_unsupported" })).toBe(
      "Ticket › Implement, Ticket › Review: antigravity_wf through acp is not set up there; " +
        "Ticket › Ship: antigravity_wf through acp does not offer the model gemini-pro"
    );

    const problems = ["missing", "unavailable", "unknown", "stale", "operation_unsupported", "model_unsupported", "unrecognized"] as const;
    expect(new Set(problems.map((problem) => explain({ problem }))).size).toBe(problems.length);
    expect(explain()).toBe("it cannot launch some steps of the workflow");
  });

  test("a worktree is only left behind when asked, and only for a task it holds back", () => {
    hegel.test((tc) => {
      const count = tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));
      const placements = Array.from({ length: count }, (_, index) => drawPlacement(tc, `task-${String(index)}`));
      const requested = drawRequest(tc);
      const requirements = tc.draw(gs.sampledFrom([null, "", " Tool:Xcode, os:macos,, tool:xcode "]));
      const leaveWorktrees = tc.draw(gs.booleans());

      const change = changeFrom({ requested, requirements, leaveWorktrees }, placements);

      // The rule Sacrum applies before it accepts a pin.
      const conflicts = (placement: TaskPlacement, target: string) => {
        const owner = placement.resolved?.location_id ?? null;
        if (!owner && !placement.worktree_path) return false;
        const pin = placement.requested.kind === "pinned" ? placement.requested.location_id : null;
        return owner !== target && !(owner === null && pin === target);
      };
      const held = placements.filter((placement) => {
        if (requested?.kind === "pinned") return conflicts(placement, requested.location_id);
        return requested !== null && Boolean(placement.resolved ?? placement.worktree_path);
      });
      expect(heldByWorktree(placements, requested)).toEqual(held);

      if (count === 0 || (requested === null && requirements === null)) {
        expect(change).toBeNull();
      } else {
        expect(change).toEqual({
          requested,
          requirements: requirements === null ? null : requirements === "" ? [] : ["tool:xcode", "os:macos"],
          release_workspace: leaveWorktrees && held.length > 0,
        });
      }
    }, { testCases: 300 });
  });

  test("requirements are shared whatever their order, and unknown when they differ", () => {
    hegel.test((tc) => {
      const placements = [drawPlacement(tc, "a"), drawPlacement(tc, "b")];
      const [a = "", b = ""] = placements.map(({ requirements }) => [...requirements].sort().join(", "));

      expect(sharedRequirements(placements)).toBe(a === b ? a : null);
    }, { testCases: 100 });
  });

  test("a dropped requirement no longer stands in the way of a pin", () => {
    const placement: TaskPlacement = {
      task_id: "task",
      key: null,
      title: "task",
      requested: { kind: "automatic" },
      resolved: null,
      worktree_path: null,
      requirements: ["tool:xcode"],
      requirements_enforced: true,
      has_active_run: false,
      candidates: [{
        location_id: "attic",
        name: "Attic",
        considered: true,
        last_reported_at: null,
        obstacles: [
          { kind: "missing_capability", requirement: "tool:xcode" },
          { kind: "missing_capability", requirement: "provider:openai" },
        ],
      }],
    };
    const at = (requirements: string | null) =>
      obstaclesAt("attic", [placement], { requested: null, requirements, leaveWorktrees: false });

    expect(at(null)).toEqual(["does not have tool:xcode", "does not have provider:openai"]);
    expect(at("")).toEqual(["does not have provider:openai"]);
  });

  test("names what is short, and how old the reports behind it are", () => {
    hegel.test((tc) => {
      const placement = drawPlacement(tc, "task");
      const now = new Date("2026-12-31T10:10:00Z");
      const reported = tc.draw(gs.booleans());
      for (const candidate of placement.candidates) {
        candidate.last_reported_at = reported ? "2026-12-31T10:07:00Z" : null;
      }
      const { state, text } = eligibilityOf(placement);

      const ages = reportAges(placement, now);

      if (state !== "blocked") expect(ages).toBe("");
      const capacity = /offline|slots are taken|memory/;
      for (const { name } of placement.candidates) {
        const reasons = new RegExp(`${name} \\(([^)]*)\\)`).exec(state === "blocked" ? text : "")?.[1] ?? "";
        const age = reported ? `${name} last reported 3m ago.` : `${name} has never reported.`;
        expect(ages.includes(age)).toBe(capacity.test(reasons));
      }
    }, { testCases: 200 });
  });
});
