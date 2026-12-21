import { useQuery } from "@tanstack/react-query";
import { commands } from "../../bindings";
import { unwrapCommand } from "../../query";
import { queryClient } from "../../query/queryClient";
import { queryKeys } from "../../query/queryKeys";

export function useBackendProjects() {
  const { data } = useQuery(
    {
      queryKey: queryKeys.backendProjects(),
      queryFn: () => unwrapCommand(commands.listBackendProjects()),
      staleTime: 0,
      gcTime: 0,
    },
    queryClient
  );

  return data;
}
