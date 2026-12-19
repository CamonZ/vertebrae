import { useCallback } from "react";
import { optionalPhase } from "../chat/chatSession";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { doCloseSession } from "./useLocalChat";
import { activeEntry, type ChatPane, type ChatWorkspaceLayout } from "../chat/chatWorkspace";

export interface UseChatPaneManagementResult {
  layout: ChatWorkspaceLayout;
  shownPane: ChatPane | null;
  focusPaneByIndex: (index: number) => boolean;
  focusPaneByOffset: (offset: number) => boolean;
  focusNeedingYou: (offset: 1 | -1) => boolean;
  activatePane: (paneId: string) => void;
  closePane: (paneId: string) => boolean;
  closeActivePane: () => boolean;
  moveActivePane: (offset: number) => boolean;
}

export function useChatPaneManagement({ needingYou }: { needingYou: readonly string[] }): UseChatPaneManagementResult {
  const layout = useChatStore((s) => s.paneLayout);
  const focusPane = useChatStore((s) => s.focusPane);
  const focusStoreByOffset = useChatStore((s) => s.focusPaneByOffset);
  const requestComposerFocus = useChatStore((s) => s.requestComposerFocus);
  const moveChat = useChatStore((s) => s.moveChat);
  const shownPane = activeEntry(layout) ?? layout.order.at(0) ?? null;

  const activatePane = useCallback((paneId: string) => {
    focusPane(paneId);
    requestComposerFocus();
  }, [focusPane, requestComposerFocus]);

  const focusPaneByIndex = useCallback((index: number) => {
    const { order } = useChatStore.getState().paneLayout;
    const pane = index >= 8 ? order.at(-1) : order.at(index);
    if (!pane) return false;
    activatePane(pane.id);
    return true;
  }, [activatePane]);

  const focusPaneByOffset = useCallback((offset: number) => {
    if (!focusStoreByOffset(offset)) return false;
    requestComposerFocus();
    return true;
  }, [focusStoreByOffset, requestComposerFocus]);

  const focusNeedingYou = useCallback((offset: 1 | -1) => {
    if (needingYou.length === 0) return false;
    const at = needingYou.indexOf(layout.activeId ?? "");
    const target = at < 0 ? (offset === 1 ? 0 : needingYou.length - 1) : (at + offset + needingYou.length) % needingYou.length;
    const next = needingYou.at(target);
    if (!next) return false;
    activatePane(next);
    return true;
  }, [activatePane, layout.activeId, needingYou]);

  const closePane = useCallback((paneId: string) => {
    const store = useChatStore.getState();
    const { order } = store.paneLayout;
    const pane = order.find((entry) => entry.id === paneId);
    if (!pane || order.length <= 1) return false;
    store.closePane(paneId);
    const session = pane.sessionId ? lookupChat(pane.sessionId) : undefined;
    const phase = optionalPhase(session);
    if (session?.harness === "claude" && phase?.backend && phase.kind !== "closing") {
      void doCloseSession(phase.backend, session.id, { preserveInterrupted: !!phase.turn, interruptTurnId: phase.turn?.turnId });
    }
    return true;
  }, []);

  const closeActivePane = useCallback(() => {
    if (!layout.activeId || !closePane(layout.activeId)) return false;
    requestComposerFocus();
    return true;
  }, [closePane, layout.activeId, requestComposerFocus]);

  const moveActivePane = useCallback((offset: number) => {
    if (!layout.activeId || layout.order.length <= 1) return false;
    moveChat(layout.activeId, offset);
    return true;
  }, [layout.activeId, layout.order.length, moveChat]);

  return { layout, shownPane, focusPaneByIndex, focusPaneByOffset, focusNeedingYou, activatePane, closePane, closeActivePane, moveActivePane };
}
