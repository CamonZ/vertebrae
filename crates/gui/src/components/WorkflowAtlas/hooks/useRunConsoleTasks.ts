import { useQuery } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo } from "react";
import { commands, events, type Task } from "../../../bindings";
import { errorMessage, queryClient, queryKeys, unwrapCommand } from "../../../query";
import { isSelectedProject, listenSelectedProject, useSelectedProjectScope } from "../../../stores/projectSelection";

const REFRESH_DEBOUNCE_MS = 150;

export interface UseRunConsoleTasksResult {
  tasks: Task[];
  isLoading: boolean;
  error: string | null;
  refetch: () => void;
}

export function useRunConsoleTasks(): UseRunConsoleTasksResult {
  const viewScope = useSelectedProjectScope();
  const queryKey = useMemo(() => queryKeys.tasks.ready(viewScope), [viewScope]);
  const { data, error, isLoading, refetch: refetchQuery } = useQuery({
    queryKey,
    queryFn: () => unwrapCommand(commands.listReady()),
  });

  const refetch = useCallback(() => { void refetchQuery(); }, [refetchQuery]);
  const invalidate = useCallback(() => { void queryClient.invalidateQueries({ queryKey }); }, [queryKey]);

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const schedule = () => {
      if (cancelled) return;
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => { timer = null; invalidate(); }, REFRESH_DEBOUNCE_MS);
    };
    const unlistenPromises = [
      events.taskChangedEvent.listen(({ payload }) => { if (isSelectedProject(payload.scope)) schedule(); }),
      listenSelectedProject(events.taskRunChangedEvent, schedule),
      listenSelectedProject(events.taskRunStepChangedEvent, schedule),
      listenSelectedProject(events.taskStepChangedEvent, schedule),
    ];
    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
      for (const p of unlistenPromises) void p.then((unlisten) => { unlisten(); }).catch(() => undefined);
    };
  }, [invalidate]);

  return { tasks: data ?? [], isLoading, error: error ? errorMessage(error) : null, refetch };
}
