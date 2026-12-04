import { create } from "zustand";
import { useChatStandbyStore } from "./chatStandbyStore";
import { useChatStore } from "./chatStore";
import { useEntityPanelStore } from "./entityPanelStore";
import { useFactoryFilterStore } from "./factoryFilterStore";
import { useNotificationStore } from "./notificationStore";
import { useSessionLogStore } from "./sessionLogStore";
import { useWorktreePrStore } from "./worktreePrStore";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";

interface ProjectScopeState {
  generation: number;
  bumpGeneration: () => void;
}

const useProjectScopeStore = create<ProjectScopeState>((set) => ({
  generation: 0,
  bumpGeneration: () => set((state) => ({ generation: state.generation + 1 })),
}));

export function getProjectScopeGeneration() {
  return useProjectScopeStore.getState().generation;
}

export function isCurrentProjectScopeGeneration(generation: number) {
  return getProjectScopeGeneration() === generation;
}

export function useProjectScopeGeneration() {
  return useProjectScopeStore((state) => state.generation);
}

/**
 * Drop client-side state whose entity IDs are scoped to the selected Sacrum
 * project. Project-scoped server queries are removed here; realtime
 * listeners and normal query fetches repopulate state for the active project.
 * Connection-scoped (account/backend) caches intentionally survive project
 * resets; only project-scoped queries are cleared. Durable notifications and
 * their dismissals are dropped; ephemeral activity survives. Chat worktree
 * PR state is dropped; GitHub's rate-limit hold-off, which is per account,
 * survives in the PR poller.
 */
export function resetProjectScopedStores() {
  useProjectScopeStore.getState().bumpGeneration();
  queryClient.removeQueries({
    queryKey: queryKeys.projectRoot(),
  });
  void queryClient.invalidateQueries({
    queryKey: queryKeys.sacrumConnection(),
  });
  useEntityPanelStore.getState().reset();
  useFactoryFilterStore.getState().reset();
  useSessionLogStore.getState().reset();
  useChatStore.getState().reset();
  useChatStandbyStore.getState().reset();
  useWorktreePrStore.getState().reset();
  useNotificationStore.getState().resetDurableNotifications();
}
