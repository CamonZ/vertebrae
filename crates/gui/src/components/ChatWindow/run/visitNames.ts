import type { ExecutionStatus, RunExecution } from "../../../bindings";
import type { HearthRunState } from "../../../utils/runState";

export interface VisitName {
  step: string;
  /** Tells this visit from others to the same step; null when it is the only one. */
  repeat: string | null;
}

type NamedExecution = Pick<
  RunExecution,
  "id" | "step_id" | "step_name" | "attempt"
>;

/** Names each visit by its step, counting returns to the step and retries of a visit. */
export function visitNames(
  executions: readonly NamedExecution[]
): ReadonlyMap<string, VisitName> {
  const visits = new Map<string, number>();

  const numbered = executions.map((execution) => {
    const step = execution.step_id ?? execution.step_name;
    const visit = Math.max(
      1,
      (visits.get(step) ?? 0) + (execution.attempt > 1 ? 0 : 1)
    );
    visits.set(step, visit);
    return { execution, step, visit };
  });

  return new Map(
    numbered.map(({ execution, step, visit }) => {
      const total = visits.get(step) ?? 1;
      const repeat = [
        total > 1 ? `Visit ${String(visit)} of ${String(total)}` : null,
        execution.attempt > 1 ? `Retry ${String(execution.attempt - 1)}` : null,
      ].filter(Boolean);

      return [
        execution.id,
        { step: execution.step_name, repeat: repeat.join(" · ") || null },
      ];
    })
  );
}

const EXECUTION_STATE: Record<
  ExecutionStatus,
  { state: HearthRunState; label: string }
> = {
  in_progress: { state: "running", label: "Running" },
  cancelling: { state: "stopping", label: "Stopping" },
  completed: { state: "completed", label: "Completed" },
  failed: { state: "failed", label: "Failed" },
  cancelled: { state: "stopped", label: "Stopped" },
};

export function executionState({
  status,
  step_type,
}: Pick<RunExecution, "status" | "step_type">) {
  // Like its run, a step that asks a person is parked rather than running.
  if (step_type === "human_input" && status === "in_progress")
    return { state: "waiting", label: "Waiting" } as const;

  return EXECUTION_STATE[status];
}
