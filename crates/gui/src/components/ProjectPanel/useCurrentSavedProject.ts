import { useQuery } from "@tanstack/react-query";
import { queryClient } from "../../query/queryClient";
import { savedProjectsOptions } from "../../query/savedProjects";
import { useSelectedProjectScope } from "../../stores/projectSelection";

export function useCurrentSavedProject() {
  const selected = useSelectedProjectScope();
  const { data } = useQuery(
    { ...savedProjectsOptions(selected?.connection_id ?? null), enabled: selected !== null },
    queryClient
  );

  return data?.find((project) => project.project_id === selected?.project_id);
}
