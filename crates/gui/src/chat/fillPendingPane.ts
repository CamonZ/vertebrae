import { persistLocalChatSession } from "../query/localChatPersistence";
import { useUIStore } from "../stores/uiStore";
import { type ChatServices, type ChatStore } from "./chatStoreTypes";
import { isOpeningPane } from "./chatWorkspace";
import { createLocalSession } from "./openChat";

export function fillPendingPane({ get, set }: Pick<ChatServices, "get" | "set">): Pick<ChatStore, "fillPendingPane"> {
  return {
    fillPendingPane: (paneId, { projectPath, place, draft, takesFocus }) => {
      const pending = get().paneLayout.order.find((pane) => pane.id === paneId);
      if (!isOpeningPane(pending)) return null;
      const session = createLocalSession("New Chat", projectPath, place);
      void persistLocalChatSession(session);
      if (draft) useUIStore.getState().setDraft(session.id, draft);
      set((state) => ({
        sessions: { ...state.sessions, [session.id]: session },
        activeSessionId: state.paneLayout.activeId === paneId ? session.id : state.activeSessionId,
        paneLayout: {
          ...state.paneLayout,
          order: state.paneLayout.order.map((pane) => (pane.id === paneId ? { id: paneId, sessionId: session.id } : pane))
        },
        composerFocusRevision: state.composerFocusRevision + (takesFocus ? 1 : 0)
      }));
      return session.id;
    }
  };
}
