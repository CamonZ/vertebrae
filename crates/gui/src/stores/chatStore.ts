import { deleteChatTree, providerThreadSessionId } from "../query/deleteChatTree";
import { reduceSession, settleChild, type SessionEvent } from "./sessionReducer";
import { resetAcpHistoryRecovery } from "../utils/acpTranscriptPersistence";
import { localChatActivityStatus } from "../utils/localChatActivity";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";
import { create } from "zustand";
import { EMPTY_WORKSPACE } from "./chatWorkspace";
import {
  isDisposableClosedLocalChatSession,
  loadPersistedLocalChatSession,
  markLocalChatSessionCleared,
  isLocalChatSessionCleared,
  persistLocalChatSession,
} from "../query/localChatPersistence";
import { forgetChatView } from "./chatViewMemory";
import { createSessionHistory } from "../query/sessionHistory";
import { type LocalChatLifecycle, type ChatSession } from "./chatSession";
import { type ChatStoreState, type ChatStore } from "./chatStoreTypes";
import { chatNavigation, focusSessionInPaneLayout, removeSessionsFromRuntime } from "./chatLayout";
import { createProviderThreadSession, hydrateLocalSession, threadEvent, openChat } from "./openChat";
import { sessionCommands, shouldPersist } from "./sessionCommands";

export { providerThreadSessionId };
export { isLocalChatLifecycleBusy } from "../utils/localChatActivity";
export type { ChatPane, ChatWorkspaceLayout, LocalChatPane, RunChatPane, RunPaneTarget } from "./chatWorkspace";
export { isRunPane, paneSessionIds } from "./chatWorkspace";

export type * from "./chatSession";
export type { ChatStore, OpenRunPaneOptions } from "./chatStoreTypes";
export { normalizePaneLayout } from "./chatLayout";

const emptyState: ChatStoreState = {
  sessions: {},
  activeSessionId: null,
  paneLayout: EMPTY_WORKSPACE,
  panelOpen: false,
  composerFocusRevision: 0,
  composerFocusHandledRevision: 0,
  activityRevisions: {},
  spawnOutlineRevisions: {},
  spawnOutlineSignatures: {},
};

function spawnOutlineSignature({ messages, providerResumeId }: ChatSession) {
  const calls = messages.flatMap((row) =>
    row.kind === "tool_call" && !row.parentToolUseId && /^(agent|task)$/i.test(row.toolName)
      ? [row.toolId + ":" + row.input]
      : []
  );
  return [providerResumeId ?? "", ...calls].join("\0");
}

function spawnOutlineMetadataPatch(state: ChatStoreState, id: string, previous: ChatSession, next: ChatSession) {
  const before = state.spawnOutlineSignatures[id] ?? spawnOutlineSignature(previous);
  const signature = spawnOutlineSignature(next);
  if (before === signature) return {};
  const revision = (state.spawnOutlineRevisions[id] ?? 0) + 1;
  return {
    spawnOutlineSignatures: { ...state.spawnOutlineSignatures, [id]: signature },
    spawnOutlineRevisions: { ...state.spawnOutlineRevisions, [id]: revision },
  };
}

export function getLocalChatLifecycle(session: ChatSession | null | undefined): LocalChatLifecycle {
  return session?.lifecycle ?? "idle";
}

export function buildBackendSessionIdIndex(sessions: Record<string, ChatSession>): Record<string, string> {
  const index: Record<string, string> = {};
  for (const session of Object.values(sessions)) {
    if (session.backendSessionId) {
      index[session.backendSessionId] = session.id;
    }
  }
  return index;
}

export function findSessionIdByBackendSessionId(
  sessions: Record<string, ChatSession>,
  backendSessionId: string | null | undefined
): string | null {
  if (!backendSessionId) return null;
  return buildBackendSessionIdIndex(sessions)[backendSessionId] ?? null;
}

export const useChatStore = create<ChatStore>((set, get, { subscribe }) => {
  function lookup(id: string, state: ChatStoreState = get()): ChatSession | undefined {
    return Object.prototype.hasOwnProperty.call(state.sessions, id) ? state.sessions[id] : undefined;
  }

  function removeSessions(ids: Set<string>) {
    set((state) => removeSessionsFromRuntime(state, ids));
  }

  const { hydrateProviderMessagesInPlace, loadOlderReplayMessages } = createSessionHistory(lookup, dispatch, subscribe);

  const updateSession = (sessionId: string, event: SessionEvent): Promise<boolean> => {
    const session = lookup(sessionId);
    if (!session) return Promise.resolve(true);

    const next = reduceSession(session, event);
    if (next === session) return Promise.resolve(true);

    const outlineChanged = next.messages !== session.messages || next.providerResumeId !== session.providerResumeId;
    const activityChanged =
      next.activeTurn !== session.activeTurn || next.compactionActive !== session.compactionActive;

    set((state) => ({
      sessions: { ...state.sessions, [sessionId]: next },
      ...(activityChanged && {
        activityRevisions: { ...state.activityRevisions, [sessionId]: (state.activityRevisions[sessionId] ?? 0) + 1 },
      }),
      ...(outlineChanged && spawnOutlineMetadataPatch(state, sessionId, session, next)),
    }));

    if (
      event.domain === "replay"
        ? next.selectedSpeedTier !== session.selectedSpeedTier
        : shouldPersist(event, session, next) || needsActivitySave(session, next)
    )
      return persistLocalChatSession(next);
    return Promise.resolve(true);
  };

  function needsActivitySave(previous: ChatSession, next: ChatSession) {
    const activity = previous.activityStatus ?? localChatActivityStatus(previous);
    const changed = activity !== next.activityStatus || previous.lifecycle !== next.lifecycle;
    return changed && Boolean(loadPersistedLocalChatSession(previous.id));
  }

  function settleFamily(id: string, event?: SessionEvent) {
    const changes: Record<string, ChatSession> = {};
    const saves: ChatSession[] = [];
    function collect(previous: ChatSession, next: ChatSession, save: boolean) {
      if (previous === next) return;
      changes[next.id] = next;
      if (save) saves.push(next);
    }

    const owner = lookup(id);
    if (owner) {
      const stopped = reduceSession(owner, { domain: "metadata", kind: "stopChildren" });
      const next = event ? reduceSession(stopped, event) : stopped;
      collect(owner, next, needsActivitySave(owner, next));
    }

    for (const child of Object.values(get().sessions)) {
      if (child.providerChild?.ownerSessionId !== id) continue;
      const next = settleChild(child, child.providerChild.turnId);
      collect(child, next, next.messages !== child.messages);
    }

    if (Object.keys(changes).length) set((state) => ({ sessions: { ...state.sessions, ...changes } }));
    for (const session of saves) void persistLocalChatSession(session);
  }

  function dispatch(id: string, event: SessionEvent): boolean {
    const previous = lookup(id);
    if (!previous) return false;

    void updateSession(id, event);
    return previous !== lookup(id);
  }

  const services = { set, get, lookup, dispatch, settleFamily, updateSession, hydrateProviderMessagesInPlace };
  return {
    ...emptyState,
    ...chatNavigation(services),
    ...sessionCommands(services),
    ...openChat(services),
    dispatch,
    loadOlderReplayMessages,

    ensureProviderThreadSession: (input) => {
      const id = providerThreadSessionId(input.harness, input.providerResumeId);
      const existing = lookup(id);
      if (
        isLocalChatSessionCleared(id) ||
        (input.providerParentResumeId &&
          isLocalChatSessionCleared(providerThreadSessionId(input.harness, input.providerParentResumeId))) ||
        (input.ownerSessionId && isLocalChatSessionCleared(input.ownerSessionId))
      )
        return id;

      const owner = input.ownerSessionId ? lookup(input.ownerSessionId) : undefined;
      const event = threadEvent(input, owner, existing);
      if (existing) dispatch(id, event);
      else {
        const session = reduceSession(hydrateLocalSession(createProviderThreadSession(input)), event);
        set((state) => ({ sessions: { ...state.sessions, [id]: session } }));
      }
      return id;
    },

    setProviderChildActivity: (id, active, turnId = null) => {
      const child = lookup(id)?.providerChild;
      if (!child || (active && lookup(child.ownerSessionId)?.providerChildrenStopped)) return;
      dispatch(id, { domain: "metadata", kind: "child", active, turnId });
    },

    settleProviderChildren: (id) => {
      settleFamily(id);
    },

    refreshProviderThreadSession: (sessionId) => {
      const session = lookup(sessionId);
      if (session?.providerReplay?.error && session.providerReplay.hasMore && session.providerReplay.nextCursor) {
        void get().loadOlderReplayMessages(sessionId);
      } else if (session) {
        hydrateProviderMessagesInPlace(sessionId, session, true);
      }
    },

    selectProviderThreadSession: (input) => {
      const providerResumeId = input.providerResumeId.trim();
      if (!providerResumeId) return Promise.resolve(null);

      const projectPath = input.projectPath ?? null;
      const runtimeSessionId = get().ensureProviderThreadSession({ ...input, providerResumeId, projectPath });

      const selected = lookup(runtimeSessionId);
      if (!selected) return Promise.resolve(null);
      hydrateProviderMessagesInPlace(runtimeSessionId, selected);

      set((state) => ({
        ...focusSessionInPaneLayout(state, runtimeSessionId, input.preferredPaneId),
        panelOpen: true,
        composerFocusRevision: state.composerFocusRevision + 1,
      }));

      return Promise.resolve(runtimeSessionId);
    },

    deleteLocalSession: (id, close) => deleteChatTree(id, () => get().sessions, removeSessions, close),

    markSessionClosed: (sessionId) => {
      flushPendingLocalChatText();
      get().interruptStreamingAssistant(sessionId);

      const session = lookup(sessionId);
      if (!session) return;
      const closedSession = reduceSession(session, { domain: "runtime", kind: "close" });
      if (isDisposableClosedLocalChatSession(closedSession)) {
        void persistLocalChatSession(closedSession);
        set((state) => {
          return removeSessionsFromRuntime(state, new Set([sessionId]));
        });
        return;
      }
      dispatch(sessionId, { domain: "runtime", kind: "close" });
    },

    clearMessages: (sessionId) => {
      flushPendingLocalChatText();

      if (!lookup(sessionId)) return;

      markLocalChatSessionCleared(sessionId);
      dispatch(sessionId, { domain: "runtime", kind: "reset", timestamp: new Date().toISOString() });
    },

    reset: () => {
      resetAcpHistoryRecovery();
      flushPendingLocalChatText();
      forgetChatView();

      set(emptyState);
    },
  };
});
