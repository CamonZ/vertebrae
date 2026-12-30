import { useQuery } from "@tanstack/react-query";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import { getSelectedProjectScope, useSelectedProjectScope } from "../stores/projectSelection";
import { commands, type ProjectScope } from "../bindings";

interface CurrentProject {
  /** Saved project slug, shown in the title bar. */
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

/** The selected project's path as last cached; it may have changed since. */
export function cachedCurrentProjectPath(): string | null {
  const key = queryKeys.currentProject(getSelectedProjectScope());
  return queryClient.getQueryData<CurrentProject>(key)?.path ?? null;
}

async function loadCurrentProject(): Promise<CurrentProject> {
  try {
    const [name, path] = await Promise.all([
      commands.getCurrentProject(),
      commands.getCurrentProjectPath(),
    ]);

    return {
      name: name.status === "ok" ? name.data : null,
      path: path.status === "ok" ? path.data : null,
    };
  } catch {
    return EMPTY;
  }
}

/** The selected project as last cached, without asking the backend for it. */
export function useCachedCurrentProject(): CurrentProject {
  const scope = useSelectedProjectScope();
  const project = useQuery<CurrentProject>(
    {
      queryKey: queryKeys.currentProject(scope),
      queryFn: loadCurrentProject,
      enabled: false,
    },
    queryClient
  );
  return project.data ?? EMPTY;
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
