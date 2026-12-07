import { useRetainedEventListener } from "./useRetainedEventListener";
import { retainedProject } from "../query/retainedProject";
import { getConnectionGeneration } from "../stores/projectSelection";
import { commands } from "../bindings";
import { upsertStepExecutionInQueryCache } from "../query";

/** Options for the step execution change listener hook */
interface UseStepExecutionChangeListenerOptions {
  /** Whether the listener is enabled (default: true) */
  enabled?: boolean;
}

/**
 * Hook that listens to StepExecutionChangedEvent from Tauri and applies entity data
 * directly to the execution query cache. No REST refetch is needed when WS
 * payloads carry the full entity.
 *
 * @param options - Configuration options for the listener
 */
export function useStepExecutionChangeListener(
  options: UseStepExecutionChangeListenerOptions = {}
) {
  const { enabled = true } = options;

  useRetainedEventListener(
    "stepExecutionChangedEvent",
    (payload) => {
      const { scope } = payload;

      const {
        execution_id,
        task_id,
        task_run_id,
        status,
        change_type,
        execution,
      } = payload;

      console.debug(
        `[StepExecutionChangeListener] Execution ${execution_id.slice(0, 6)} ${change_type}: ${status}`
      );

      if (execution) {
        upsertStepExecutionInQueryCache(execution, {
          taskId: task_id,
          taskRunId: task_run_id || execution.task_run_id,
          scope,
        });
        return;
      }

      if (!task_id) return;
      const connection = getConnectionGeneration();
      void commands
        .getTaskExecutions(task_id, scope)
        .then((result) => {
          if (
            connection !== getConnectionGeneration() ||
            !retainedProject({ scope })
          )
            return;
          if (result.status !== "ok") return;
          for (const fetchedExecution of result.data) {
            upsertStepExecutionInQueryCache(fetchedExecution, {
              taskId: task_id,
              taskRunId: fetchedExecution.task_run_id ?? null,
              scope,
            });
          }
        })
        .catch(() => {});
    },
    enabled
  );
}
