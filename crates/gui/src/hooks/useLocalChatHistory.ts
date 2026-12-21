import { useSessionHistory } from "../query/localChatSessionQueries";
import { useCallback, useEffect, useMemo, useState } from "react";
import { commands } from "../bindings";
import type { SavedProject } from "../bindings";
import { savedProjectsOptions } from "../query/savedProjects";
import { queryClient } from "../query/queryClient";
import {
  getSelectedProjectScope,
  useProjectScopeGeneration,
  useShowsAllProjects,
} from "../stores/projectSelection";
import { loadProjectUses } from "../components/ProjectSwitcher/projectActivation";
import { orderProjects } from "../components/ProjectSwitcher/projectSwitcherModel";
import {
  filterLocalChatSessionGroups,
  groupLocalChatSessionsByProject,
  savedProjectDisplayName,
  type LocalChatSessionGroup,
} from "../utils/localChatSessionGroups";
import { normalizeProjectPath } from "../utils/localChatPersistence";

export type ProjectLoadStatus = "idle" | "loaded" | "error";

export const PROJECT_LOAD_WARNING =
  "Could not load saved projects. Showing current project chats only.";

export const ALL_PROJECTS_LOAD_WARNING =
  "Could not load saved projects. Chats are listed without their project.";

const EMPTY_SAVED_PROJECTS: SavedProject[] = [];

function inSwitcherOrder(
  groups: readonly LocalChatSessionGroup[],
  savedProjects: readonly SavedProject[]
): LocalChatSessionGroup[] {
  const positions = new Map(
    orderProjects(savedProjects, loadProjectUses()).map((project, index) => [
      normalizeProjectPath(project.path),
      index,
    ])
  );
  const position = (group: LocalChatSessionGroup) =>
    positions.get(group.projectPath) ?? savedProjects.length;

  return [...groups].sort((a, b) => position(a) - position(b));
}

interface ProjectGroupingState {
  generation: number;
  currentProjectPath: string | null;
  projects: SavedProject[];
  projectsStatus: ProjectLoadStatus;
}

interface UseLocalChatHistoryResult {
  /** Resolve the current project path from the backend. Returns null on miss. */
  loadCurrentProjectPath: () => Promise<string | null>;
  /** Persist a freshly-resolved project path + scope generation. */
  commitCurrentProjectPath: (projectPath: string | null) => void;
  allLocalSessionGroups: LocalChatSessionGroup[];
  /** Chats of the project selected in the top project switcher. */
  currentProject: LocalChatSessionGroup | undefined;
  shownProjects: LocalChatSessionGroup[];
  localSessionGroups: LocalChatSessionGroup[];
  sessionQuery: string;
  setSessionQuery: (query: string) => void;
  /** Warning string shown when saved-project loading failed; null when ok. */
  projectGroupingWarning: string | null;
  /** Saved-project labels keyed by their normalized path. */
  projectLabelsByPath: ReadonlyMap<string, string>;
}

export function useLocalChatHistory(visible = true): UseLocalChatHistoryResult {
  const projectScopeGeneration = useProjectScopeGeneration();
  const allProjects = useShowsAllProjects();
  const [sessionQuery, setSessionQuery] = useState("");
  const [projectGroupingState, setProjectGroupingState] =
    useState<ProjectGroupingState>({
      generation: -1,
      currentProjectPath: null,
      projects: [],
      projectsStatus: "idle",
    });

  const loadCurrentProjectPath = useCallback(async () => {
    try {
      const result = await commands.getCurrentProjectPath();
      return result.status === "ok" && result.data ? result.data : null;
    } catch {
      return null;
    }
  }, []);

  const loadSavedProjects = useCallback(async () => {
    const connection = getSelectedProjectScope()?.connection_id;
    try {
      const projects = await queryClient.fetchQuery({
        ...savedProjectsOptions(connection ?? null),
        staleTime: 0,
      });
      return { projects, status: "loaded" as const };
    } catch (error) {
      console.warn("Failed to load saved projects for chat grouping", error);
    }
    return { projects: [], status: "error" as const };
  }, []);

  useEffect(() => {
    let cancelled = false;
    void Promise.all([loadCurrentProjectPath(), loadSavedProjects()]).then(
      ([currentProjectPath, projectLoad]) => {
        if (!cancelled) {
          setProjectGroupingState((state) => ({
            generation: projectScopeGeneration,
            currentProjectPath,
            projects:
              projectLoad.status === "loaded"
                ? projectLoad.projects
                : state.projects,
            projectsStatus: projectLoad.status,
          }));
        }
      }
    );
    return () => {
      cancelled = true;
    };
  }, [loadCurrentProjectPath, loadSavedProjects, projectScopeGeneration]);

  const commitCurrentProjectPath = useCallback(
    (projectPath: string | null) => {
      setProjectGroupingState((state) => ({
        generation: projectScopeGeneration,
        currentProjectPath: projectPath,
        projects: state.projects,
        projectsStatus: state.projectsStatus,
      }));
    },
    [projectScopeGeneration]
  );

  const currentProjectPath =
    projectGroupingState.generation === projectScopeGeneration
      ? projectGroupingState.currentProjectPath
      : null;
  const projectsLoadFailed =
    projectGroupingState.generation === projectScopeGeneration &&
    projectGroupingState.projectsStatus === "error";
  const savedProjects =
    projectGroupingState.generation === projectScopeGeneration
      ? projectGroupingState.projects
      : EMPTY_SAVED_PROJECTS;
  const projectLabelsByPath = useMemo(() => {
    const labels = new Map<string, string>();
    for (const project of savedProjects) {
      const path = normalizeProjectPath(project.path);
      if (path) labels.set(path, savedProjectDisplayName(project));
    }
    return labels;
  }, [savedProjects]);

  const summaries = useSessionHistory(
    projectsLoadFailed && !allProjects ? currentProjectPath : undefined,
    visible
  );
  const allLocalSessionGroups = useMemo(
    () =>
      groupLocalChatSessionsByProject(
        summaries ?? [],
        savedProjects,
        currentProjectPath,
        true
      ),
    [summaries, savedProjects, currentProjectPath]
  );

  const currentProject = useMemo(
    () =>
      allLocalSessionGroups.find((group) => group.isCurrentProject) ??
      (projectsLoadFailed
        ? allLocalSessionGroups.find((group) => group.isFallback)
        : undefined),
    [allLocalSessionGroups, projectsLoadFailed]
  );

  const shownProjects = useMemo(() => {
    if (!allProjects) return currentProject ? [currentProject] : [];

    return inSwitcherOrder(allLocalSessionGroups, savedProjects);
  }, [allLocalSessionGroups, allProjects, currentProject, savedProjects]);

  const localSessionGroups = useMemo(
    () =>
      filterLocalChatSessionGroups(allLocalSessionGroups, sessionQuery).filter(
        (group) => group.sessions.length > 0
      ),
    [allLocalSessionGroups, sessionQuery]
  );

  const loadWarning = allProjects
    ? ALL_PROJECTS_LOAD_WARNING
    : PROJECT_LOAD_WARNING;
  const projectGroupingWarning = projectsLoadFailed ? loadWarning : null;

  return {
    loadCurrentProjectPath,
    commitCurrentProjectPath,
    allLocalSessionGroups,
    currentProject,
    shownProjects,
    localSessionGroups,
    sessionQuery,
    setSessionQuery,
    projectGroupingWarning,
    projectLabelsByPath,
  };
}
