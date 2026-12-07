import type { ProjectSelection } from "../bindings";
import { useChatStandbyStore } from "./chatStandbyStore";
import { useChatAttentionStore } from "./chatAttentionStore";
import { useChatStore } from "./chatStore";
import { useEntityPanelStore } from "./entityPanelStore";
import { useFactoryFilterStore } from "./factoryFilterStore";
import {
  switchNotificationPartition,
  useNotificationStore,
} from "./notificationStore";
import { switchLogPartition, useSessionLogStore } from "./sessionLogStore";
import { useWorktreePrStore } from "./worktreePrStore";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";

import { useProjectScopeStore } from "./projectSelection";


export function selectProjectScope(selection: ProjectSelection) {
  const previous = useProjectScopeStore.getState().scope;
  if (selection.same_connection) {
    switchLogPartition(previous, selection.scope);
    switchNotificationPartition(previous, selection.scope);
  }
  resetProjectScopedStores(selection.same_connection, selection.scope);
}

/** Same-account selection retains server data. Replacing the connection also
 * retires its session, log and notification state. */
export function resetProjectScopedStores(
  sameConnection = false,
  scope?: ProjectSelection["scope"]
) {
  useProjectScopeStore.getState().bumpGeneration(sameConnection, scope);
  if (!sameConnection) {
    queryClient.removeQueries({ queryKey: queryKeys.projectRoot() });
    void queryClient.invalidateQueries({
      queryKey: queryKeys.sacrumConnection(),
    });
    useSessionLogStore.getState().reset();
    useNotificationStore.getState().resetDurableNotifications();
    useChatAttentionStore.getState().selectConnection(null);
    useChatStore.getState().reset();
    useChatStandbyStore.getState().reset();
  }
  useEntityPanelStore.getState().reset();
  useFactoryFilterStore.getState().reset();
  useWorktreePrStore.getState().reset();
}
