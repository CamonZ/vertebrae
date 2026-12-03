import { describe, expect, it } from "vitest";
import type { Task, TaskRun, TaskRunStatus } from "../../../bindings";
import { atlasWork, runRole, stepParts } from "./atlasWork";

const run = (status: TaskRunStatus, exec: string | null = null) =>
  ({ status, latest_step_execution_id: exec }) as TaskRun;
const task = (
  step: string | null,
  status?: TaskRunStatus,
  exec: string | null = null
) =>
  ({
    current_step_id: step,
    run_controls: status ? { active_run: run(status, exec) } : null,
  }) as Pick<Task, "current_step_id" | "run_controls">;

const parts = new Map([
  ["s1", "p1"],
  ["s2", "p2"],
]);
const empty = new Map();
const input = (tasks: ReturnType<typeof task>[], extra = {}) =>
  atlasWork({
    tasks,
    parts,
    enteredAt: empty,
    activity: empty,
    arrivals: empty,
    ...extra,
  });

describe("the Atlas's live work", () => {
  it("reads the published run status", () => {
    expect(runRole("executing")).toBe("working");
    expect(runRole("stopping")).toBe("working");
    expect(runRole("queued")).toBe("queued");
    expect(runRole("waiting")).toBe("waiting");
    for (const s of ["stopped", "completed", "failed"] as const)
      expect(runRole(s)).toBeNull();
  });

  it("puts each active run on its task's current step part", () => {
    const work = input([
      task("s1", "executing", "e1"),
      task("s1", "queued"),
      task("s2", "waiting", "e2"),
      task("s2", "completed"),
      task("s3", "executing"), // a step with no part (collapsed station)
      task("s1"), // parked: no run
    ]);
    expect([...work.keys()]).toEqual(["p1", "p2"]);
    expect(work.get("p1")!.runs.map((r) => r.status)).toEqual([
      "working",
      "queued",
    ]);
    expect(work.get("p2")!.runs.map((r) => r.status)).toEqual(["waiting"]);
  });

  it("joins entry times, activity and arrivals by execution and step", () => {
    const work = input([task("s1", "executing", "e1")], {
      enteredAt: new Map([["e1", 100]]),
      activity: new Map([["e1", [150, 180]]]),
      arrivals: new Map([["s1", 90]]),
    });
    expect(work.get("p1")).toEqual({
      runs: [{ status: "working", since: 100, activity: [150, 180] }],
      failed: undefined,
      arrivedAt: 90,
    });
  });

  it("has a slot for per-step failures, empty until the backend reports them", () => {
    expect(input([]).size).toBe(0);
    const work = input([], { failed: new Map([["s2", 3]]) });
    expect(work.get("p2")).toMatchObject({ runs: [], failed: 3 });
  });

  it("maps step ids to step parts from the canvas selections", () => {
    const map = stepParts({
      selections: new Map([
        ["a", { type: "step", workflowId: "w", stepId: "s1" }],
        ["b", { type: "workflow", workflowId: "w" }],
      ]),
    });
    expect([...map]).toEqual([["s1", "a"]]);
  });
});
