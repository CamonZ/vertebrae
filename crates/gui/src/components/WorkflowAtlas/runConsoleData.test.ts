import { describe, expect, it } from "vitest";
import type { PipelineSummary, Task, TaskRun } from "../../bindings";
import { formatElapsed, miniPipeline, runtimeSince, splitRunConsole } from "./runConsoleData";

const mkTask = (id: string, workflowId: string | null, stepId: string | null = null): Task =>
  ({ id, title: id, workflow_id: workflowId, current_step_id: stepId, level: "task" }) as unknown as Task;

const mkRun = (taskId: string, startedAt: string | null): TaskRun =>
  ({ id: `r-${taskId}`, task_id: taskId, status: "executing", started_at: startedAt, inserted_at: null }) as unknown as TaskRun;

describe("runConsoleData", () => {
  it("splits tasks into running and ready while dropping workflow-less tasks", () => {
    const tasks = [mkTask("t1", "wf1"), mkTask("t2", "wf1"), mkTask("t3", null)];
    const active = new Map([["t1", mkRun("t1", "2026-01-01T00:00:00Z")]]);
    const split = splitRunConsole(tasks, active);
    expect(split.running.map((r) => r.task.id)).toEqual(["t1"]);
    expect(split.ready.map((r) => r.task.id)).toEqual(["t2"]);
  });

  it("projects workflow steps into mini-pipeline segments for running vs parked tasks", () => {
    const summary: PipelineSummary = {
      workflows: [{
        id: "wf1", name: "Build", description: null, initial_step_id: "s1", kanban_column: null,
        factory_name: null, is_default: false, display_order: 0, transitions: [],
        workflow_steps: [
          { id: "s1", name: "Plan", workflow_id: "wf1", goal: null, step_order: 0, step_type: "llm_inference", transitions_to: [], transition_sessions: {}, task_counts: { epic: 0, ticket: 0, task: 0 }, pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 }, active_count: 0 },
          { id: "s2", name: "Review", workflow_id: "wf1", goal: null, step_order: 1, step_type: "human_input", transitions_to: [], transition_sessions: {}, task_counts: { epic: 0, ticket: 0, task: 0 }, pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 }, active_count: 0 },
          { id: "s3", name: "Done", workflow_id: "wf1", goal: null, step_order: 2, step_type: "finish", transitions_to: [], transition_sessions: {}, task_counts: { epic: 0, ticket: 0, task: 0 }, pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 }, active_count: 0 },
        ],
      }],
    };
    expect(miniPipeline(mkTask("t1", "wf1", "s2"), summary, true)).toEqual([
      { kind: "llm", state: "done" },
      { kind: "human", state: "running" },
      { kind: "finish", state: "queued" },
    ]);
    expect(miniPipeline(mkTask("t1", "wf1", "s2"), summary, false)[1]?.state).toBe("current");
    expect(miniPipeline(mkTask("t1", "wf1", null), summary, false).every((s) => s.state === "queued")).toBe(true);
  });

  it("formats elapsed durations and null-safe runtimeSince", () => {
    expect(formatElapsed(5_000)).toBe("5s");
    expect(formatElapsed(125_000)).toBe("2m 5s");
    expect(formatElapsed(3_720_000)).toBe("1h 2m");
    expect(runtimeSince(null, 10_000)).toBeNull();
    expect(runtimeSince("not-a-date", 10_000)).toBeNull();
    expect(runtimeSince("2026-01-01T00:00:00Z", Date.parse("2026-01-01T00:01:05Z"))).toBe("1m 5s");
  });
});
