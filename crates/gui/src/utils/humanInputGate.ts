import type { StepExecution, TaskRun } from "../bindings";
import { safeMs } from "./timeUtils";
import { executionHumanInput } from "./stepConfig";

export type WaitingGateKind = "human_input" | "wait_children";

export interface HumanInputGateContext {
  run: TaskRun;
  execution: StepExecution | null;
  stepName: string | null;
  role?: string | null;
  question: string | null;
  outputSchema: unknown;
  artifact: string | null;
  attempt?: number;
}

export function pickLatestExecution(run: TaskRun, executions: readonly StepExecution[]): StepExecution | null {
  if (run.latest_step_execution_id) {
    const match = executions.find((e) => e.id === run.latest_step_execution_id);
    if (match) return match;
  }
  let latest: StepExecution | null = null;
  let latestMs = Number.NEGATIVE_INFINITY;
  for (const exec of executions) {
    if (exec.task_run_id && exec.task_run_id !== run.id) continue;
    const ts = safeMs(exec.started_at);
    if (ts !== null && ts > latestMs) {
      latestMs = ts;
      latest = exec;
    }
  }
  return latest;
}

export const classifyWaitingRun = (execution: StepExecution | null): WaitingGateKind =>
  execution?.step_type === "wait_children" ? "wait_children" : "human_input";

const gateAttemptCount = (run: TaskRun, execution: StepExecution | null, executions: readonly StepExecution[]) =>
  executions.filter(
    (c) =>
      (c.task_run_id ?? run.id) === run.id &&
      c.step_name === execution?.step_name &&
      c.step_type === "human_input"
  ).length || 1;

const configFields = (execution: StepExecution | null) => {
  const config = executionHumanInput(execution);
  return {
    role: config?.role ?? null,
    question: config?.question ?? null,
    outputSchema: config?.output_schema ?? null,
    artifact: config?.artifact ?? null,
  };
};

export function resolveHumanInputGate(
  run: TaskRun | null | undefined,
  executions: readonly StepExecution[]
): HumanInputGateContext | null {
  if (run?.status !== "waiting") return null;
  const execution = pickLatestExecution(run, executions);
  if (classifyWaitingRun(execution) !== "human_input") return null;
  return {
    run,
    execution,
    stepName: execution?.step_name ?? null,
    ...configFields(execution),
    attempt: gateAttemptCount(run, execution, executions),
  };
}
