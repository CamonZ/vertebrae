import type { StepExecution, TaskRun } from "../../bindings";

/** Where a followed run stands at one recorded attempt. */
export type FollowState =
  | "working"
  | "waiting_answer"
  | "waiting_children"
  | "completed"
  | "finished"
  | "failed"
  | "stopped"
  | "pending";

export const FOLLOW_STATE_LABEL: Record<FollowState, string> = {
  working: "Working",
  waiting_answer: "Waiting for answer",
  waiting_children: "Waiting for children",
  completed: "Completed",
  finished: "Finished",
  failed: "Failed",
  stopped: "Stopped",
  pending: "Pending",
};

/**
 * The state of one attempt, from its step type and status and the run's
 * status. Step names never take part.
 */
export function followState(
  execution: StepExecution,
  run: Pick<TaskRun, "status">
): FollowState {
  if (execution.step_type === "stop" && run.status === "stopped")
    return "stopped";
  if (execution.step_type === "finish" && execution.status === "completed")
    return "finished";
  if (execution.status === "failed") return "failed";
  if (execution.status === "completed") return "completed";
  if (run.status === "stopped") return "stopped";
  if (run.status === "failed") return "failed";
  if (execution.step_type === "human_input") return "waiting_answer";
  if (execution.step_type === "wait_children") return "waiting_children";
  return execution.status === "in_progress" ? "working" : "pending";
}
