import { taskListOptions } from "../query/taskListOptions";
import { partialMatchKey, useQuery } from "@tanstack/react-query";
import type { Task, TaskFilterOptions } from "../bindings";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";
import {
  errorMessage,
  normalizeTaskFilter,
  queryClient,
  queryKeys,
} from "../query";
import { taskMatchesFilter } from "../utils/taskMerge";

const NO_TASKS: Task[] = [];

export function useTasks(
  filter?: TaskFilterOptions,
  options: { enabled?: boolean; target?: ProjectTarget } = {}
) {
  const activeFilter = normalizeTaskFilter(filter);
  const { scope: viewScope, canQuery } = useProjectQueryTarget(
    options.target ?? SELECTED_PROJECT_TARGET
  );
  const enabled = (options.enabled ?? true) && canQuery;

  const query = useQuery(
    {
      ...taskListOptions(viewScope, activeFilter),
      enabled,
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
    queryClient
  );

  return {
    tasks: enabled ? (query.data ?? NO_TASKS) : NO_TASKS,
    isLoading: enabled && query.isLoading,
    error: enabled && query.error ? errorMessage(query.error) : null,
    refetch: () => {
      if (enabled) void query.refetch();
    },
  };
}
