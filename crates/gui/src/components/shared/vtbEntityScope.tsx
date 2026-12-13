import { createContext, useContext, useMemo, type ReactNode } from "react";
import { QueryClientContext, useQuery } from "@tanstack/react-query";
import { queryClient } from "../../query/queryClient";
import { retainedProjectScopes } from "../../query/retainedProject";
import {
  projectIdLookupByPath,
  resolveConversationProjectScope,
  savedProjectsOptions,
  type ConversationProjectScopeResolution,
} from "../../query/savedProjects";
import {
  projectScopeKey,
  useSelectedProjectScope,
} from "../../stores/projectSelection";
import { normalizeProjectPath } from "../../utils/localChatPersistence";

export type VtbEntityScopeResolution =
  | { kind: "inherit" }
  | ConversationProjectScopeResolution;

type VtbEntityScopeContextValue =
  | { mode: "resolved"; resolution: VtbEntityScopeResolution }
  | { mode: "conversation"; projectPath: string | null };

export const INHERIT_VTB_ENTITY_SCOPE: VtbEntityScopeResolution = {
  kind: "inherit",
};

const DEFAULT_CONTEXT_VALUE: VtbEntityScopeContextValue = {
  mode: "resolved",
  resolution: INHERIT_VTB_ENTITY_SCOPE,
};

const VtbEntityScopeContext = createContext<VtbEntityScopeContextValue>(
  DEFAULT_CONTEXT_VALUE
);

export function vtbEntityScopeKey(resolution: VtbEntityScopeResolution): string {
  if (resolution.kind === "project") {
    return `project:${projectScopeKey(resolution.scope)}`;
  }

  return resolution.kind;
}

export function useConversationProjectScope(
  projectPath: string | null | undefined,
  enabled = true
): ConversationProjectScopeResolution {
  const activeClient = useContext(QueryClientContext) ?? queryClient;
  const selectedScope = useSelectedProjectScope();
  const connectionId = selectedScope?.connection_id ?? null;
  const normalizedPath = enabled ? normalizeProjectPath(projectPath) : null;

  const savedProjectsQuery = useQuery(
    {
      ...savedProjectsOptions(connectionId),
      enabled: Boolean(enabled && normalizedPath && connectionId),
    },
    activeClient
  );

  const cachedProjectId = useMemo(() => {
    if (!enabled || !normalizedPath || !connectionId) return null;

    const lookup = projectIdLookupByPath(
      connectionId,
      retainedProjectScopes(connectionId, activeClient),
      activeClient
    );

    return lookup(normalizedPath) ?? null;
  }, [
    activeClient,
    connectionId,
    enabled,
    normalizedPath,
    savedProjectsQuery.dataUpdatedAt,
    selectedScope,
  ]);

  return useMemo(
    () =>
      resolveConversationProjectScope({
        projectPath: normalizedPath,
        connectionId,
        savedProjects: savedProjectsQuery.data,
        savedProjectsStatus: savedProjectsQuery.status,
        cachedProjectId,
      }),
    [
      cachedProjectId,
      connectionId,
      normalizedPath,
      savedProjectsQuery.data,
      savedProjectsQuery.status,
    ]
  );
}

export function useVtbEntityScope(): VtbEntityScopeResolution {
  const ctx = useContext(VtbEntityScopeContext);
  const conversationResolution = useConversationProjectScope(
    ctx.mode === "conversation" ? ctx.projectPath : null,
    ctx.mode === "conversation"
  );

  return ctx.mode === "resolved" ? ctx.resolution : conversationResolution;
}

export function VtbEntityScopeProvider({
  value,
  children,
}: {
  value: VtbEntityScopeResolution;
  children: ReactNode;
}) {
  const contextValue = useMemo<VtbEntityScopeContextValue>(
    () => ({ mode: "resolved", resolution: value }),
    [value]
  );

  return (
    <VtbEntityScopeContext.Provider value={contextValue}>
      {children}
    </VtbEntityScopeContext.Provider>
  );
}

export function ConversationVtbEntityScopeProvider({
  projectPath,
  children,
}: {
  projectPath?: string | null | undefined;
  children: ReactNode;
}) {
  const contextValue = useMemo<VtbEntityScopeContextValue>(
    () => ({ mode: "conversation", projectPath: projectPath ?? null }),
    [projectPath]
  );

  return (
    <VtbEntityScopeContext.Provider value={contextValue}>
      {children}
    </VtbEntityScopeContext.Provider>
  );
}
