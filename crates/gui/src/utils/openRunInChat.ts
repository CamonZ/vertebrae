import { useUIStore } from "../stores/uiStore";
import type { StepExecution, TaskRun } from "../bindings";
import { queryClient, taskRunsQueryOptions } from "../query";
import { sortRunsNewestFirst, selectActiveTaskRun } from "../hooks/useTaskRuns";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { useChatStore } from "../stores/chatStore";

export interface RunInChatTarget {
  taskId: string;
  runId: string;
  threadId?: string | null;
}

export function openRunInChat({ taskId, runId, threadId }: RunInChatTarget) {
  useUIStore.getState().setChatPanelPresentation("expanded");
  return useChatStore.getState().openRunPane({ taskId, runId }, { scrollToThreadId: threadId ?? null });
}

export async function resolveTaskRunTarget(
  taskId: string,
  subtreeExecutions: readonly StepExecution[] = []
): Promise<RunInChatTarget | null> {
  const runs = await queryClient.fetchQuery<TaskRun[]>({
    ...taskRunsQueryOptions(getSelectedProjectScope(), taskId),
    staleTime: 0,
  });
  const own = selectActiveTaskRun(runs) ?? sortRunsNewestFirst(runs).at(0);
  if (own) return { taskId, runId: own.id };

  const newest = [...subtreeExecutions]
    .filter((e) => e.task_run_id)
    .sort((a, b) => b.started_at.localeCompare(a.started_at))
    .at(0);
  return newest?.task_run_id ? { taskId: newest.task_id, runId: newest.task_run_id } : null;
}
