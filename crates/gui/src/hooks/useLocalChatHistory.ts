import { useCallback, useEffect, useMemo, useState } from "react";
import { commands } from "../bindings";
import type { SavedProject } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { savedProjectsOptions } from "../query/savedProjects";
import { queryClient } from "../query/queryClient";
import {
  getSelectedProjectScope,
  useProjectScopeGeneration,
} from "../stores/projectSelection";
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

const EMPTY_SAVED_PROJECTS: SavedProject[] = [];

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
  projectsReady: boolean;
  localSessionGroups: LocalChatSessionGroup[];
  sessionQuery: string;
  setSessionQuery: (query: string) => void;
  /** Warning string shown when saved-project loading failed; null when ok. */
  projectGroupingWarning: string | null;
  /** Saved-project labels keyed by their normalized path. */
  projectLabelsByPath: ReadonlyMap<string, string>;
  /** Bump to force the grouping memo to re-read the local chat index after deletes. */
  bumpHistoryRevision: () => void;
}

interface UseLocalChatHistoryOptions {
  /**
   * Token that changes whenever the in-memory session map changes. Used as a
   * dep of the grouping memo so updates reflect immediately.
   */
  sessionChangeToken: string;
}

/**
 * Async project loading + session-history grouping for local chats. Tracks the
 * project-scope generation so a stale load (e.g. mid-switch) is discarded, and
 * keeps a manual revision counter so persisted-only deletes invalidate.
 */
export function useLocalChatHistory({
  sessionChangeToken,
}: UseLocalChatHistoryOptions): UseLocalChatHistoryResult {
  const listLocalSessions = useChatStore((s) => s.listLocalSessions);
  const hydrateLocalSessionIndex = useChatStore(
    (s) => s.hydrateLocalSessionIndex
  );
  const projectScopeGeneration = useProjectScopeGeneration();
  const [historyRevision, setHistoryRevision] = useState(0);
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
    void hydrateLocalSessionIndex();
  }, [hydrateLocalSessionIndex]);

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

  const allLocalSessionGroups = useMemo(() => {
    // Persisted-only deletes need a React-side invalidation even when the
    // in-memory session map is unchanged.
    void historyRevision;
    void sessionChangeToken;
    const summaries = listLocalSessions(
      projectsLoadFailed ? currentProjectPath : undefined
    );
    return groupLocalChatSessionsByProject(
      summaries,
      savedProjects,
      currentProjectPath,
      true
    );
  }, [
    currentProjectPath,
    historyRevision,
    listLocalSessions,
    projectsLoadFailed,
    savedProjects,
    sessionChangeToken,
  ]);
  const localSessionGroups = useMemo(
    () =>
      filterLocalChatSessionGroups(allLocalSessionGroups, sessionQuery).filter(
        (group) => group.sessions.length > 0
      ),
    [allLocalSessionGroups, sessionQuery]
  );

  const projectGroupingWarning = projectsLoadFailed
    ? PROJECT_LOAD_WARNING
    : null;

  const bumpHistoryRevision = useCallback(
    () => setHistoryRevision((revision) => revision + 1),
    []
  );

  return {
    loadCurrentProjectPath,
    commitCurrentProjectPath,
    allLocalSessionGroups,
    projectsReady:
      projectGroupingState.generation === projectScopeGeneration &&
      projectGroupingState.projectsStatus !== "idle",
    localSessionGroups,
    sessionQuery,
    setSessionQuery,
    projectGroupingWarning,
    projectLabelsByPath,
    bumpHistoryRevision,
  };
}
