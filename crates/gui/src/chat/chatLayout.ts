import { rememberHistory } from "./historyBookmark";
import { isOpenLocalChatConversation } from "../utils/localChatDiscussion";
import {
  EMPTY_WORKSPACE,
  activateByOffset,
  closeEntry,
  moveEntry,
  moveEntryBefore,
  activateEntry,
  activeEntry,
  findEntry,
  insertEntryAfterActive,
  isLocalPane,
  normalizeWorkspace,
  reopenRunEntry,
  retargetEntry,
  shownEntry,
  updateRunEntry,
  isRunPane,
  type ChatPane,
  type ChatWorkspaceLayout,
  type RunPaneTarget,
} from "./chatWorkspace";
import { goBack, goToPlace, NO_NAVIGATION, runNavigation, showSteps } from "./runNavigation";
import { newestSession } from "../utils/localChatCatalog";
import { type ChatSession } from "./chatSession";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { forgetChatView } from "../stores/uiSelectors";
import { type ChatStore, type ChatServices, type OpenRunPaneOptions, type ChatStoreState } from "./chatStoreTypes";

function generatePaneId(): string {
  return `pane-${String(Date.now())}-${Math.random().toString(36).substring(2, 9)}`;
}

type LayoutState = Pick<ChatStoreState, "sessions" | "activeSessionId" | "paneLayout">;
type LayoutPatch = Pick<ChatStoreState, "activeSessionId" | "paneLayout">;

function activeSessionIdFromPaneLayout(paneLayout: ChatWorkspaceLayout, fallback: string | null = null): string | null {
  const active = activeEntry(paneLayout);
  if (!active) return null;
  if (isLocalPane(active)) return active.sessionId;
  // A focused run or opening pane keeps the last local session as the active session.
  return fallback ?? paneLayout.order.find(isLocalPane)?.sessionId ?? null;
}

/** Entries stay open while their session is an open conversation. */
function keepOpenEntries(sessions: Record<string, ChatSession>) {
  return (pane: ChatPane) => !isLocalPane(pane) || isOpenLocalChatConversation(sessions[pane.sessionId]);
}

export function normalizePaneLayout(
  paneLayout: ChatWorkspaceLayout | undefined,
  sessions: Record<string, ChatSession>
): ChatWorkspaceLayout {
  return normalizeWorkspace(paneLayout ?? EMPTY_WORKSPACE, keepOpenEntries(sessions));
}

/** Commit a layout and derive the active session from its active chat. */
function withLayout(state: LayoutState, paneLayout: ChatWorkspaceLayout) {
  return {
    activeSessionId: activeSessionIdFromPaneLayout(paneLayout, state.activeSessionId),
    paneLayout,
  } satisfies LayoutPatch;
}

export function showSessionInTab(state: LayoutState, sessionId: string, anchorId?: string): LayoutPatch {
  const layout = normalizePaneLayout(state.paneLayout, state.sessions);
  if (!isOpenLocalChatConversation(state.sessions[sessionId]))
    return { activeSessionId: state.activeSessionId, paneLayout: layout };
  return withLayout(state, showBeside(layout, sessionId, anchorId));
}

function showBeside(layout: ChatWorkspaceLayout, sessionId: string, anchorId?: string) {
  const existing = findEntry(layout, { sessionId });
  return existing
    ? activateEntry(layout, existing.id)
    : insertEntryAfterActive(layout, { id: generatePaneId(), sessionId }, anchorId);
}

/**
 * An open active session always has a tab: when `paneLayout` has none
 * showing it, the session opens in a new tab after the active one. Store
 * actions that change the active session run their layout through this.
 */
export function withActiveSessionTab(
  paneLayout: ChatWorkspaceLayout,
  activeSessionId: string | null,
  sessions: Record<string, ChatSession>
): ChatWorkspaceLayout {
  if (
    !activeSessionId ||
    !isOpenLocalChatConversation(sessions[activeSessionId]) ||
    findEntry(paneLayout, { sessionId: activeSessionId })
  ) {
    return paneLayout;
  }
  return insertEntryAfterActive(paneLayout, { id: generatePaneId(), sessionId: activeSessionId });
}

/**
 * The visible chat when it was restored without its transcript and no replay
 * has started. A failed replay does not count: the user retries it.
 */
export function visibleChatAwaitingTranscript(
  state: Pick<ChatStoreState, "sessions" | "paneLayout" | "panelOpen">
): string | null {
  const pane = state.panelOpen ? shownEntry(state.paneLayout) : null;
  if (!isLocalPane(pane)) return null;
  const sessions: Partial<Record<string, ChatSession>> = state.sessions;
  const session = sessions[pane.sessionId];
  return session?.awaitingTranscript && !session.providerReplay ? session.id : null;
}

export function removeSessionsFromRuntime(state: ChatStoreState, ids: ReadonlySet<string>) {
  const keep = <T>(records: Record<string, T>) =>
    Object.fromEntries(Object.entries(records).filter(([id]) => !ids.has(id)));
  const remaining = keep(state.sessions);
  const normalizedPaneLayout = normalizePaneLayout(state.paneLayout, remaining);
  const activePaneSessionId = activeSessionIdFromPaneLayout(normalizedPaneLayout);
  const activeSessionStillOpen = state.activeSessionId !== null && !!remaining[state.activeSessionId];
  const hasOtherPanes = normalizedPaneLayout.order.some((pane) => !isLocalPane(pane));
  const activeSessionId = activeSessionStillOpen
    ? state.activeSessionId
    : (activePaneSessionId ?? newestSession(remaining)?.id ?? null);
  // Removing the last open chat shows the session that stays active in a
  // tab of its own, so the panel never goes blank.
  const paneLayout =
    normalizedPaneLayout.order.length === 0
      ? withActiveSessionTab(normalizedPaneLayout, activeSessionId, remaining)
      : normalizedPaneLayout;

  return {
    sessions: remaining,
    activityRevisions: keep(state.activityRevisions),
    spawnOutlineRevisions: keep(state.spawnOutlineRevisions),
    spawnOutlineSignatures: keep(state.spawnOutlineSignatures),
    activeSessionId,
    paneLayout,
    panelOpen: state.panelOpen && (hasOtherPanes || Object.keys(remaining).length > 0),
  };
}

function openRunPaneInLayout(
  state: LayoutState,
  target: RunPaneTarget,
  paneId: string,
  options: OpenRunPaneOptions
): { paneId: string; paneLayout: ChatWorkspaceLayout } {
  const normalized = normalizePaneLayout(state.paneLayout, state.sessions);
  const existing = findEntry(normalized, target);
  if (isRunPane(existing)) {
    const before = runNavigation(existing);
    const navigation = {
      ...before,
      visitId: target.scrollRequest ? null : before.visitId,
      stepsOpen: before.stepsOpen || !!options.showSteps,
    };
    return { paneId: existing.id, paneLayout: retargetEntry(normalized, existing.id, { ...target, navigation }) };
  }

  // Keep the shown session's tab beside the run.
  const paneLayout = withActiveSessionTab(normalized, state.activeSessionId, state.sessions);

  const entry: ChatPane = {
    id: paneId,
    ...target,
    ...(options.showSteps ? { navigation: { ...NO_NAVIGATION, stepsOpen: true } } : {}),
  };
  const next = insertEntryAfterActive(paneLayout, entry, options.anchorPaneId);
  return { paneId: next.activeId ?? paneId, paneLayout: next };
}

let runPaneScrollNonce = 0;

export function chatNavigation({ set, get, lookup }: ChatServices) {
  return {
    closeSession: (sessionId) => {
      forgetChatView(sessionId, true);
      rememberHistory(lookup(sessionId));
      set((state) => {
        if (!lookup(sessionId, state)) return state;
        return removeSessionsFromRuntime(state, new Set([sessionId]));
      });
    },

    focusSession: (sessionId) => {
      set((state) => showSessionInTab(state, sessionId));
    },

    focusPane: (paneId) => {
      set((state) => {
        const paneLayout = normalizePaneLayout(state.paneLayout, state.sessions);
        if (!paneLayout.order.some((pane) => pane.id === paneId)) {
          return { paneLayout };
        }
        return {
          ...withLayout(state, activateEntry(paneLayout, paneId)),
          // Choosing a pane supersedes a composer focus request not yet taken.
          composerFocusHandledRevision: state.composerFocusRevision,
        };
      });
    },

    focusPaneByOffset: (offset) => {
      const before = get().paneLayout;
      set((state) =>
        withLayout(state, activateByOffset(normalizePaneLayout(state.paneLayout, state.sessions), offset))
      );
      return get().paneLayout.activeId !== before.activeId;
    },

    bindPaneToSession: (paneId, sessionId) => {
      const state = get();
      const layout = normalizePaneLayout(state.paneLayout, state.sessions);
      const existing = findEntry(layout, { sessionId });
      if (
        !isOpenLocalChatConversation(lookup(sessionId, state)) ||
        (!existing && !layout.order.some((pane) => pane.id === paneId))
      ) {
        set({ paneLayout: layout });
        return false;
      }
      set(withLayout(state, existing ? activateEntry(layout, existing.id) : retargetEntry(layout, paneId, { sessionId })));
      return true;
    },

    closePane: (paneId) => {
      set((state) => withLayout(state, closeEntry(normalizePaneLayout(state.paneLayout, state.sessions), paneId)));
    },

    moveChat: (paneId, offset) => {
      set((state) => ({ paneLayout: moveEntry(state.paneLayout, paneId, offset) }));
    },

    moveChatBefore: (paneId, beforeId) => {
      set((state) => ({ paneLayout: moveEntryBefore(state.paneLayout, paneId, beforeId) }));
    },

    openRunPane: (target, options = {}) => {
      const runTarget: RunPaneTarget = {
        scope: target.scope ?? getSelectedProjectScope(),
        kind: "run",
        taskId: target.taskId,
        runId: target.runId,
        focusThreadId: target.focusThreadId ?? null,
        scrollRequest: options.scrollToThreadId
          ? { threadId: options.scrollToThreadId, nonce: ++runPaneScrollNonce }
          : null,
      };
      const state = get();
      const { paneId, paneLayout } = openRunPaneInLayout(state, runTarget, generatePaneId(), options);
      set({ ...withLayout(state, paneLayout), panelOpen: true });
      return paneId;
    },

    reopenRunPane: (pane) => {
      set((state) => {
        const paneLayout = reopenRunEntry(normalizePaneLayout(state.paneLayout, state.sessions), {
          ...pane,
          scrollRequest: pane.scrollRequest ? { ...pane.scrollRequest, nonce: ++runPaneScrollNonce } : null,
        });
        return { ...withLayout(state, paneLayout), panelOpen: true };
      });
    },

    goToRunPlace: (paneId, place, reading) => {
      set(({ paneLayout }) => ({
        paneLayout: updateRunEntry(paneLayout, paneId, (pane) =>
          goToPlace(pane, place, reading, ++runPaneScrollNonce)
        ),
      }));
    },

    goBackInRunPane: (paneId) => {
      set(({ paneLayout }) => ({
        paneLayout: updateRunEntry(paneLayout, paneId, (pane) => goBack(pane, ++runPaneScrollNonce)),
      }));
    },

    setRunStepsOpen: (paneId, open, reading) => {
      set(({ paneLayout }) => ({
        paneLayout: updateRunEntry(paneLayout, paneId, (pane) =>
          showSteps(pane, open, reading, ++runPaneScrollNonce)
        ),
      }));
    },

    openPendingPane: () => {
      const id = generatePaneId();
      set((state) => ({
        ...withLayout(
          state,
          insertEntryAfterActive(normalizePaneLayout(state.paneLayout, state.sessions), { id, kind: "opening" })
        ),
        composerFocusRevision: state.composerFocusRevision + 1,
      }));
      return id;
    },

    showSessionBesideRunPane: (sessionId, anchor) => {
      set((state) => showSessionInTab(state, sessionId, anchor.id));
    },

    togglePanel: () => {
      get().setPanelOpen(!get().panelOpen);
    },

    requestComposerFocus: () => {
      set((state) => ({ composerFocusRevision: state.composerFocusRevision + 1 }));
    },

    markComposerFocusHandled: (revision) => {
      set((state) =>
        state.composerFocusHandledRevision >= revision ? state : { composerFocusHandledRevision: revision }
      );
    },

    setPanelOpen: (open) => {
      set((state) => ({
        panelOpen: open,
        composerFocusRevision: state.composerFocusRevision + (open && !state.panelOpen ? 1 : 0),
      }));
    },
  } satisfies Partial<ChatStore>;
}
