import { describe, expect, it } from "vitest";
import type { Task, TaskRunStatus } from "../../../bindings";
import { atlasWork, runRole, stepParts } from "./atlasWork";

const taskWithRun = (stepId: string | null, status: TaskRunStatus, execId: string | null = null): Pick<Task, "current_step_id" | "run_controls"> => ({
  current_step_id: stepId,
  run_controls: {
    active_run: {
      id: "r1", task_id: "t1", workflow_id: "w1", status, latest_step_execution_id: execId,
      started_at: "", updated_at: "",
    },
  } as unknown as NonNullable<Task["run_controls"]>,
});

describe("atlasWork", () => {
  it("maps run statuses to part roles and joins task runs, timings, and failures", () => {
    expect(runRole("executing")).toBe("working");
    expect(runRole("stopping")).toBe("working");
    expect(runRole("queued")).toBe("queued");
    expect(runRole("waiting")).toBe("waiting");
    expect(runRole("completed")).toBeNull();
    expect(runRole("failed")).toBeNull();

    const parts = stepParts({
      selections: new Map([
        ["p-s1", { type: "step", workflowId: "w1", stepId: "s1" }],
        ["p-s2", { type: "step", workflowId: "w1", stepId: "s2" }],
        ["p-wf", { type: "workflow", workflowId: "w1" }],
      ]),
    });
    expect(parts).toEqual(new Map([["s1", "p-s1"], ["s2", "p-s2"]]));

    const work = atlasWork({
      tasks: [taskWithRun("s1", "executing", "e1"), taskWithRun("s1", "completed", "e2")],
      parts,
      enteredAt: new Map([["e1", 1000]]),
      activity: new Map([["e1", [1100, 1200]]]),
      arrivals: new Map([["s1", 900]]),
      failed: new Map([["s2", 2]]),
    });
    expect(work.get("p-s1")).toEqual({ runs: [{ status: "working", since: 1000, activity: [1100, 1200] }], arrivedAt: 900 });
    expect(work.get("p-s2")).toEqual({ runs: [], failed: 2 });
  });
});
