import { skipToken, useQuery } from "@tanstack/react-query";
import { commands } from "../bindings";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { errorMessage, queryKeys, unwrapCommand } from "../query";

/**
 * Hook for fetching a single workflow with its associated tasks.
 *
 * TanStack Query owns the server-state cache for workflow detail data.
 */
export function useWorkflow(id: string | null | undefined) {
  const viewScope = useSelectedProjectScope();

  const query = useQuery({
    queryKey: queryKeys.workflows.detail(viewScope, id ?? ""),
    queryFn: id
      ? () => unwrapCommand(commands.getWorkflowWithTasks(id, viewScope))
      : skipToken,
  });

  return {
    workflow: query.data ?? null,
    isLoading: query.isLoading,
    error: query.error ? errorMessage(query.error) : null,
    refetch: () => {
      void query.refetch();
    },
  };
}
