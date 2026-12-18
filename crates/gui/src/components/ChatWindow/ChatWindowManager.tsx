import { phaseOf } from "../../chat/sessionPhase";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { useUIStore } from "../../stores/uiStore";
import { useShallow } from "zustand/react/shallow";
import { loadMainChatWorktree } from "../../utils/chatAssociation/defaultWorktree";
import { moveChatArea } from "./chatAreas";
import { getProjectScopeGeneration } from "../../stores/projectSelection";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { isRunPane, useChatStore, type ChatSession } from "../../stores/chatStore";
import { useGlassPanel } from "../../hooks/useGlassPanel";
import { PANEL_SLIDE_MS, usePanelExitTransition } from "../../hooks/usePanelExitTransition";
import { doCloseSession } from "../../hooks/useLocalChat";
import { useChatPanelLayout } from "../../hooks/useChatPanelLayout";
import { clampHistoryWidthForLayout, maxHistoryWidthForLayout, useChatHistoryPanelLayout } from "../../hooks/useChatHistoryPanelLayout";
import { useChatKeyboardShortcuts, type ShortcutDispatchState } from "../../hooks/useChatKeyboardShortcuts";
import { WorkspaceCommandsContext, type WorkspaceCommands } from "./chatPaletteCommands";
import { WorkspaceChromeContext } from "./WorkspaceChromeContext";
import { useChildChatSessions } from "../../hooks/useChildChatSessions";
import { useLocalChatHistory } from "../../hooks/useLocalChatHistory";
import { useChatPaneManagement } from "../../hooks/useChatPaneManagement";
import { CHAT_PANEL_ID, SIDE_PANEL_INSET_PX } from "../../stores/panels";
import { normalizeProjectPath } from "../../utils/localChatPersistence";
import { ChatPaneList, type SideColumnControls } from "./ChatPaneList";
import { ChatTabStrip } from "./ChatTabStrip";
import { chatsNeedingYou, useChatTabs } from "./useChatTabs";
import { ChatResizeHandle } from "./ChatResizeHandle";
import { ChatHistoryResizeHandle } from "./ChatHistoryResizeHandle";
import { LocalChatMiniPanel, type LocalChatSessionActivity } from "./LocalChatMiniPanel";
import { ChatShortcutHints } from "./ChatShortcutHints";
import { scrollToSpawn, type SpawnOutlineItem } from "./sessionListUtils";
import { useHistorySidebarModel } from "./useHistorySidebarModel";
import { settledChatView } from "../../utils/chatVisibility";
import { useNotificationStore } from "../../stores/notificationStore";

const EXIT_MS = 180;

function lookupSession(sessions: Record<string, ChatSession>, id: string | null): ChatSession | undefined {
  if (!id || !Object.prototype.hasOwnProperty.call(sessions, id)) return undefined;
  return sessions[id];
}

function computeActivityBySessionId(sessionList: readonly string[]): Map<string, LocalChatSessionActivity> {
  const activity = new Map<string, LocalChatSessionActivity>();
  const sessions = useChatStore.getState().sessions;
  for (const id of sessionList) {
    const session = lookupSession(sessions, id);
    if (!session) continue;
    const { compacting, turn } = phaseOf(session);
    if (compacting) activity.set(session.id, "compacting");
    else if (turn?.phase === "stopping") activity.set(session.id, "stopping");
    else if (turn) activity.set(session.id, "thinking");
  }
  return activity;
}

function buildChildOutlineKey(sessionIdsToken: string, sessionActivityToken: string, sessionList: readonly string[]): string {
  const sessions = useChatStore.getState().sessions;
  const details = sessionList
    .map((id) => {
      const s = lookupSession(sessions, id);
      return `${String(s?.harness)}:${String(s?.providerResumeId)}:${String(s?.projectPath)}`;
    })
    .join("\0");
  return `${sessionIdsToken}\0${sessionActivityToken}\0${details}`;
}

function computeProjectLabels(
  history: ReturnType<typeof useLocalChatHistory>,
  sessionList: readonly string[],
  sessionPaths: readonly (string | null | undefined)[],
): Map<string, string> {
  const labels = new Map<string, string>();
  for (const group of history.allLocalSessionGroups)
    for (const s of group.allSessions ?? group.sessions) labels.set(s.id, group.label);
  sessionList.forEach((id, i) => {
    const path = normalizeProjectPath(sessionPaths.at(i));
    const label = path ? history.projectLabelsByPath.get(path) : undefined;
    if (label) labels.set(id, label);
  });
  return labels;
}

function buildProviderThreadRequest(
  parent: ChatSession,
  parentSessionId: string,
  agent: SpawnOutlineItem & { threadId: string },
  preferredPaneId: string | undefined,
) {
  const base = {
    harness: parent.harness,
    providerId: parent.providerId ?? null,
    providerResumeId: agent.threadId,
    ownerSessionId: parentSessionId,
    projectPath: parent.projectPath ?? null,
    label: agent.label,
    title: agent.label,
    model: parent.model ?? parent.selectedModelId ?? null,
  };
  return preferredPaneId === undefined ? base : { ...base, preferredPaneId };
}

export function ChatWindowManager({
  renderObserver,
}: {
  renderObserver?: (paneId: string, part: "transcript" | "composer") => void;
}) {
  const activeSessionId = useChatStore((s) => s.activeSessionId);
  const activeProviderThreadId = useChatStore((s) => lookupSession(s.sessions, s.activeSessionId)?.providerResumeId ?? null);
  const sessionIdsToken = useChatStore((s) => Object.keys(s.sessions).join("\0"));
  const activityRevisions = useChatStore((s) => s.activityRevisions);
  const spawnOutlineRevisions = useChatStore((s) => s.spawnOutlineRevisions);
  const panelOpen = useChatStore((s) => s.panelOpen);
  const workspaceOrder = useChatStore((s) => s.paneLayout.order);
  const chatActions = useChatStore(
    useShallow((s) => ({
      togglePanel: s.togglePanel,
      selectPersistedSession: s.selectPersistedSession,
      selectProviderThreadSession: s.selectProviderThreadSession,
      deleteLocalSession: s.deleteLocalSession,
      startFreshSession: s.startFreshSession,
      bindPaneToSession: s.bindPaneToSession,
      startFreshSessionInNewTab: s.startFreshSessionInNewTab,
      focusPane: s.focusPane,
      openRunPane: s.openRunPane,
      moveChatBefore: s.moveChatBefore,
    }))
  );
  const thinkingIndicatorStyle = usePreferencesStore((s) => s.thinkingIndicatorStyle);
  const uiActions = useUIStore(
    useShallow((s) => ({
      setChatLayout: s.setChatLayout,
      setPanelReach: s.setPanelReach,
      clearPanelReach: s.clearPanelReach,
      clearChatLayout: s.clearChatLayout,
      setPresentation: s.setChatPanelPresentation,
    }))
  );
  const presentation = useUIStore((s) => s.chrome.chatPanelPresentation);

  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [historyVisible, setHistoryVisible] = useState(true);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [revealSession, setRevealSession] = useState<{ sessionId: string; revision: number; fromSessionId: string | null } | null>(null);

  const sessionList = useMemo(() => sessionIdsToken.split("\0").filter(Boolean), [sessionIdsToken]);
  const sessionActivityToken = sessionList.map((id) => `${id}:${String(activityRevisions[id] ?? 0)}`).join("\0");
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const activityBySessionId = useMemo(() => computeActivityBySessionId(sessionList), [sessionActivityToken]);

  const spawnOutlineToken = sessionList.map((id) => `${id}:${String(spawnOutlineRevisions[id] ?? 0)}`).join("\0");
  const discoveredChildOutlines = useChildChatSessions(
    buildChildOutlineKey(sessionIdsToken, sessionActivityToken, sessionList),
    panelOpen
  );

  const layout = useChatPanelLayout();
  const { historyWidth, resizeHistoryWidth } = useChatHistoryPanelLayout();
  const history = useLocalChatHistory(layout.isMaximized);

  const sessionPaths = useChatStore(useShallow((s) => sessionList.map((id) => lookupSession(s.sessions, id)?.projectPath)));
  const projectLabelBySessionId = useMemo(
    () => computeProjectLabels(history, sessionList, sessionPaths),
    [history, sessionList, sessionPaths]
  );

  const tabs = useChatTabs(workspaceOrder, projectLabelBySessionId);
  const needingYou = useMemo(() => chatsNeedingYou(tabs), [tabs]);
  const panes = useChatPaneManagement({ needingYou });
  const { shownPane } = panes;
  const shownPaneId = shownPane?.id ?? null;

  const sidebar = useHistorySidebarModel({
    visible: panelOpen && layout.isMaximized && historyVisible && !!shownPane,
    project: history.currentProject,
    sessionList,
    spawnOutlineToken,
    discoveredChildOutlines,
    sessionQuery: history.sessionQuery,
  });

  const activeRunPane = isRunPane(shownPane) ? shownPane : null;
  const historyMaxWidth = maxHistoryWidthForLayout(layout.renderedPanelWidth);
  const effectiveHistoryWidth = clampHistoryWidthForLayout(historyWidth, layout.renderedPanelWidth);

  useEffect(() => { if (!panelOpen) setShortcutsOpen(false); }, [panelOpen]);

  const closeChatPanel = useCallback(() => {
    layout.dismissMaximized();
    chatActions.togglePanel();
  }, [layout, chatActions]);

  const loadFreshChatTarget = useCallback(
    async (paneId: string | null) => {
      const generation = getProjectScopeGeneration();
      const projectPath = await history.loadCurrentProjectPath();
      const mainWorktree = await loadMainChatWorktree(projectPath);
      if (generation !== getProjectScopeGeneration()) return null;
      if (paneId !== null && !useChatStore.getState().paneLayout.order.some((p) => p.id === paneId)) return null;
      history.commitCurrentProjectPath(projectPath);
      return { projectPath, mainWorktree };
    },
    [history]
  );

  const startFreshActiveSession = useCallback(
    async (paneId: string) => {
      const target = await loadFreshChatTarget(paneId);
      if (!target) return false;
      const sessionId = chatActions.startFreshSession("New Chat", target.projectPath, target.mainWorktree);
      return chatActions.bindPaneToSession(paneId, sessionId);
    },
    [chatActions, loadFreshChatTarget]
  );

  const openFreshChat = useCallback(async () => {
    const target = await loadFreshChatTarget(null);
    if (!target) return false;
    chatActions.startFreshSessionInNewTab("New Chat", target.projectPath, target.mainWorktree);
    return true;
  }, [chatActions, loadFreshChatTarget]);

  const toggleHistorySelector = useCallback(() => {
    setHistoryVisible(true);
    if (!layout.isMaximized) layout.toggleMaximized();
    requestAnimationFrame(() => document.querySelector<HTMLElement>('[data-testid="local-chat-mini-panel"]')?.focus());
    return true;
  }, [layout]);

  const toggleHistoryVisibility = useCallback(() => {
    if (!layout.isMaximized) { toggleHistorySelector(); return; }
    if (historyVisible && document.activeElement?.closest(".hc-mini-history, .hc-history-resize-handle"))
      layout.panelRef.current?.querySelector<HTMLElement>('[data-testid="chat-pane"]')?.focus();
    setHistoryVisible((v) => !v);
  }, [historyVisible, layout, toggleHistorySelector]);

  const selectHistorySessionForActivePane = useCallback(
    (sessionId: string, preferredPaneId?: string) => {
      setDeleteError(null);
      return chatActions.selectPersistedSession(sessionId, preferredPaneId);
    },
    [chatActions]
  );

  const focusHistorySearch = useCallback(() => {
    if (!layout.isMaximized) return false;
    const focusSearch = () => document.querySelector<HTMLInputElement>("#local-chat-session-search")?.focus();
    if (!historyVisible) { setHistoryVisible(true); requestAnimationFrame(focusSearch); }
    else focusSearch();
    return true;
  }, [historyVisible, layout.isMaximized]);

  const selectHistorySessionByOffset = useCallback(
    (offset: number) => {
      if (!layout.isMaximized) return false;
      const items = sidebar.matchingHistorySessions;
      if (items.length === 0) return false;
      const cursor = revealSession?.fromSessionId === activeSessionId ? revealSession.sessionId : activeSessionId;
      const curIdx = items.findIndex((s) => s.id === cursor);
      const nextIdx = curIdx < 0 ? (offset < 0 ? items.length - 1 : 0) : (curIdx + offset + items.length) % items.length;
      const next = items.at(nextIdx);
      if (!next) return false;
      setHistoryVisible(true);
      setRevealSession((cur) => ({ sessionId: next.id, revision: (cur?.revision ?? 0) + 1, fromSessionId: activeSessionId }));
      return true;
    },
    [activeSessionId, layout.isMaximized, sidebar.matchingHistorySessions, revealSession]
  );

  const selectAgentThreadForActivePane = useCallback(
    async (parentSessionId: string, agent: SpawnOutlineItem, preferredPaneId?: string) => {
      const targetPaneId = preferredPaneId ?? useChatStore.getState().paneLayout.activeId ?? undefined;
      if (agent.sessionId) { await selectHistorySessionForActivePane(agent.sessionId, targetPaneId); return null; }
      const parent = lookupSession(useChatStore.getState().sessions, parentSessionId);
      if (!parent || !agent.threadId) {
        await selectHistorySessionForActivePane(parentSessionId, targetPaneId);
        requestAnimationFrame(() => { scrollToSpawn(parentSessionId, agent.spawnId); });
        return null;
      }
      setDeleteError(null);
      return chatActions.selectProviderThreadSession(
        buildProviderThreadRequest(parent, parentSessionId, { ...agent, threadId: agent.threadId }, targetPaneId),
      );
    },
    [selectHistorySessionForActivePane, chatActions]
  );

  const handleDeleteSession = useCallback(
    (sessionId: string) => {
      setDeleteError(null);
      void chatActions
        .deleteLocalSession(sessionId, async (target) => {
          const backend = phaseOf(target).backend;
          if (!backend) return;
          if (!(await doCloseSession(backend, target.id, { markClosed: true })))
            throw new Error("Provider session close failed");
        })
        .catch(() => {
          try {
            useNotificationStore.getState().addNotification({
              message: "The chat was deleted, but some session cleanup may have failed.",
              type: "error",
              entity: "application",
              entityId: `local-chat-close-${sessionId}`,
            });
          } catch (error) {
            console.error("Could not report local chat close failure", error);
          }
        });
    },
    [chatActions]
  );

  const startFreshShownPaneSession = useCallback(
    async () => (shownPaneId ? startFreshActiveSession(shownPaneId) : false),
    [shownPaneId, startFreshActiveSession]
  );

  const sideColumns = useRef(new Map<string, SideColumnControls>());
  const registerSideColumn = useCallback((paneId: string, controls: SideColumnControls | null) => {
    if (controls) sideColumns.current.set(paneId, controls);
    else sideColumns.current.delete(paneId);
  }, []);
  const shownSideColumn = () => (shownPaneId ? sideColumns.current.get(shownPaneId) : undefined);

  const paneFinds = useRef(new Map<string, () => boolean>());
  const registerPaneFind = useCallback((paneId: string, openFind: (() => boolean) | null) => {
    if (openFind) paneFinds.current.set(paneId, openFind);
    else paneFinds.current.delete(paneId);
  }, []);

  const dispatch: ShortcutDispatchState = {
    shortcutsOpen,
    hasActiveSession: !!activeSessionId,
    toggleExpanded: layout.toggleFromShortcut,
    focusPaneByIndex: panes.focusPaneByIndex,
    focusPaneByOffset: panes.focusPaneByOffset,
    focusNeedingYou: panes.focusNeedingYou,
    moveActivePane: panes.moveActivePane,
    focusAreaByOffset: (offset) => moveChatArea(document.activeElement, offset),
    openFreshChat,
    closeActivePane: panes.closeActivePane,
    historyNavigationEnabled: layout.isMaximized,
    focusHistorySearch,
    openPaneFind: () => (shownPaneId ? paneFinds.current.get(shownPaneId)?.() : undefined) ?? false,
    selectHistorySessionByOffset,
    startFreshActiveSession: startFreshShownPaneSession,
    toggleHistorySelector,
    toggleHistoryVisibility,
    toggleSideColumn: () => shownSideColumn()?.toggle() ?? false,
    toggleSideSection: (section) => shownSideColumn()?.toggleSection(section) ?? false,
  };
  useChatKeyboardShortcuts({ open: panelOpen, dispatch, setShortcutsOpen });

  const commandsValue: WorkspaceCommands = { ...dispatch, openShortcutSheet: () => { setShortcutsOpen(true); } };
  const workspaceCommands = useRef<WorkspaceCommands>(commandsValue);
  useLayoutEffect(() => { workspaceCommands.current = commandsValue; });
  const getWorkspaceCommands = useCallback(() => workspaceCommands.current, []);

  const workspaceChrome = useMemo(
    () => ({ expanded: layout.isMaximized, onToggleExpanded: layout.toggleMaximized, onToggleHistory: toggleHistoryVisibility }),
    [layout.isMaximized, layout.toggleMaximized, toggleHistoryVisibility]
  );

  const shouldHandleChatPanelEscape = useCallback(() => {
    const active = document.activeElement;
    if (active?.closest("[data-pane-find]")) return false;
    return !(active instanceof HTMLInputElement && active.closest("[data-mini-history-search]") && active.value);
  }, []);

  const { isFocused, focusProps } = useGlassPanel({
    id: "chat",
    isOpen: panelOpen,
    onClose: () => { if (!shownSideColumn()?.leaveExpanded()) closeChatPanel(); },
    shouldHandleEscape: shouldHandleChatPanelEscape,
  });

  const exit = usePanelExitTransition(panelOpen, EXIT_MS);
  const mounted = exit.mounted && presentation !== "suspended";
  const historyTransition = usePanelExitTransition(historyVisible, PANEL_SLIDE_MS);

  useLayoutEffect(() => {
    const settled = settledChatView({ panelOpen, presentation });
    if (settled.presentation !== presentation) uiActions.setPresentation(settled.presentation);
  }, [panelOpen, presentation, uiActions]);

  useLayoutEffect(() => {
    uiActions.setChatLayout({ isPresent: mounted, renderedWidth: mounted ? layout.renderedPanelWidth : 0, isMaximized: mounted && layout.isMaximized });
  }, [layout.isMaximized, mounted, layout.renderedPanelWidth, uiActions]);

  useEffect(() => () => { uiActions.clearChatLayout(); }, [uiActions]);

  const pageReach = mounted && !exit.closing && !layout.isMaximized ? SIDE_PANEL_INSET_PX + layout.renderedPanelWidth : 0;
  useLayoutEffect(() => { uiActions.setPanelReach(CHAT_PANEL_ID, pageReach); }, [pageReach, uiActions]);
  useLayoutEffect(() => () => { uiActions.clearPanelReach(CHAT_PANEL_ID); }, [uiActions]);

  const wasMountedRef = useRef(mounted);
  useEffect(() => {
    const wasMounted = wasMountedRef.current;
    wasMountedRef.current = mounted;
    if (wasMounted && !mounted) layout.collapseMaximized();
  }, [layout, mounted]);

  if (!mounted) return null;

  return (
    <div
      ref={layout.panelRef}
      className={`hc-panel${exit.closing ? " is-closing" : ""}`}
      style={layout.panelInsets}
      data-testid="chat-window-manager"
      data-focused={isFocused || undefined}
      data-closing={exit.closing || undefined}
      data-maximized={layout.isMaximized || undefined}
      data-resizing={layout.isResizing || layout.isWindowResizing || undefined}
      onAnimationEnd={exit.onAnimationEnd}
      {...focusProps}
    >
      <ChatResizeHandle renderedPanelWidth={layout.renderedPanelWidth} isResizing={layout.isResizing} startResizeDrag={layout.startResizeDrag} resizePanel={layout.resizePanel} />
      {shownPane && (
        <div className="hc-panel-main">
          {layout.isMaximized && historyTransition.mounted && (
            <LocalChatMiniPanel
              width={effectiveHistoryWidth}
              motion={historyTransition.motionProps}
              activeSessionId={isRunPane(shownPane) ? "" : (activeSessionId ?? shownPane.sessionId)}
              activeRunId={activeRunPane?.runId ?? null}
              activeProviderThreadId={activeProviderThreadId}
              searchQuery={history.sessionQuery}
              onSearchQueryChange={history.setSessionQuery}
              project={sidebar.visibleHistoryProject}
              revealSession={revealSession}
              excludedProviderThreadIds={sidebar.childProviderThreadIds}
              nestedSessionIds={sidebar.nestedHistoryIds}
              completedSessionIds={sidebar.completedHistoryIds}
              hiddenCompletedCount={sidebar.hiddenCompletedCount}
              showCompleted={sidebar.showCompletedHistory}
              onShowCompletedChange={sidebar.setShowCompletedHistory}
              historyLoad={sidebar.historyLoad}
              spawnOutlineBySessionId={sidebar.spawnOutlineBySessionId}
              activityBySessionId={activityBySessionId}
              thinkingIndicatorStyle={thinkingIndicatorStyle}
              projectWarning={history.projectGroupingWarning}
              onSelect={(sessionId) => { void selectHistorySessionForActivePane(sessionId); }}
              onSelectAgent={(sessionId, agent) => { void selectAgentThreadForActivePane(sessionId, agent); }}
              onSelectRun={(row) => { chatActions.openRunPane({ taskId: row.taskId, runId: row.id, ...(row.scope !== undefined ? { scope: row.scope } : {}) }); }}
              onSelectRunStep={(row, executionId) => { chatActions.openRunPane({ taskId: row.taskId, runId: row.id, ...(row.scope !== undefined ? { scope: row.scope } : {}) }, { scrollToThreadId: executionId }); }}
              deleteError={deleteError}
              onDelete={handleDeleteSession}
            />
          )}
          {layout.isMaximized && historyVisible && (
            <ChatHistoryResizeHandle historyWidth={effectiveHistoryWidth} maxWidth={historyMaxWidth} onResize={resizeHistoryWidth} />
          )}
          <div className="hc-workspace">
            <ChatTabStrip
              tabs={tabs}
              activeId={shownPaneId}
              expanded={layout.isMaximized}
              needingYou={needingYou}
              historyVisible={historyVisible}
              onSelect={chatActions.focusPane}
              onEnterChat={panes.activatePane}
              onClose={panes.closePane}
              onMoveBefore={chatActions.moveChatBefore}
              onFreshChat={() => void openFreshChat()}
              onToggleExpanded={layout.toggleMaximized}
              onToggleHistory={toggleHistoryVisibility}
              onNextNeedingYou={() => panes.focusNeedingYou(1)}
            />
            <WorkspaceCommandsContext.Provider value={getWorkspaceCommands}>
              <WorkspaceChromeContext.Provider value={workspaceChrome}>
                <ChatPaneList
                  registerSideColumn={registerSideColumn}
                  registerPaneFind={registerPaneFind}
                  shownPane={shownPane}
                  tabPanels={layout.isMaximized}
                  focusPane={chatActions.focusPane}
                  closeChatPanel={closeChatPanel}
                  startFreshActiveSession={startFreshActiveSession}
                  projectLabelBySessionId={projectLabelBySessionId}
                  {...(renderObserver ? { renderObserver } : {})}
                />
              </WorkspaceChromeContext.Provider>
            </WorkspaceCommandsContext.Provider>
          </div>
        </div>
      )}
      {shortcutsOpen && <ChatShortcutHints onClose={() => { setShortcutsOpen(false); }} />}
    </div>
  );
}
