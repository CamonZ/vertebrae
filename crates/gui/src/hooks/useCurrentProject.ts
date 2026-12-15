import { useQuery } from "@tanstack/react-query";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { commands, type ProjectScope } from "../bindings";

interface CurrentProject {
  /** Last segment of the project path, shown in the title bar. */
  name: string | null;
  /** Full filesystem path. */
  path: string | null;
}

const EMPTY: CurrentProject = { name: null, path: null };

export function cacheCurrentProject(
  scope: ProjectScope,
  project: { slug: string; path: string }
) {
  queryClient.setQueryData(queryKeys.currentProject(scope), {
    path: project.path,
    name: project.slug,
  });
}

async function loadCurrentProject(): Promise<CurrentProject> {
  try {
    const result = await commands.getCurrentProject();
    if (result.status === "ok" && result.data) {
      const parts = result.data.split("/").filter(Boolean);
      return {
        name: parts[parts.length - 1] ?? null,
        path: result.data,
      };
    }
  } catch {
    // Treat command failures the same as no loaded project.
  }
  return EMPTY;
}

/**
 * Subscribes to the currently-loaded project. Concurrent shell consumers share
 * one command request, while later remounts can observe project changes.
 */
export function useCurrentProject(): CurrentProject {
  const generation = useSelectedProjectScope();
  const project = useQuery(
    {
      queryKey: queryKeys.currentProject(generation),
      queryFn: loadCurrentProject,
      staleTime: Infinity,
    },
    queryClient
  );
  return project.data ?? EMPTY;
}
