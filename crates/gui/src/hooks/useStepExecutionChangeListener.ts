import { useRetainedEventListener } from "./useRetainedEventListener";
import { retainedProject } from "../query/retainedProject";
import { getConnectionGeneration } from "../stores/projectSelection";
import { commands } from "../bindings";
import {
  invalidateSubtreeExecutionSummaries,
  reloadExecutionHistory,
  upsertStepExecutionInQueryCache,
} from "../query";

export function useStepExecutionChangeListener({ enabled = true }: { enabled?: boolean } = {}) {
  useRetainedEventListener(
    "stepExecutionChangedEvent",
    ({ scope, execution_id, task_id, task_run_id, status, change_type, execution }) => {
      console.debug(`[StepExecutionChangeListener] Execution ${execution_id.slice(0, 6)} ${change_type}: ${status}`);

      const runId = task_run_id || execution?.task_run_id;
      if (runId) reloadExecutionHistory(scope, runId, execution_id);

      if (change_type === "Created" || !execution) {
        invalidateSubtreeExecutionSummaries(scope);
      }

      if (execution) {
        upsertStepExecutionInQueryCache(execution, {
          taskId: task_id,
          taskRunId: (task_run_id || execution.task_run_id) ?? null,
          scope,
        });
        return;
      }

      if (!task_id) return;

      const connection = getConnectionGeneration();
      void commands
        .getTaskExecutions(task_id, scope)
        .then((result) => {
          if (connection !== getConnectionGeneration() || !retainedProject({ scope }) || result.status !== "ok") return;
          for (const fetched of result.data) {
            upsertStepExecutionInQueryCache(fetched, { taskId: task_id, taskRunId: fetched.task_run_id ?? null, scope });
          }
        })
        .catch(() => undefined);
    },
    enabled
  );
}
