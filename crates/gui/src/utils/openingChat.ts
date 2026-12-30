import { create } from "zustand";
import { isOpeningPane } from "../chat/chatWorkspace";
import { useChatStore } from "../stores/chatStore";
import { getProjectScopeGeneration, useProjectScopeStore } from "../stores/projectSelection";
import type { ChatPlace } from "./chatAssociation/review";

export interface FreshChatTarget {
  projectPath: string | null;
  /** The main worktree, or the checkout of the review the chat is opened over. */
  place: ChatPlace | null;
}

/** What is being looked up for a chat that is opening. */
export type OpeningStage = "review" | "project" | "checkout";

export type OpeningProgress =
  | { kind: "looking-up"; stage: OpeningStage; since: number }
  | { kind: "failed" };

interface OpeningChat {
  /** What was typed so far; it moves into the chat once that exists. */
  draft: string;
  progress: OpeningProgress;
  retry: () => void;
}

/** Chats still being opened, by the pane showing them. Never saved. */
export const useOpeningChats = create<{ byPane: Partial<Record<string, OpeningChat>> }>(() => ({ byPane: {} }));

function update(paneId: string, patch: Partial<OpeningChat>) {
  useOpeningChats.setState(({ byPane }) => {
    const chat = byPane[paneId];
    return chat ? { byPane: { ...byPane, [paneId]: { ...chat, ...patch } } } : {};
  });
}

function forget(paneId: string) {
  useOpeningChats.setState(({ byPane }) => {
    return { byPane: Object.fromEntries(Object.entries(byPane).filter(([id]) => id !== paneId)) };
  });
}

export const setOpeningDraft = (paneId: string, draft: string) => { update(paneId, { draft }); };

const isPending = (paneId: string) =>
  useChatStore.getState().paneLayout.order.some((pane) => pane.id === paneId && isOpeningPane(pane));

const holdsFocus = (paneId: string) =>
  document.activeElement?.closest<HTMLElement>("[data-pane-id]")?.dataset.paneId === paneId;

/**
 * Shows a tab at once and fills it with a chat when `lookUp` has found where
 * the chat works. A lookup that finds nothing takes the tab away; one that
 * throws leaves it, offering to try again. Closing the tab or switching
 * projects ends the opening, whatever its lookup still answers.
 *
 * Resolves with the target of the opened chat, or null when none was opened.
 * `withdrawn` runs, in the same tick, after the tab was taken away.
 */
export function openChatInPendingTab(
  lookUp: (report: (stage: OpeningStage) => void) => Promise<FreshChatTarget | null>,
  withdrawn: () => void
): Promise<FreshChatTarget | null> {
  const generation = getProjectScopeGeneration();
  const previousPaneId = useChatStore.getState().paneLayout.activeId;
  const paneId = useChatStore.getState().openPendingPane();

  return new Promise((resolve) => {
    // The running lookup; null once the opening is over. Answers of any other are dropped.
    let current: object | null = null;

    const finish = (target: FreshChatTarget | null) => {
      current = null;
      stopWatchingTabs();
      stopWatchingProject();
      forget(paneId);
      resolve(target);
    };

    const withdraw = () => {
      const returnsFocus = holdsFocus(paneId);
      finish(null);
      const chat = useChatStore.getState();
      const wasShown = chat.paneLayout.activeId === paneId;
      chat.closePane(paneId);
      if (wasShown && previousPaneId) chat.focusPane(previousPaneId);
      if (returnsFocus) chat.requestComposerFocus();
      withdrawn();
    };

    const fill = (target: FreshChatTarget | null) => {
      if (!target?.projectPath) {
        withdraw();
        return;
      }
      const draft = useOpeningChats.getState().byPane[paneId]?.draft ?? "";
      const { projectPath, place } = target;
      const takesFocus = holdsFocus(paneId);
      finish(target);
      useChatStore.getState().fillPendingPane(paneId, { projectPath, place, draft, takesFocus });
    };

    const start = () => {
      const lookup = {};
      const since = Date.now();
      current = lookup;
      const report = (stage: OpeningStage) => {
        if (current === lookup) update(paneId, { progress: { kind: "looking-up", stage, since } });
      };
      lookUp(report).then(
        (target) => { if (current === lookup) fill(target); },
        (error: unknown) => {
          if (current !== lookup) return;
          console.warn("Could not look up where the new chat works", error);
          update(paneId, { progress: { kind: "failed" } });
        }
      );
    };

    const stopWatchingTabs = useChatStore.subscribe(() => { if (!isPending(paneId)) finish(null); });
    const stopWatchingProject = useProjectScopeStore.subscribe((state) => {
      if (state.generation !== generation) withdraw();
    });

    useOpeningChats.setState(({ byPane }) => ({
      byPane: {
        ...byPane,
        [paneId]: { draft: "", progress: { kind: "looking-up", stage: "project", since: Date.now() }, retry: start },
      },
    }));
    start();
  });
}
