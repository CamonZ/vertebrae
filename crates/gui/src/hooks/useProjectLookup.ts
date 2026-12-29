import { useCallback, useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { commands, type ProjectScope, type SavedProject } from "../bindings";
import { queryClient } from "../query/queryClient";
import { savedProjectsOptions } from "../query/savedProjects";
import {
  getSelectedProjectScope,
  sameProjectScope,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";
import { useCachedCurrentProject } from "./useCurrentProject";

type ProjectLoadStatus = "idle" | "loaded" | "error";

const EMPTY_SAVED_PROJECTS: SavedProject[] = [];

interface ProjectLookup {
  generation: number;
  /** Undefined until the backend answers. */
  currentProjectPath: string | null | undefined;
  projectsStatus: ProjectLoadStatus;
}

const pendingLookup = (generation: number): ProjectLookup => ({
  generation,
  currentProjectPath: undefined,
  projectsStatus: "idle",
});

/**
 * The saved projects, including the selected one even when the cached list is
 * missing or predates it.
 */
function withSelectedProject(
  projects: SavedProject[],
  scope: ProjectScope | null,
  cached: { name: string | null; path: string | null }
): SavedProject[] {
  if (!scope || !cached.path) return projects;
  if (projects.some((project) => project.project_id === scope.project_id))
    return projects;

  return [
    ...projects,
    {
      slug: cached.name ?? "",
      project_id: scope.project_id,
      path: cached.path,
    },
  ];
}

export async function loadCurrentProjectPath() {
  try {
    const result = await commands.getCurrentProjectPath();
    return result.status === "ok" && result.data ? result.data : null;
  } catch {
    return null;
  }
}

/** During a rapid switch the backend may already be on the next project. */
async function isBackendElsewhere(selected: ProjectScope | null) {
  if (!selected) return false;
  try {
    const result = await commands.getCurrentProjectScope();
    return (
      result.status === "ok" &&
      result.data !== null &&
      !sameProjectScope(result.data, selected)
    );
  } catch {
    return false;
  }
}

async function loadSelectedProjectPath() {
  const selected = getSelectedProjectScope();
  const path = await loadCurrentProjectPath();
  return (await isBackendElsewhere(selected)) ? null : path;
}

async function loadSavedProjects() {
  const options = {
    ...savedProjectsOptions(getSelectedProjectScope()?.connection_id ?? null),
    staleTime: 0,
    networkMode: "always" as const,
  };
  // A read already in flight may have been asked before the backend was back.
  const isJoining = queryClient.isFetching({ queryKey: options.queryKey }) > 0;
  try {
    await queryClient.fetchQuery(options).catch((error: unknown) => {
      if (!isJoining) throw error;
      return queryClient.fetchQuery(options);
    });
    return "loaded" as const;
  } catch (error) {
    console.warn("Failed to load saved projects for chat grouping", error);
    return "error" as const;
  }
}

/**
 * Which project is selected and which are saved. What is already cached answers
 * at once; the backend is asked again in the background after every switch.
 */
export function useProjectLookup() {
  const projectScopeGeneration = useProjectScopeGeneration();
  const scope = useSelectedProjectScope();
  const cachedProject = useCachedCurrentProject();
  const { data: cachedProjects, isFetching: isLoadingProjects } = useQuery(
    { ...savedProjectsOptions(scope?.connection_id ?? null), enabled: false },
    queryClient
  );
  const [lookupState, setLookup] = useState(() =>
    pendingLookup(projectScopeGeneration)
  );
  const lookup =
    lookupState.generation === projectScopeGeneration
      ? lookupState
      : pendingLookup(projectScopeGeneration);

  const updateLookup = useCallback(
    (change: Partial<ProjectLookup>) => {
      setLookup((state) => ({
        ...(state.generation === projectScopeGeneration
          ? state
          : pendingLookup(projectScopeGeneration)),
        ...change,
      }));
    },
    [projectScopeGeneration]
  );

  const [attempt, setAttempt] = useState(0);
  const retryProjects = useCallback(() => {
    setAttempt((count) => count + 1);
  }, []);

  useEffect(() => {
    let disposed = false;
    const subscription = listen<string>(
      "websocket-state-changed",
      ({ payload }) => {
        if (!disposed && payload === "connected") retryProjects();
      }
    ).catch(() => {
      console.warn("[LocalChatHistory] listener_failed");
      return () => undefined;
    });
    return () => {
      disposed = true;
      void subscription.then((unlisten) => {
        unlisten();
      });
    };
  }, [retryProjects]);

  useEffect(() => {
    let cancelled = false;
    const update = (change: Partial<ProjectLookup>) => {
      if (!cancelled) updateLookup(change);
    };
    void loadSelectedProjectPath().then((currentProjectPath) => {
      update({ currentProjectPath });
    });
    void loadSavedProjects().then((projectsStatus) => {
      update({ projectsStatus });
    });
    return () => {
      cancelled = true;
    };
  }, [attempt, updateLookup]);

  const commitCurrentProjectPath = useCallback(
    (currentProjectPath: string | null) => {
      updateLookup({ currentProjectPath });
    },
    [updateLookup]
  );

  const projectsLoadFailed = lookup.projectsStatus === "error";
  // Without a selected scope, a cached list may belong to another account.
  const knownProjects =
    scope || lookup.projectsStatus === "loaded" ? cachedProjects : undefined;
  const savedProjects = useMemo(
    () =>
      withSelectedProject(
        knownProjects ?? EMPTY_SAVED_PROJECTS,
        scope,
        cachedProject
      ),
    [knownProjects, scope, cachedProject]
  );
  const currentProjectPath =
    savedProjects.find((project) => project.project_id === scope?.project_id)
      ?.path ??
    lookup.currentProjectPath ??
    null;

  return {
    savedProjects,
    currentProjectPath,
    projectsLoadFailed,
    isLookingUp:
      lookup.projectsStatus === "idle" ||
      lookup.currentProjectPath === undefined,
    isLoadingProjects,
    retryProjects,
    commitCurrentProjectPath,
  };
}
