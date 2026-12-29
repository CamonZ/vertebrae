import { useUIStore } from "./uiStore";
import type { ProjectSelection } from "../bindings";
import { useChatStore } from "./chatStore";
import { switchNotificationPartition, useNotificationStore } from "./notificationStore";
import { sessionLogs } from "../query/sessionLogs";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import { setConversationScope, useProjectScopeStore } from "./projectSelection";

export function selectProjectScope(selection: ProjectSelection) {
  const previous = useProjectScopeStore.getState().scope;
  if (selection.same_connection) {
    switchNotificationPartition(previous, selection.scope);
  }
  resetProjectScopedStores(selection.same_connection, selection.scope);
  setConversationScope("project");
}

/** Same-account selection retains server data. Replacing the connection also
 * retires its session, log and notification state. */
export function resetProjectScopedStores(sameConnection = false, scope?: ProjectSelection["scope"]) {
  useProjectScopeStore.getState().bumpGeneration(sameConnection, scope);
  if (!sameConnection) {
    queryClient.removeQueries({ queryKey: queryKeys.projectRoot() });
    void queryClient.invalidateQueries({
      queryKey: queryKeys.sacrumConnection(),
    });
    sessionLogs.reset();
    useNotificationStore.getState().resetDurableNotifications();

    useChatStore.getState().reset();
    // The catalog holds the previous account's chats. Read it again.
    void queryClient.resetQueries({ queryKey: queryKeys.localChatSessions });
  }
  useUIStore.getState().resetProjectScope(sameConnection);
  queryClient.removeQueries({ queryKey: queryKeys.github.root });
}
