import { useMemo, useState } from "react";
import type { SavedProject } from "../bindings";
import { useSessionHistory } from "../query/localChatSessionQueries";
import { useShowsAllProjects } from "../stores/projectSelection";
import { loadProjectUses } from "../components/ProjectSwitcher/projectActivation";
import { orderProjects } from "../components/ProjectSwitcher/projectSwitcherModel";
import {
  filterLocalChatSessionGroups,
  groupLocalChatSessionsByProject,
  savedProjectDisplayName,
  type LocalChatSessionGroup,
} from "../utils/localChatSessionGroups";
import { normalizeProjectPath } from "../utils/localChatPersistence";
import { loadCurrentProjectPath, useProjectLookup } from "./useProjectLookup";

export const PROJECT_LOAD_WARNING =
  "Could not load saved projects. Showing current project chats only.";

export const ALL_PROJECTS_LOAD_WARNING =
  "Could not load saved projects. Chats are listed without their project.";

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
  /** True until the selected project is known or its lookup has ended. */
  isResolvingProject: boolean;
  isLoadingProjects: boolean;
  retryProjects: () => void;
  /** Saved-project labels keyed by their normalized path. */
  projectLabelsByPath: ReadonlyMap<string, string>;
}

export function useLocalChatHistory(visible = true): UseLocalChatHistoryResult {
  const {
    savedProjects,
    currentProjectPath,
    projectsLoadFailed,
    isLookingUp,
    isLoadingProjects,
    retryProjects,
    commitCurrentProjectPath,
  } = useProjectLookup();
  const allProjects = useShowsAllProjects();
  const [sessionQuery, setSessionQuery] = useState("");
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

  const isResolvingProject = isLookingUp && !shownProjects.length;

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
    isResolvingProject,
    isLoadingProjects,
    retryProjects,
    projectLabelsByPath,
  };
}
