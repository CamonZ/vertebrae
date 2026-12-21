import { skipToken, useQuery } from "@tanstack/react-query";
import { commands } from "../../bindings";
import { unwrapCommand } from "../../query";
import { queryClient } from "../../query/queryClient";
import { queryKeys } from "../../query/queryKeys";
import { projectName, type ProjectDraft } from "./projectDraft";

export function useProjectNameCheck(draft: ProjectDraft) {
  const { path } = draft;
  const name = projectName(draft).trim();
  const ready = path !== null && name !== "";

  return useQuery(
    {
      queryKey: queryKeys.projectNameCheck(path ?? "", name),
      queryFn: ready ? () => unwrapCommand(commands.checkProjectName(path, name)) : skipToken,
      staleTime: 0,
      gcTime: 0,
    },
    queryClient
  );
}
