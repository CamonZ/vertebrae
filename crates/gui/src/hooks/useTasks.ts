import { taskListOptions } from "../query/taskListOptions";
import { partialMatchKey, useQuery } from "@tanstack/react-query";
import type { ProjectScope, Task, TaskFilterOptions } from "../bindings";
import { useSelectedProjectScope } from "../stores/projectSelection";
import {
  errorMessage,
  normalizeTaskFilter,
  queryClient,
  queryKeys,
} from "../query";
import { taskMatchesFilter } from "../utils/taskMerge";

const NO_TASKS: Task[] = [];

function resolveTaskListTarget(
  explicitScope: ProjectScope | null | undefined,
  selectedScope: ProjectScope | null,
  enabled: boolean
): { viewScope: ProjectScope | null; canQuery: boolean } {
  if (explicitScope === undefined) {
    return { viewScope: selectedScope, canQuery: enabled };
  }

  return {
    viewScope: explicitScope,
    canQuery: enabled && explicitScope !== null,
  };
}

export function useTasks(
  filter?: TaskFilterOptions,
  options: { enabled?: boolean; scope?: ProjectScope | null } = {}
) {
  const activeFilter = normalizeTaskFilter(filter);
  const selectedScope = useSelectedProjectScope();
  const { viewScope, canQuery } = resolveTaskListTarget(
    options.scope,
    selectedScope,
    options.enabled ?? true
  );

  const query = useQuery(
    {
      ...taskListOptions(viewScope, activeFilter),
      enabled: canQuery,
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
    tasks: canQuery ? (query.data ?? NO_TASKS) : NO_TASKS,
    isLoading: canQuery && query.isLoading,
    error: canQuery && query.error ? errorMessage(query.error) : null,
    refetch: () => {
      if (canQuery) void query.refetch();
    },
  };
}
