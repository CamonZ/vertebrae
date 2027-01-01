import { useUIStore } from "../stores/uiStore";
import type { ProjectScope, TaskRun, TaskSubtreeRunTarget } from "../bindings";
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
  return useChatStore.getState().openRunPane({ taskId, runId }, { scrollToThreadId: threadId ?? null, showSteps: true });
}

export async function resolveTaskRunTarget(
  taskId: string,
  fallbackTarget?: TaskSubtreeRunTarget | null,
  scope?: ProjectScope | null
): Promise<RunInChatTarget | null> {
  const resolvedScope = scope === undefined ? getSelectedProjectScope() : scope;

  const runs = await queryClient.fetchQuery<TaskRun[]>({
    ...taskRunsQueryOptions(resolvedScope, taskId),
    staleTime: 0,
  });

  const own = selectActiveTaskRun(runs) ?? sortRunsNewestFirst(runs).at(0);
  if (own) return { taskId, runId: own.id };

  return fallbackTarget
    ? { taskId: fallbackTarget.task_id, runId: fallbackTarget.task_run_id }
    : null;
}
