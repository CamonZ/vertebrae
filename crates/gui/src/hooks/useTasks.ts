import { taskListOptions } from "../query/taskListOptions";
import { partialMatchKey, useQuery } from "@tanstack/react-query";
import type { Task, TaskFilterOptions } from "../bindings";
import { useSelectedProjectScope } from "../stores/projectSelection";
import {
  errorMessage,
  normalizeTaskFilter,
  queryClient,
  queryKeys,
} from "../query";
import { taskMatchesFilter } from "../utils/taskMerge";

// Stable fallback for renders where the query has no data yet (loading or
// error). A fresh `[]` per render changes identity every time and re-fires
// any effect/memo that depends on `tasks`, which can loop render → effect →
// state update → render.
const NO_TASKS: Task[] = [];

/**
 * Hook for fetching and managing the task list.
 *
 * TanStack Query owns the server-state cache for task list data.
 */
export function useTasks(
  filter?: TaskFilterOptions,
  options: { enabled?: boolean } = {}
) {
  const activeFilter = normalizeTaskFilter(filter);
  const viewScope = useSelectedProjectScope();

  const query = useQuery(
    {
      ...taskListOptions(viewScope, activeFilter),
      enabled: options.enabled ?? true,
      // Keep matching rows mounted across filter requests in the same project.
      // Never carry a previous project's data into a new scope.
      placeholderData: (previous, previousQuery) => {
        if (
          !previous ||
          !previousQuery ||
          !partialMatchKey(previousQuery.queryKey, queryKeys.project(viewScope))
        )
          return undefined;
        const matching = previous.filter((task) =>
          taskMatchesFilter(task, activeFilter)
        );
        return matching.length === previous.length ? previous : matching;
      },
    },
    // Explicit client: also used by surfaces mounted outside the provider.
    queryClient
  );

  return {
    tasks: query.data ?? NO_TASKS,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
    refetch: () => {
      void query.refetch();
    },
  };
}
