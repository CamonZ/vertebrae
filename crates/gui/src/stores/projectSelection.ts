import type { Event, UnlistenFn } from "@tauri-apps/api/event";
import { create } from "zustand";
import type { ProjectScope } from "../bindings";
import {
  loadConversationScope,
  saveConversationScope,
  type ConversationScope,
} from "./conversationScope";

interface ProjectScopeState {
  generation: number;
  connectionGeneration: number;
  scope: ProjectScope | null;
  conversationScope: ConversationScope;
  bumpGeneration: (
    sameConnection: boolean,
    scope?: ProjectScope | null
  ) => void;
}

export const useProjectScopeStore = create<ProjectScopeState>((set) => ({
  generation: 0,
  connectionGeneration: 0,
  scope: null,
  conversationScope: loadConversationScope(),
  bumpGeneration: (sameConnection, scope) =>
    { set((state) => ({
      generation: state.generation + 1,
      scope: scope === undefined ? state.scope && { ...state.scope } : scope,
      connectionGeneration:
        state.connectionGeneration + (sameConnection ? 0 : 1),
    })); },
}));

export function getProjectScopeGeneration() {
  return useProjectScopeStore.getState().generation;
}

export function initializeProjectScope(scope: ProjectScope | null) {
  useProjectScopeStore.setState({ scope });
}

export function getSelectedProjectScope() {
  return useProjectScopeStore.getState().scope;
}

export function useSelectedProjectScope() {
  return useProjectScopeStore((state) => state.scope);
}

export function setConversationScope(conversationScope: ConversationScope) {
  if (useProjectScopeStore.getState().conversationScope === conversationScope)
    return;

  useProjectScopeStore.setState({ conversationScope });
  saveConversationScope(conversationScope);
}

export function showsAllProjects() {
  return useProjectScopeStore.getState().conversationScope === "all";
}

export function useShowsAllProjects() {
  return useProjectScopeStore((state) => state.conversationScope === "all");
}

export function belongsToCurrentConnection(
  scope: ProjectScope | null | undefined
): scope is ProjectScope {
  return (
    typeof scope?.project_id === "string" &&
    scope.project_id.trim().length > 0 &&
    typeof scope.connection_id === "string" &&
    scope.connection_id === getSelectedProjectScope()?.connection_id
  );
}

export function sameProjectScope(
  left: ProjectScope | null | undefined,
  right: ProjectScope | null | undefined
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;

  return (
    left.connection_id === right.connection_id &&
    left.project_id === right.project_id
  );
}

export function projectScopeKey(scope: ProjectScope | null | undefined): string {
  return scope ? `${scope.connection_id}:${scope.project_id}` : "none";
}

export function siblingProjectScope(
  scope: ProjectScope | null,
  projectId: string | null
): ProjectScope | null {
  return scope && projectId ? { ...scope, project_id: projectId } : null;
}

export function isSelectedProject(scope: ProjectScope) {
  return sameProjectScope(scope, getSelectedProjectScope());
}

export function getConnectionGeneration() {
  return useProjectScopeStore.getState().connectionGeneration;
}

export function isCurrentProjectScopeGeneration(generation: number) {
  return getProjectScopeGeneration() === generation;
}

export function useProjectScopeGeneration() {
  return useProjectScopeStore((state) => state.generation);
}

/** View-local listeners accept only events belonging to their visible project. */
export function listenSelectedProject<T extends { scope: ProjectScope }>(
  source: {
    listen: (callback: (event: Event<T>) => void) => Promise<UnlistenFn>;
  },
  callback: (event: Event<T>) => void
) {
  return source.listen((event) => {
    if (isSelectedProject(event.payload.scope)) callback(event);
  });
}

export function useConnectionGeneration() {
  return useProjectScopeStore((state) => state.connectionGeneration);
}

export function requireProjectScope(scope: ProjectScope | null): ProjectScope {
  if (!scope) throw new Error("No project selected");
  return scope;
}

/** Disable delivery immediately, including while Tauri is still registering. */
export function listenUntilDisposed<T>(
  source: {
    listen: (callback: (event: Event<T>) => void) => Promise<UnlistenFn>;
  },
  callback: (event: Event<T>) => void
) {
  let disposed = false;
  const registered = source
    .listen((event) => {
      if (!disposed) callback(event);
    })
    .catch((error: unknown) => {
      console.warn("Event registration failed", error);
    });
  return () => {
    if (disposed) return;
    disposed = true;
    void registered
      .then((unlisten) => unlisten?.())
      .catch((error: unknown) => { console.warn("Event cleanup failed", error); });
  };
}
