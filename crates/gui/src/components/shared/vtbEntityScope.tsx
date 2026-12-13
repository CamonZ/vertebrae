import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { QueryClientContext, useQuery } from "@tanstack/react-query";
import {
  loadingProjectTarget,
  SELECTED_PROJECT_TARGET,
  type ProjectTarget,
} from "../../query/projectTarget";
import { queryClient } from "../../query/queryClient";
import { retainedProjectScopes } from "../../query/retainedProject";
import {
  projectIdLookupByPath,
  resolveConversationProjectScope,
  savedProjectsOptions,
} from "../../query/savedProjects";
import type { SavedProject } from "../../bindings";
import { queryKeys } from "../../query/queryKeys";
import {
  sameProjectScope,
  useSelectedProjectScope,
} from "../../stores/projectSelection";
import { normalizeProjectPath } from "../../utils/localChatPersistence";

interface VtbEntityTargetContextValue {
  target: ProjectTarget;
  requestScope?: () => void;
}

const DEFAULT_CONTEXT_VALUE: VtbEntityTargetContextValue = {
  target: SELECTED_PROJECT_TARGET,
};

const VtbEntityTargetContext = createContext<VtbEntityTargetContextValue>(
  DEFAULT_CONTEXT_VALUE
);

export function useConversationProjectTarget(
  projectPath: string | null | undefined,
  enabled = true
): ProjectTarget {
  const activeClient = useContext(QueryClientContext) ?? queryClient;
  const selectedScope = useSelectedProjectScope();
  const connectionId = selectedScope?.connection_id ?? null;
  const normalizedPath = normalizeProjectPath(projectPath);
  const canFetch = Boolean(enabled && normalizedPath && connectionId);

  const savedProjectsQuery = useQuery(
    {
      ...savedProjectsOptions(connectionId),
      enabled: canFetch,
    },
    activeClient
  );

  const cachedProjectId = useMemo(() => {
    if (!canFetch || !normalizedPath || !connectionId) return null;

    const lookup = projectIdLookupByPath(
      connectionId,
      retainedProjectScopes(connectionId, activeClient),
      activeClient
    );

    return lookup(normalizedPath) ?? null;
  }, [
    activeClient,
    canFetch,
    connectionId,
    normalizedPath,
    savedProjectsQuery.dataUpdatedAt,
    selectedScope,
  ]);

  if (!enabled && normalizedPath && connectionId) {
    return loadingProjectTarget(normalizedPath);
  }

  return resolveConversationProjectScope({
    projectPath: normalizedPath,
    connectionId,
    savedProjects: savedProjectsQuery.data,
    savedProjectsStatus: savedProjectsQuery.status,
    cachedProjectId,
  });
}

export function useResolvedProjectTarget(target: ProjectTarget): ProjectTarget {
  const loadingPath = target.kind === "loading" ? target.projectPath : null;
  const resolved = useConversationProjectTarget(
    loadingPath,
    target.kind === "loading"
  );

  return target.kind === "loading" ? resolved : target;
}

export function useCrossProjectLabel(target: ProjectTarget): string | null {
  const activeClient = useContext(QueryClientContext) ?? queryClient;
  const selectedScope = useSelectedProjectScope();

  if (
    target.kind !== "project" ||
    !selectedScope ||
    sameProjectScope(target.scope, selectedScope)
  ) {
    return null;
  }

  const projects = activeClient.getQueryData<SavedProject[]>(
    queryKeys.savedProjects(target.scope.connection_id)
  );
  const matched = projects?.find(
    (project) => project.project_id === target.scope.project_id
  );

  return matched?.slug ?? target.scope.project_id.slice(0, 8);
}

export function useVtbEntityTarget(): ProjectTarget {
  const { target, requestScope } = useContext(VtbEntityTargetContext);

  useEffect(() => {
    requestScope?.();
  }, [requestScope]);

  return target;
}

export function VtbEntityScopeProvider({
  value,
  children,
}: {
  value: ProjectTarget;
  children: ReactNode;
}) {
  const contextValue = useMemo<VtbEntityTargetContextValue>(
    () => ({ target: value }),
    [value]
  );

  return (
    <VtbEntityTargetContext.Provider value={contextValue}>
      {children}
    </VtbEntityTargetContext.Provider>
  );
}

export function ConversationVtbEntityScopeProvider({
  projectPath,
  children,
}: {
  projectPath?: string | null | undefined;
  children: ReactNode;
}) {
  const [needsScope, setNeedsScope] = useState(false);
  const requestScope = useCallback(() => {
    setNeedsScope(true);
  }, []);
  const target = useConversationProjectTarget(projectPath, needsScope);
  const contextValue = useMemo<VtbEntityTargetContextValue>(
    () => ({ target, requestScope }),
    [requestScope, target]
  );

  return (
    <VtbEntityTargetContext.Provider value={contextValue}>
      {children}
    </VtbEntityTargetContext.Provider>
  );
}
