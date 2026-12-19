import { describe, it, expect } from "vitest";
import type { StepExecution, TaskRun } from "../bindings";
import { classifyWaitingRun, pickLatestExecution, resolveHumanInputGate } from "./humanInputGate";

const makeRun = (overrides: Partial<TaskRun> & { id: string }): TaskRun => ({
  task_id: "task-1",
  project_id: "project-1",
  user_id: null,
  status: "waiting",
  max_concurrency: null,
  started_at: "2026-05-08T10:00:00Z",
  ended_at: null,
  stop_requested_at: null,
  latest_step_execution_id: null,
  outcome_kind: null,
  outcome_context: null,
  parent_task_run_id: null,
  root_task_run_id: null,
  triggered_by_step_execution_id: null,
  inserted_at: null,
  updated_at: null,
  ...overrides,
});

function makeExec(
  overrides: Partial<Omit<StepExecution, "step_type">> & { id: string; step_type?: string | null | undefined }
): StepExecution {
  const { step_type, ...rest } = overrides;
  const hasStepType = Object.prototype.hasOwnProperty.call(overrides, "step_type");
  return {
    task_id: "task-1",
    task_run_id: "run-1",
    workflow_id: "wf-1",
    step_name: "implement",
    started_at: "2026-05-08T10:00:00Z",
    completed_at: null,
    status: "in_progress",
    config: null,
    output: null,
    context: null,
    transition_result: null,
    model_used: null,
    model_provider: null,
    token_usage: null,
    cost_usd: null,
    duration_ms: null,
    handoff: null,
    session_id: null,
    ...rest,
    ...(hasStepType ? (step_type !== undefined ? { step_type } : {}) : { step_type: "human_input" }),
  };
}

describe("classifyWaitingRun", () => {
  it("classifies by step_type regardless of step_name and defaults absent/missing to human_input", () => {
    expect(classifyWaitingRun(makeExec({ id: "e-1", step_name: "wait", step_type: "wait_children" }))).toBe("wait_children");
    expect(classifyWaitingRun(makeExec({ id: "e-1", step_name: "wait_children", step_type: "human_input" }))).toBe("human_input");
    expect(classifyWaitingRun(makeExec({ id: "e-1", step_name: "wait_children", step_type: undefined }))).toBe("human_input");
    expect(classifyWaitingRun(makeExec({ id: "e-1", step_name: "review", step_type: undefined }))).toBe("human_input");
    expect(classifyWaitingRun(null)).toBe("human_input");
  });
});

describe("pickLatestExecution", () => {
  it("prefers latest_step_execution_id, falls back to newest started_at for the same run, or null", () => {
    const execs = [
      makeExec({ id: "e-old", started_at: "2026-05-08T09:00:00Z" }),
      makeExec({ id: "e-target", started_at: "2026-05-08T08:00:00Z" }),
      makeExec({ id: "e-new", started_at: "2026-05-08T11:00:00Z" }),
    ];
    expect(pickLatestExecution(makeRun({ id: "run-1", latest_step_execution_id: "e-target" }), execs)?.id).toBe("e-target");
    expect(pickLatestExecution(makeRun({ id: "run-1" }), execs)?.id).toBe("e-new");
    expect(
      pickLatestExecution(makeRun({ id: "run-1" }), [
        makeExec({ id: "e-other", task_run_id: "run-2", started_at: "2026-05-08T11:00:00Z" }),
        makeExec({ id: "e-mine", started_at: "2026-05-08T10:00:00Z" }),
      ])?.id
    ).toBe("e-mine");
    expect(pickLatestExecution(makeRun({ id: "run-1" }), [])).toBeNull();
  });
});

describe("resolveHumanInputGate", () => {
  it("returns null for non-waiting or wait_children runs", () => {
    expect(resolveHumanInputGate(makeRun({ id: "run-1", status: "executing" }), [makeExec({ id: "e-1", step_name: "review" })])).toBeNull();
    expect(
      resolveHumanInputGate(
        makeRun({ id: "run-1", latest_step_execution_id: "e-1" }),
        [makeExec({ id: "e-1", step_name: "wait", step_type: "wait_children" })]
      )
    ).toBeNull();
  });

  it("returns gate context with or without rendered config and when executions are empty", () => {
    const basic = resolveHumanInputGate(
      makeRun({ id: "run-1", latest_step_execution_id: "e-1" }),
      [makeExec({ id: "e-1", step_name: "approval" })]
    );
    expect(basic).toMatchObject({
      run: { id: "run-1" },
      execution: { id: "e-1" },
      stepName: "approval",
      question: null,
      role: null,
      outputSchema: null,
      artifact: null,
    });

    const schema = { type: "object", required: ["decision"] };
    const configured = resolveHumanInputGate(makeRun({ id: "run-1" }), [
      makeExec({
        id: "e-1",
        step_name: "approval",
        config: { version: 2, role: "Release manager", question: "Ship v2?", artifact: "decision", output_schema: schema },
      }),
    ]);
    expect(configured).toMatchObject({
      question: "Ship v2?",
      role: "Release manager",
      outputSchema: schema,
      artifact: "decision",
    });

    expect(resolveHumanInputGate(makeRun({ id: "run-1" }), [])).not.toBeNull();
  });
});
