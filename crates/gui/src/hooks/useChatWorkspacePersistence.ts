import { useEffect, useRef } from "react";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import { catalogSession, hasCatalog } from "../query/localChatCatalog";
import { hydrateSessionIndexCache } from "../query/localChatPersistence";
import { queryClient } from "../query/queryClient";
import { hydrateLocalSession } from "../chat/openChat";
import {
  chatWorkspacePersistence,
  restoreChatDrafts,
  restoreChatWorkspaceLayout,
  workspaceScopeFromProjectScope,
} from "../chat/chatWorkspacePersistence";
import { visibleChatAwaitingTranscript } from "../chat/chatLayout";
import { EMPTY_WORKSPACE, insertEntryAfterActive, isLocalPane, isOpeningPane, type ChatWorkspaceLayout } from "../chat/chatWorkspace";
import type { PersistedChatWorkspaceSnapshot } from "../bindings";

function hydrateMissingLocalSessions(
  layout: ChatWorkspaceLayout,
  currentSessions: Record<string, ChatSession>,
): { sessions: Record<string, ChatSession>; changed: boolean; missingCount: number } {
  let nextSessions = currentSessions;
  let changed = false;
  let missingCount = 0;

  for (const pane of layout.order) {
    if (!isLocalPane(pane)) continue;
    if (Object.prototype.hasOwnProperty.call(nextSessions, pane.sessionId)) continue;
    const cached = catalogSession(pane.sessionId);
    if (!cached) {
      missingCount += 1;
      continue;
    }
    if (!changed) {
      nextSessions = { ...nextSessions };
      changed = true;
    }
    nextSessions[pane.sessionId] = hydrateLocalSession(cached);
  }

  return { sessions: nextSessions, changed, missingCount };
}

function activeSessionForLayout(layout: ChatWorkspaceLayout): string | null {
  const activePane = layout.order.find((pane) => pane.id === layout.activeId);
  if (isLocalPane(activePane)) return activePane.sessionId;
  return layout.order.find(isLocalPane)?.sessionId ?? null;
}

function applyRestoredWorkspace(snapshot: PersistedChatWorkspaceSnapshot): {
  layout: ChatWorkspaceLayout;
  panelOpen: boolean;
  needsCatalogReconcile: boolean;
} {
  const chatState = useChatStore.getState();
  const catalogReady = hasCatalog();
  const isSessionAvailable = (sessionId: string) =>
    Object.prototype.hasOwnProperty.call(chatState.sessions, sessionId) ||
    Boolean(catalogSession(sessionId));
  const restored = restoreChatWorkspaceLayout(snapshot, isSessionAvailable, catalogReady);
  // A chat being opened when the saved tabs arrive joins them.
  const opening = chatState.paneLayout.order.filter(isOpeningPane);
  const layout = opening.reduce((tabs, pane) => insertEntryAfterActive(tabs, pane), restored.layout);
  const panelOpen = restored.panelOpen || (opening.length > 0 && chatState.panelOpen);
  const { sessions, changed, missingCount } = hydrateMissingLocalSessions(
    layout,
    chatState.sessions,
  );

  useChatStore.setState({
    ...(changed ? { sessions } : {}),
    paneLayout: layout,
    activeSessionId: activeSessionForLayout(layout),
    panelOpen,
  });

  return {
    layout,
    panelOpen,
    needsCatalogReconcile: !catalogReady && missingCount > 0,
  };
}

function applyEmptyWorkspaceReset(): { layout: ChatWorkspaceLayout; panelOpen: boolean } {
  useChatStore.setState({
    paneLayout: EMPTY_WORKSPACE,
    activeSessionId: null,
    panelOpen: false,
  });
  return { layout: EMPTY_WORKSPACE, panelOpen: false };
}

function reconcilePendingSnapshot(snapshot: PersistedChatWorkspaceSnapshot): boolean {
  if (!hasCatalog()) return false;
  applyRestoredWorkspace(snapshot);
  return true;
}

function applyRestoredDrafts(
  drafts: readonly Parameters<typeof restoreChatDrafts>[0][number][],
  mergeWithExisting: boolean,
) {
  const restored = restoreChatDrafts(drafts);
  useUIStore.setState((state) => ({
    chatViews: {
      ...state.chatViews,
      drafts: mergeWithExisting
        ? { ...state.chatViews.drafts, ...restored.drafts }
        : restored.drafts,
      byScope: mergeWithExisting
        ? { ...state.chatViews.byScope, ...restored.byScope }
        : restored.byScope,
    },
  }));
  return mergeWithExisting
    ? {
        drafts: useUIStore.getState().chatViews.drafts,
        byScope: useUIStore.getState().chatViews.byScope,
      }
    : restored;
}

function resolveWorkspaceState(
  snapshot: PersistedChatWorkspaceSnapshot | null,
  workspaceLoaded: boolean,
  isSameAccountProjectSwitch: boolean,
  switchedAccount: boolean,
): { layout: ChatWorkspaceLayout; panelOpen: boolean; pendingReconcile: PersistedChatWorkspaceSnapshot | null } {
  const chatState = useChatStore.getState();
  if (isSameAccountProjectSwitch || !workspaceLoaded) {
    return { layout: chatState.paneLayout, panelOpen: chatState.panelOpen, pendingReconcile: null };
  }
  if (snapshot) {
    const applied = applyRestoredWorkspace(snapshot);
    return {
      layout: applied.layout,
      panelOpen: applied.panelOpen,
      pendingReconcile: applied.needsCatalogReconcile ? snapshot : null,
    };
  }
  if (switchedAccount) {
    const reset = applyEmptyWorkspaceReset();
    return { ...reset, pendingReconcile: null };
  }
  return { layout: chatState.paneLayout, panelOpen: chatState.panelOpen, pendingReconcile: null };
}

/**
 * Hydrates and autosaves the chat workspace layout and per-conversation
 * composer drafts scoped to the active account and workspace.
 *
 * Restoring runs on initial launch (and when switching accounts for strict
 * isolation). Same-account in-session project switches preserve the live chat
 * workspace (open tabs, streaming gate chats, and `panelOpen`) while seeding
 * the new scope's revision baseline so the previous project's layout is not
 * written into the new project's SQLite row.
 *
 * Restored tabs start without messages. Each loads its transcript the first
 * time it is visible, however it was activated, so hidden tabs cost nothing.
 */
export function useChatWorkspacePersistence(): void {
  const projectScope = useSelectedProjectScope();
  const accountId = projectScope?.connection_id ?? null;
  const workspaceId = projectScope?.project_id ?? null;
  const previousAccountIdRef = useRef<string | null>(null);
  const hasHydratedOnceRef = useRef(false);
  const awaitingTranscriptId = useChatStore(visibleChatAwaitingTranscript);
  const loadVisibleTranscript = useChatStore((s) => s.loadVisibleTranscript);

  useEffect(() => {
    if (awaitingTranscriptId) loadVisibleTranscript();
  }, [awaitingTranscriptId, loadVisibleTranscript]);

  useEffect(() => {
    const scope = workspaceScopeFromProjectScope(
      accountId && workspaceId ? { connection_id: accountId, project_id: workspaceId } : null,
    );
    const generation = chatWorkspacePersistence.activateScope(scope);
    if (!scope) {
      previousAccountIdRef.current = null;
      hasHydratedOnceRef.current = false;
      return;
    }

    const switchedAccount =
      previousAccountIdRef.current !== null && previousAccountIdRef.current !== scope.account_id;
    const isSameAccountProjectSwitch = hasHydratedOnceRef.current && !switchedAccount;
    previousAccountIdRef.current = scope.account_id;

    let cancelled = false;
    let pendingReconcileSnapshot: PersistedChatWorkspaceSnapshot | null = null;

    const hydrate = async () => {
      const [{ snapshot, drafts, workspaceLoaded, draftsLoaded }] = await Promise.all([
        chatWorkspacePersistence.loadForScope(scope, generation),
        isSameAccountProjectSwitch
          ? Promise.resolve(undefined)
          : hydrateSessionIndexCache().catch(() => undefined),
      ]);
      if (cancelled) return;

      const resolved = resolveWorkspaceState(
        snapshot,
        workspaceLoaded,
        isSameAccountProjectSwitch,
        switchedAccount,
      );
      pendingReconcileSnapshot = resolved.pendingReconcile;

      const uiState = useUIStore.getState();
      const restoredDrafts = draftsLoaded
        ? applyRestoredDrafts(drafts, isSameAccountProjectSwitch)
        : { drafts: uiState.chatViews.drafts, byScope: uiState.chatViews.byScope };

      if (workspaceLoaded && draftsLoaded) {
        chatWorkspacePersistence.markHydrated(
          scope,
          generation,
          resolved.layout,
          resolved.panelOpen,
          restoredDrafts.drafts,
          restoredDrafts.byScope,
        );
        hasHydratedOnceRef.current = true;
      }
    };

    void hydrate();

    const unsubscribeCatalog = queryClient.getQueryCache().subscribe(() => {
      if (cancelled || !pendingReconcileSnapshot) return;
      if (reconcilePendingSnapshot(pendingReconcileSnapshot)) {
        pendingReconcileSnapshot = null;
      }
    });

    const unsubscribeChat = useChatStore.subscribe((state, prevState) => {
      if (state.paneLayout === prevState.paneLayout && state.panelOpen === prevState.panelOpen) {
        return;
      }
      chatWorkspacePersistence.scheduleWorkspaceSave(state.paneLayout, state.panelOpen);
    });

    const unsubscribeUI = useUIStore.subscribe((state, prevState) => {
      if (
        state.chatViews.drafts === prevState.chatViews.drafts &&
        state.chatViews.byScope === prevState.chatViews.byScope
      ) {
        return;
      }
      chatWorkspacePersistence.scheduleDraftSync(state.chatViews.drafts, state.chatViews.byScope);
    });

    return () => {
      cancelled = true;
      unsubscribeCatalog();
      unsubscribeChat();
      unsubscribeUI();
    };
  }, [accountId, workspaceId]);
}
