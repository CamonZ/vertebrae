import { expect, it } from "vitest";
import type { StepExecution, TaskRunStatus } from "../../bindings";
import { createMockStepExecution } from "../../test/test-utils";
import { followState } from "./followState";

const attempt = (
  step_type: string,
  status: StepExecution["status"]
): StepExecution =>
  createMockStepExecution({ id: "a", completed_at: null, step_type, status });

it.each<[string, StepExecution["status"], TaskRunStatus, string]>([
  ["stop", "completed", "stopped", "stopped"],
  ["finish", "completed", "completed", "finished"],
  ["execute", "failed", "executing", "failed"],
  ["execute", "completed", "executing", "completed"],
  ["execute", "in_progress", "stopped", "stopped"],
  ["execute", "in_progress", "failed", "failed"],
  ["human_input", "in_progress", "waiting", "waiting_answer"],
  ["wait_children", "in_progress", "waiting", "waiting_children"],
  ["execute", "in_progress", "executing", "working"],
])(
  "a %s attempt (%s) in a %s run is %s",
  (stepType, status, runStatus, expected) => {
    expect(followState(attempt(stepType, status), { status: runStatus })).toBe(
      expected
    );
  }
);
